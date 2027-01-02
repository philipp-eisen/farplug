//! The virtual ports of the Linux kernel (`vhci-hcd`). The kernel speaks USB/IP on the socket that it
//! gets here.

use std::{fs, io, os::fd::AsRawFd, path::Path, process::Command};

use tokio::net::UnixStream;

use crate::{
    borrow::Ports,
    device::{Device, Speed},
};

const VHCI: &str = "/sys/devices/platform/vhci_hcd.0";
/// The state of a port without a device, as the kernel writes it.
const FREE: &str = "004";

#[derive(Clone)]
pub struct SystemPorts(());

impl SystemPorts {
    /// Only an administrator can load the driver and use its ports. This gives the ports to the
    /// current user until the next restart.
    pub fn prepare() -> io::Result<Self> {
        Self::open().or_else(|_| {
            let attach = Path::new(VHCI).join("attach");
            eprintln!("Administrator rights are necessary to turn on the virtual USB ports.");
            let script = format!("modprobe vhci-hcd && chown \"$SUDO_UID\" {}", attach.display());
            if !Command::new("sudo").args(["sh", "-c", &script]).status()?.success() {
                return Err(io::Error::other("The virtual USB ports did not turn on."));
            }
            Self::open()
        })
    }

    /// Gives the ports if they are ready.
    pub fn open() -> io::Result<Self> {
        fs::OpenOptions::new().write(true).open(Path::new(VHCI).join("attach"))?;
        Ok(Self(()))
    }
}

impl Ports for SystemPorts {
    type Stream = UnixStream;

    async fn attach(&self, device: &Device) -> io::Result<UnixStream> {
        let status = fs::read_to_string(Path::new(VHCI).join("status"))?;
        let port = free_port(&status, device.speed)
            .ok_or_else(|| io::Error::other("All virtual USB ports are in use."))?;
        let (ours, kernels) = std::os::unix::net::UnixStream::pair()?;
        // The kernel keeps its own reference to the socket after the write.
        let request = format!("{port} {} {} {}", kernels.as_raw_fd(), device.id, device.speed.code());
        fs::write(Path::new(VHCI).join("attach"), request)?;
        ours.set_nonblocking(true)?;
        UnixStream::from_std(ours)
    }
}

/// The lines have the type of the port, its number and its state, for example `hs 0000 004`.
fn free_port(status: &str, speed: Speed) -> Option<u32> {
    let hub = if speed == Speed::Super { "ss" } else { "hs" };
    status.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        let is_free = fields.next() == Some(hub);
        let port = fields.next()?;
        (is_free && fields.next() == Some(FREE)).then(|| port.parse().ok())?
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_gets_a_free_port_of_its_speed() {
        let status = "hub port sta spd dev      sockfd local_busid\n\
            hs  0000 006 003 00010001 000003 1-1\n\
            hs  0001 004 000 00000000 000000 0-0\n\
            ss  0008 004 000 00000000 000000 0-0\n";
        assert_eq!(free_port(status, Speed::High), Some(1));
        assert_eq!(free_port(status, Speed::Super), Some(8));
        assert_eq!(free_port(&status.replace("004", "006"), Speed::High), None);
    }
}
