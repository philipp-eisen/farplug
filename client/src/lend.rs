//! The computer that has the device.

use std::io;

use iroh::{Endpoint, EndpointAddr, endpoint::Connection};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::{
    device::Device,
    relay::relay,
    request::{Refusal, Secret},
    wire::{self, Answer, Loan, Offer},
};

/// Gives the device again and again, once for each time that it connects.
pub trait Source: Send {
    type Stream: AsyncRead + AsyncWrite + Unpin + Send;

    /// Waits for the device. It fails when the source has ended and gives no more devices.
    fn next(&mut self) -> impl Future<Output = io::Result<(Device, Self::Stream)>> + Send;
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
    let greet = || async {
        let connection =
            endpoint.connect(borrower.clone(), wire::PROTOCOL).await.map_err(io::Error::other)?;
        let (mut output, mut input) = connection.open_bi().await?;
        wire::write_message(&mut output, &Offer { secret: secret.clone() }).await?;
        let answer: Answer = wire::read_message(&mut input).await?;
        Ok(answer.map(|()| Loan(connection)))
    };
    let mut loan = wire::connect(greet).await.ok_or(Error::NoAnswer)??;
    loop {
        tell(Event::Connected);
        serve(&loan.0, source, &tell).await.map_err(Error::NoDevice)?;
        if loan.0.close_reason().is_some_and(|reason| wire::is_finished(&reason)) {
            return Ok(());
        }
        tell(Event::ConnectionLost);
        loan = wire::connect_again(greet).await.ok_or(Error::NoAnswer)??;
    }
}

/// Serves until the connection ends. It fails when the source has ended.
pub(crate) async fn serve(
    connection: &Connection,
    source: &mut impl Source,
    tell: &impl Fn(Event),
) -> io::Result<()> {
    loop {
        let (device, stream) = tokio::select! {
            _ = connection.closed() => return Ok(()),
            next = source.next() => next?,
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
