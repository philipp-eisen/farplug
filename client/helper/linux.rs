//! Takes a USB device from the drivers of Linux and lets the kernel answer USB/IP requests for it
//! (`usbip-host`). Only a program with administrator rights can do that, so this one is small and has
//! no network access. `helper.rs` of the client describes how it talks to the client.

use std::{
    env, fs, io,
    io::Write,
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::sleep,
    time::{Duration, Instant},
};

use serde_json::json;
use signal_hook::{consts, flag};

const DEVICES: &str = "/sys/bus/usb/devices";
const DRIVERS: &str = "/sys/bus/usb/drivers";
const DRIVER: &str = "usbip-host";
const TURN: Duration = Duration::from_millis(50);
/// Linux can still prepare a device that was just connected.
const TAKE_WITHIN: Duration = Duration::from_secs(5);
/// The state of a device that the kernel lends at this moment, as it writes it.
const LENT: &str = "2";

/// The devices that the person wants to lend.
struct Wanted {
    vendor: u16,
    first: u16,
    last: u16,
    /// After the first loan, only the same device.
    serial: Option<String>,
}

impl Wanted {
    /// Without a device, an iPhone or iPad.
    fn parse(argument: Option<&str>) -> Option<Self> {
        let Some(text) = argument else {
            return Some(Self { vendor: 0x05ac, first: 0x1290, last: 0x12af, serial: None });
        };
        let (vendor, product) = text.split_once(':')?;
        let number = |text| u16::from_str_radix(text, 16).ok();
        let product = number(product)?;
        Some(Self { vendor: number(vendor)?, first: product, last: product, serial: None })
    }

    fn matches(&self, device: &Device) -> bool {
        device.number("idVendor") == Some(self.vendor)
            && device.number("idProduct").is_some_and(|product| (self.first..=self.last).contains(&product))
            && (self.serial.is_none() || self.serial == device.text("serial"))
            // A device that another computer lends to this one.
            && !fs::canonicalize(&device.0).is_ok_and(|path| path.to_string_lossy().contains("vhci_hcd"))
    }

    fn find(&self, devices: &Path) -> Option<Device> {
        let entries = fs::read_dir(devices).ok()?;
        entries.flatten().map(|entry| Device(entry.path())).find(|device| self.matches(device))
    }
}

/// The directory in which the kernel describes the device.
struct Device(PathBuf);

impl Device {
    fn text(&self, file: &str) -> Option<String> {
        Some(fs::read_to_string(self.0.join(file)).ok()?.trim().to_owned())
    }

    fn number(&self, file: &str) -> Option<u16> {
        u16::from_str_radix(&self.text(file)?, 16).ok()
    }

    fn port(&self) -> String {
        self.0.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }

    fn is_taken(&self) -> bool {
        fs::read_link(self.0.join("driver")).is_ok_and(|driver| driver.ends_with(DRIVER))
    }

    /// The line that the client gets first.
    fn describe(&self) -> Option<String> {
        let bus: u32 = self.text("busnum")?.parse().ok()?;
        let address: u32 = self.text("devnum")?.parse().ok()?;
        let speed = match self.text("speed")?.as_str() {
            "1.5" => "low",
            "12" => "full",
            "480" => "high",
            _ => "super",
        };
        let description = json!({
            "name": self.text("product").unwrap_or_else(|| "USB device".to_owned()),
            "vendor": self.number("idVendor")?,
            "product": self.number("idProduct")?,
            "speed": speed,
            "id": bus << 16 | address,
        });
        Some(format!("{description}\n"))
    }

    fn take(&self) -> io::Result<()> {
        if self.is_taken() {
            return Ok(());
        }
        let driver = Path::new(DRIVERS).join(DRIVER);
        fs::write(driver.join("match_busid"), format!("add {}", self.port()))?;
        if self.0.join("driver").exists() {
            fs::write(self.0.join("driver/unbind"), self.port())?;
        }
        fs::write(driver.join("bind"), self.port())
    }

    /// Gives the device back to the usual drivers.
    fn release(&self) -> io::Result<()> {
        if !self.is_taken() {
            return Ok(());
        }
        let driver = Path::new(DRIVERS).join(DRIVER);
        fs::write(driver.join("unbind"), self.port())?;
        fs::write(driver.join("rebind"), self.port())
    }

    /// The kernel keeps its own reference to the connection.
    fn serve(&self, mut connection: UnixStream, description: &str) -> io::Result<()> {
        connection.write_all(description.as_bytes())?;
        fs::write(self.0.join("usbip_sockfd"), connection.as_raw_fd().to_string())
    }

    fn is_lent(&self) -> bool {
        self.text("usbip_status").as_deref() == Some(LENT)
    }
}

