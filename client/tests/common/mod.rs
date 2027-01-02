//! Computers in one process, without a relay and without drivers.

use std::{io, time::Duration};

use iroh::{Endpoint, RelayMode, SecretKey, endpoint::presets};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex, split},
    sync::mpsc,
    time::timeout,
};
use yoinkport::{
    borrow::Ports,
    device::{Device, Speed},
    lend::Source,
    wire,
};

pub const SOON: Duration = Duration::from_secs(20);

/// Each of the tests uses only one of the protocols.
pub async fn computer(key: &SecretKey, protocol: &[u8]) -> Endpoint {
    wire::endpoint(presets::Minimal, protocol)
        .relay_mode(RelayMode::Disabled)
        .secret_key(key.clone())
        .bind()
        .await
        .unwrap()
}

pub fn phone() -> Device {
    Device { name: "Phone".to_owned().into(), vendor: 1, product: 2, speed: Speed::High, id: 0x1_0002 }
}

/// Gives the other end of each attached device to the test.
#[derive(Clone)]
pub struct TestPorts(pub mpsc::UnboundedSender<DuplexStream>);

impl Ports for TestPorts {
    type Stream = DuplexStream;

    async fn attach(&self, device: &Device) -> io::Result<DuplexStream> {
        assert_eq!(device, &phone());
        let (ours, theirs) = duplex(1024);
        self.0.send(theirs).map_err(io::Error::other)?;
        Ok(ours)
    }
}

/// A device that is always there and sends back what it gets.
pub struct Echo;

impl Source for Echo {
    type Stream = DuplexStream;

    async fn next(&mut self) -> io::Result<(Device, DuplexStream)> {
        let (ours, theirs) = duplex(1024);
        let (mut input, mut output) = split(theirs);
        tokio::spawn(async move { tokio::io::copy(&mut input, &mut output).await });
        Ok((phone(), ours))
    }
}

/// Checks that the next attached device sends back what it gets.
pub async fn check_echo(devices: &mut mpsc::UnboundedReceiver<DuplexStream>) -> DuplexStream {
    let mut device = timeout(SOON, devices.recv()).await.unwrap().unwrap();
    let sent = vec![7; 100_000];
    let mut received = vec![0; sent.len()];
    let (mut input, mut output) = split(&mut device);
    let (written, read) = tokio::join!(output.write_all(&sent), input.read_exact(&mut received));
    written.unwrap();
    read.unwrap();
    assert_eq!(received, sent);
    device
}
