//! The devices that this computer shares. It decides itself who can use them: the server only says
//! which computers belong to which user, and who is in a team.

use std::{
    collections::HashMap,
    io,
    pin::pin,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime},
};

use iroh::EndpointId;
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    sync::{mpsc, watch},
    time::timeout,
};

use crate::{
    account::{Directory, TeamId},
    device::{Device, Name},
    lend::{Source, serve},
    wire::{Ask, GREET_WITHIN, Listing, Loan, State, Visitor},
};

/// Without an answer from the server for this time, members of a team lose their access.
const TRUST_TEAMS_FOR: Duration = Duration::from_hours(1);
const CHECK_EVERY: Duration = Duration::from_secs(30);
/// The visitors that wait for an answer about one device.
const MAX_VISITORS: usize = 8;

/// Names a device as long as it is shared. After that, nobody can use the old name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Id(u64);

/// Who can use a device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Audience {
    MyComputers,
    Team(TeamId),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum Refusal {
    #[error("The other computer does not know this computer. Try again in a minute.")]
    Unknown,
    #[error("The other computer does not share this device with you.")]
    NotShared,
    #[error("{0} uses this device.")]
    InUse(Name),
}

/// What happens to a device while it is shared.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    Ready(Device),
    Unplugged(Device),
    /// A computer with this name uses it.
    Borrowed(Name),
    Returned(Name),
}

/// The last answer of the server.
pub struct Known {
    pub directory: Directory,
    /// An `Instant` would stop while the computer sleeps.
    pub since: SystemTime,
}

impl Known {
    fn name(&self, computer: EndpointId) -> Option<Name> {
        Some(self.directory.computer(computer)?.name.clone().into())
    }

    fn allows(&self, audience: &Audience, computer: EndpointId) -> bool {
        let Some(computer) = self.directory.computer(computer) else { return false };
        computer.user_id == self.directory.user_id
            || match audience {
                Audience::MyComputers => false,
                Audience::Team(team) => {
                    self.directory.is_member(&computer.user_id, team)
                        // A clock that went back says nothing about the age.
                        && self.since.elapsed().is_ok_and(|age| age < TRUST_TEAMS_FOR)
                }
            }
    }
}

/// All devices that this computer shares.
pub struct Shares {
    known: watch::Receiver<Known>,
    items: Mutex<HashMap<Id, Item>>,
}

struct Item {
    audience: Audience,
    /// Nothing, until the device is connected for the first time.
    device: Option<Device>,
    borrower: Option<Name>,
    visitors: mpsc::Sender<Visitor>,
}

impl Shares {
    #[must_use]
    pub fn new(known: watch::Receiver<Known>) -> Self {
        Self { known, items: Mutex::default() }
    }

    fn items(&self) -> MutexGuard<'_, HashMap<Id, Item>> {
        // Each change is one step, so the map is good also after a panic.
        self.items.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Answers a computer that connected.
    pub async fn receive(&self, ask: Ask, visitor: Visitor) {
        let computer = visitor.connection.remote_id();
        if self.known.borrow().directory.computer(computer).is_none() {
            return visitor.dismiss(Err::<(), _>(Refusal::Unknown)).await;
        }
        match ask {
            Ask::List => visitor.dismiss(Ok::<_, Refusal>(self.list(computer))).await,
            Ask::Use(id) => match self.door(id, computer) {
                Some(door) => match door.try_send(visitor) {
                    Ok(()) => (),
                    // The share just ended, or too many computers want the device.
                    Err(error) => error.into_inner().dismiss(Err::<(), _>(Refusal::NotShared)).await,
                },
                None => visitor.dismiss(Err::<(), _>(Refusal::NotShared)).await,
            },
        }
    }

    fn list(&self, computer: EndpointId) -> Vec<Listing> {
        let known = self.known.borrow();
        let items = self.items();
        let visible = items.iter().filter(|(_, item)| known.allows(&item.audience, computer));
        visible
            .filter_map(|(id, item)| {
                let state = item.borrower.clone().map_or(State::Free, State::UsedBy);
                Some(Listing { id: *id, device: item.device.clone()?, state })
            })
            .collect()
    }

    fn door(&self, id: Id, computer: EndpointId) -> Option<mpsc::Sender<Visitor>> {
        let known = self.known.borrow();
        let items = self.items();
        let item = items.get(&id)?;
        known.allows(&item.audience, computer).then(|| item.visitors.clone())
    }

