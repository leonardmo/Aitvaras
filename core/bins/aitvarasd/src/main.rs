//! `aitvarasd`: the headless Aitvaras peer.
//!
//! Configuration is only the state directory, the port, the address to
//! listen on and the log level
//! (flags or environment); everything else comes from paired apps.
#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use aitvaras_agents::login::{self as cli_login, LoginCli};
use aitvarasd::daemon::{self, Control, ControlReply, Options};
use aitvarasd::state::StateDir;
use aitvarasd::update::{Feed, UpdateKey, built_in_key};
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
    /// Be reachable only on this address, such as the VPN's (default: all
    /// networks, D9). Other devices learn it over the mesh.
    #[arg(long, env = "AITVARASD_LISTEN", global = true)]
    listen: Option<std::net::IpAddr>,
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
    /// Open a ten-minute, one-use pairing window and print its link and QR code.
    Pair {
        /// Give this device a new key first, after it was removed from the
        /// others. It then needs your OK like a new device.
        #[arg(long)]
        new_key: bool,
    },
    /// Show this peer's device id, port, paired devices and setup.
    Status,
    /// Unpair a device by its id.
    Unpair { device: String },
    /// Let a paired device use this one: run chats here and change its
    /// settings. Its id is in `status`.
    Allow { device: String },
    /// List the files your devices sent here, with their paths, and those
    /// that wait here for another device.
    Files {
        /// Delete the file with this id instead.
        #[arg(long, value_name = "ID")]
        delete: Option<String>,
    },
    /// Stop waiting for your OK after pairing: forgets the devices it paired
    /// with, here only. Your other devices aren't told.
    StopWaiting,
    /// List this device's agents, their accounts and whether they're signed in.
    Accounts,
    /// Sign an agent in from this terminal, adding it if it isn't set up yet.
    /// Paired apps can do this too (Devices, Sign In).
    Login {
        #[arg(value_enum)]
        cli: LoginTarget,
        /// Sign in this account, by its name or id (see `accounts`).
        #[arg(long, value_name = "NAME")]
        account: Option<String>,
        /// Add another account with this name and sign it in.
        #[arg(long, value_name = "NAME", conflicts_with = "account")]
        add: Option<String>,
    },
    /// Check for the agent CLIs (claude, codex, gh, glab).
    Probe,
    /// Relay one stdio MCP session to this peer's gateway.
    #[command(hide = true)]
    Mcp {
        #[arg(long)]
        socket: PathBuf,
    },
    /// Print the version.
    Version,
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum LoginTarget {
    Claude,
    Codex,
    Gh,
    Glab,
}

