//! Starting a command of the user's in a terminal of its own (D39).
//!
//! Not for agents: nothing here is sandboxed. The command gets a
//! pseudo-terminal as its input and output, in a session of its own, so
//! `sudo` and `ssh` can ask for a password and a program sees a terminal. On
//! macOS it is responsible for itself, like an agent
//! ([`crate::spawn`]): it never acts under Aitvaras's own privacy permissions.
//!
//! **Nothing is left behind unnoticed.** A command that ends can leave others
//! running in its session. [`Event::Left`] says so, and [`Event::Ended`]
//! comes only once the session is empty. Until then the command isn't
//! reaped, so the session's number can't belong to anyone else and
//! [`Terminal::stop`] only ever reaches this command's processes.
//!
//! What is typed goes to the terminal and nowhere else. It has no `Debug`
//! output, and no error quotes it.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::process::ExitStatus;
use std::sync::{Arc, Mutex, PoisonError, mpsc as std_mpsc};
use std::time::Duration;

use tokio::sync::mpsc;

use crate::spawn::Command;

/// How often what a command left running is looked at.
const LEFT_CHECK: Duration = Duration::from_millis(250);
/// How long a wait for output lasts before the end is looked at again.
const READ_WAIT: Duration = Duration::from_millis(50);
/// Between the request to end and the end by force.
pub const GRACE: Duration = Duration::from_secs(2);
/// What may wait to be typed; a program that reads nothing doesn't fill the
/// memory.
const TYPED: usize = 256;
const CHUNK: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub columns: u16,
    pub rows: u16,
}

impl From<Size> for rustix::termios::Winsize {
    fn from(size: Size) -> Self {
        rustix::termios::Winsize {
            ws_row: size.rows,
            ws_col: size.columns,
            ws_xpixel: 0,
            ws_ypixel: 0,
        }
    }
}

/// A command of the user's own, with everything it gets: nothing is
/// inherited. A type of its own, so what starts agents
/// ([`crate::spawn::spawn`]) can't take one, and [`Terminal::start`] can't
/// take a launch that was meant for the sandbox.
#[derive(Clone)]
pub struct UserCommand {
    pub program: std::path::PathBuf,
    pub args: Vec<String>,
    pub cwd: std::path::PathBuf,
    pub env: Vec<(String, String)>,
}

/// Without the values of its environment.
impl std::fmt::Debug for UserCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UserCommand")
            .field("program", &self.program)
            .finish_non_exhaustive()
    }
}

impl UserCommand {
    fn launch(&self) -> Command {
        Command {
            program: self.program.clone(),
            args: self.args.clone(),
            cwd: self.cwd.clone(),
            env: self.env.clone(),
            own: crate::spawn::Own::Group,
        }
    }
}

/// What happens in a terminal, in order. `Ended` is the last.
#[derive(Debug)]
pub enum Event {
    Output(Vec<u8>),
    /// The command ended and left something running in its terminal.
    Left,
    Ended(ExitStatus),
}

/// A running command and its terminal. Dropping it ends the command and what
/// it started there, by force.
pub struct Terminal {
    session: u32,
    main: Arc<File>,
    typed: std_mpsc::SyncSender<Vec<u8>>,
    /// Whether the session is over. Held while it is signalled, so its number
    /// is never freed in between.
    over: Arc<Mutex<bool>>,
}

impl std::fmt::Debug for Terminal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Terminal")
            .field("session", &self.session)
            .finish_non_exhaustive()
    }
}

/// Linux: from now on nothing this process starts can gain rights (`sudo`,
/// setuid), except the user's commands in a [`Terminal`]. For a server, which
/// starts agents in Full access and MCP servers as well (D43).
///
/// `no_new_privs` belongs to a thread and what it starts, and can't be taken
/// back. So one thread is set aside before, which starts the terminals. Call it
/// first thing in `main`: threads that are there already keep their rights.
pub fn keep_rights_for_terminals() -> io::Result<()> {
    platform::keep_rights()
}

