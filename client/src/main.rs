use std::{
    io::{self, Write},
    path::PathBuf,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use farplug::{
    account::{Account, log_in},
    borrow::{self, borrow},
    helper::Helper,
    lend::{self, lend},
    port::SystemPorts,
    request::{Code, Request, Secret},
    wire,
};
use iroh::{Endpoint, endpoint::presets};
use reqwest::Url;
use rustix::system::uname;
use tokio::{
    signal::unix::{SignalKind, signal},
    time::timeout,
};
use tracing_subscriber::EnvFilter;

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
        #[arg(long, env = "FARPLUG_SERVER")]
        server: Url,
    },
    /// Remove this computer from your account
    Logout,
    /// Show the computers that you can share devices with
    List,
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
        Command::List => list().await,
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

async fn list() -> Result<()> {
    let directory = Account::load()?.directory().await?;
    let users = directory.user_names();
    let rows = directory.computers.iter().map(|computer| {
        let is_own = computer.user_id == directory.user_id;
        let teams = if is_own { String::new() } else { directory.teams_with(&computer.user_id).join(", ") };
        [computer.name.clone(), users.get(&computer.user_id).copied().unwrap_or("?").to_owned(), teams]
    });
    let header = ["COMPUTER", "USER", "TEAM"].map(str::to_owned);
    let rows: Vec<_> = std::iter::once(header).chain(rows).collect();
    let width = |column: usize| rows.iter().map(|row| row[column].chars().count()).max().unwrap_or(0);
    let (first, second) = (width(0), width(1));
    for [computer, user, teams] in &rows {
        println!("{}", format!("{computer:first$}   {user:second$}   {teams}").trim_end());
    }
    Ok(())
}

/// Does the work with a connection to the relay, until it is done or somebody stops the program.
async fn with_endpoint(work: impl AsyncFnOnce(&Endpoint) -> Result<()>) -> Result<()> {
    let endpoint = Endpoint::builder(presets::N0)
        .alpns(vec![wire::PROTOCOL.to_vec()])
        .bind()
        .await
        .context("There is no network connection.")?;
    let result = tokio::select! {
        result = work(&endpoint) => result,
        result = stopped() => result,
    };
    // This tells the other computer that the loan is over.
    endpoint.close().await;
    result
}

async fn stopped() -> Result<()> {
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
    println!("The person who has the device runs this command:\n\n  farplug lend {code}\n");
    let end = borrow(endpoint, Request::new(secret, Instant::now()), ports, |event| match event {
        borrow::Event::LenderConnected => println!("The other computer is connected."),
        borrow::Event::LenderLost => println!("The connection was lost. Waiting for the other computer."),
        borrow::Event::Attached(device) => println!("{device}: connected."),
        borrow::Event::AttachFailed(device, problem) => println!("{device}: {problem}"),
        borrow::Event::Detached(device) => println!("{device}: disconnected."),
    })
    .await;
    println!("{end}");
    Ok(())
}

async fn lend_device(
    endpoint: &Endpoint,
    code: Code,
    device: Option<String>,
    helper: Option<PathBuf>,
) -> Result<()> {
    let mut source = if let Some(program) = helper {
        Helper::start_plain(program)?
    } else {
        println!("Administrator rights are necessary to take the device from this computer.");
        Helper::start(std::env::current_exe()?.with_file_name("farplug-helper"), device)?
    };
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
