//! The messages between the two computers.
//!
//! The lender connects. Its first stream has one `Offer` and gets one `Answer`. Each other stream is
//! one connection of the device: a `Device`, and then the USB/IP requests and answers. A phone can
//! disconnect and return, so one loan can have many of these streams.
//!
//! For a shared device, the borrower connects. Its first stream has one `Ask` and gets one answer. If
//! the answer to `Ask::Use` is good, the lender opens the other streams in the same way.
//!
//! The end of a `Loan` ends the connection with `FINISHED`. After any other end, the computer that
//! connected does it again.

use std::{io, time::Duration};

use iroh::{
    Endpoint,
    endpoint::{
        Builder, Connection, ConnectionError, Incoming, QuicTransportConfig, SendStream, presets::Preset,
    },
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    time::{sleep, timeout},
};

use crate::{
    device::{Device, Name},
    request::{Refusal, Secret},
    share,
};

pub const PROTOCOL: &[u8] = b"yoinkport/1";
pub const SHARE_PROTOCOL: &[u8] = b"yoinkport/share/1";

/// How long a computer that connects can take for its first message.
pub const GREET_WITHIN: Duration = Duration::from_secs(5);
/// Strangers can connect too, and they must not keep the others out for long.
pub const MAX_GREETINGS: usize = 32;

const CONNECT_WITHIN: Duration = Duration::from_secs(20);
const TRY_AGAIN_AFTER: Duration = Duration::from_secs(1);

/// How long both computers try to continue a loan after they lost the connection.
pub const RETURN_WITHIN: Duration = Duration::from_mins(5);

/// A connection that is dropped before the loan started also closes, but with the number 0.
const FINISHED: u32 = 1;

const MAX_MESSAGE: u32 = 64 * 1024;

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

/// What a computer wants from another one that shares devices.
#[derive(Serialize, Deserialize)]
pub enum Ask {
    /// The answer is `Result<Vec<Listing>, share::Refusal>`.
    List,
    /// The answer is `Result<(), share::Refusal>`.
    Use(share::Id),
}

/// A shared device, for the computers that can use it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listing {
    pub id: share::Id,
    pub device: Device,
    pub state: State,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Free,
    UsedBy(Name),
}

/// A computer that connected and waits for an answer.
pub struct Visitor {
    pub connection: Connection,
    output: SendStream,
}

impl Visitor {
    /// Waits for the first message.
    pub async fn greet<T: DeserializeOwned>(incoming: Incoming) -> io::Result<(T, Self)> {
        let connection = incoming.await.map_err(io::Error::other)?;
        let (output, mut input) = connection.accept_bi().await?;
        Ok((read_message(&mut input).await?, Self { connection, output }))
    }

    pub async fn answer(&mut self, answer: &impl Serialize) -> io::Result<()> {
        write_message(&mut self.output, answer).await?;
        self.output.finish().map_err(io::Error::other)
    }

    /// Gives the only answer that this visitor gets.
    pub async fn dismiss(mut self, answer: impl Serialize) {
        let say = async {
            self.answer(&answer).await?;
            // The other computer closes the connection after it has the answer.
            self.connection.closed().await;
            io::Result::Ok(())
        };
        // A visitor that does not listen gets no answer.
        let _ = timeout(GREET_WITHIN, say).await;
    }
}

/// Each loan needs the stream of the greeting and one for each device. The memory for more of them
/// would only help an attacker.
const MAX_STREAMS: u8 = 16;

/// Starts to make an endpoint for one of the two protocols.
pub fn endpoint(preset: impl Preset, protocol: &[u8]) -> Builder {
    let limits = QuicTransportConfig::builder()
        .max_concurrent_bidi_streams(MAX_STREAMS.into())
        .max_concurrent_uni_streams(0_u8.into())
        .build();
    Endpoint::builder(preset).alpns(vec![protocol.to_vec()]).transport_config(limits)
}

/// Tries one time to reach the other computer.
pub async fn connect<T, F: Future<Output = io::Result<T>>>(greet: impl Fn() -> F) -> Option<T> {
    timeout(CONNECT_WITHIN, greet()).await.ok()?.ok()
}

/// Tries to reach the other computer again, as long as it keeps the loan.
pub async fn connect_again<T, F: Future<Output = io::Result<T>>>(greet: impl Fn() -> F) -> Option<T> {
    let again = async {
        loop {
            if let Some(result) = connect(&greet).await {
                break result;
            }
            sleep(TRY_AGAIN_AFTER).await;
        }
    };
    timeout(RETURN_WITHIN, again).await.ok()
}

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
