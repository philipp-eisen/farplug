//! The computer that has the device.

use std::{io, time::Duration};

use iroh::{
    Endpoint, EndpointAddr,
    endpoint::{Connection, ConnectionError},
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::{sleep, timeout},
};

use crate::{
    device::Device,
    relay::relay,
    request::{Refusal, Secret},
    wire::{self, Answer, Offer},
};

const CONNECT_WITHIN: Duration = Duration::from_secs(20);
const TRY_AGAIN_AFTER: Duration = Duration::from_secs(1);

/// Gives the device again and again, once for each time that it connects.
pub trait Source {
    type Stream: AsyncRead + AsyncWrite + Unpin;

    /// Waits for the device. It fails when the source has ended and gives no more devices.
    fn next(&mut self) -> impl Future<Output = io::Result<(Device, Self::Stream)>>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Connected,
    ConnectionLost,
    Lent(Device),
    Unplugged(Device),
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error("The other computer did not answer. Is the program still open there?")]
    NoAnswer,
    #[error("The program that takes the device has stopped.")]
    NoDevice(#[source] io::Error),
}

/// Lends the devices of the source until the borrower ends the loan.
pub async fn lend(
    endpoint: &Endpoint,
    borrower: EndpointAddr,
    secret: Secret,
    source: &mut impl Source,
    tell: impl Fn(Event),
) -> Result<(), Error> {
    let mut connection = connect(endpoint, borrower.clone(), &secret).await?;
    loop {
        tell(Event::Connected);
        serve(&connection, source, &tell).await?;
        if matches!(connection.close_reason(), Some(ConnectionError::ApplicationClosed(_))) {
            return Ok(());
        }
        tell(Event::ConnectionLost);
        let again = async {
            loop {
                match connect(endpoint, borrower.clone(), &secret).await {
                    Err(Error::NoAnswer) => sleep(TRY_AGAIN_AFTER).await,
                    result => break result,
                }
            }
        };
        connection = timeout(wire::RETURN_WITHIN, again).await.unwrap_or(Err(Error::NoAnswer))?;
    }
}

async fn connect(endpoint: &Endpoint, borrower: EndpointAddr, secret: &Secret) -> Result<Connection, Error> {
    let greet = async {
        let connection = endpoint.connect(borrower, wire::PROTOCOL).await.map_err(io::Error::other)?;
        let (mut output, mut input) = connection.open_bi().await?;
        wire::write_message(&mut output, &Offer { secret: secret.clone() }).await?;
        let answer: Answer = wire::read_message(&mut input).await?;
        io::Result::Ok((connection, answer))
    };
    let Ok(Ok((connection, answer))) = timeout(CONNECT_WITHIN, greet).await else {
        return Err(Error::NoAnswer);
    };
    answer?;
    Ok(connection)
}

/// Serves until the connection ends.
async fn serve(
    connection: &Connection,
    source: &mut impl Source,
    tell: &impl Fn(Event),
) -> Result<(), Error> {
    loop {
        let (device, stream) = tokio::select! {
            _ = connection.closed() => return Ok(()),
            next = source.next() => next.map_err(Error::NoDevice)?,
        };
        let Ok((mut output, input)) = connection.open_bi().await else { return Ok(()) };
        if wire::write_message(&mut output, &device).await.is_err() {
            return Ok(());
        }
        tell(Event::Lent(device.clone()));
        relay(stream, output, input).await;
        if connection.close_reason().is_none() {
            tell(Event::Unplugged(device));
        }
    }
}
