//! Copies USB/IP data between a device or a virtual port and the other computer.

use iroh::endpoint::{RecvStream, SendStream};
use tokio::io::{AsyncRead, AsyncWrite, BufReader, copy_buf, split};

const BUFFER: usize = 64 * 1024;

/// Copies in both directions until one of them ends. A device cannot work with only one direction.
pub async fn relay(local: impl AsyncRead + AsyncWrite, mut output: SendStream, input: RecvStream) {
    let (reader, mut writer) = split(local);
    let mut reader = BufReader::with_capacity(BUFFER, reader);
    let mut input = BufReader::with_capacity(BUFFER, input);
    tokio::select! {
        _ = copy_buf(&mut reader, &mut output) => (),
        _ = copy_buf(&mut input, &mut writer) => (),
    }
}
