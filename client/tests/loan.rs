//! Lends an echo between two computers in one process, without a relay and without drivers.

mod common;

use std::time::{Duration, Instant};

use common::{Echo, SOON, TestPorts, check_echo};
use iroh::{Endpoint, EndpointAddr, SecretKey};
use tokio::{
    io::{AsyncReadExt, DuplexStream},
    sync::mpsc,
    time::timeout,
};
use yoinkport::{
    borrow::{self, End, borrow},
    lend::{self, lend},
    request::{Refusal, Request, Secret},
    wire,
};

async fn computer(key: &SecretKey) -> Endpoint {
    common::computer(key, wire::PROTOCOL).await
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
        check_echo(&mut self.devices).await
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
    let mut silent = Vec::new();
    for _ in 0..5 {
        silent.push(stranger.connect(borrower.address.clone(), wire::PROTOCOL).await.unwrap());
    }
    let started = Instant::now();
    let _loan = borrower.lend_from(computer(&SecretKey::generate()).await);
    borrower.check_echo().await;
    // One after the other, they would take 25 seconds. A connection alone can take more than 3.
    assert!(started.elapsed() < Duration::from_secs(15), "{:?}", started.elapsed());
}
