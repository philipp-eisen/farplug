//! The computer that uses a device.

use std::{io, pin::Pin, time::Instant};

use iroh::{
    Endpoint,
    endpoint::{RecvStream, SendStream},
};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    task::JoinSet,
    time::{sleep_until, timeout},
};

use crate::{
    device::Device,
    relay::relay,
    request::{Request, VALID_FOR},
    wire::{self, Answer, GREET_WITHIN, Loan, MAX_GREETINGS, Offer, Visitor},
};

/// Makes virtual USB ports. The tests have one without an operating system.
pub trait Ports: Clone + Send + Sync + 'static {
    type Stream: AsyncRead + AsyncWrite + Unpin + Send;

    /// Connects a device, and gives the requests of the operating system for it.
    fn attach(&self, device: &Device) -> impl Future<Output = io::Result<Self::Stream>> + Send;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    LenderConnected,
    LenderLost,
    Attached(Device),
    AttachFailed(Device, String),
    Detached(Device),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum End {
    #[error("The other person stopped the loan.")]
    Returned,
    #[error("The other computer did not come back.")]
    Lost,
    #[error("Nobody used the code. Start the program again for a new one.")]
    Expired,
}

/// Waits for the lender of the request, and uses its devices until the loan ends.
pub async fn borrow(
    endpoint: &Endpoint,
    mut request: Request,
    ports: impl Ports,
    tell: impl Fn(Event) + Clone + Send + 'static,
) -> End {
    let mut state = State::Waiting(Instant::now() + VALID_FOR, End::Expired);
    let mut greetings = JoinSet::new();
    loop {
        tokio::select! {
            end = state.ended() => match (end, state) {
                (End::Lost, State::Serving(_)) => {
                    tell(Event::LenderLost);
                    state = State::Waiting(Instant::now() + wire::RETURN_WITHIN, End::Lost);
                }
                (end, _) => return end,
            },
            incoming = endpoint.accept(), if greetings.len() < MAX_GREETINGS => match incoming {
                Some(incoming) => {
                    greetings.spawn(timeout(GREET_WITHIN, Visitor::greet::<Offer>(incoming)));
                }
                None => return End::Lost,
            },
            Some(greeting) = greetings.join_next() => {
                let Ok(Ok(Ok((offer, visitor)))) = greeting else { continue };
                match request.accept(visitor.connection.remote_id(), &offer.secret, Instant::now()) {
                    Ok(()) => {
                        tell(Event::LenderConnected);
                        // The lender knows first that a connection is lost, so this can replace one.
                        state = State::Serving(Box::pin(serve(visitor, ports.clone(), tell.clone())));
                    }
                    Err(refusal) => {
                        tokio::spawn(visitor.dismiss(Answer::Err(refusal)));
                    }
                }
            }
        }
    }
}

enum State {
    Waiting(Instant, End),
    Serving(Pin<Box<dyn Future<Output = End> + Send>>),
}

impl State {
    async fn ended(&mut self) -> End {
        match self {
            Self::Waiting(deadline, end) => {
                sleep_until((*deadline).into()).await;
                *end
            }
            Self::Serving(serving) => serving.await,
        }
    }
}

async fn serve(
    mut visitor: Visitor,
    ports: impl Ports,
    tell: impl Fn(Event) + Clone + Send + 'static,
) -> End {
    let answered = visitor.answer(&Answer::Ok(())).await;
    let loan = Loan(visitor.connection);
    if answered.is_err() {
        return End::Lost;
    }
    use_devices(&loan, ports, tell).await
}

/// Uses each device that the lender connects, until the connection ends.
pub(crate) async fn use_devices(
    loan: &Loan,
    ports: impl Ports,
    tell: impl Fn(Event) + Clone + Send + 'static,
) -> End {
    let mut devices = JoinSet::new();
    let reason = loop {
        match loan.0.accept_bi().await {
            Ok((output, input)) => {
                devices.spawn(use_device(output, input, ports.clone(), tell.clone()));
            }
            Err(reason) => break reason,
        }
    };
    // The streams end with the connection, so each device disconnects now.
    devices.join_all().await;
    if wire::is_finished(&reason) { End::Returned } else { End::Lost }
}

async fn use_device(output: SendStream, mut input: RecvStream, ports: impl Ports, tell: impl Fn(Event)) {
    let Ok(Ok(device)) = timeout(GREET_WITHIN, wire::read_message::<Device>(&mut input)).await else {
        return;
    };
    match ports.attach(&device).await {
        Ok(port) => {
            tell(Event::Attached(device.clone()));
            relay(port, output, input).await;
            tell(Event::Detached(device));
        }
        Err(error) => tell(Event::AttachFailed(device, error.to_string())),
    }
}
