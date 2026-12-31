use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use iroh::{Endpoint, endpoint::presets};
use tokio::{
    signal::unix::{SignalKind, signal},
    time::timeout,
};
use usb_tunnel::{
    borrow::{self, borrow},
    helper::Helper,
    lend::{self, lend},
    port::SystemPorts,
    request::{Code, Request, Secret},
    wire,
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
    let command = Arguments::parse().command;
    let endpoint = Endpoint::builder(presets::N0)
        .alpns(vec![wire::PROTOCOL.to_vec()])
        .bind()
        .await
        .context("There is no network connection.")?;
    let work = async {
        match command {
            Command::Request => request_device(&endpoint).await,
            Command::Lend { code, device, helper } => lend_device(&endpoint, code, device, helper).await,
        }
    };
    let result = tokio::select! {
        result = work => result,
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
    println!("The person who has the device runs this command:\n\n  usb-tunnel lend {code}\n");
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
        Helper::start(std::env::current_exe()?.with_file_name("usb-tunnel-helper"), device)?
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
