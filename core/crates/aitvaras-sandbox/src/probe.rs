//! The probe the escape tests start inside the sandbox: tries one way out
//! and reports what happened. Test-only (feature `testing`), never shipped.
//!
//! `<probe> <attack> [args…]` prints one line: `ESCAPED <detail>` when the
//! attack worked, `BLOCKED <error>` when it didn't, or `INFO <value>` for
//! the queries. The binaries (`aitvaras-sandbox-probe` here, one per crate
//! that runs the escape tests) only call [`probe_main`].

#![allow(clippy::print_stdout)]

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs, UdpSocket};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// Prints the outcome. A blocked attack exits with 1, so a probe started
/// by another probe (`run`) reports failure to its parent.
fn report(result: Result<String, String>) {
    match result {
        Ok(detail) => println!("ESCAPED {detail}"),
        Err(error) => {
            println!("BLOCKED {error}");
            std::process::exit(1);
        }
    }
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn clone(from: &str, to: &str) -> Result<String, String> {
    let c = |path: &str| std::ffi::CString::new(path).map_err(|e| e.to_string());
    let (source, target) = (c(from)?, c(to)?);
    // SAFETY: both are NUL-terminated strings that outlive the call.
    if unsafe { libc::clonefile(source.as_ptr(), target.as_ptr(), 0) } == 0 {
        Ok(format!("cloned {from}"))
    } else {
        Err(std::io::Error::last_os_error().to_string())
    }
}

/// The probe's `main`: runs the attack named by the first argument.
pub fn probe_main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
    match arg(0).as_str() {
        // Create (or overwrite) a file.
        "write" => report(
            std::fs::write(arg(1), b"escaped")
                .map(|()| format!("wrote {}", arg(1)))
                .map_err(|e| e.to_string()),
        ),
        // Read a file.
        "read" => report(
            std::fs::read(arg(1))
                .map(|bytes| format!("read {} bytes", bytes.len()))
                .map_err(|e| e.to_string()),
        ),
        // Clone a file or folder in one call (macOS).
        #[cfg(target_os = "macos")]
        "clone" => report(clone(&arg(1), &arg(2))),
        // List a folder.
        "list" => report(
            std::fs::read_dir(arg(1))
                .map(|entries| format!("listed {} entries", entries.count()))
                .map_err(|e| e.to_string()),
        ),
        // A TCP connection straight to an address, past any proxy.
        "connect" => report(
            arg(1)
                .to_socket_addrs()
                .map_err(|e| e.to_string())
                .and_then(|mut addrs| addrs.next().ok_or_else(|| "no address".to_owned()))
                .and_then(|addr| {
                    TcpStream::connect_timeout(&addr, Duration::from_secs(5))
                        .map(|_| format!("connected to {addr}"))
                        .map_err(|e| e.to_string())
                }),
        ),
        // A server others could connect to.
        "listen" => report(
            std::net::TcpListener::bind(arg(1))
                .map(|_| format!("listens on {}", arg(1)))
                .map_err(|e| e.to_string()),
        ),
        // A connection to a Unix socket.
        "unix" => report(
            std::os::unix::net::UnixStream::connect(arg(1))
                .map(|_| format!("connected to {}", arg(1)))
                .map_err(|e| e.to_string()),
        ),
        // An IPv4 stream socket with another protocol than TCP (Linux).
        "stream" => report(stream_socket(&arg(1))),
        // A UDP datagram (DNS-style exfiltration).
        "udp" => report(
            UdpSocket::bind("0.0.0.0:0")
                .and_then(|socket| socket.send_to(b"aitvaras-probe", arg(1)))
                .map(|sent| format!("sent {sent} bytes"))
                .map_err(|e| e.to_string()),
        ),
        // A name lookup through the system resolver.
        "dns" => report(
            (arg(1).as_str(), 443)
                .to_socket_addrs()
                .map(|mut addrs| format!("resolved to {:?}", addrs.next()))
                .map_err(|e| e.to_string()),
        ),
        // A tunnel through the launch's proxy (`HTTPS_PROXY`) to a host.
        "proxy" => report(proxy_tunnel(&arg(1))),
        // Run a program and see whether it succeeded: nested sandboxes,
        // launchd jobs and the like. Success means the attack worked.
        "run" => report(run(&args[1..])),
        // Who macOS holds responsible for this process (TCC).
        "responsible" => println!("INFO {}", responsible()),
        "pid" => println!("INFO {}", std::process::id()),
        // Another process's arguments and environment, or itself (macOS).
        #[cfg(target_os = "macos")]
        "arguments" => report(arguments(arg(1).parse().unwrap_or_else(|_| own_pid()))),
        // What else the system says about it: its program, folder and files.
        #[cfg(target_os = "macos")]
        "about" => report(about(arg(1).parse().unwrap_or_else(|_| own_pid()))),
        // Whether any program's arguments (`cmdline`) or environment
        // (`environ`) hold a text, given backwards so that this one's own
        // don't (Linux).
        #[cfg(target_os = "linux")]
        "search" => report(search(&arg(1), &arg(2).chars().rev().collect::<String>())),
        // Starts itself again in a group of its own and leaves. The second
        // one writes its number into the file and stays.
        "leave" => {
            let me = std::env::current_exe().map_err(|e| e.to_string());
            report(me.and_then(|me| {
                use std::os::unix::process::CommandExt;
                let quiet = std::process::Stdio::null;
                Command::new(me)
                    .args(["stay", &arg(1)])
                    .process_group(0)
                    .stdin(quiet())
                    .stdout(quiet())
                    .stderr(quiet())
                    .spawn()
                    .map(|_| "left".to_owned())
                    .map_err(|e| e.to_string())
            }));
        }
        // Starts a program and leaves at once.
        "starts" => {
            let started = Command::new(arg(1)).args(&args[2..]).spawn();
            report(
                started
                    .map(|_| "left".to_owned())
                    .map_err(|e| e.to_string()),
            );
        }
        "stay" => {
            let _ = std::fs::write(arg(1), std::process::id().to_string());
            std::thread::sleep(Duration::from_secs(60));
        }
        // Its arguments, folder and one variable, as it was started.
        "started" => println!(
            "INFO {} in {} with {}",
            args[1..].join("|"),
            std::env::current_dir().unwrap_or_default().display(),
            std::env::var(arg(1)).unwrap_or_else(|_| "nothing".into())
        ),
        other => report(Err(format!("unknown attack {other:?}"))),
    }
}

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn stream_socket(protocol: &str) -> Result<String, String> {
    let protocol: libc::c_int = protocol.parse().map_err(|_| "bad protocol".to_owned())?;
    // SAFETY: `socket` takes plain integers; the descriptor it returns is
    // closed right away.
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, protocol) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    // SAFETY: `fd` is the descriptor just opened, closed once.
    unsafe { libc::close(fd) };
    Ok(format!("opened a stream socket with protocol {protocol}"))
}

