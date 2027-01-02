//! Shares an echo between the computers of two users.

mod common;

use std::{
    io,
    sync::Arc,
    time::{Duration, SystemTime},
};

use common::{Echo, SOON, TestPorts, check_echo, phone};
use iroh::{
    Endpoint, EndpointAddr, RelayMode, SecretKey,
    endpoint::{QuicTransportConfig, presets},
};
use tokio::{
    io::{AsyncReadExt, DuplexStream, duplex},
    sync::{mpsc, watch},
    task::JoinHandle,
    time::timeout,
};
use yoinkport::{
    account::{Computer, Directory, Membership, Team, TeamId, User, UserId},
    borrow,
    connect::{self, connect, devices},
    device::Device,
    lend::Source,
    share::{Audience, Event, Known, Refusal, Shares},
    wire::{self, Ask, State, Visitor},
};

async fn computer(key: &SecretKey) -> Endpoint {
    common::computer(key, wire::SHARE_PROTOCOL).await
}

const ANNA: &str = "anna";
const SAM: &str = "sam";
const LAB: &str = "lab";

fn lab() -> Audience {
    Audience::Team(TeamId(LAB.to_owned()))
}

/// What the server tells Anna's computer. The computers are the ones of these users.
fn known(computers: &[(&Endpoint, &str)], lab_members: &[&str]) -> Known {
    let user = |id: &str| UserId(id.to_owned());
    let team = || TeamId(LAB.to_owned());
    let directory = Directory {
        computers: computers
            .iter()
            .map(|(endpoint, id)| Computer {
                key: endpoint.id(),
                name: format!("computer of {id}"),
                user_id: user(id),
            })
            .collect(),
        members: lab_members.iter().map(|id| Membership { team_id: team(), user_id: user(id) }).collect(),
        teams: vec![Team { id: team(), name: "Lab".to_owned() }],
        user_id: user(ANNA),
        users: [ANNA, SAM].map(|id| User { id: user(id), name: id.to_owned() }).into(),
    };
    Known { directory, since: SystemTime::now() }
}

/// Anna's computer, which shares a device.
struct Lender {
    address: EndpointAddr,
    news: watch::Sender<Known>,
    events: mpsc::UnboundedReceiver<Event>,
    share: JoinHandle<io::Error>,
}

async fn lender(audience: Audience, source: impl Source + 'static, news: Known) -> Lender {
    let endpoint = computer(&SecretKey::generate()).await;
    let address = endpoint.addr();
    let (news, known) = watch::channel(news);
    let shares = Arc::new(Shares::new(known));
    let door = Arc::clone(&shares);
    tokio::spawn(async move {
        while let Some(incoming) = endpoint.accept().await {
            let door = Arc::clone(&door);
            tokio::spawn(async move {
                if let Ok((ask, visitor)) = Visitor::greet::<Ask>(incoming).await {
                    door.receive(ask, visitor).await;
                }
            });
        }
    });
    let (tell, events) = mpsc::unbounded_channel();
    let share =
        tokio::spawn(async move { shares.share(audience, source, move |event| _ = tell.send(event)).await });
    Lender { address, news, events, share }
}

impl Lender {
    async fn event(&mut self) -> Event {
        timeout(SOON, self.events.recv()).await.unwrap().unwrap()
    }
}

/// One computer that uses the device of the lender.
struct Borrower {
    devices: mpsc::UnboundedReceiver<DuplexStream>,
    loan: JoinHandle<Result<(), connect::Error>>,
}

async fn borrow_from(lender: &Lender, endpoint: &Endpoint) -> Borrower {
    let listing = devices(endpoint, &lender.address).await.unwrap().remove(0);
    let (send, devices) = mpsc::unbounded_channel();
    let (endpoint, address) = (endpoint.clone(), lender.address.clone());
    let loan = tokio::spawn(async move {
        connect(&endpoint, &address, listing.id, TestPorts(send), |_: borrow::Event| ()).await
    });
    Borrower { devices, loan }
}

fn name(user: &str) -> yoinkport::device::Name {
    format!("computer of {user}").into()
}

