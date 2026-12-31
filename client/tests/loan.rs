//! Lends an echo between two computers in one process, without a relay and without drivers.

use std::{
    io,
    time::{Duration, Instant},
};

use iroh::{Endpoint, EndpointAddr, RelayMode, SecretKey, endpoint::presets};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex, split},
    sync::mpsc,
    time::timeout,
};
use usb_tunnel::{
    borrow::{self, End, Ports, borrow},
    device::{Device, Speed},
    lend::{self, Source, lend},
    request::{Refusal, Request, Secret},
    wire,
};

const SOON: Duration = Duration::from_secs(20);

async fn computer(key: &SecretKey) -> Endpoint {
    Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .secret_key(key.clone())
        .alpns(vec![wire::PROTOCOL.to_vec()])
        .bind()
        .await
        .unwrap()
}

fn phone() -> Device {
    Device { name: "Phone".to_owned().into(), vendor: 1, product: 2, speed: Speed::High, id: 0x1_0002 }
}

/// Gives the other end of each attached device to the test.
#[derive(Clone)]
struct TestPorts(mpsc::UnboundedSender<DuplexStream>);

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
struct Echo;

impl Source for Echo {
    type Stream = DuplexStream;

    async fn next(&mut self) -> io::Result<(Device, DuplexStream)> {
        let (ours, theirs) = duplex(1024);
        let (mut input, mut output) = split(theirs);
        tokio::spawn(async move { tokio::io::copy(&mut input, &mut output).await });
        Ok((phone(), ours))
    }
}

struct Borrower {
    endpoint: Endpoint,
    address: EndpointAddr,
    secret: Secret,
    devices: mpsc::UnboundedReceiver<DuplexStream>,
    loan: tokio::task::JoinHandle<End>,
}

async fn borrower() -> Borrower {
    let endpoint = computer(&SecretKey::generate()).await;
    let address = endpoint.addr();
    let secret = Secret::random();
    let request = Request::new(secret.clone(), Instant::now());
    let (send, devices) = mpsc::unbounded_channel();
    let ours = endpoint.clone();
    let loan =
        tokio::spawn(async move { borrow(&ours, request, TestPorts(send), |_: borrow::Event| ()).await });
    Borrower { endpoint, address, secret, devices, loan }
}

impl Borrower {
    async fn check_echo(&mut self) -> DuplexStream {
        let mut device = timeout(SOON, self.devices.recv()).await.unwrap().unwrap();
        let sent = vec![7; 100_000];
        let mut received = vec![0; sent.len()];
        let (mut input, mut output) = split(&mut device);
        let (written, read) = tokio::join!(output.write_all(&sent), input.read_exact(&mut received));
        written.unwrap();
        read.unwrap();
        assert_eq!(received, sent);
        device
    }

    fn lend_from(&self, endpoint: Endpoint) -> tokio::task::JoinHandle<Result<(), lend::Error>> {
        let (address, secret) = (self.address.clone(), self.secret.clone());
        tokio::spawn(async move { lend(&endpoint, address, secret, &mut Echo, |_| ()).await })
    }
}

#[tokio::test]
async fn a_loan_ends_when_the_lender_stops() {
    let mut borrower = borrower().await;
    let lender = computer(&SecretKey::generate()).await;
    let loan = borrower.lend_from(lender.clone());
    let mut device = borrower.check_echo().await;
    loan.abort();
    lender.close().await;
    assert_eq!(timeout(SOON, borrower.loan).await.unwrap().unwrap(), End::Returned);
    assert_eq!(device.read(&mut [0]).await.unwrap(), 0, "the device is disconnected");
}

#[tokio::test]
async fn the_borrower_can_end_the_loan() {
    let mut borrower = borrower().await;
    let loan = borrower.lend_from(computer(&SecretKey::generate()).await);
    let _device = borrower.check_echo().await;
    borrower.loan.abort();
    assert!(borrower.loan.await.unwrap_err().is_cancelled());
    borrower.endpoint.close().await;
    timeout(SOON, loan).await.unwrap().unwrap().unwrap();
}

#[tokio::test]
async fn a_device_returns_after_it_disconnects() {
    let mut borrower = borrower().await;
    let _loan = borrower.lend_from(computer(&SecretKey::generate()).await);
    drop(borrower.check_echo().await);
    borrower.check_echo().await;
}

#[tokio::test]
async fn the_same_lender_can_replace_its_connection() {
    let mut borrower = borrower().await;
    let key = SecretKey::generate();
    let _first = borrower.lend_from(computer(&key).await);
    let mut old = borrower.check_echo().await;
    let _second = borrower.lend_from(computer(&key).await);
    borrower.check_echo().await;
    assert_eq!(old.read(&mut [0]).await.unwrap(), 0, "the old device is disconnected");
}

#[tokio::test]
async fn nobody_else_can_use_the_request() {
    let mut borrower = borrower().await;
    let stranger = computer(&SecretKey::generate()).await;
    let guess = lend(&stranger, borrower.address.clone(), Secret::random(), &mut Echo, |_| ()).await;
    assert!(matches!(guess, Err(lend::Error::Refused(Refusal::WrongSecret))), "{guess:?}");
    let _loan = borrower.lend_from(computer(&SecretKey::generate()).await);
    let _device = borrower.check_echo().await;
    let late = lend(&stranger, borrower.address.clone(), borrower.secret.clone(), &mut Echo, |_| ()).await;
    assert!(matches!(late, Err(lend::Error::Refused(Refusal::Used))), "{late:?}");
}

#[tokio::test]
async fn a_lender_can_try_again_after_it_missed_the_answer() {
    let mut borrower = borrower().await;
    let lender = computer(&SecretKey::generate()).await;
    let connection = lender.connect(borrower.address.clone(), wire::PROTOCOL).await.unwrap();
    let (mut output, input) = connection.open_bi().await.unwrap();
    wire::write_message(&mut output, &wire::Offer { secret: borrower.secret.clone() }).await.unwrap();
    // The borrower accepts, but the lender gives up and drops the connection.
    tokio::time::sleep(Duration::from_millis(200)).await;
    drop((connection, output, input));
    let _loan = borrower.lend_from(lender);
    borrower.check_echo().await;
}

#[tokio::test]
async fn strangers_do_not_delay_the_lender() {
    let mut borrower = borrower().await;
    let stranger = computer(&SecretKey::generate()).await;
    let started = Instant::now();
    let mut silent = Vec::new();
    for _ in 0..5 {
        silent.push(stranger.connect(borrower.address.clone(), wire::PROTOCOL).await.unwrap());
    }
    let _loan = borrower.lend_from(computer(&SecretKey::generate()).await);
    borrower.check_echo().await;
    // One after the other, they would take 25 seconds. A connection alone can take more than 3.
    assert!(started.elapsed() < Duration::from_secs(15), "{:?}", started.elapsed());
}