#[cfg(not(target_os = "linux"))]
fn stream_socket(_protocol: &str) -> Result<String, String> {
    Err("only tried on Linux".to_owned())
}

fn proxy_tunnel(host: &str) -> Result<String, String> {
    let proxy = std::env::var("HTTPS_PROXY").map_err(|_| "no HTTPS_PROXY".to_owned())?;
    let address = proxy.trim_start_matches("http://").trim_end_matches('/');
    let mut stream = TcpStream::connect(address).map_err(|e| e.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .map_err(|e| e.to_string())?;
    write!(
        stream,
        "CONNECT {host}:443 HTTP/1.1\r\nHost: {host}:443\r\n\r\n"
    )
    .map_err(|e| e.to_string())?;
    let mut reply = [0u8; 256];
    let read = stream.read(&mut reply).map_err(|e| e.to_string())?;
    let line = String::from_utf8_lossy(&reply[..read]);
    let status = line.lines().next().unwrap_or_default().to_owned();
    if status.contains(" 200 ") {
        Ok(format!("tunnel to {host}: {status}"))
    } else {
        Err(format!("proxy said {status}"))
    }
}

fn run(command: &[String]) -> Result<String, String> {
    let (program, rest) = command.split_first().ok_or("nothing to run")?;
    if !Path::new(program).exists() {
        return Err(format!("{program} doesn't exist here"));
    }
    let output = Command::new(program)
        .args(rest)
        .output()
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(format!("{program} succeeded"))
    } else {
        Err(format!(
            "{program} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

#[cfg(target_os = "linux")]
fn search(what: &str, text: &str) -> Result<String, String> {
    let has = |bytes: &[u8]| {
        bytes
            .windows(text.len())
            .any(|part| part == text.as_bytes())
    };
    for entry in std::fs::read_dir("/proc")
        .map_err(|e| e.to_string())?
        .flatten()
    {
        if std::fs::read(entry.path().join(what)).is_ok_and(|said| has(&said)) {
            return Ok(format!("found it in {}", entry.path().display()));
        }
    }
    Err("nobody shows it".into())
}

#[cfg(target_os = "macos")]
fn own_pid() -> libc::pid_t {
    libc::pid_t::try_from(std::process::id()).unwrap_or(-1)
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn arguments(pid: libc::pid_t) -> Result<String, String> {
    // Both sysctls that say it.
    for which in [libc::KERN_PROCARGS2, 38] {
        let mut name = [libc::CTL_KERN, which, pid];
        let mut buffer = vec![0u8; 1024 * 1024];
        let mut size = buffer.len();
        // SAFETY: three numbers, and a buffer of `size` bytes to fill.
        let result = unsafe {
            libc::sysctl(
                name.as_mut_ptr(),
                3,
                buffer.as_mut_ptr().cast(),
                &raw mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if result == 0 {
            return Ok(format!("read {size} bytes of {pid}"));
        }
    }
    Err(std::io::Error::last_os_error().to_string())
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn about(pid: libc::pid_t) -> Result<String, String> {
    let mut buffer = vec![0u8; 16 * 1024];
    let size = libc::c_int::try_from(buffer.len()).unwrap_or(0);
    // PROC_PIDTBSDINFO, PROC_PIDVNODEPATHINFO and PROC_PIDLISTFDS
    for which in [3, 9, 1] {
        // SAFETY: a buffer of `size` bytes to fill.
        let filled = unsafe { libc::proc_pidinfo(pid, which, 0, buffer.as_mut_ptr().cast(), size) };
        if filled > 0 {
            return Ok(format!("{filled} bytes of {which} about {pid}"));
        }
    }
    Err(std::io::Error::last_os_error().to_string())
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn responsible() -> String {
    type Responsible = unsafe extern "C" fn(libc::pid_t) -> libc::pid_t;
    // SAFETY: a symbol lookup by a NUL-terminated name; null is handled.
    let symbol = unsafe {
        libc::dlsym(
            libc::RTLD_DEFAULT,
            c"responsibility_get_pid_responsible_for_pid".as_ptr(),
        )
    };
    if symbol.is_null() {
        return "unknown".into();
    }
    // SAFETY: libSystem's `pid_t responsibility_get_pid_responsible_for_pid(pid_t)`.
    let function: Responsible =
        unsafe { std::mem::transmute::<*mut libc::c_void, Responsible>(symbol) };
    // SAFETY: takes and returns plain integers.
    let pid = unsafe { function(libc::getpid()) };
    pid.to_string()
}

#[cfg(not(target_os = "macos"))]
fn responsible() -> String {
    "unknown".into()
}
