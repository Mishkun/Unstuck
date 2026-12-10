import AppKit

func check(_ value: Bool, _ message: String) {
    if !value { fatalError(message) }
}
func counts(_ text: String) -> Counts? { try? Counts.parse(Data(text.utf8)) }
check(counts(#"{"blockers":0,"others":0}"#)?.title == "", "zero is bare tray")
check(counts(#"{"blockers":3,"others":8}"#)?.title == "!3", "blockers take priority")
check(counts(#"{"blockers":0,"others":18}"#)?.title == "18", "other count only")
for bad in [#"{"blockers":-1,"others":0}"#, #"{"blockers":1.5,"others":0}"#,
            #"{"blockers":true,"others":0}"#, #"{"blockers":0}"#, "null", "{}\n{}"] {
    check(counts(bad) == nil, "invalid response rejected")
}
var state = CountState()
check(state.title == "?", "unknown startup")
state.update(Counts(blockers: 2, others: 3))
state.update(nil)
check(state.title == "?" && state.lastGood?.blockers == 2, "stale values are not live counts")
state.update(Counts(blockers: 0, others: 0))
check(state.title == "", "recovery clears unknown")
state.update(try WorkerCounts.parse(Data(#"{"status":"partial","counts":{"blockers":2,"others":5}}"#.utf8)))
check(state.title == "!2+" && state.description.contains("at least"), "partial totals are explicitly lower bounds")
state.update(try WorkerCounts.parse(Data(#"{"status":"partial","counts":{"blockers":0,"others":0}}"#.utf8)))
check(state.title == "?" && state.description.contains("partially"), "partial zero never means caught up")
check((try? WorkerCounts.parse(Data(#"{"status":"unavailable"}"#.utf8))) == nil, "unavailable has no count")

let svg = URL(fileURLWithPath: CommandLine.arguments[1])
let image = NSImage(contentsOf: svg)
check(image != nil, "AppKit loads approved SVG")
image!.size = NSSize(width: 18, height: 18)
image!.isTemplate = true
check(image!.size == NSSize(width: 18, height: 18) && image!.isTemplate, "18pt template")
let preview = NSImage(size: NSSize(width: 430, height: 50))
preview.lockFocus()
NSColor.white.setFill()
NSRect(x: 0, y: 0, width: 430, height: 50).fill()
for (i, title) in ["", "!3", "7", "!123", "?"].enumerated() {
    let x = CGFloat(i * 86 + 12)
    image!.draw(in: NSRect(x: x, y: 16, width: 18, height: 18))
    (title as NSString).draw(at: NSPoint(x: x + 23, y: 17),
        withAttributes: [.font: NSFont.monospacedDigitSystemFont(ofSize: 13, weight: .regular),
                         .foregroundColor: NSColor.black])
}
preview.unlockFocus()
let bitmap = NSBitmapImageRep(data: preview.tiffRepresentation!)!
try bitmap.representation(using: .png, properties: [:])!.write(to:
    svg.deletingLastPathComponent().appendingPathComponent("build/render-check.png"))
let start = Date()
check((try? run("/bin/sleep", ["5"], cwd: "/", timeout: 0.1)) == nil, "subprocess times out")
check(Date().timeIntervalSince(start) < 2, "bounded timeout")
let output = try run("/usr/bin/printf", ["ok"], cwd: "/")
check(String(data: output, encoding: .utf8) == "ok", "subprocess output")
print("Swift menu bar tests passed")

func workerCounts(_ text: String) -> Counts? { try? WorkerCounts.parse(Data(text.utf8)) }
check(workerCounts(#"{"status":"ok","counts":{"blockers":1,"others":2}}"#) == Counts(blockers: 1, others: 2), "worker counts protocol")
for bad in [#"{"status":"unavailable"}"#, #"{"status":"ok"}"#,
            #"{"status":"ok","counts":{"blockers":-1,"others":2}}"#,
            #"{"status":"unexpected","counts":{"blockers":1,"others":2}}"#] {
    check(workerCounts(bad) == nil, "unknown and malformed worker responses unavailable")
}
let reusableScript = """
import sys, json
i = 0
for line in sys.stdin:
    i += 1
    print(json.dumps({"status":"ok","counts":{"blockers":i,"others":0}}), flush=True)
"""
let persistent = CountsWorker("/usr/bin/python3", ["-u", "-c", reusableScript], cwd: "/")
check(try persistent.poll().blockers == 1, "first worker poll")
let firstPID = persistent.processID!
check(try persistent.poll().blockers == 2, "worker state reused")
check(persistent.processID == firstPID, "exactly one worker")
check(getpgid(firstPID) == firstPID, "worker owns isolated process group")
persistent.close()
check(persistent.processID == nil, "shutdown clears process")
var workerStatus: Int32 = 0
check(waitpid(firstPID, &workerStatus, WNOHANG) == -1 && errno == ECHILD, "child reaped")
check(try persistent.poll().blockers == 1, "explicit next poll restarts after close")
let crashedPID = persistent.processID!
kill(crashedPID, SIGKILL)
check((try? persistent.poll()) == nil && persistent.processID == nil, "crash invalidates without immediate retry")
check(try persistent.poll().blockers == 1, "next poll recovers after crash")
persistent.close()

let unavailable = CountsWorker("/usr/bin/python3", ["-u", "-c",
    "import sys; sys.stdin.readline(); print('{\"status\":\"unavailable\"}', flush=True)"], cwd: "/")
check((try? unavailable.poll()) == nil && unavailable.processID == nil, "unavailable worker invalidated")
let malformedWorker = CountsWorker("/usr/bin/python3", ["-u", "-c",
    "import sys; sys.stdin.readline(); print('x'*8192, flush=True)"], cwd: "/")
check((try? malformedWorker.poll()) == nil && malformedWorker.processID == nil, "oversized protocol invalidated")
let hungWorker = CountsWorker("/usr/bin/python3", ["-u", "-c",
    "import signal,time; signal.signal(signal.SIGTERM,signal.SIG_IGN); time.sleep(60)"], cwd: "/")
let workerTimeoutStart = Date()
check((try? hungWorker.poll(timeout: 0.1)) == nil && hungWorker.processID == nil, "hung worker invalidated")
check(Date().timeIntervalSince(workerTimeoutStart) < 2, "hung shutdown bounded")

// An unresponsive worker's child models SSH. Group cleanup must kill both.
let fixture = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
try FileManager.default.createDirectory(at: fixture, withIntermediateDirectories: true)
defer { try? FileManager.default.removeItem(at: fixture) }
let pidFile = fixture.appendingPathComponent("child.pid")
let groupScript = """
import subprocess, sys, signal, time
child = subprocess.Popen(['/bin/sleep', '60'])
open(sys.argv[1], 'w').write(str(child.pid))
signal.signal(signal.SIGTERM, signal.SIG_IGN)
sys.stdin.readline()
print('{"status":"ok","counts":{"blockers":0,"others":0}}', flush=True)
time.sleep(60)
"""
let groupWorker = CountsWorker("/usr/bin/python3", ["-u", "-c", groupScript, pidFile.path], cwd: "/")
_ = try groupWorker.poll()
let descendant = Int32(try String(contentsOf: pidFile, encoding: .utf8))!
let groupPID = groupWorker.processID!
check(getpgid(descendant) == groupPID, "SSH-like child belongs to owned process group")
groupWorker.close()
// A just-killed orphan may briefly be a zombie until launchd reaps it; it cannot run.
let descendantState = try? run("/bin/ps", ["-p", String(descendant), "-o", "stat="], cwd: "/")
check(descendantState == nil || String(decoding: descendantState!, as: UTF8.self).contains("Z"),
      "worker shutdown kills its descendants")
print("Swift persistent worker tests passed")

// Explicit opt-in; default test.sh only uses disposable local fixtures.
if let bun = ProcessInfo.processInfo.environment["ASYNC_INBOX_TEST_LIVE_BUN"] {
    let checkout = svg.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().path
    let live = CountsWorker(bun, [checkout + "/src/menubar/worker.ts"], cwd: checkout)
    var samePID: pid_t?
    for index in 0..<2 {
        let started = Date()
        _ = try live.poll()
        if let samePID { check(live.processID == samePID, "live worker process reused") }
        samePID = live.processID
        print("Live Swift worker poll \(index): \(Int(Date().timeIntervalSince(started) * 1000)) ms")
    }
    live.close()
    check(live.processID == nil, "live worker shutdown")
}
