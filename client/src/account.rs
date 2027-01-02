//! The membership of this computer: whose computer it is, and which other computers it can know.

use std::{
    collections::HashMap,
    env,
    fs::{self, DirBuilder},
    io::{self, ErrorKind, Write},
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    time::Duration,
};

use data_encoding::HEXLOWER;
use iroh::{
    EndpointId, SecretKey,
    tls::{CaTlsConfig, default_provider},
};
use reqwest::{Client, RequestBuilder, StatusCode, Url};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tempfile::NamedTempFile;

/// What this computer keeps after the login. The file has the private key, so only its user reads it.
#[derive(Serialize, Deserialize)]
pub struct Account {
    server: Url,
    key: SecretKey,
    token: String,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("This computer is not logged in. Run yoinkport login.")]
    LoggedOut,
    #[error("The server does not answer. Check the connection and try again.")]
    NoAnswer(#[source] reqwest::Error),
    #[error("{0}")]
    Refused(String),
    #[error("The server gave an answer that this version does not understand. Update yoinkport.")]
    Unknown,
    #[error("The account file does not work.")]
    File(#[from] io::Error),
}

/// The answer to a wrong request. The server explains it for people.
#[derive(Deserialize)]
struct Problem {
    text: String,
}

#[derive(Deserialize)]
struct LoggedIn {
    token: String,
    user: String,
}

#[derive(Clone, PartialEq, Eq, Hash, Deserialize)]
pub struct UserId(pub String);

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TeamId(pub String);

#[derive(Deserialize)]
pub struct User {
    pub id: UserId,
    pub name: String,
}

#[derive(Deserialize)]
pub struct Team {
    pub id: TeamId,
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Membership {
    pub team_id: TeamId,
    pub user_id: UserId,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Computer {
    pub key: EndpointId,
    pub name: String,
    pub user_id: UserId,
}

/// The people and computers that this computer can share devices with.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Directory {
    pub computers: Vec<Computer>,
    pub members: Vec<Membership>,
    pub teams: Vec<Team>,
    pub user_id: UserId,
    pub users: Vec<User>,
}

impl Directory {
    #[must_use]
    pub fn user_names(&self) -> HashMap<&UserId, &str> {
        self.users.iter().map(|user| (&user.id, user.name.as_str())).collect()
    }

    /// The names of the teams that this user and the other user have in common.
    #[must_use]
    pub fn teams_with(&self, user: &UserId) -> Vec<&str> {
        let teams = self.teams.iter().filter(|team| self.is_member(user, &team.id));
        teams.map(|team| team.name.as_str()).collect()
    }

    #[must_use]
    pub fn is_member(&self, user: &UserId, team: &TeamId) -> bool {
        self.members.iter().any(|member| member.team_id == *team && member.user_id == *user)
    }

    #[must_use]
    pub fn computer(&self, key: EndpointId) -> Option<&Computer> {
        self.computers.iter().find(|computer| computer.key == key)
    }
}

/// The directory that only this user can open, after the login.
pub(crate) fn config_directory() -> io::Result<PathBuf> {
    let home = env::home_dir().ok_or_else(|| io::Error::other("there is no home directory"))?;
    Ok(home.join(".config/yoinkport"))
}

/// The code as the server knows it, without the lines between its groups.
fn normalize(code: &str) -> String {
    code.chars().filter(char::is_ascii_alphanumeric).map(|letter| letter.to_ascii_uppercase()).collect()
}

/// Adds this computer to the user who got the code. Returns the name of that user.
pub async fn log_in(server: Url, code: &str, name: &str) -> Result<String, Error> {
    // After a second login, it is still the same computer for the others.
    let key = match Account::load() {
        Ok(account) => account.key,
        Err(Error::LoggedOut) => SecretKey::generate(),
        Err(error) => return Err(error),
    };
    let code = normalize(code);
    let signature = key.sign(format!("yoinkport login {code}").as_bytes());
    let request = client()?.post(address(&server, "api/login")).json(&serde_json::json!({
        "code": code,
        "key": key.public(),
        "name": name,
        "signature": HEXLOWER.encode(&signature.to_bytes()),
    }));
    let LoggedIn { token, user } = send(request).await?;
    Account { server, key, token }.save()?;
    Ok(user)
}

impl Account {
    fn path() -> io::Result<PathBuf> {
        Ok(config_directory()?.join("account.json"))
    }

    pub fn load() -> Result<Self, Error> {
        match fs::read(Self::path()?) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes).map_err(io::Error::from)?),
            Err(error) if error.kind() == ErrorKind::NotFound => Err(Error::LoggedOut),
            Err(error) => Err(error.into()),
        }
    }

    fn save(&self) -> io::Result<()> {
        let path = Self::path()?;
        let directory = path.parent().ok_or(ErrorKind::NotFound)?;
        DirBuilder::new().recursive(true).mode(0o700).create(directory)?;
        // A new file from `tempfile` is only for its user.
        let mut file = NamedTempFile::new_in(directory)?;
        file.write_all(&serde_json::to_vec_pretty(self)?)?;
        file.persist(path)?;
        Ok(())
    }

    /// The identity of this computer in the connections to others.
    #[must_use]
    pub fn key(&self) -> &SecretKey {
        &self.key
    }

    pub async fn directory(&self) -> Result<Directory, Error> {
        send(client()?.get(address(&self.server, "api/directory")).bearer_auth(&self.token)).await
    }

    /// Removes this computer from the user, and then its key from this computer.
    pub async fn log_out(self) -> Result<(), Error> {
        let request = client()?.post(address(&self.server, "api/logout")).bearer_auth(&self.token);
        send::<serde::de::IgnoredAny>(request).await?;
        Ok(fs::remove_file(Self::path()?)?)
    }
}

fn address(server: &Url, path: &str) -> Url {
    let mut url = server.clone();
    url.set_path(path);
    url
}

fn client() -> Result<Client, Error> {
    let tls = CaTlsConfig::default().client_config(default_provider())?;
    Client::builder()
        .tls_backend_preconfigured(tls)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(Error::NoAnswer)
}

async fn send<T: DeserializeOwned>(request: RequestBuilder) -> Result<T, Error> {
    let response = request.send().await.map_err(Error::NoAnswer)?;
    let status = response.status();
    let body = response.bytes().await.map_err(Error::NoAnswer)?;
    if status.is_success() {
        return serde_json::from_slice(&body).map_err(|_| Error::Unknown);
    }
    if status == StatusCode::UNAUTHORIZED {
        return Err(Error::LoggedOut);
    }
    Err(serde_json::from_slice(&body).map_or(Error::Unknown, |Problem { text }| Error::Refused(text)))
}
