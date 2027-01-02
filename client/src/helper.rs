//! The helper is a small program with administrator rights, because only an administrator can take a
//! device from the drivers of the operating system. It has no network access.
//!
//! It gets the path of a socket. Each time the device connects, the helper opens a connection to the
//! socket, sends one line of JSON that describes the device, and then answers USB/IP requests.

use std::{
    env,
    fs::Permissions,
    io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Stdio,
};

use tempfile::TempDir;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    net::{UnixListener, UnixStream},
    process::{Child, Command},
};

use crate::{device::Device, lend::Source};

const MAX_DESCRIPTION: u64 = 4096;
const SOCKET: &str = "device";

/// The socket on which a helper offers its device.
pub struct Offers {
    listener: UnixListener,
    // Only this user can open the directory, so no other user can offer a device.
    directory: TempDir,
}

impl Offers {
    pub fn open() -> io::Result<Self> {
        let directory = tempfile::Builder::new().permissions(Permissions::from_mode(0o700)).tempdir()?;
        let listener = UnixListener::bind(directory.path().join(SOCKET))?;
        Ok(Self { listener, directory })
    }

    #[must_use]
    pub fn path(&self) -> PathBuf {
        self.directory.path().join(SOCKET)
    }
}

impl Source for Offers {
    type Stream = BufReader<UnixStream>;

    async fn next(&mut self) -> io::Result<(Device, Self::Stream)> {
        let (stream, _) = self.listener.accept().await?;
        let mut stream = BufReader::new(stream);
        let mut line = String::new();
        (&mut stream).take(MAX_DESCRIPTION).read_line(&mut line).await?;
        Ok((serde_json::from_str(&line)?, stream))
    }
}

/// How to start the helper.
pub enum Program {
    /// With administrator rights. `sudo` asks for the password in the terminal. Without a device, the
    /// helper takes an iPhone or iPad.
    Usual { device: Option<String> },
    /// Another program without administrator rights, for tests.
    Plain(PathBuf),
}

impl Program {
    /// Starts the helper, which offers its device on the socket.
    pub fn start(self, offers: &Path) -> io::Result<Child> {
        let mut command = match self {
            Self::Usual { device } => {
                println!("Administrator rights are necessary to take the device from this computer.");
                let mut command = Command::new("sudo");
                command.arg(env::current_exe()?.with_file_name("yoinkport-helper")).arg(offers).args(device);
                command
            }
            Self::Plain(program) => {
                let mut command = Command::new(program);
                command.arg(offers);
                command
            }
        };
        command.stdin(Stdio::null()).kill_on_drop(true).spawn()
    }
}

/// A helper that gives its device to this program.
pub struct Helper {
    offers: Offers,
    process: Child,
}

impl Helper {
    pub fn start(program: Program) -> io::Result<Self> {
        let offers = Offers::open()?;
        Ok(Self { process: program.start(&offers.path())?, offers })
    }
}

impl Source for Helper {
    type Stream = BufReader<UnixStream>;

    async fn next(&mut self) -> io::Result<(Device, Self::Stream)> {
        tokio::select! {
            status = self.process.wait() => Err(io::Error::other(status?.to_string())),
            next = self.offers.next() => next,
        }
    }
}