/// Lends the device each time the client accepts a connection. It returns when the device is gone,
/// the client has ended, or somebody stops this program.
fn lend(device: &Device, client: &Path, stopping: &AtomicBool) -> io::Result<()> {
    let started = Instant::now();
    while let Err(problem) = device.take() {
        if !device.0.exists() {
            return Ok(());
        }
        if started.elapsed() > TAKE_WITHIN {
            return Err(problem);
        }
        sleep(TURN);
    }
    while !stopping.load(Ordering::Relaxed) {
        let Some(description) = device.describe() else { break };
        let Ok(connection) = UnixStream::connect(client) else { break };
        if device.serve(connection, &description).is_err() {
            break;
        }
        while device.is_lent() && !stopping.load(Ordering::Relaxed) {
            sleep(TURN);
        }
    }
    Ok(())
}

fn run(client: &Path, mut wanted: Wanted) -> io::Result<()> {
    let stopping = Arc::new(AtomicBool::new(false));
    for signal in [consts::SIGINT, consts::SIGTERM, consts::SIGHUP] {
        flag::register(signal, Arc::clone(&stopping))?;
    }
    if !Command::new("modprobe").arg(DRIVER).status()?.success() {
        return Err(io::Error::other("Linux did not load the driver usbip-host."));
    }
    let mut told = false;
    while !stopping.load(Ordering::Relaxed) && client.exists() {
        let Some(device) = wanted.find(Path::new(DEVICES)) else {
            if !told {
                eprintln!("Connect the device to this computer with a cable. Unlock it if it is a phone.");
            }
            told = true;
            sleep(TURN);
            continue;
        };
        told = false;
        wanted.serial = device.text("serial").or(wanted.serial);
        let result = lend(&device, client, &stopping);
        let is_gone = !device.0.exists();
        if !is_gone {
            device.release()?;
        }
        result?;
        // Without a serial number, another device of the same type could take its place.
        if is_gone && wanted.serial.is_none() {
            break;
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let Some(client) = arguments.first() else {
        eprintln!("This program is a part of usb-tunnel. Do not start it.");
        return ExitCode::from(2);
    };
    let Some(wanted) = Wanted::parse(arguments.get(1).map(String::as_str)) else {
        eprintln!("Give the device as VENDOR:PRODUCT.");
        return ExitCode::from(2);
    };
    match run(Path::new(client), wanted) {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => {
            eprintln!("This computer did not give the device: {problem}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes the files with which the kernel describes a device.
    fn connect(devices: &Path, port: &str, files: &[(&str, &str)]) {
        fs::create_dir_all(devices.join(port)).unwrap();
        for (file, text) in files {
            fs::write(devices.join(port).join(file), format!("{text}\n")).unwrap();
        }
    }

    const PHONE: [(&str, &str); 7] = [
        ("idVendor", "05ac"),
        ("idProduct", "12a8"),
        ("serial", "A"),
        ("product", "iPhone"),
        ("busnum", "3"),
        ("devnum", "10"),
        ("speed", "480"),
    ];

    #[test]
    fn it_finds_and_describes_a_phone() {
        let devices = tempfile::tempdir().unwrap();
        connect(devices.path(), "1-1", &[("idVendor", "1d6b"), ("idProduct", "0002")]);
        connect(devices.path(), "3-2", &PHONE);
        let phone = Wanted::parse(None).unwrap().find(devices.path()).unwrap();
        assert_eq!(phone.port(), "3-2");
        let description: serde_json::Value = serde_json::from_str(&phone.describe().unwrap()).unwrap();
        let expected =
            json!({"name": "iPhone", "vendor": 0x05ac, "product": 0x12a8, "speed": "high", "id": 0x3_000a});
        assert_eq!(description, expected);
    }

    #[test]
    fn it_takes_only_the_wanted_device() {
        let devices = tempfile::tempdir().unwrap();
        connect(devices.path(), "3-2", &PHONE);
        let find = |wanted: Wanted| wanted.find(devices.path()).is_some();
        assert!(find(Wanted::parse(Some("05ac:12a8")).unwrap()));
        assert!(!find(Wanted::parse(Some("05ac:12a9")).unwrap()));
        assert!(!find(Wanted { serial: Some("B".to_owned()), ..Wanted::parse(None).unwrap() }));
        assert!(Wanted::parse(Some("05ac")).is_none());
    }

    #[test]
    fn it_does_not_lend_a_borrowed_device() {
        let system = tempfile::tempdir().unwrap();
        connect(&system.path().join("vhci_hcd.0"), "3-2", &PHONE);
        let devices = system.path().join("devices");
        fs::create_dir(&devices).unwrap();
        std::os::unix::fs::symlink(system.path().join("vhci_hcd.0/3-2"), devices.join("3-2")).unwrap();
        assert!(Wanted::parse(None).unwrap().find(&devices).is_none());
    }
}
