//! The messages between the two computers.
//!
//! The lender connects. Its first stream has one `Offer` and gets one `Answer`. Each other stream is
//! one connection of the device: a `Device`, and then the USB/IP requests and answers. A phone can
//! disconnect and return, so one loan can have many of these streams.
//!
//! The end of a `Loan` ends the connection with `FINISHED`. After any other end, the lender connects
//! again.

use std::{io, time::Duration};

use iroh::endpoint::{Connection, ConnectionError};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::request::{Refusal, Secret};

pub const PROTOCOL: &[u8] = b"usb-tunnel/1";

/// How long both computers try to continue a loan after they lost the connection.
pub const RETURN_WITHIN: Duration = Duration::from_mins(5);

/// A connection that is dropped before the loan started also closes, but with the number 0.
const FINISHED: u32 = 1;

const MAX_MESSAGE: u32 = 4096;

/// An accepted connection. It tells the other computer that the loan is over when it is dropped.
pub struct Loan(pub Connection);

impl Drop for Loan {
    fn drop(&mut self) {
        self.0.close(FINISHED.into(), &[]);
    }
}

#[must_use]
pub fn is_finished(reason: &ConnectionError) -> bool {
    matches!(reason, ConnectionError::ApplicationClosed(close) if close.error_code == FINISHED.into())
}

#[derive(Serialize, Deserialize)]
pub struct Offer {
    pub secret: Secret,
}

pub type Answer = Result<(), Refusal>;

pub async fn write_message(
    stream: &mut (impl AsyncWrite + Unpin),
    message: &impl Serialize,
) -> io::Result<()> {
    let bytes = serde_json::to_vec(message)?;
    let length = u32::try_from(bytes.len()).map_err(io::Error::other)?;
    stream.write_u32(length).await?;
    stream.write_all(&bytes).await
}

pub async fn read_message<T: DeserializeOwned>(stream: &mut (impl AsyncRead + Unpin)) -> io::Result<T> {
    let length = stream.read_u32().await?;
    if length > MAX_MESSAGE {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "The message is too long."));
    }
    let mut bytes = vec![0; length as usize];
    stream.read_exact(&mut bytes).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_long_message_is_refused_before_it_is_read() {
        let mut input: &[u8] = &[0xff; 4];
        let error = read_message::<String>(&mut input).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
}