/// Signs an account of an agent in through the service
/// ([`aitvarasd::accounts`]).
fn login(
    state_dir: &Path,
    cli: LoginTarget,
    account: Option<String>,
    add: Option<String>,
) -> ExitCode {
    use aitvaras_viewmodels::ChatAgent;
    use aitvarasd::accounts::Which;
    let agent = match cli {
        LoginTarget::Claude => ChatAgent::ClaudeCode,
        LoginTarget::Codex => ChatAgent::Codex,
        LoginTarget::Gh if account.is_none() && add.is_none() => {
            return forge_login(LoginCli::GitHub);
        }
        LoginTarget::Glab if account.is_none() && add.is_none() => {
            return forge_login(LoginCli::GitLab);
        }
        LoginTarget::Gh | LoginTarget::Glab => {
            eprintln!("This CLI has no accounts here.");
            return ExitCode::FAILURE;
        }
    };
    let which = match (account, add) {
        (Some(name), _) => Which::Named(name),
        (None, Some(name)) => Which::New(name),
        (None, None) => Which::Only,
    };
    let input = BufReader::new(std::io::stdin());
    let result = connect(state_dir).and_then(|stream| {
        aitvarasd::accounts::in_terminal(stream, agent, which, input, &mut std::io::stdout())
    });
    match result {
        Ok(account) => {
            println!("{account} is signed in.");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

/// Runs the GitHub or GitLab CLI's own login in this terminal, with the environment
/// the service gives it.
fn forge_login(cli: LoginCli) -> ExitCode {
    let parent: Vec<(String, String)> = std::env::vars().collect();
    let path = std::env::var("PATH").ok();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let Some(program) = cli_login::locate(cli, path.as_deref(), home.as_deref()) else {
        eprintln!("{} isn't installed (see `aitvarasd probe`).", cli.title());
        return ExitCode::FAILURE;
    };
    let mut command = std::process::Command::new(program);
    aitvaras_sandbox::spawn::default_signals(&mut command)
        .args(cli.login_args())
        .env_clear()
        .envs(cli_login::login_env(&parent));
    let cleared = aitvaras_sandbox::disclaim::Environment::Cleared;
    let started = aitvaras_sandbox::disclaim::disclaim(&mut command, cleared);
    match started.and_then(|()| command.status()) {
        Ok(s) if s.success() => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("can't start {}: {e}", cli.title());
            ExitCode::FAILURE
        }
    }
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
    use tracing_subscriber::prelude::*;

    let layer = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .with_target(false)
        .with_ansi(!journal);
    let diagnostics = tracing_subscriber::filter::filter_fn(may_log);
    let subscriber = tracing_subscriber::registry().with(filter);
    if journal {
        subscriber
            .with(layer.without_time().with_filter(diagnostics))
            .init();
    } else {
        subscriber.with(layer.with_filter(diagnostics)).init();
    }
}

// The transport library emits upstream MCP session IDs as diagnostic fields.
fn may_log(metadata: &tracing::Metadata<'_>) -> bool {
    let source = metadata.module_path().unwrap_or(metadata.target());
    [source, metadata.target()]
        .iter()
        .all(|source| *source != "rmcp" && !source.starts_with("rmcp::"))
}

/// How long the service waits after a failed migration. Debug builds
/// (tests) may make it shorter.
fn migrate_again() -> Duration {
    #[cfg(debug_assertions)]
    if let Some(ms) = std::env::var("AITVARASD_TEST_MIGRATE_AGAIN_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
    {
        return Duration::from_millis(ms);
    }
    aitvarasd::daemon::MIGRATE_AGAIN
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
            return (key.or_else(built_in_key), feed.unwrap_or_else(Feed::github));
        }
    }
    (built_in_key(), Feed::github())
}

fn connect(state_dir: &Path) -> Result<UnixStream, String> {
    let state = StateDir::open(state_dir).map_err(|e| e.to_string())?;
    // Not "restart it": with another folder than the service's, that would
    // stop a healthy server.
    UnixStream::connect(state.control_socket()).map_err(|_| {
        format!(
            "No aitvarasd answers in {}. If the service uses another folder, name it with --state-dir. \
             Otherwise see whether it is running, and why not, with: systemctl --user status aitvarasd; \
             journalctl --user -u aitvarasd",
            state_dir.display()
        )
    })
}

fn control(state_dir: &Path, command: &Control) -> Result<ControlReply, String> {
    let mut stream = connect(state_dir)?;
    // Listing the accounts asks each CLI first.
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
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

/// How long work still running at the end may take.
const LAST_WORK: Duration = Duration::from_secs(5);

fn main() -> ExitCode {
    let cli = Cli::parse();
    let state_dir = cli.state_dir.clone().unwrap_or_else(default_state_dir);
    match cli.command.unwrap_or(Command::Run) {
        Command::Mcp { socket } => match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime.block_on(aitvaras_tools::helper::run(&socket)),
            Err(error) => {
                eprintln!("MCP relay could not start: {error}");
                ExitCode::FAILURE
            }
        },
        Command::Version => {
            println!("{}", aitvarasd::VERSION);
            ExitCode::SUCCESS
        }
        Command::Probe => {
            let mut all = true;
            // The same sign-in check the device page shows (P3), so the two
            // never disagree.
            let signed_in = probe::sign_ins();
            for tool in probe::probe_here() {
                if tool.found {
                    match signed_in.iter().find(|(name, _)| *name == tool.name) {
                        Some((_, Some(state))) => println!("✓ {} ({state})", tool.name),
                        _ => println!("✓ {}", tool.name),
                    }
                } else {
                    all = false;
                    match &tool.install {
                        Some(cmd) => println!("✗ {} — install: {cmd}  ({})", tool.name, tool.docs),
                        None => println!("✗ {} — install: see {}", tool.name, tool.docs),
                    }
                }
            }
            // Comes with the server, never from the user's PATH.
            match probe::pi() {
                Ok(version) => println!("✓ Pi {version} (for local models)"),
                Err(error) => {
                    all = false;
                    println!("✗ Pi — {error}");
                }
            }
            // Agents run only in the sandbox (D31): check it works here.
            // In container mode the CLIs' own settings must already be
            // read-only, or every launch is refused.
            let locked = || -> Result<(), String> {
                #[cfg(unix)]
                if let Some(home) = std::env::var_os("HOME") {
                    let paths = aitvaras_agents::sandbox::locked_cli_settings(Path::new(&home));
                    return aitvaras_sandbox::locked::check(&paths);
                }
                Ok(())
            };
            match aitvaras_sandbox::self_test() {
                Ok(()) if aitvaras_sandbox::container_mode() => match locked() {
                    Ok(()) => {
                        println!("✓ sandbox (container mode: the container is the outer wall)");
                    }
                    Err(error) => {
                        all = false;
                        println!("✗ sandbox — {error}");
                    }
                },
                Ok(()) => println!("✓ sandbox"),
                Err(error) => {
                    all = false;
                    println!("✗ sandbox — {error}");
                }
            }
            if all {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        Command::Pair { new_key } => match control(&state_dir, &Control::Pair { new_key }) {
            Ok(ControlReply::Pairing {
                link,
                seconds,
                new_key,
            }) => {
                println!("{}", qr::render(&link));
                let minutes = seconds.div_ceil(60);
                println!(
                    "Scan the code, or paste this link in the app ({minutes} min, one device):"
                );
                println!("{link}");
                if new_key {
                    println!(
                        "This device has a new key: pair it again, then approve it on a device with a screen."
                    );
                }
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
        Command::Login { cli, account, add } => login(&state_dir, cli, account, add),
        Command::Accounts => match control(&state_dir, &Control::Accounts) {
            Ok(ControlReply::Accounts { accounts }) => {
                println!("{}", aitvarasd::accounts::render(&accounts));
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
        Command::Allow { device } => match control(&state_dir, &Control::Allow { device }) {
            Ok(ControlReply::Allowed) => {
                println!("Allowed.");
                ExitCode::SUCCESS
            }
            other => fail(other),
        },
        Command::Files { delete: Some(id) } => {
            match control(&state_dir, &Control::DeleteFile { id }) {
                Ok(ControlReply::FileDeleted) => {
                    println!("Deleted.");
                    ExitCode::SUCCESS
                }
                other => fail(other),
            }
        }
        Command::Files { delete: None } => match control(&state_dir, &Control::Files) {
            Ok(ControlReply::Files { files }) => {
                if files.is_empty() {
                    println!("No files.");
                }
                for file in files {
                    println!("{}  {}", file.row.id, file.row.name);
                    println!("  {}", file.row.line);
                    if let Some(note) = file.row.note {
                        println!("  \u{201c}{note}\u{201d}");
                    }
                    if let Some(path) = file.path {
                        println!("  {path}");
                    }
                }
                ExitCode::SUCCESS
            }
            other => fail(other),
        },
        Command::StopWaiting => match control(&state_dir, &Control::StopWaiting) {
            Ok(ControlReply::StoppedWaiting) => {
                println!("Stopped waiting. Pair again to join your devices.");
                ExitCode::SUCCESS
            }
            other => fail(other),
        },
        Command::Run => {
            // Before there is any other thread.
            if let Err(error) = aitvaras_sandbox::terminal::keep_rights_for_terminals() {
                eprintln!("can't give up the right to more rights: {error}");
                return ExitCode::FAILURE;
            }
            init_logging(&cli.log_level);
            aitvaras_contain::install(|line| tracing::error!("{line}"));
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
                listen: cli.listen,
                exe,
                key,
                feed,
                migrate_again: migrate_again(),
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
            let ended = aitvaras_contain::caught_now(|| {
                runtime.block_on(daemon::run(options, Path::new("/")))
            });
            // Work that never ends must not keep systemd from starting it again.
            runtime.shutdown_timeout(LAST_WORK);
            match ended {
                Ok(Ok(exit)) => ExitCode::from(exit.code()),
                Ok(Err(e)) => {
                    tracing::error!(error = %e, "aitvarasd failed");
                    ExitCode::from(e.code())
                }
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

#[cfg(test)]
mod logging_tests {
    #[test]
    fn upstream_protocol_traces_are_excluded_even_at_info_level() {
        let filter = tracing_subscriber::filter::filter_fn(super::may_log);
        let subscriber = tracing_subscriber::layer::SubscriberExt::with(
            tracing_subscriber::registry(),
            tracing_subscriber::Layer::with_filter(tracing_subscriber::fmt::layer(), filter),
        );
        tracing::subscriber::with_default(subscriber, || {
            assert!(
                !tracing::enabled!(target: "rmcp::transport::streamable_http_client", tracing::Level::INFO)
            );
            assert!(tracing::enabled!(target: "aitvarasd", tracing::Level::INFO));
        });
    }
}