#[tokio::test]
async fn the_computers_of_one_user_share_a_device() {
    let laptop = computer(&SecretKey::generate()).await;
    let mut lender = lender(Audience::MyComputers, Echo, known(&[(&laptop, ANNA)], &[])).await;
    assert_eq!(lender.event().await, Event::Ready(phone()));
    let mut borrower = borrow_from(&lender, &laptop).await;
    let _device = check_echo(&mut borrower.devices).await;
    assert_eq!(lender.event().await, Event::Borrowed(name(ANNA)));
    let listing = devices(&laptop, &lender.address).await.unwrap().remove(0);
    assert_eq!((listing.device, listing.state), (phone(), State::UsedBy(name(ANNA))));
    borrower.loan.abort();
    assert_eq!(lender.event().await, Event::Returned(name(ANNA)));
    let listing = devices(&laptop, &lender.address).await.unwrap().remove(0);
    assert_eq!(listing.state, State::Free);
    let mut again = borrow_from(&lender, &laptop).await;
    check_echo(&mut again.devices).await;
}

#[tokio::test]
async fn others_see_only_what_is_shared_with_them() {
    let laptop = computer(&SecretKey::generate()).await;
    let member = computer(&SecretKey::generate()).await;
    let stranger = computer(&SecretKey::generate()).await;
    let news = || known(&[(&laptop, ANNA), (&member, SAM)], &[ANNA, SAM]);
    let mut private = lender(Audience::MyComputers, Echo, news()).await;
    let mut shared = lender(lab(), Echo, news()).await;
    private.event().await;
    shared.event().await;
    assert_eq!(devices(&laptop, &private.address).await.unwrap().len(), 1);
    assert_eq!(devices(&member, &private.address).await.unwrap().len(), 0);
    assert_eq!(devices(&member, &shared.address).await.unwrap().len(), 1);
    let refused = devices(&stranger, &shared.address).await;
    assert!(matches!(refused, Err(connect::Error::Refused(Refusal::Unknown))), "{refused:?}");

    // A computer that learned the number of a device still needs the permission. It also does not
    // learn who uses the device.
    let mut loan = borrow_from(&private, &laptop).await;
    let _device = check_echo(&mut loan.devices).await;
    let id = devices(&laptop, &private.address).await.unwrap().remove(0).id;
    for (endpoint, reason) in [(&member, Refusal::NotShared), (&stranger, Refusal::Unknown)] {
        let (send, _devices) = mpsc::unbounded_channel();
        let result = connect(endpoint, &private.address, id, TestPorts(send), |_| ()).await;
        assert!(matches!(&result, Err(connect::Error::Refused(why)) if *why == reason), "{result:?}");
    }
}

#[tokio::test]
async fn one_computer_at_a_time_uses_the_device() {
    let first = computer(&SecretKey::generate()).await;
    let second = computer(&SecretKey::generate()).await;
    let news = known(&[(&first, ANNA), (&second, SAM)], &[ANNA, SAM]);
    let mut lender = lender(lab(), Echo, news).await;
    lender.event().await;
    let mut loan = borrow_from(&lender, &first).await;
    let _device = check_echo(&mut loan.devices).await;
    let refused = borrow_from(&lender, &second).await.loan;
    let refused = timeout(SOON, refused).await.unwrap().unwrap();
    assert!(
        matches!(&refused, Err(connect::Error::Refused(Refusal::InUse(user))) if *user == name(ANNA)),
        "{refused:?}"
    );
    assert!(!loan.loan.is_finished());
}

#[tokio::test]
async fn a_removed_member_loses_the_device() {
    let member = computer(&SecretKey::generate()).await;
    let mut lender = lender(lab(), Echo, known(&[(&member, SAM)], &[ANNA, SAM])).await;
    lender.event().await;
    let mut borrower = borrow_from(&lender, &member).await;
    let mut device = check_echo(&mut borrower.devices).await;
    // Other news does not disturb the loan.
    lender.news.send_replace(known(&[(&member, SAM)], &[SAM]));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!borrower.loan.is_finished());
    lender.news.send_replace(known(&[(&member, SAM)], &[ANNA]));
    timeout(SOON, borrower.loan).await.unwrap().unwrap().unwrap();
    assert_eq!(device.read(&mut [0]).await.unwrap(), 0, "the device is disconnected");
    assert_eq!(devices(&member, &lender.address).await.unwrap().len(), 0);
}

