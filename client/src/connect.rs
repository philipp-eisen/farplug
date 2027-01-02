//! Uses a device that another computer shares.

use std::io;

use iroh::{Endpoint, EndpointAddr, endpoint::Connection};
use serde::de::DeserializeOwned;

use crate::{
    borrow::{End, Event, Ports, use_devices},
    share::{self, Refusal},
    wire::{self, Ask, Listing, Loan},
};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error("The other computer does not answer.")]
    NoAnswer,
}

async fn ask<T: DeserializeOwned>(
    endpoint: &Endpoint,
    lender: &EndpointAddr,
    ask: &Ask,
) -> io::Result<(Connection, Result<T, Refusal>)> {
    let connection =
        endpoint.connect(lender.clone(), wire::SHARE_PROTOCOL).await.map_err(io::Error::other)?;
    let (mut output, mut input) = connection.open_bi().await?;
    wire::write_message(&mut output, ask).await?;
    let answer = wire::read_message(&mut input).await?;
    Ok((connection, answer))
}

/// The devices that the other computer shares with this one.
pub async fn devices(endpoint: &Endpoint, lender: &EndpointAddr) -> Result<Vec<Listing>, Error> {
    let (_, answer) = wire::connect(|| ask(endpoint, lender, &Ask::List)).await.ok_or(Error::NoAnswer)?;
    Ok(answer?)
}

/// Uses the device until the other computer ends the loan. Drop the future to give it back.
pub async fn connect(
    endpoint: &Endpoint,
    lender: &EndpointAddr,
    device: share::Id,
    ports: impl Ports,
    tell: impl Fn(Event) + Clone + Send + 'static,
) -> Result<(), Error> {
    let greet = || async {
        let (connection, answer) = ask::<()>(endpoint, lender, &Ask::Use(device)).await?;
        Ok(answer.map(|()| Loan(connection)))
    };
    let mut loan = wire::connect(greet).await.ok_or(Error::NoAnswer)??;
    loop {
        tell(Event::LenderConnected);
        match use_devices(&loan, ports.clone(), tell.clone()).await {
            End::Lost => tell(Event::LenderLost),
            End::Returned | End::Expired => return Ok(()),
        }
        loan = wire::connect_again(greet).await.ok_or(Error::NoAnswer)??;
    }
}
