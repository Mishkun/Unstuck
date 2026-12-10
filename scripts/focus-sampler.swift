import AppKit
import ApplicationServices

func emit(_ line: String) {
    FileHandle.standardOutput.write(Data((line + "\n").utf8))
}

func fail(_ reason: String) -> Never {
    emit("fail \(reason)")
    exit(1)
}

func element(_ owner: AXUIElement, _ attribute: String) -> AXUIElement? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(owner, attribute as CFString, &value) == .success,
          let value, CFGetTypeID(value) == AXUIElementGetTypeID() else { return nil }
    return (value as! AXUIElement)
}

func pid(of element: AXUIElement) -> pid_t {
    var pid: pid_t = 0
    return AXUIElementGetPid(element, &pid) == .success ? pid : 0
}

// A nonactivating key panel can change keyboard ownership without changing
// NSWorkspace's frontmost PID, so compare against the system-wide AX focus.
guard CommandLine.arguments.count == 2 else { fail("missing target PID file") }
guard AXIsProcessTrusted() else { fail("Accessibility permission unavailable (no prompt requested)") }
let workspace = NSWorkspace.shared
let system = AXUIElementCreateSystemWide()
AXUIElementSetMessagingTimeout(system, 0.15)
guard let originalPID = workspace.frontmostApplication?.processIdentifier,
      originalPID > 1 else { fail("frontmost PID unavailable") }
let originalApp = AXUIElementCreateApplication(originalPID)
let systemReportsApp = element(system, kAXFocusedApplicationAttribute) != nil
let systemReportsUI = element(system, kAXFocusedUIElementAttribute) != nil
AXUIElementSetMessagingTimeout(originalApp, 0.15)
guard let originalWindow = element(originalApp, kAXFocusedWindowAttribute),
      pid(of: originalWindow) == originalPID else { fail("no readable AX focused window") }

func focusChange(_ reason: String, _ newPID: pid_t?) -> Never {
    let identity = newPID.map(String.init) ?? "unavailable"
    fail("\(reason) (baseline PID \(originalPID), observed PID \(identity), fixture PID \(target.map(String.init) ?? "not tracked"))")
}

let activation = workspace.notificationCenter.addObserver(
    forName: NSWorkspace.didActivateApplicationNotification, object: nil, queue: .main
) { notification in
    guard let app = notification.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication,
          app.processIdentifier == originalPID else { focusChange("frontmost app activation changed", (notification.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication)?.processIdentifier) }
}
var observer: AXObserver?
let observed = AXObserverCreate(originalPID, { _, _, _, _ in
    fail("AX focused window changed")
}, &observer)
if observed == .success, let observer,
   AXObserverAddNotification(observer, originalApp, kAXFocusedWindowChangedNotification as CFString, nil) == .success {
    CFRunLoopAddSource(CFRunLoopGetCurrent(), AXObserverGetRunLoopSource(observer), .defaultMode)
}

let targetFile = URL(fileURLWithPath: CommandLine.arguments[1])
var target: pid_t?
var mode = "baseline"

func bounds(_ info: [String: Any]) -> CGRect? {
    guard let raw = info[kCGWindowBounds as String] as? NSDictionary else { return nil }
    return CGRect(dictionaryRepresentation: raw)
}

while true {
    if target == nil, let raw = try? String(contentsOf: targetFile, encoding: .utf8) {
        let fields = raw.split(separator: " ")
        guard fields.count == 2, let pid = pid_t(fields[0]), pid > 1, pid != originalPID,
              fields[1] == "covered" || fields[1] == "windowless" else { fail("invalid target") }
        target = pid
        mode = String(fields[1])
    }
    guard workspace.frontmostApplication?.processIdentifier == originalPID else { focusChange("frontmost PID changed", workspace.frontmostApplication?.processIdentifier) }
    if let focusedApp = element(system, kAXFocusedApplicationAttribute) {
        guard pid(of: focusedApp) == originalPID else { focusChange("AX focused application changed", pid(of: focusedApp)) }
    } else if systemReportsApp {
        fail("system-wide AX focused application became unavailable")
    }
    guard let window = element(originalApp, kAXFocusedWindowAttribute),
          CFEqual(window, originalWindow) else { fail("AX focused window changed or became unavailable") }
    if let focusedUI = element(system, kAXFocusedUIElementAttribute) {
        guard pid(of: focusedUI) == originalPID else { fail("AX keyboard recipient changed") }
    } else if systemReportsUI {
        fail("system-wide AX keyboard recipient became unavailable")
    }
    guard workspace.frontmostApplication?.processIdentifier == originalPID else { fail("inconsistent focus sample") }

    if let target {
        if NSRunningApplication(processIdentifier: target)?.isActive == true {
            fail("fixture became active")
        }
        let targetApp = AXUIElementCreateApplication(target)
        AXUIElementSetMessagingTimeout(targetApp, 0.1)
        if let keyWindow = element(targetApp, kAXFocusedWindowAttribute), pid(of: keyWindow) == target {
            fail("fixture reports an AX focused window")
        }
        guard let windows = CGWindowListCopyWindowInfo(
            [.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID
        ) as? [[String: Any]] else { fail("on-screen window metadata unavailable") }
        // The list is front-to-back. An offscreen or transparent fixture
        // need not appear. Any on-screen fixture window must lie entirely
        // below and within an opaque window of the existing foreground app.
        // Read only PID, alpha and geometry; never title, value or pixels.
        var covers: [CGRect] = []
        for info in windows {
            let owner = info[kCGWindowOwnerPID as String] as? Int
            let alpha = info[kCGWindowAlpha as String] as? Double
            if owner == Int(originalPID), alpha == 1, let rectangle = bounds(info) {
                covers.append(rectangle)
            }
            if owner == Int(target), alpha != 0 {
                if mode == "windowless" {
                    if (info[kCGWindowLayer as String] as? Int ?? 0) <= 0 {
                        fail("windowless fixture mapped an app window")
                    }
                    continue
                }
                guard let rectangle = bounds(info),
                      covers.contains(where: { $0.contains(rectangle) }) else {
                    fail("fixture window exposed on screen")
                }
            }
        }
    }
    emit("sample \(originalPID) \(mode) \(DispatchTime.now().uptimeNanoseconds)")
    RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.025))
}
