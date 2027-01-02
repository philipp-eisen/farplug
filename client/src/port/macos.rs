//! The virtual ports of macOS. Apple lets only programs with a special permission make them. Until
//! this program has it, `usbip.app` makes them, and it must be installed. It is a USB/IP client, so
//! this program is its server.

use std::{
    io,
    path::Path,
    pin::Pin,
    process::Stdio,
    task::{Context, Poll},
    time::Duration,
};

use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf},
    net::{TcpListener, TcpStream},
    process::{Child, Command},
    time::timeout,
};

use crate::{borrow::Ports, device::Device};

const CLIENT: &str = "/Applications/usbip.app/Contents/MacOS/usbip-macos";
const START_WITHIN: Duration = Duration::from_secs(5);

const VERSION: u16 = 0x0111;
const LIST_REPLY: u16 = 0x0005;
const IMPORT_REPLY: u16 = 0x0003;
const LIST_REQUEST: usize = 8;
const IMPORT_REQUEST: usize = 40;
const BUS_ID: &str = "1-1";

#[derive(Clone)]
pub struct SystemPorts(());

impl SystemPorts {
    /// There is nothing to prepare, because `usbip.app` has its own service.
    pub fn prepare() -> io::Result<Self> {
        Self::open()
    }

    pub fn open() -> io::Result<Self> {
        if !Path::new(CLIENT).exists() {
            return Err(io::Error::other("Install /Applications/usbip.app first."));
        }
        Ok(Self(()))
    }
}

/// The device stays connected as long as the client runs.
pub struct Port {
    socket: TcpStream,
    _client: Child,
}

impl Ports for SystemPorts {
    type Stream = Port;

    async fn attach(&self, device: &Device) -> io::Result<Port> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port().to_string();
        let client = Command::new(CLIENT)
            .args(["--remote", "127.0.0.1", "--tcp-port", &port, "attach", "--busid", BUS_ID])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let socket = timeout(START_WITHIN, introduce(&listener, device))
            .await
            .map_err(|_| io::Error::other("usbip.app did not take the device."))??;
        Ok(Port { socket, _client: client })
    }
}

/// The client asks for the list of devices on one connection, and for the device on the next. The
/// second one then has the requests of macOS.
async fn introduce(listener: &TcpListener, device: &Device) -> io::Result<TcpStream> {
    let (mut list, _) = listener.accept().await?;
    list.read_exact(&mut [0; LIST_REQUEST]).await?;
    list.write_all(&[&reply(LIST_REPLY)[..], &1_u32.to_be_bytes(), &description(device)].concat()).await?;
    let (mut socket, _) = listener.accept().await?;
    socket.read_exact(&mut [0; IMPORT_REQUEST]).await?;
    socket.write_all(&[&reply(IMPORT_REPLY)[..], &description(device)].concat()).await?;
    socket.set_nodelay(true)?;
    Ok(socket)
}

fn reply(code: u16) -> [u8; 8] {
    let mut bytes = [0; 8];
    bytes[..2].copy_from_slice(&VERSION.to_be_bytes());
    bytes[2..4].copy_from_slice(&code.to_be_bytes());
    bytes
}

/// Path (256 bytes), bus ID (32), bus, device, speed, and 12 bytes about the kind of the device. The
/// client does not use the last ones, because it reads the descriptors of the device later.
fn description(device: &Device) -> [u8; 312] {
    let mut bytes = [0; 312];
    bytes[256..256 + BUS_ID.len()].copy_from_slice(BUS_ID.as_bytes());
    for (at, number) in [(288, device.id >> 16), (292, device.id & 0xffff), (296, device.speed.code())] {
        bytes[at..at + 4].copy_from_slice(&number.to_be_bytes());
    }
    bytes
}

impl AsyncRead for Port {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context,
        buffer: &mut ReadBuf,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_read(context, buffer)
    }
}

impl AsyncWrite for Port {
    fn poll_write(mut self: Pin<&mut Self>, context: &mut Context, data: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.socket).poll_write(context, data)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_shutdown(context)
    }
}