    /// Shares the devices of the source until the source ends. Drop the future to stop sharing.
    pub async fn share(&self, audience: Audience, source: impl Source, tell: impl Fn(Event)) -> io::Error {
        let (send, mut visitors) = mpsc::channel(MAX_VISITORS);
        let entry = Entry { shares: self, id: Id(rand::random()), audience: audience.clone() };
        self.items().insert(entry.id, Item { audience, device: None, borrower: None, visitors: send });
        let mut dock = Dock { source, ready: None, entry: &entry };
        let mut next = None;
        loop {
            let visitor = if let Some(visitor) = next.take() {
                visitor
            } else {
                tokio::select! {
                    problem = dock.wait(&tell) => return problem,
                    Some(visitor) = visitors.recv() => visitor,
                }
            };
            match entry.lend(visitor, &mut dock, &mut visitors, &tell).await {
                Ok(replacement) => next = replacement,
                Err(problem) => return problem,
            }
        }
    }
}

/// One shared device. Nobody can find it after this is dropped.
struct Entry<'a> {
    shares: &'a Shares,
    id: Id,
    audience: Audience,
}

impl Drop for Entry<'_> {
    fn drop(&mut self) {
        self.shares.items().remove(&self.id);
    }
}

impl Entry<'_> {
    fn change(&self, change: impl FnOnce(&mut Item)) {
        if let Some(item) = self.shares.items().get_mut(&self.id) {
            change(item);
        }
    }

    /// Lends the device to one computer until the loan ends. Returns the next connection of the same
    /// computer, if that is the reason.
    async fn lend(
        &self,
        mut visitor: Visitor,
        dock: &mut Dock<'_, impl Source>,
        visitors: &mut mpsc::Receiver<Visitor>,
        tell: &impl Fn(Event),
    ) -> io::Result<Option<Visitor>> {
        let borrower = visitor.connection.remote_id();
        let Some(name) = self.name_of_allowed(borrower) else {
            // The permission ended while the visitor waited.
            tokio::spawn(visitor.dismiss(Err::<(), _>(Refusal::NotShared)));
            return Ok(None);
        };
        // A visitor that does not read its answer must not stop the others.
        let answered = timeout(GREET_WITHIN, visitor.answer(&Ok::<(), Refusal>(()))).await;
        let loan = Loan(visitor.connection);
        if !matches!(answered, Ok(Ok(()))) {
            return Ok(None);
        }
        self.change(|item| item.borrower = Some(name.clone()));
        tell(Event::Borrowed(name.clone()));
        let result = tokio::select! {
            result = serve(&loan.0, dock, &|_| ()) => result.map(|()| None),
            visitor = returned(borrower, &name, visitors) => Ok(Some(visitor)),
            () = self.forbidden(borrower) => Ok(None),
        };
        self.change(|item| item.borrower = None);
        tell(Event::Returned(name));
        result
    }

    fn name_of_allowed(&self, computer: EndpointId) -> Option<Name> {
        let known = self.shares.known.borrow();
        known.name(computer).filter(|_| known.allows(&self.audience, computer))
    }

    /// Waits until this computer has no permission.
    async fn forbidden(&self, computer: EndpointId) {
        let mut known = self.shares.known.clone();
        while known.borrow_and_update().allows(&self.audience, computer) {
            // The permission can also end because there is no news.
            if let Ok(Err(_)) = timeout(CHECK_EVERY, known.changed()).await {
                return;
            }
        }
    }
}

/// Waits until the borrower connects again, because it lost the connection. It knows that before this
/// computer does. All others must wait for the end of the loan.
async fn returned(borrower: EndpointId, name: &Name, visitors: &mut mpsc::Receiver<Visitor>) -> Visitor {
    loop {
        match visitors.recv().await {
            Some(visitor) if visitor.connection.remote_id() == borrower => return visitor,
            Some(visitor) => {
                tokio::spawn(visitor.dismiss(Err::<(), _>(Refusal::InUse(name.clone()))));
            }
            None => std::future::pending().await,
        }
    }
}

/// keeps the device ready between two loans.
struct Dock<'a, S: Source> {
    source: S,
    ready: Option<(Device, BufReader<S::Stream>)>,
    entry: &'a Entry<'a>,
}

impl<S: Source> Dock<'_, S> {
    /// Waits for the device, and notices when it is unplugged. It returns when the source has ended.
    async fn wait(&mut self, tell: &impl Fn(Event)) -> io::Error {
        loop {
            if let Some((device, stream)) = &mut self.ready {
                // A device says nothing before somebody uses it.
                let _ = pin!(stream.fill_buf()).await;
                tell(Event::Unplugged(device.clone()));
                self.ready = None;
            }
            match self.next().await {
                Ok(ready) => {
                    tell(Event::Ready(ready.0.clone()));
                    self.ready = Some(ready);
                }
                Err(problem) => return problem,
            }
        }
    }
}

impl<S: Source> Source for Dock<'_, S> {
    type Stream = BufReader<S::Stream>;

    async fn next(&mut self) -> io::Result<(Device, Self::Stream)> {
        if let Some(ready) = self.ready.take() {
            return Ok(ready);
        }
        let (device, stream) = self.source.next().await?;
        self.entry.change(|item| item.device = Some(device.clone()));
        Ok((device, BufReader::new(stream)))
    }
}
