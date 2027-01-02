//! The service is the only program on a computer that uses its key. It shares and uses devices for
//! the small programs of the same user, which give it one `Command` each on a local socket.
//!
//! What a command started ends when its program ends, because then the socket closes.

use std::{
    fs,
    io::{self, ErrorKind},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime},
};

use iroh::{Endpoint, EndpointId, endpoint::presets};
use serde::{Deserialize, Serialize};
use tokio::{
    io::AsyncReadExt,
    net::{UnixListener, UnixStream},
    sync::{mpsc, watch},
    task::JoinSet,
    time::{sleep, timeout},
};

use crate::{
    account::{self, Account, Directory, config_directory},
    borrow,
    connect::{connect, devices},
    device::Name,
    helper::Offers,
    port::SystemPorts,
    share::{self, Audience, Known, Shares},
    wire::{self, Ask, GREET_WITHIN, Listing, MAX_GREETINGS, Visitor},
};

const ASK_SERVER_EVERY: Duration = Duration::from_secs(30);

#[derive(Serialize, Deserialize)]
pub enum Command {
    /// Gives one `Reply::Computer` for each other computer.
    Devices,
    /// Gives a `Reply::Offers`, and then shares what the helper offers there. Without a team, only the
    /// computers of the same user can use it.
    Share { team: Option<String> },
    /// Uses a device, by its name or its type. Without a computer, only the other computers of the same
    /// user count. Another person could give their device any name.
    Connect { device: String, computer: Option<String> },
}

#[derive(Serialize, Deserialize)]
pub enum Reply {
    Computer(Neighbor),
    /// The socket for the helper.
    Offers(PathBuf),
    Shared(share::Event),
    Borrowed(borrow::Event),
    /// One of these two is always the last reply.
    Done,
    Problem(String),
}

