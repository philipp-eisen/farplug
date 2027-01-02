use std::{
    io::{self, Write},
    path::PathBuf,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use iroh::{Endpoint, endpoint::presets};
use reqwest::Url;
use rustix::system::uname;
use tokio::{
    signal::unix::{SignalKind, signal},
    time::timeout,
};
use tracing_subscriber::EnvFilter;
use yoinkport::{
    account::{Account, log_in},
    borrow::{self, borrow},
    helper::{Helper, Program},
    lend::{self, lend},
    port::SystemPorts,
    request::{Code, Request, Secret},
    service::{self, Neighbor, Reply},
    share,
    wire::{self, State},
};

/// The relay normally answers in about one second.
const ONLINE_WITHIN: Duration = Duration::from_secs(20);

/// Use a USB device that is connected to another computer.
#[derive(Parser)]
struct Arguments {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Add this computer to your account
    Login {
        /// The code from the web page. Without it, the program asks for it
        code: Option<String>,
        /// The name that you and your teams see. Without it, the name of this computer
        #[arg(long)]
        name: Option<String>,
        /// The address of the server
        #[arg(long, env = "YOINKPORT_SERVER", default_value = "https://yoinkport.com")]
        server: Url,
    },
    /// Remove this computer from your account
    Logout,
    /// Show the computers that you can share devices with
    Computers,
    /// Share and use devices, until you stop it. The commands below need it
    Service,
    /// Show the devices that other computers share with you
    Devices,
    /// Share a USB device with your other computers, until you stop the command
    Share {
        /// The device, as VENDOR:PRODUCT, for example 05ac:12a8. Without it, an iPhone or iPad
        device: Option<String>,
        /// Share it with all members of this team too
        #[arg(long)]
        team: Option<String>,
        /// A program that takes the device in place of the usual one, for tests
        #[arg(long, hide = true)]
        helper: Option<PathBuf>,
    },
    /// Use a device that another computer shares, until you stop the command
    Connect {
        /// The name of the device, or its type as VENDOR:PRODUCT
        device: String,
        /// The computer that shares it, or USER/COMPUTER if it is not yours. Without it, one of your
        /// own computers
        #[arg(long)]
        from: Option<String>,
    },
    /// Ask a person for a USB device
    Request,
    /// Lend a USB device to the person who sent you a code
    Lend {
        code: Code,
        /// The device, as VENDOR:PRODUCT, for example 05ac:12a8. Without it, an iPhone or iPad
        device: Option<String>,
        /// A program that takes the device in place of the usual one, for tests
        #[arg(long, hide = true)]
        helper: Option<PathBuf>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    // `RUST_LOG=iroh=debug` shows why a connection does not work.
    tracing_subscriber::fmt().with_env_filter(EnvFilter::from_default_env()).with_writer(io::stderr).init();
    match Arguments::parse().command {
        Command::Login { code, name, server } => login(server, code, name).await,
        Command::Logout => {
            Account::load()?.log_out().await?;
            println!("This computer is no longer in your account.");
            Ok(())
        }
        Command::Computers => show_computers().await,
        Command::Service => {
            let started = || println!("The service runs. Press Control-C to stop it.");
            Ok(Box::pin(service::run(started, stopped())).await?)
        }
        Command::Devices => show_devices().await,
        Command::Share { device, team, helper } => {
            until_stopped(share_device(team, helper_program(device, helper))).await
        }
        Command::Connect { device, from } => until_stopped(use_device(device, from)).await,
        Command::Request => with_endpoint(async |endpoint| request_device(endpoint).await).await,
        Command::Lend { code, device, helper } => {
            with_endpoint(async |endpoint| lend_device(endpoint, code, device, helper).await).await
        }
    }
}

async fn login(server: Url, code: Option<String>, name: Option<String>) -> Result<()> {
    let code = code.map_or_else(|| ask_for_code(&server), Ok)?;
    let user =
        log_in(server, &code, &name.unwrap_or_else(|| short_name(&uname().nodename().to_string_lossy())))
            .await?;
    println!("This computer is now in the account of {user}.");
    Ok(())
}

fn ask_for_code(server: &Url) -> io::Result<String> {
    println!("Open {server} and select \"Add a computer\".");
    print!("Code: ");
    io::stdout().flush()?;
    let mut code = String::new();
    io::stdin().read_line(&mut code)?;
    Ok(code)
}

/// The name of a computer in its network, as the server accepts it: not empty, and up to 60 letters.
/// The part for the local network, such as `.local`, tells people nothing.
fn short_name(host: &str) -> String {
    let name: String = host.split('.').next().unwrap_or_default().chars().take(60).collect();
    if name.is_empty() { "computer".to_owned() } else { name }
}

async fn show_computers() -> Result<()> {
    let directory = Account::load()?.directory().await?;
    let users = directory.user_names();
    let rows = directory.computers.iter().map(|computer| {
        let is_own = computer.user_id == directory.user_id;
        let teams = if is_own { String::new() } else { directory.teams_with(&computer.user_id).join(", ") };
        [computer.name.clone(), users.get(&computer.user_id).copied().unwrap_or("?").to_owned(), teams]
    });
    print_table(["COMPUTER", "USER", "TEAM"], rows);
    Ok(())
}

async fn show_devices() -> Result<()> {
    let mut replies = service::send(&service::Command::Devices).await?;
    let mut rows = Vec::new();
    while let Some(reply) = service::next_reply(&mut replies).await? {
        let Reply::Computer(Neighbor { name, user, devices, .. }) = reply else { continue };
        let row = |device: String, state: String| [name.to_string(), user.to_string(), device, state];
        match devices {
            None => rows.push(row("-".to_owned(), "no answer".to_owned())),
            Some(devices) if devices.is_empty() => {
                rows.push(row("-".to_owned(), "shares nothing".to_owned()));
            }
            Some(devices) => rows.extend(devices.into_iter().map(|listing| {
                let state = match listing.state {
                    State::Free => "free".to_owned(),
                    State::UsedBy(computer) => format!("used by {computer}"),
                };
                row(listing.device.to_string(), state)
            })),
        }
    }
    print_table(["COMPUTER", "USER", "DEVICE", "STATE"], rows);
    Ok(())
}

fn print_table<const N: usize>(header: [&str; N], rows: impl IntoIterator<Item = [String; N]>) {
    let rows: Vec<_> = std::iter::once(header.map(str::to_owned)).chain(rows).collect();
    for row in &rows {
        let cells = row.iter().enumerate().map(|(column, cell)| {
            let width = rows.iter().map(|row| row[column].chars().count()).max().unwrap_or(0);
            format!("{cell:width$}")
        });
        println!("{}", cells.collect::<Vec<_>>().join("   ").trim_end());
    }
}

fn helper_program(device: Option<String>, other: Option<PathBuf>) -> Program {
    other.map_or(Program::Usual { device }, Program::Plain)
}

async fn share_device(team: Option<String>, program: Program) -> Result<()> {
    let mut replies = service::send(&service::Command::Share { team }).await?;
    let Some(Reply::Offers(offers)) = service::next_reply(&mut replies).await? else {
        return Err(service::Error::Stopped.into());
    };
    let mut helper = program.start(&offers)?;
    loop {
        let reply = tokio::select! {
            reply = service::next_reply(&mut replies) => reply?.ok_or(service::Error::Stopped)?,
            _ = helper.wait() => bail!("The program that takes the device has stopped."),
        };
        let Reply::Shared(event) = reply else { continue };
        match event {
            share::Event::Ready(device) => println!("{device}: shared. Press Control-C to stop."),
            share::Event::Unplugged(device) => println!("{device}: not connected to this computer."),
            share::Event::Borrowed(computer) => println!("{computer} uses the device."),
            share::Event::Returned(computer) => println!("{computer} returned the device."),
        }
    }
}

async fn use_device(device: String, computer: Option<String>) -> Result<()> {
    SystemPorts::prepare()?;
    let mut replies = service::send(&service::Command::Connect { device, computer }).await?;
    while let Some(reply) = service::next_reply(&mut replies).await? {
        if let Reply::Borrowed(event) = reply {
            show_borrowed(event);
        }
    }
    println!("The other computer ended the loan.");
    Ok(())
}

fn show_borrowed(event: borrow::Event) {
    match event {
        borrow::Event::LenderConnected => println!("The other computer is connected."),
        borrow::Event::LenderLost => println!("The connection was lost. Trying again."),
        borrow::Event::Attached(device) => println!("{device}: connected."),
        borrow::Event::AttachFailed(device, problem) => println!("{device}: {problem}"),
        borrow::Event::Detached(device) => println!("{device}: disconnected."),
    }
}

/// Does the work with a connection to the relay, until it is done or somebody stops the program.
async fn with_endpoint(work: impl AsyncFnOnce(&Endpoint) -> Result<()>) -> Result<()> {
    let endpoint = wire::endpoint(presets::N0, wire::PROTOCOL)
        .bind()
        .await
        .context("There is no network connection.")?;
    let result = until_stopped(work(&endpoint)).await;
    // This tells the other computer that the loan is over.
    endpoint.close().await;
    result
}

/// Does the work until it is done or somebody stops the program.
async fn until_stopped(work: impl Future<Output = Result<()>>) -> Result<()> {
    tokio::select! {
        result = work => result,
        result = stopped() => Ok(result?),
    }
}

async fn stopped() -> io::Result<()> {
    let mut terminate = signal(SignalKind::terminate())?;
    let mut hang_up = signal(SignalKind::hangup())?;
    tokio::select! {
        result = tokio::signal::ctrl_c() => result?,
        _ = terminate.recv() => (),
        _ = hang_up.recv() => (),
    }
    Ok(())
}

async fn request_device(endpoint: &Endpoint) -> Result<()> {
    let ports = SystemPorts::prepare()?;
    timeout(ONLINE_WITHIN, endpoint.online())
        .await
        .ok()
        .context("The relay on the internet does not answer. Check the connection and try again.")?;
    let secret = Secret::random();
    let code = Code { borrower: endpoint.id(), secret: secret.clone() };
    println!("The person who has the device runs this command:\n\n  yoinkport lend {code}\n");
    let end = borrow(endpoint, Request::new(secret, Instant::now()), ports, show_borrowed).await;
    println!("{end}");
    Ok(())
}

async fn lend_device(
    endpoint: &Endpoint,
    code: Code,
    device: Option<String>,
    helper: Option<PathBuf>,
) -> Result<()> {
    let mut source = Helper::start(helper_program(device, helper))?;
    lend(endpoint, code.borrower.into(), code.secret, &mut source, |event| match event {
        lend::Event::Connected => println!("The other computer is connected. Press Control-C to stop."),
        lend::Event::ConnectionLost => println!("The connection was lost. Trying again."),
        lend::Event::Lent(device) => println!("{device}: lent."),
        lend::Event::Unplugged(device) => println!("{device}: disconnected."),
    })
    .await?;
    println!("The other person ended the loan.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::short_name;

    #[test]
    fn a_computer_always_has_a_name_that_the_server_accepts() {
        assert_eq!(short_name("studio"), "studio");
        assert_eq!(short_name("studio.local"), "studio");
        assert_eq!(short_name(""), "computer");
        assert_eq!(short_name(".local"), "computer");
        assert_eq!(short_name(&"x".repeat(64)), "x".repeat(60));
    }
}
