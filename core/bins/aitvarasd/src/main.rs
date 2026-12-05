//! `aitvarasd`: the headless Aitvaras peer.
//!
//! Configuration is only the state directory, the port and the log level
//! (flags or environment); everything else comes from paired apps.
#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use aitvarasd::daemon::{self, Control, ControlReply, Options};
use aitvarasd::state::StateDir;
use aitvarasd::update::{Feed, UpdateKey};
use aitvarasd::{probe, qr};
use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "aitvarasd",
    about = "The headless Aitvaras peer",
    disable_version_flag = true
)]
struct Cli {
    /// Where the identity, database and paired devices live.
    #[arg(long, env = "AITVARASD_STATE_DIR", global = true)]
    state_dir: Option<PathBuf>,
    /// UDP port to listen on (default: random on first start, then kept).
    #[arg(long, env = "AITVARASD_PORT", global = true)]
    port: Option<u16>,
    /// error, warn, info, debug or trace.
    #[arg(
        long,
        env = "AITVARASD_LOG_LEVEL",
        default_value = "info",
        global = true
    )]
    log_level: String,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the service (the default).
    Run,
    /// Open a one-minute pairing window and print its link and QR code.
    Pair,
    /// Show this peer's device id, port, paired devices and setup.
    Status,
    /// Unpair a device by its id.
    Unpair { device: String },
    /// Check for the agent CLIs (claude, codex, gh).
    Probe,
    /// Print the version.
    Version,
}

fn default_state_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_STATE_HOME").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir).join("aitvarasd");
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| ".".into());
    home.join(".local/state/aitvarasd")
}

fn init_logging(level: &str) {
    // Under systemd the journal adds time and unit; colors would be noise.
    let journal = std::env::var_os("JOURNAL_STREAM").is_some();
    let filter = tracing_subscriber::EnvFilter::try_new(level)
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(false)
        .with_ansi(!journal);
    if journal {
        builder.without_time().init();
    } else {
        builder.init();
    }
}

/// Update key and feed. Release builds use only the key built in and
/// GitHub Releases. Debug builds (tests) may point both elsewhere.
fn update_source() -> (Option<UpdateKey>, Feed) {
    #[cfg(debug_assertions)]
    {
        let key = std::env::var("AITVARASD_TEST_UPDATE_KEY")
            .ok()
            .and_then(|k| UpdateKey::from_base64(&k));
        let feed = std::env::var("AITVARASD_TEST_UPDATE_FEED")
            .ok()
            .map(|base| Feed {
                allow_http: base.starts_with("http://127.0.0.1:"),
                base,
            });
        if key.is_some() || feed.is_some() {
            return (
                key.or_else(UpdateKey::built_in),
                feed.unwrap_or_else(Feed::github),
            );
        }
    }
    (UpdateKey::built_in(), Feed::github())
}

fn control(state_dir: &Path, command: &Control) -> Result<ControlReply, String> {
    let state = StateDir::open(state_dir).map_err(|e| e.to_string())?;
    let mut stream = UnixStream::connect(state.control_socket()).map_err(|_| {
        "aitvarasd isn't running for this user (start it with: systemctl --user start aitvarasd)"
            .to_owned()
    })?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(|e| e.to_string())?;
    let mut line = serde_json::to_vec(command).map_err(|e| e.to_string())?;
    line.push(b'\n');
    stream.write_all(&line).map_err(|e| e.to_string())?;
    let mut reply = String::new();
    BufReader::new(stream)
        .read_line(&mut reply)
        .map_err(|e| e.to_string())?;
    serde_json::from_str(&reply).map_err(|_| "unexpected answer from aitvarasd".to_owned())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let state_dir = cli.state_dir.clone().unwrap_or_else(default_state_dir);
    match cli.command.unwrap_or(Command::Run) {
        Command::Version => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Command::Probe => {
            let mut all = true;
            for tool in probe::probe_here() {
                if tool.found {
                    println!("✓ {}", tool.name);
                } else {
                    all = false;
                    match &tool.install {
                        Some(cmd) => println!("✗ {} — install: {cmd}  ({})", tool.name, tool.docs),
                        None => println!("✗ {} — install: see {}", tool.name, tool.docs),
                    }
                }
            }
            if all {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        Command::Pair => match control(&state_dir, &Control::Pair) {
            Ok(ControlReply::Pairing { link, seconds }) => {
                println!("{}", qr::render(&link));
                println!("Scan the code, or paste this link in the app ({seconds} s, one device):");
                println!("{link}");
                ExitCode::SUCCESS
            }
            other => fail(other),
        },
        Command::Status => match control(&state_dir, &Control::Status) {
            Ok(reply @ ControlReply::Status { .. }) => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&reply).unwrap_or_default()
                );
                ExitCode::SUCCESS
            }
            other => fail(other),
        },
        Command::Unpair { device } => match control(&state_dir, &Control::Unpair { device }) {
            Ok(ControlReply::Unpaired) => {
                println!("Unpaired.");
                ExitCode::SUCCESS
            }
            other => fail(other),
        },
        Command::Run => {
            init_logging(&cli.log_level);
            let exe = match std::env::current_exe().and_then(|p| p.canonicalize()) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("can't find my own binary: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let (key, feed) = update_source();
            let options = Options {
                state_dir,
                port: cli.port,
                exe,
                key,
                feed,
                check_updates: true,
            };
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("can't start: {e}");
                    return ExitCode::FAILURE;
                }
            };
            match runtime.block_on(daemon::run(options, Path::new("/"))) {
                Ok(exit) => ExitCode::from(exit.code()),
                Err(e) => {
                    tracing::error!(error = %e, "aitvarasd failed");
                    ExitCode::FAILURE
                }
            }
        }
    }
}

fn fail(reply: Result<ControlReply, String>) -> ExitCode {
    match reply {
        Ok(ControlReply::Error { message }) => eprintln!("{message}"),
        Ok(_) => eprintln!("unexpected answer from aitvarasd"),
        Err(message) => eprintln!("{message}"),
    }
    ExitCode::FAILURE
}
