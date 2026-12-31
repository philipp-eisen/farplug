//! The helper is a small program with administrator rights, because only an administrator can take a
//! device from the drivers of the operating system. It has no network access.
//!
//! It gets the path of a socket. Each time the device connects, the helper opens a connection to the
//! socket, sends one line of JSON that describes the device, and then answers USB/IP requests.

use std::{ffi::OsString, io, path::PathBuf, process::Stdio};

use tempfile::TempDir;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    net::{UnixListener, UnixStream},
    process::{Child, Command},
};

use crate::{device::Device, lend::Source};

const MAX_DESCRIPTION: u64 = 4096;

pub struct Helper {
    listener: UnixListener,
    process: Child,
    // Only this user can open the directory, so no other user can offer a device.
    _directory: TempDir,
}

impl Helper {
    /// Starts the helper with administrator rights. `sudo` asks for the password in the terminal.
    pub fn start(program: PathBuf, device: Option<String>) -> io::Result<Self> {
        Self::run("sudo".into(), vec![program.into()], device)
    }

    /// Starts another program as the helper, without administrator rights.
    pub fn start_plain(program: PathBuf) -> io::Result<Self> {
        Self::run(program.into(), vec![], None)
    }

    fn run(program: OsString, mut arguments: Vec<OsString>, device: Option<String>) -> io::Result<Self> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("device");
        let listener = UnixListener::bind(&path)?;
        arguments.push(path.into());
        arguments.extend(device.map(OsString::from));
        let process =
            Command::new(program).args(arguments).stdin(Stdio::null()).kill_on_drop(true).spawn()?;
        Ok(Self { listener, process, _directory: directory })
    }
}

impl Source for Helper {
    type Stream = BufReader<UnixStream>;

    async fn next(&mut self) -> io::Result<(Device, Self::Stream)> {
        let (stream, _) = tokio::select! {
            status = self.process.wait() => return Err(io::Error::other(status?.to_string())),
            connection = self.listener.accept() => connection?,
        };
        let mut stream = BufReader::new(stream);
        let mut line = String::new();
        (&mut stream).take(MAX_DESCRIPTION).read_line(&mut line).await?;
        Ok((serde_json::from_str(&line)?, stream))
    }
}