impl Terminal {
    /// Starts `command` in a new terminal.
    pub fn start(command: &UserCommand, size: Size) -> io::Result<(Self, mpsc::Receiver<Event>)> {
        let (main, side) = open(size)?;
        let pid = platform::launch(&command.launch(), &side.path)?;
        drop(side);
        let session = u32::try_from(pid).map_err(|_| io::Error::other("bad pid"))?;
        let main = Arc::new(File::from(main));
        let over = Arc::new(Mutex::new(false));

        let (state, states) = std_mpsc::channel();
        let (events, receiver) = mpsc::channel(64);
        let (typed, to_type) = std_mpsc::sync_channel::<Vec<u8>>(TYPED);
        let terminal = Terminal {
            session,
            main: main.clone(),
            typed,
            over: over.clone(),
        };
        // From here on a failure drops `terminal`, which ends the command.
        thread("wait", move || wait(session, &over, &state))?;
        let output = main.clone();
        thread("read", move || read(&output, &states, &events))?;
        thread("type", move || {
            for bytes in to_type {
                if (&*main).write_all(&bytes).is_err() {
                    return;
                }
            }
        })?;
        Ok((terminal, receiver))
    }

    /// Types `bytes`. False when the command takes nothing any more.
    pub fn write(&self, bytes: Vec<u8>) -> bool {
        self.typed.try_send(bytes).is_ok()
    }

    pub fn resize(&self, size: Size) -> io::Result<()> {
        Ok(rustix::termios::tcsetwinsize(&*self.main, size.into())?)
    }

    /// Asks everything in the terminal to end. Ctrl-C goes first, since it
    /// also reaches a program with admin rights, which no signal of the
    /// user's does.
    pub fn stop(&self) {
        self.write(vec![3]);
        self.signal(&[libc::SIGHUP, libc::SIGTERM, libc::SIGCONT]);
    }