#[tokio::test]
async fn old_news_gives_no_access_to_a_team() {
    let own = computer(&SecretKey::generate()).await;
    let member = computer(&SecretKey::generate()).await;
    let mut news = known(&[(&own, ANNA), (&member, SAM)], &[ANNA, SAM]);
    news.since = SystemTime::now() - Duration::from_hours(1);
    let mut lender = lender(lab(), Echo, news).await;
    lender.event().await;
    assert_eq!(devices(&own, &lender.address).await.unwrap().len(), 1);
    assert_eq!(devices(&member, &lender.address).await.unwrap().len(), 0);
}

#[tokio::test]
async fn the_same_computer_can_replace_its_connection() {
    let key = SecretKey::generate();
    let laptop = computer(&key).await;
    let mut lender = lender(Audience::MyComputers, Echo, known(&[(&laptop, ANNA)], &[])).await;
    lender.event().await;
    let mut first = borrow_from(&lender, &laptop).await;
    let mut old = check_echo(&mut first.devices).await;
    let mut second = borrow_from(&lender, &computer(&key).await).await;
    let _new = check_echo(&mut second.devices).await;
    assert_eq!(old.read(&mut [0]).await.unwrap(), 0, "the old device is disconnected");
}

#[tokio::test]
async fn nobody_can_use_a_device_that_is_no_longer_shared() {
    let laptop = computer(&SecretKey::generate()).await;
    let mut lender = lender(Audience::MyComputers, Echo, known(&[(&laptop, ANNA)], &[])).await;
    lender.event().await;
    let mut borrower = borrow_from(&lender, &laptop).await;
    let _device = check_echo(&mut borrower.devices).await;
    lender.share.abort();
    timeout(SOON, borrower.loan).await.unwrap().unwrap().unwrap();
    assert_eq!(devices(&laptop, &lender.address).await.unwrap().len(), 0);
}

#[tokio::test]
async fn a_computer_that_does_not_read_cannot_block_the_device() {
    let key = SecretKey::generate();
    let deaf = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .secret_key(key)
        .transport_config(QuicTransportConfig::builder().stream_receive_window(0_u8.into()).build())
        .bind()
        .await
        .unwrap();
    let laptop = computer(&SecretKey::generate()).await;
    let news = known(&[(&laptop, ANNA), (&deaf, SAM)], &[ANNA, SAM]);
    let mut lender = lender(lab(), Echo, news).await;
    lender.event().await;
    let id = devices(&laptop, &lender.address).await.unwrap().remove(0).id;
    let connection = deaf.connect(lender.address.clone(), wire::SHARE_PROTOCOL).await.unwrap();
    let (mut output, _input) = connection.open_bi().await.unwrap();
    wire::write_message(&mut output, &Ask::Use(id)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut borrower = borrow_from(&lender, &laptop).await;
    check_echo(&mut borrower.devices).await;
}

/// Gives the streams that the test makes.
struct Cable(mpsc::UnboundedReceiver<DuplexStream>);

impl Source for Cable {
    type Stream = DuplexStream;

    async fn next(&mut self) -> io::Result<(Device, DuplexStream)> {
        Ok((phone(), self.0.recv().await.ok_or(io::ErrorKind::NotConnected)?))
    }
}

#[tokio::test]
async fn a_free_device_can_be_unplugged() {
    let (plug, cable) = mpsc::unbounded_channel();
    let mut lender = lender(Audience::MyComputers, Cable(cable), known(&[], &[])).await;
    for _ in 0..2 {
        let (ours, theirs) = duplex(64);
        plug.send(theirs).unwrap();
        assert_eq!(lender.event().await, Event::Ready(phone()));
        drop(ours);
        assert_eq!(lender.event().await, Event::Unplugged(phone()));
    }
    drop(plug);
    let end = timeout(SOON, lender.share).await.unwrap().unwrap();
    assert_eq!(end.kind(), io::ErrorKind::NotConnected);
}
