//! The computer that uses a device.

use std::{
    io,
    pin::Pin,
    time::{Duration, Instant},
};

use iroh::{
    Endpoint,
    endpoint::{Connection, Incoming, RecvStream, SendStream},
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    task::JoinSet,
    time::{sleep_until, timeout},
};

use crate::{
    device::Device,
    relay::relay,
    request::{Refusal, Request, VALID_FOR},
    wire::{self, Answer, Loan, Offer},
};

const GREET_WITHIN: Duration = Duration::from_secs(5);
/// Strangers can connect too, and they must not keep the lender out for long.
const MAX_GREETINGS: usize = 32;

/// Makes virtual USB ports. The tests have one without an operating system.
pub trait Ports: Clone + Send + Sync + 'static {
    type Stream: AsyncRead + AsyncWrite + Unpin + Send;

    /// Connects a device, and gives the requests of the operating system for it.
    fn attach(&self, device: &Device) -> impl Future<Output = io::Result<Self::Stream>> + Send;
}

#[derive(Clone, Debug, PartialEq, Eq)]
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
                    greetings.spawn(timeout(GREET_WITHIN, read_offer(incoming)));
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
                        tokio::spawn(timeout(GREET_WITHIN, refuse(visitor, refusal)));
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

/// A computer that connected and waits for an answer.
struct Visitor {
    connection: Connection,
    output: SendStream,
}

impl Visitor {
    async fn answer(&mut self, answer: Answer) -> io::Result<()> {
        wire::write_message(&mut self.output, &answer).await?;
        self.output.finish().map_err(io::Error::other)
    }
}

async fn read_offer(incoming: Incoming) -> io::Result<(Offer, Visitor)> {
    let connection = incoming.await.map_err(io::Error::other)?;
    let (output, mut input) = connection.accept_bi().await?;
    Ok((wire::read_message(&mut input).await?, Visitor { connection, output }))
}

async fn refuse(mut visitor: Visitor, refusal: Refusal) -> io::Result<()> {
    visitor.answer(Err(refusal)).await?;
    // The lender closes the connection after it has the answer.
    visitor.connection.closed().await;
    Ok(())
}

async fn serve(
    mut visitor: Visitor,
    ports: impl Ports,
    tell: impl Fn(Event) + Clone + Send + 'static,
) -> End {
    let answered = visitor.answer(Ok(())).await;
    let loan = Loan(visitor.connection);
    if answered.is_err() {
        return End::Lost;
    }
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