    /// Ends everything in the terminal that the user can end. What has admin
    /// rights may go on. Blocks for up to 50 ms.
    pub fn kill(&self) {
        // Again until nothing is left: one of them may have started another
        // before it died.
        for _ in 0..50 {
            if self.signal(&[libc::SIGKILL]) == 0 {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Sends `signals` to the session. Returns how many processes took them.
    fn signal(&self, signals: &[libc::c_int]) -> usize {
        let over = self.over.lock().unwrap_or_else(PoisonError::into_inner);
        if *over {
            return 0;
        }
        platform::members(self.session)
            .into_iter()
            .filter(|pid| platform::signal(*pid, signals))
            .count()
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.kill();
    }
}

fn thread(name: &str, run: impl FnOnce() + Send + 'static) -> io::Result<()> {
    std::thread::Builder::new()
        .name(format!("aitvaras-terminal-{name}"))
        .spawn(run)?;
    Ok(())
}

/// The command's side of a new terminal. Kept open until the command has it:
/// macOS otherwise reports an end before anything began.
struct Side {
    path: std::path::PathBuf,
    _open: OwnedFd,
}

fn open(size: Size) -> io::Result<(OwnedFd, Side)> {
    use rustix::fs::{Mode, OFlags};
    use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
    use std::os::unix::ffi::OsStrExt;

    let main = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)?;
    // Not for anything else this process starts meanwhile.
    rustix::io::fcntl_setfd(&main, rustix::io::FdFlags::CLOEXEC)?;
    grantpt(&main)?;
    unlockpt(&main)?;
    let name = ptsname(&main, Vec::new())?;
    let path = std::path::PathBuf::from(std::ffi::OsStr::from_bytes(name.to_bytes()));
    let open = rustix::fs::open(
        &path,
        OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    rustix::termios::tcsetwinsize(&open, size.into())?;
    Ok((main, Side { path, _open: open }))
}

enum State {
    Left,
    Ended(ExitStatus),
}

/// Waits for the command and then for what it left running.
fn wait(session: u32, over: &Mutex<bool>, state: &std_mpsc::Sender<State>) {
    let mut left = false;
    if crate::spawn::wait_unreaped(session) {
        while !platform::members(session).is_empty() {
            if !left {
                left = true;
                let _ = state.send(State::Left);
            }
            std::thread::sleep(LEFT_CHECK);
        }
    }
    let status = {
        let mut over = over.lock().unwrap_or_else(PoisonError::into_inner);
        *over = true;
        platform::reap(session)
    };
    let _ = state.send(State::Ended(status));
}

/// Passes the output on until the command is over and nothing more comes.
fn read(main: &File, states: &std_mpsc::Receiver<State>, events: &mpsc::Sender<Event>) {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let wait = Timespec {
        tv_sec: 0,
        tv_nsec: READ_WAIT.subsec_nanos().into(),
    };
    let mut buffer = vec![0; CHUNK];
    let mut ended = None;
    let mut open = true;
    loop {
        if !open && let Some(status) = ended.take() {
            let _ = events.blocking_send(Event::Ended(status));
            return;
        }
        // Without output left to wait for, only the end can come.
        let state = if open {
            states.try_recv().ok()
        } else {
            match states.recv() {
                Ok(state) => Some(state),
                Err(_) => return,
            }
        };
        match state {
            Some(State::Left) => {
                if events.blocking_send(Event::Left).is_err() {
                    return;
                }
            }
            Some(State::Ended(status)) => ended = Some(status),
            None => {}
        }
        if !open {
            continue;
        }
        let mut wanted = [PollFd::new(main, PollFlags::IN)];
        match poll(&mut wanted, Some(&wait)) {
            // A service that left the terminal may hold it open for good.
            Ok(0) => open = ended.is_none(),
            Ok(_) => match { main }.read(&mut buffer) {
                Ok(0) => open = false,
                Ok(read) => {
                    let output = Event::Output(buffer[..read].to_vec());
                    if events.blocking_send(output).is_err() {
                        return;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                // Linux answers with an error once nobody has the command's
                // side open.
                Err(_) => open = false,
            },
            Err(rustix::io::Errno::INTR) => {}
            Err(_) => open = false,
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[allow(unsafe_code)]
mod platform {
    use std::os::unix::process::ExitStatusExt;

    use super::*;

    /// The living processes of `session`. The command itself is none once it
    /// has ended.
    pub(super) fn members(session: u32) -> Vec<libc::pid_t> {
        let Ok(leader) = libc::pid_t::try_from(session) else {
            return Vec::new();
        };
        let mut pids = all();
        // SAFETY: `getsid` takes and returns plain integers.
        pids.retain(|pid| *pid > 1 && unsafe { libc::getsid(*pid) } == leader && lives(*pid));
        pids
    }

    /// Whether `pid` hasn't ended: one that wasn't reaped is still listed.
    #[cfg(target_os = "linux")]
    fn lives(pid: libc::pid_t) -> bool {
        // "pid (name) state …"; the name can hold anything, also ")".
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            stat.rsplit_once(") ")
                .is_some_and(|(_, rest)| !rest.starts_with(['Z', 'X']))
        })
    }

    #[cfg(target_os = "macos")]
    fn lives(pid: libc::pid_t) -> bool {
        // SAFETY: a zeroed `proc_bsdinfo` is a valid one, and the call fills
        // at most the size it is given.
        let (filled, info) = unsafe {
            let mut info: libc::proc_bsdinfo = std::mem::zeroed();
            let size = libc::c_int::try_from(size_of::<libc::proc_bsdinfo>()).unwrap_or(0);
            let filled =
                libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size);
            (filled, info)
        };
        if filled <= 0 {
            // Another user's process says nothing about itself, but is there.
            return io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
        }
        info.pbi_status != libc::SZOMB
    }

    #[cfg(target_os = "linux")]
    fn all() -> Vec<libc::pid_t> {
        std::fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
            .collect()
    }

    #[cfg(target_os = "macos")]
    fn all() -> Vec<libc::pid_t> {
        let mut pids: Vec<libc::pid_t> = vec![0; 32_768];
        let bytes = libc::c_int::try_from(size_of_val(pids.as_slice())).unwrap_or(0);
        // SAFETY: `pids` is a buffer of `bytes` bytes for the call to fill.
        let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        pids.truncate(usize::try_from(count).unwrap_or(0));
        pids
    }

    /// Whether `pid` took the signals: one with other rights doesn't.
    pub(super) fn signal(pid: libc::pid_t, signals: &[libc::c_int]) -> bool {
        let refused = |signal: &&libc::c_int| {
            // SAFETY: `kill` takes plain integers. The process was named as a
            // member of this command's session a moment ago.
            (unsafe { libc::kill(pid, **signal) }) != 0
        };
        // Counted, so that every signal is sent.
        signals.iter().filter(refused).count() == 0
    }

    /// The command's status. It has ended, so this doesn't wait.
    pub(super) fn reap(session: u32) -> ExitStatus {
        let pid = libc::pid_t::try_from(session).unwrap_or(libc::pid_t::MAX);
        let mut raw: libc::c_int = 0;
        loop {
            // SAFETY: `raw` is a valid int to receive the status of our own
            // child.
            if unsafe { libc::waitpid(pid, &mut raw, 0) } == pid {
                return ExitStatus::from_raw(raw);
            }
            if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                // Someone else reaped it; report a kill.
                return ExitStatus::from_raw(libc::SIGKILL);
            }
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn keep_rights() -> io::Result<()> {
        Ok(())
    }

    #[cfg(target_os = "linux")]
    type Start = (
        Command,
        std::path::PathBuf,
        std_mpsc::SyncSender<io::Result<libc::pid_t>>,
    );

    /// The thread that keeps its rights, once there is one.
    #[cfg(target_os = "linux")]
    static STARTER: std::sync::OnceLock<std_mpsc::Sender<Start>> = std::sync::OnceLock::new();

    #[cfg(target_os = "linux")]
    pub(super) fn keep_rights() -> io::Result<()> {
        let (starter, starts) = std_mpsc::channel::<Start>();
        if STARTER.set(starter).is_ok() {
            thread("start", move || {
                for (command, path, started) in starts {
                    let _ = started.send(launch_here(&command, &path));
                }
            })?;
        }
        Ok(rustix::thread::set_no_new_privs(true)?)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn launch(command: &Command, path: &std::path::Path) -> io::Result<libc::pid_t> {
        let Some(starter) = STARTER.get() else {
            return launch_here(command, path);
        };
        let gone = || io::Error::other("the thread that starts terminals is gone");
        let (started, start) = std_mpsc::sync_channel(1);
        starter
            .send((command.clone(), path.to_owned(), started))
            .map_err(|_| gone())?;
        start.recv().map_err(|_| gone())?
    }

    #[cfg(target_os = "macos")]
    pub(super) fn launch(command: &Command, path: &std::path::Path) -> io::Result<libc::pid_t> {
        use crate::spawn::platform::{Stdio, launch};
        launch(command, &Stdio::Terminal(path))
    }

    #[cfg(target_os = "linux")]
    fn launch_here(command: &Command, path: &std::path::Path) -> io::Result<libc::pid_t> {
        use std::os::unix::fs::OpenOptionsExt;
        use std::os::unix::process::CommandExt;

        let side = || {
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(libc::O_NOCTTY)
                .open(path)
        };
        let mut child = std::process::Command::new(&command.program);
        child
            .args(&command.args)
            .current_dir(&command.cwd)
            .env_clear()
            .envs(command.env.iter().map(|(k, v)| (k, v)))
            .stdin(side()?)
            .stdout(side()?)
            .stderr(side()?);
        crate::spawn::default_signals(&mut child);
        let own_session = || {
            // SAFETY: only system calls on numbers and this process's own
            // files, all async-signal-safe.
            unsafe {
                // Whatever else this process has open closes at the exec.
                // An old kernel says no; then only what was opened without
                // the flag could stay open, which nothing here does.
                libc::syscall(
                    libc::SYS_close_range,
                    3 as libc::c_uint,
                    libc::c_uint::MAX,
                    libc::CLOSE_RANGE_CLOEXEC,
                );
                if libc::setsid() == -1 || libc::ioctl(0, libc::TIOCSCTTY, 0) == -1 {
                    return Err(io::Error::last_os_error());
                }
                // A login's: the server's own keeps its files to itself, but
                // what the user makes here others may have to read. A shell's
                // profile can still say otherwise.
                libc::umask(0o022);
            }
            Ok(())
        };
        // SAFETY: the closure runs in the forked child, where only
        // async-signal-safe calls are allowed; it makes no others and
        // allocates nothing.
        let child = unsafe { child.pre_exec(own_session) }.spawn()?;
        // `reap` reaps it: std's handle neither waits nor kills when dropped.
        libc::pid_t::try_from(child.id()).map_err(|_| io::Error::other("bad pid"))
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod platform {
    use super::*;

    pub(super) fn members(_session: u32) -> Vec<libc::pid_t> {
        Vec::new()
    }

    pub(super) fn signal(_pid: libc::pid_t, _signals: &[libc::c_int]) -> bool {
        false
    }

    pub(super) fn reap(_session: u32) -> ExitStatus {
        ExitStatus::default()
    }

    pub(super) fn keep_rights() -> io::Result<()> {
        Ok(())
    }

    pub(super) fn launch(_command: &Command, _path: &std::path::Path) -> io::Result<libc::pid_t> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Aitvaras can't start programs on this operating system",
        ))
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use std::path::PathBuf;

    use super::*;

    const SIZE: Size = Size {
        columns: 80,
        rows: 24,
    };

    fn sh(script: &str) -> UserCommand {
        UserCommand {
            program: PathBuf::from("/bin/sh"),
            args: vec!["-c".into(), script.into()],
            cwd: std::env::temp_dir(),
            env: vec![("PATH".into(), "/usr/bin:/bin".into())],
        }
    }

    /// Everything until the end, or until `until` is in the output.
    async fn output(
        events: &mut mpsc::Receiver<Event>,
        until: &str,
    ) -> (String, Option<ExitStatus>) {
        let mut text = Vec::new();
        let all = async {
            while let Some(event) = events.recv().await {
                match event {
                    Event::Output(bytes) => text.extend(bytes),
                    Event::Left => text.extend(b"<left>"),
                    Event::Ended(status) => return Some(status),
                }
                if !until.is_empty() && String::from_utf8_lossy(&text).contains(until) {
                    return None;
                }
            }
            panic!("no end")
        };
        let status = tokio::time::timeout(Duration::from_secs(20), all)
            .await
            .expect("in time");
        (String::from_utf8_lossy(&text).into_owned(), status)
    }

    #[tokio::test]
    async fn the_command_has_a_terminal_it_controls() {
        let script = "test -t 0 && test -t 1 && test -t 2 && echo yes; \
                      echo asked >/dev/tty; stty size; exit 3";
        let (_terminal, mut events) = Terminal::start(&sh(script), SIZE).unwrap();
        let (text, status) = output(&mut events, "").await;
        assert_eq!(text, "yes\r\nasked\r\n24 80\r\n");
        assert_eq!(status.unwrap().code(), Some(3));
    }

    #[tokio::test]
    async fn a_password_is_taken_and_not_shown() {
        let script = "stty -echo; printf 'Password: '; read secret; stty echo; \
                      echo; echo \"${#secret} letters\"";
        let (terminal, mut events) = Terminal::start(&sh(script), SIZE).unwrap();
        output(&mut events, "Password: ").await;
        assert!(terminal.write(b"example\r".to_vec()));
        let (text, status) = output(&mut events, "").await;
        assert_eq!(text, "\r\n7 letters\r\n");
        assert!(status.unwrap().success());
    }

    #[tokio::test]
    async fn a_new_size_reaches_the_command() {
        let script = "trap 'stty size; exit' WINCH; echo ready; while :; do sleep 0.05; done";
        let (terminal, mut events) = Terminal::start(&sh(script), SIZE).unwrap();
        output(&mut events, "ready").await;
        terminal
            .resize(Size {
                columns: 40,
                rows: 10,
            })
            .unwrap();
        let (text, _) = output(&mut events, "").await;
        assert!(text.contains("10 40"), "{text:?}");
    }

    #[tokio::test]
    async fn stop_ends_the_command_and_its_jobs() {
        let (terminal, mut events) =
            Terminal::start(&sh("sleep 300 & echo ready; sleep 300"), SIZE).unwrap();
        output(&mut events, "ready").await;
        terminal.stop();
        output(&mut events, "").await;
        assert!(platform::members(terminal.session).is_empty());
    }

    #[tokio::test]
    async fn one_that_ignores_the_request_is_ended_by_force() {
        let script = "trap '' INT HUP TERM; echo ready; while :; do sleep 0.05; done";
        let (terminal, mut events) = Terminal::start(&sh(script), SIZE).unwrap();
        output(&mut events, "ready").await;
        terminal.stop();
        terminal.kill();
        let (_, status) = output(&mut events, "").await;
        assert_eq!(status.unwrap().code(), None, "killed by a signal");
    }

    #[tokio::test]
    async fn what_it_leaves_running_counts_until_it_ends() {
        // Ignored before the shell can end and hang up on it.
        let script = "trap '' HUP; sleep 300 >/dev/null 2>&1 </dev/null & exit 0";
        let (terminal, mut events) = Terminal::start(&sh(script), SIZE).unwrap();
        output(&mut events, "<left>").await;
        terminal.kill();
        let (_, status) = output(&mut events, "").await;
        assert!(status.unwrap().success(), "the command itself went well");
    }

    #[tokio::test]
    async fn dropping_it_ends_everything() {
        let script = "trap '' HUP TERM; echo ready; sleep 300; sleep 300";
        let (terminal, mut events) = Terminal::start(&sh(script), SIZE).unwrap();
        output(&mut events, "ready").await;
        drop(terminal);
        output(&mut events, "").await;
    }

    #[tokio::test]
    async fn a_missing_folder_or_program_starts_nothing() {
        let mut command = sh("true");
        command.cwd = PathBuf::from("/nonexistent/aitvaras-test");
        assert!(Terminal::start(&command, SIZE).is_err());
        let mut command = sh("true");
        command.program = PathBuf::from("/nonexistent/aitvaras-test");
        assert!(Terminal::start(&command, SIZE).is_err());
    }

    #[tokio::test]
    #[allow(unsafe_code)]
    async fn nothing_this_process_has_open_reaches_the_command() {
        use std::os::fd::AsRawFd;
        let open = std::fs::File::open("/dev/null").unwrap();
        // One that would be inherited, as a library might leave it.
        // SAFETY: `open` is an open file; this only clears a flag.
        assert_eq!(
            unsafe { libc::fcntl(open.as_raw_fd(), libc::F_SETFD, 0) },
            0
        );
        let script = format!(
            // Its own output is open: this way of looking finds open files.
            "[ -e /dev/fd/1 ] || echo blind; \
             if [ -e /dev/fd/{0} ]; then echo open; else echo closed; fi; env",
            open.as_raw_fd()
        );
        let (_terminal, mut events) = Terminal::start(&sh(&script), SIZE).unwrap();
        let (text, _) = output(&mut events, "").await;
        assert!(text.starts_with("closed"), "{text}");
        let names: Vec<&str> = text
            .lines()
            .skip(1)
            .filter_map(|line| line.split('=').next())
            .collect();
        // What the shell itself sets, and the one it was given.
        assert!(
            names
                .iter()
                .all(|name| ["PATH", "PWD", "SHLVL", "_", "OLDPWD"].contains(name)),
            "{names:?}"
        );
    }

    #[tokio::test]
    async fn debug_output_has_nothing_typed() {
        let (terminal, _events) = Terminal::start(&sh("cat"), SIZE).unwrap();
        terminal.write(b"example\r".to_vec());
        assert!(!format!("{terminal:?}").contains("example"));
    }
}