/// Another computer, and what it shares with this one.
#[derive(Serialize, Deserialize)]
pub struct Neighbor {
    pub name: Name,
    pub user: Name,
    pub is_own: bool,
    /// Nothing, if the computer does not answer.
    pub devices: Option<Vec<Listing>>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Account(#[from] account::Error),
    #[error("The service already runs on this computer.")]
    Running,
    #[error("The service does not run. Start it with yoinkport service.")]
    NotRunning,
    #[error("The service stopped.")]
    Stopped,
    #[error("{0}")]
    Refused(String),
    #[error("There is no network connection.")]
    Network(#[source] io::Error),
    #[error("The socket of the service does not work.")]
    Socket(#[from] io::Error),
}

fn socket() -> io::Result<PathBuf> {
    Ok(config_directory()?.join("service.sock"))
}

/// Gives a command to the service of this user.
pub async fn send(command: &Command) -> Result<UnixStream, Error> {
    let mut stream = UnixStream::connect(socket()?).await.map_err(|_| Error::NotRunning)?;
    wire::write_message(&mut stream, command).await?;
    Ok(stream)
}

/// The next reply to a command, or nothing when it is done.
pub async fn next_reply(stream: &mut UnixStream) -> Result<Option<Reply>, Error> {
    match wire::read_message(stream).await {
        Ok(Reply::Done) => Ok(None),
        Ok(Reply::Problem(problem)) => Err(Error::Refused(problem)),
        Ok(reply) => Ok(Some(reply)),
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => Err(Error::Stopped),
        Err(error) => Err(error.into()),
    }
}

async fn listen() -> Result<UnixListener, Error> {
    let path = socket()?;
    if UnixStream::connect(&path).await.is_ok() {
        return Err(Error::Running);
    }
    // The socket of a service that did not end well.
    match fs::remove_file(&path) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
        _ => (),
    }
    let listener = UnixListener::bind(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

struct Service {
    endpoint: Endpoint,
    known: watch::Receiver<Known>,
    shares: Shares,
}

/// Runs until `stop` ends, or this computer is no longer in the account. Do not drop the future,
/// because then the other computers do not learn that the loans are over.
pub async fn run(started: impl FnOnce(), stop: impl Future<Output = io::Result<()>>) -> Result<(), Error> {
    let account = Account::load()?;
    let directory = account.directory().await?;
    let programs = listen().await?;
    let endpoint = wire::endpoint(presets::N0, wire::SHARE_PROTOCOL)
        .secret_key(account.key().clone())
        .bind()
        .await
        .map_err(|error| Error::Network(io::Error::other(error)))?;
    let (news, known) = watch::channel(Known { directory, since: SystemTime::now() });
    let service =
        Arc::new(Service { endpoint: endpoint.clone(), known: known.clone(), shares: Shares::new(known) });
    started();
    // All tasks of the service end with this set.
    let mut commands = JoinSet::new();
    let result = tokio::select! {
        result = stop => result.map_err(Error::from),
        error = ask_server(&account, &news) => Err(error.into()),
        () = answer_computers(&service) => Ok(()),
        error = async {
            loop {
                tokio::select! {
                    program = programs.accept() => match program {
                        Ok((stream, _)) => { commands.spawn(obey(Arc::clone(&service), stream)); }
                        Err(error) => break error,
                    },
                    Some(_) = commands.join_next() => (),
                }
            }
        } => Err(error.into()),
    };
    commands.shutdown().await;
    endpoint.close().await;
    result
}

/// Keeps the directory new. It returns when the server does not know this computer any more.
async fn ask_server(account: &Account, news: &watch::Sender<Known>) -> account::Error {
    loop {
        sleep(ASK_SERVER_EVERY).await;
        match account.directory().await {
            Ok(directory) => _ = news.send_replace(Known { directory, since: SystemTime::now() }),
            Err(error @ account::Error::LoggedOut) => return error,
            // The old directory stays valid for some time.
            Err(_) => (),
        }
    }
}

async fn answer_computers(service: &Arc<Service>) {
    let mut greetings = JoinSet::new();
    loop {
        tokio::select! {
            incoming = service.endpoint.accept(), if greetings.len() < MAX_GREETINGS => {
                let Some(incoming) = incoming else { return };
                let service = Arc::clone(service);
                greetings.spawn(async move {
                    if let Ok(Ok((ask, visitor))) = timeout(GREET_WITHIN, Visitor::greet::<Ask>(incoming)).await {
                        service.shares.receive(ask, visitor).await;
                    }
                });
            }
            Some(_) = greetings.join_next() => (),
        }
    }
}

/// Does what one program wants, until it is done or the program ends.
async fn obey(service: Arc<Service>, stream: UnixStream) {
    let (mut input, mut output) = stream.into_split();
    let Ok(command) = wire::read_message::<Command>(&mut input).await else { return };
    let (say, mut replies) = mpsc::unbounded_channel();
    let work = async move {
        let result = service.execute(command, &say).await;
        _ = say.send(result.map_or_else(Reply::Problem, |()| Reply::Done));
    };
    let write = async {
        while let Some(reply) = replies.recv().await {
            if wire::write_message(&mut output, &reply).await.is_err() {
                return;
            }
        }
    };
    tokio::select! {
        // The last replies must arrive before the socket closes.
        _ = async { tokio::join!(work, write) } => (),
        // The program says nothing more, so this is its end.
        _ = input.read_u8() => (),
    }
}

impl Service {
    async fn execute(&self, command: Command, say: &mpsc::UnboundedSender<Reply>) -> Result<(), String> {
        match command {
            Command::Devices => {
                for (_, neighbor) in self.neighbors().await {
                    _ = say.send(Reply::Computer(neighbor));
                }
                Ok(())
            }
            Command::Share { team } => {
                let audience = audience(&self.known.borrow().directory, team)?;
                let offers = Offers::open().map_err(|error| error.to_string())?;
                _ = say.send(Reply::Offers(offers.path()));
                let tell = |event| _ = say.send(Reply::Shared(event));
                Err(self.shares.share(audience, offers, tell).await.to_string())
            }
            Command::Connect { device, computer } => {
                let (key, listing) = choose(self.neighbors().await, &device, computer.as_deref())?;
                let ports = SystemPorts::open().map_err(|error| error.to_string())?;
                let say = say.clone();
                let tell = move |event| _ = say.send(Reply::Borrowed(event));
                let result = connect(&self.endpoint, &key.into(), listing, ports, tell).await;
                result.map_err(|error| error.to_string())
            }
        }
    }

    /// Asks all other computers at the same time what they share.
    async fn neighbors(&self) -> Vec<(EndpointId, Neighbor)> {
        let others: Vec<_> = {
            let known = self.known.borrow();
            let users = known.directory.user_names();
            let computers = &known.directory.computers;
            let others = computers.iter().filter(|computer| computer.key != self.endpoint.id());
            others
                .map(|computer| {
                    let user = users.get(&computer.user_id).copied().unwrap_or("?");
                    let neighbor = Neighbor {
                        name: computer.name.clone().into(),
                        user: user.to_owned().into(),
                        is_own: computer.user_id == known.directory.user_id,
                        devices: None,
                    };
                    (computer.key, neighbor)
                })
                .collect()
        };
        let answers: JoinSet<_> = others
            .into_iter()
            .map(|(key, neighbor)| {
                let endpoint = self.endpoint.clone();
                async move {
                    let devices = timeout(GREET_WITHIN, devices(&endpoint, &key.into())).await;
                    (key, Neighbor { devices: devices.ok().and_then(Result::ok), ..neighbor })
                }
            })
            .collect();
        let mut neighbors = answers.join_all().await;
        // The own computers first.
        neighbors.sort_by_key(|(_, neighbor)| (!neighbor.is_own, neighbor.full_name()));
        neighbors
    }
}

fn audience(directory: &Directory, team: Option<String>) -> Result<Audience, String> {
    let Some(name) = team else { return Ok(Audience::MyComputers) };
    let mut teams = directory.teams.iter().filter(|team| team.name.eq_ignore_ascii_case(&name));
    match (teams.next(), teams.next()) {
        (Some(team), None) => Ok(Audience::Team(team.id.clone())),
        (None, _) => Err(format!("You are not in a team with the name {name}.")),
        // A guess could show the device to the wrong people.
        (Some(_), Some(_)) => Err(format!("You are in more than one team with the name {name}.")),
    }
}

/// Finds the only device that the person can mean. The computer of another person has the name of this
/// person in front, for example `sam/lab`.
fn choose(
    neighbors: Vec<(EndpointId, Neighbor)>,
    device: &str,
    computer: Option<&str>,
) -> Result<(EndpointId, share::Id), String> {
    let mut found = Vec::new();
    let mut hints = Vec::new();
    for (key, neighbor) in neighbors {
        let name = neighbor.full_name();
        let is_meant = computer.map_or(neighbor.is_own, |computer| name.eq_ignore_ascii_case(computer));
        for listing in neighbor.devices.into_iter().flatten() {
            if listing.device.is_called(device) {
                hints.push(format!("--from {name}"));
                if is_meant {
                    found.push((key, listing.id));
                }
            }
        }
    }
    match found[..] {
        [one] => Ok(one),
        _ if hints.is_empty() => {
            Err("No computer shares this device with you now. Run yoinkport devices to see all.".to_owned())
        }
        _ => Err(format!("Say which computer you mean: {}", hints.join(", "))),
    }
}

impl Neighbor {
    /// As `choose` expects it.
    #[must_use]
    pub fn full_name(&self) -> String {
        if self.is_own { self.name.to_string() } else { format!("{}/{}", self.user, self.name) }
    }
}

#[cfg(test)]
mod tests {
    use iroh::SecretKey;

    use super::*;
    use crate::{
        account::{Team, TeamId, UserId},
        wire::State,
    };

    fn neighbor(user: &str, name: &str, devices: &[&str]) -> (EndpointId, Neighbor) {
        let listing = |(id, name): (usize, &&str)| -> Listing {
            let device = serde_json::json!({
                "name": name, "vendor": 0x05ac, "product": 0x12a8 + id, "speed": "high", "id": 1
            });
            let device = serde_json::from_value(device).unwrap();
            Listing { id: serde_json::from_value(id.into()).unwrap(), device, state: State::Free }
        };
        let devices = Some(devices.iter().enumerate().map(listing).collect());
        let [name, user_name] = [name, user].map(|text| text.to_owned().into());
        let key = SecretKey::generate().public();
        (key, Neighbor { name, user: user_name, is_own: user == "anna", devices })
    }

    #[test]
    fn a_device_is_chosen_only_if_it_is_clear() {
        let neighbors = || {
            vec![
                neighbor("anna", "studio", &["iPhone", "Probe"]),
                neighbor("anna", "lab", &["iPhone"]),
                neighbor("sam", "lab", &["iPhone", "iPad"]),
            ]
        };
        let chosen = |device, computer| choose(neighbors(), device, computer).map(|(_, id)| id);
        let id = |number: u64| serde_json::from_value(number.into()).unwrap();
        assert_eq!(chosen("probe", None), Ok(id(1)));
        assert_eq!(chosen("05ac:12a8", Some("Lab")), Ok(id(0)));
        assert_eq!(chosen("iPad", Some("sam/lab")), Ok(id(1)));
        let hints = "Say which computer you mean: --from studio, --from lab, --from sam/lab";
        assert_eq!(chosen("iPhone", None), Err(hints.to_owned()));
        // A device of another person needs the name of this person.
        assert!(chosen("iPad", None).unwrap_err().ends_with("--from sam/lab"));
        assert!(chosen("iPad", Some("lab")).unwrap_err().ends_with("--from sam/lab"));
        assert!(chosen("J-Link", None).is_err());
    }

    #[test]
    fn a_team_is_chosen_only_if_it_is_clear() {
        let team = |id: &str, name: &str| Team { id: TeamId(id.to_owned()), name: name.to_owned() };
        let directory = Directory {
            computers: vec![],
            members: vec![],
            teams: vec![team("1", "Lab"), team("2", "Home"), team("3", "home")],
            user_id: UserId("anna".to_owned()),
            users: vec![],
        };
        let chosen = |name: &str| audience(&directory, Some(name.to_owned()));
        assert_eq!(audience(&directory, None), Ok(Audience::MyComputers));
        assert_eq!(chosen("lab"), Ok(Audience::Team(TeamId("1".to_owned()))));
        assert!(chosen("home").is_err());
        assert!(chosen("office").is_err());
    }
}
