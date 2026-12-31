//! The computer that uses a device.

use std::{
    io,
    pin::Pin,
    time::{Duration, Instant},
};

use iroh::{
    Endpoint,
    endpoint::{Connection, ConnectionError, RecvStream, SendStream},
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
    wire::{self, Answer, Offer},
};

const GREET_WITHIN: Duration = Duration::from_secs(5);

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
    loop {
        let incoming = tokio::select! {
            end = state.ended() => match (end, state) {
                (End::Lost, State::Serving(_)) => {
                    tell(Event::LenderLost);
                    state = State::Waiting(Instant::now() + wire::RETURN_WITHIN, End::Lost);
                    continue;
                }
                (end, _) => return end,
            },
            incoming = endpoint.accept() => match incoming {
                Some(incoming) => incoming,
                None => return End::Lost,
            },
        };
        let Ok(Ok(connection)) = timeout(GREET_WITHIN, incoming).await else { continue };
        if let Ok(Ok(Ok(()))) = timeout(GREET_WITHIN, greet(&connection, &mut request)).await {
            tell(Event::LenderConnected);
            // The lender knows first that a connection is lost, so this can replace one.
            state = State::Serving(Box::pin(serve(connection, ports.clone(), tell.clone())));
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

/// Checks the secret of the lender before anything else.
async fn greet(connection: &Connection, request: &mut Request) -> io::Result<Result<(), Refusal>> {
    let (mut output, mut input) = connection.accept_bi().await?;
    let offer: Offer = wire::read_message(&mut input).await?;
    let answer: Answer = request.accept(connection.remote_id(), &offer.secret, Instant::now());
    wire::write_message(&mut output, &answer).await?;
    let _ = output.finish();
    if answer.is_err() {
        // The lender closes the connection after it has the answer.
        connection.closed().await;
    }
    Ok(answer)
}

async fn serve(
    connection: Connection,
    ports: impl Ports,
    tell: impl Fn(Event) + Clone + Send + 'static,
) -> End {
    let mut devices = JoinSet::new();
    let reason = loop {
        match connection.accept_bi().await {
            Ok((output, input)) => {
                devices.spawn(use_device(output, input, ports.clone(), tell.clone()));
            }
            Err(reason) => break reason,
        }
    };
    // The streams end with the connection, so each device disconnects now.
    devices.join_all().await;
    match reason {
        ConnectionError::ApplicationClosed(_) => End::Returned,
        _ => End::Lost,
    }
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
