import AitvarasCore
import IOKit.pwr_mgt
import XCTest
@testable import AitvarasMacUI

/// The app isn't napped while this Mac is needed (#585), and looks for the
/// other devices after a sleep or a change of network (#569).
@MainActor
final class NeededTests: XCTestCase {
    private final class Log: @unchecked Sendable {
        private let lock = NSLock()
        private var entries: [String] = []
        func add(_ entry: String) { lock.withLock { entries.append(entry) } }
        var all: [String] { lock.withLock { entries } }
    }

    func testOneActivityWhileNeededAndNoneAfterwards() {
        let log = Log()
        let noNap = NoNap(begin: { log.add("begin"); return NSObject() }, end: { _ in log.add("end") })
        noNap.onWork(needed: false)
        XCTAssertEqual(log.all, [])
        noNap.onWork(needed: true)
        noNap.onWork(needed: true)
        XCTAssertTrue(noNap.isHeld)
        noNap.onWork(needed: false)
        noNap.onWork(needed: false)
        XCTAssertEqual(log.all, ["begin", "end"])
        // The session closes while a chat runs, and a late word changes nothing.
        noNap.onWork(needed: true)
        noNap.close()
        noNap.onWork(needed: true)
        XCTAssertFalse(noNap.isHeld)
        XCTAssertEqual(log.all, ["begin", "end", "begin", "end"])
    }

    func testAnActivityEndsWithItsOwner() {
        let log = Log()
        var noNap: NoNap? = NoNap(begin: { log.add("begin"); return NSObject() }, end: { _ in log.add("end") })
        noNap?.onWork(needed: true)
        noNap = nil
        XCTAssertEqual(log.all, ["begin", "end"])
    }

    func testTheRealActivityLetsTheMacSleep() {
        let before = sleepAssertions()
        let noNap = NoNap()
        noNap.onWork(needed: true)
        XCTAssertTrue(noNap.isHeld)
        XCTAssertEqual(sleepAssertions(), before)
        XCTAssertFalse(NoNap.options.contains(.idleSystemSleepDisabled))
        XCTAssertFalse(NoNap.options.contains(.idleDisplaySleepDisabled))
        noNap.close()
    }

    /// What this process does against an idle sleep of the Mac.
    private func sleepAssertions() -> Int {
        var byProcess: Unmanaged<CFDictionary>?
        guard IOPMCopyAssertionsByProcess(&byProcess) == kIOReturnSuccess,
              let all = byProcess?.takeRetainedValue() as? [NSNumber: [[String: Any]]]
        else { return 0 }
        return (all[NSNumber(value: getpid())] ?? []).filter {
            [kIOPMAssertionTypePreventUserIdleSystemSleep, kIOPMAssertionTypePreventSystemSleep]
                .contains($0[kIOPMAssertionTypeKey] as? String)
        }.count
    }

    /// Lets a test hold the wait before a look, and the look itself.
    private final class Gate: @unchecked Sendable {
        private let lock = NSLock()
        private var open: [CheckedContinuation<Void, Never>] = []
        private var tickets = 0
        func pass() async {
            await withCheckedContinuation { waiting in
                let now = lock.withLock { () -> Bool in
                    if tickets > 0 { tickets -= 1; return true }
                    open.append(waiting)
                    return false
                }
                if now { waiting.resume() }
            }
        }
        func letOne() {
            let next = lock.withLock { () -> CheckedContinuation<Void, Never>? in
                if open.isEmpty { tickets += 1; return nil }
                return open.removeFirst()
            }
            next?.resume()
        }
    }

    private func settle() async { for _ in 0..<50 { await Task.yield() } }

    private func until(_ what: String, _ done: () -> Bool) async {
        for _ in 0..<2_000 where !done() { try? await Task.sleep(for: .milliseconds(2)) }
        XCTAssertTrue(done(), what)
    }

    func testEventsThatComeTogetherMakeOneLook() async {
        let (gathering, looking) = (Gate(), Gate())
        var looks = 0
        let lookout = Lookout(wait: { await gathering.pass() }, look: {
            looks += 1
            await looking.pass()
        })
        // The state at the start is no news, and no network is nobody to find.
        lookout.networkChanged(usable: true)
        lookout.networkChanged(usable: false)
        gathering.letOne()
        await settle()
        XCTAssertEqual(looks, 0)

        lookout.woke()
        lookout.networkChanged(usable: false)
        lookout.networkChanged(usable: true)
        lookout.networkChanged(usable: true)
        await until("one look") { looks == 1 }
        // During the look: it may have missed this, so there is one more.
        lookout.networkChanged(usable: true)
        lookout.woke()
        looking.letOne()
        gathering.letOne()
        await until("one more") { looks == 2 }
        looking.letOne()
        await settle()
        XCTAssertEqual(looks, 2)

        // And it works again afterwards.
        lookout.woke()
        gathering.letOne()
        await until("the next wake-up") { looks == 3 }
        lookout.stop()
        looking.letOne()
    }

    func testAClosedSessionDoesNotLook() async {
        let gathering = Gate()
        var looks = 0
        let lookout = Lookout(wait: { await gathering.pass() }, look: { looks += 1 })
        lookout.woke()
        await settle()
        lookout.stop()
        gathering.letOne()
        await settle()
        XCTAssertEqual(looks, 0)
    }
}
