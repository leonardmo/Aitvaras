import Darwin
import Foundation

/// Opens the app again after a crash (launch-and-notices.md, "When the app
/// itself ends"). A second, windowless process of the same program waits for
/// the app to end and looks at how it ended. It lives exactly as long as the
/// app does.
public enum CrashWatch {
    /// How a process ended.
    enum Ending: Equatable {
        case exited(Int32)
        case signal(Int32)
        /// macOS ended it because memory ran out.
        case outOfMemory

        /// Whether nobody meant it to end: not a normal exit, and not one of
        /// the signals that Force Quit, logging out, `kill` and a terminal
        /// send.
        var isCrash: Bool {
            switch self {
            case .exited(let code): code != 0
            case .signal(let signal): ![SIGKILL, SIGTERM, SIGINT, SIGHUP].contains(signal)
            case .outOfMemory: true
            }
        }
    }

    private static let watchArgument = "--watch"
    private static let openedArgument = "--opened-after-crash"
    /// A crash sooner than this after opening again isn't followed by another.
    static let loopLimit: Duration = .seconds(60)

    static func opensAgain(after ending: Ending, lived: Duration, wasOpenedAgain: Bool) -> Bool {
        ending.isCrash && !(wasOpenedAgain && lived < loopLimit)
    }

    /// What the watching process is told. The app that `openArguments` opened
    /// passes on that it was, which is what ends a loop of crashes.
    struct Job: Equatable {
        let app: pid_t
        let wasOpenedAgain: Bool

        /// `app`, which was started with the arguments `own`.
        init(app: pid_t, startedWith own: [String]) {
            self.app = app
            wasOpenedAgain = own.contains(openedArgument)
        }

        /// From a watching process's own arguments; `nil` in the app.
        init?(arguments: [String]) {
            guard arguments.count > 2, arguments[1] == watchArgument, let app = pid_t(arguments[2]) else { return nil }
            self.init(app: app, startedWith: arguments)
        }

        var arguments: [String] {
            [watchArgument, "\(app)"] + (wasOpenedAgain ? [openedArgument] : [])
        }
    }

    /// What `/usr/bin/open` gets, to open the app again.
    static func openArguments(_ app: URL, isolated: Bool) -> [String] {
        (isolated ? ["-n"] : []) + [app.path, "--args", openedArgument]
    }

    // MARK: In the app

    /// Starts the process that watches this one. `nil` outside an app bundle
    /// (tests), where there is nothing to open again, or when it can't start:
    /// the app works without it.
    static func start() -> Process? {
        guard Bundle.main.bundleURL.pathExtension == "app", let program = Bundle.main.executableURL else { return nil }
        let watcher = Process()
        watcher.executableURL = program
        watcher.arguments = Job(app: getpid(), startedWith: CommandLine.arguments).arguments
        watcher.standardInput = FileHandle.nullDevice
        watcher.standardOutput = FileHandle.nullDevice
        watcher.standardError = FileHandle.nullDevice
        do { try watcher.run() } catch { return nil }
        return watcher
    }

    // MARK: In the watching process

    /// Called first in `main`. In a process started by `start` it watches,
    /// and never returns.
    public static func runIfAsked() {
        guard let job = Job(arguments: CommandLine.arguments) else { return }
        let started = SuspendingClock.now
        // Only its own parent: a number may belong to another program by now.
        guard let ending = wait(for: job.app, while: { getppid() == job.app }), ending.isCrash else { exit(0) }
        if let directory = try? StateDirectory.resolve() { CrashRecord.write(in: directory) }
        if opensAgain(
            after: ending, lived: SuspendingClock.now - started,
            wasOpenedAgain: job.wasOpenedAgain) {
            open(Bundle.main.bundleURL)
        }
        exit(0)
    }

    /// Blocks until `pid` ends. `nil` when it had already ended, or isn't the
    /// right one, so nothing is known about how it ended.
    static func wait(for pid: pid_t, while isRight: () -> Bool = { true }) -> Ending? {
        let queue = kqueue()
        guard queue >= 0 else { return nil }
        defer { close(queue) }
        let flags = UInt32(NOTE_EXIT) | UInt32(NOTE_EXITSTATUS) | UInt32(NOTE_EXIT_DETAIL)
        var change = kevent(
            ident: UInt(pid), filter: Int16(EVFILT_PROC), flags: UInt16(EV_ADD | EV_ONESHOT),
            fflags: flags, data: 0, udata: nil)
        guard kevent(queue, &change, 1, nil, 0, nil) == 0, isRight() else { return nil }
        var event = kevent()
        var count: Int32
        repeat { count = kevent(queue, nil, 0, &event, 1, nil) } while count < 0 && errno == EINTR
        guard count == 1, event.flags & UInt16(EV_ERROR) == 0 else { return nil }
        if event.data & Int(NOTE_EXIT_MEMORY) != 0 { return .outOfMemory }
        // As in <sys/wait.h>: the signal in the low seven bits, else the code.
        let status = Int32(truncatingIfNeeded: event.data) & 0xffff
        return status & 0x7f == 0 ? .exited(status >> 8) : .signal(status & 0x7f)
    }

    /// Opens the app as Finder does. It inherits this process's environment,
    /// so an isolated profile stays one; there it may run next to another
    /// copy, which plain `open` would bring to the front instead.
    private static func open(_ app: URL) {
        let isolated = ProcessInfo.processInfo.environment["AITVARAS_STATE_DIR"]?.isEmpty == false
        // macOS may still count the crashed app as running for a moment, and
        // refuses then.
        for _ in 0..<5 {
            let opener = Process()
            opener.executableURL = URL(fileURLWithPath: "/usr/bin/open")
            opener.arguments = openArguments(app, isolated: isolated)
            guard (try? opener.run()) != nil else { return }
            opener.waitUntilExit()
            if opener.terminationStatus == 0 { return }
            sleep(1)
        }
    }
}

/// The note a crash leaves in the state directory for the next start. Empty:
/// nothing of the user's goes into it.
enum CrashRecord {
    static let message = "Aitvaras closed unexpectedly. Your chats and drafts are still here."

    private static func file(in directory: URL) -> URL {
        directory.appendingPathComponent("closed-unexpectedly")
    }

    static func write(in directory: URL) {
        try? Data().write(to: file(in: directory))
    }

    /// Whether there was one. It is gone afterwards, so it's said once.
    static func take(in directory: URL) -> Bool {
        (try? FileManager.default.removeItem(at: file(in: directory))) != nil
    }
}
