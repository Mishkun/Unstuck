import AppKit
import ApplicationServices
import Darwin

// Each command targets only the newly launched fixture PID. Coordinate events
// still go through WindowServer, including a real AppKit file dragging session.
func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data("\(message)\n".utf8))
    exit(1)
}

func emit(_ object: Any) {
    do { print(String(decoding: try JSONSerialization.data(withJSONObject: object), as: UTF8.self)) }
    catch { fail("Could not encode native probe result") }
}

func ax(_ element: AXUIElement, _ name: String) -> AnyObject? {
    var value: CFTypeRef?
    return AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success ? value : nil
}

func geometry(_ element: AXUIElement) -> CGRect? {
    guard let p = ax(element, kAXPositionAttribute), let s = ax(element, kAXSizeAttribute),
          CFGetTypeID(p) == AXValueGetTypeID(), CFGetTypeID(s) == AXValueGetTypeID() else { return nil }
    var origin = CGPoint.zero
    var size = CGSize.zero
    guard AXValueGetValue(p as! AXValue, .cgPoint, &origin),
          AXValueGetValue(s as! AXValue, .cgSize, &size) else { return nil }
    return CGRect(origin: origin, size: size)
}

func snapshot(_ root: AXUIElement) -> [[String: Any]] {
    var result: [[String: Any]] = []
    func visit(_ element: AXUIElement, depth: Int) {
        guard depth < 24, result.count < 1500 else { return }
        var node: [String: Any] = [:]
        for attribute in [kAXIdentifierAttribute, kAXRoleAttribute, kAXTitleAttribute,
                          kAXDescriptionAttribute, kAXValueAttribute, kAXEnabledAttribute] {
            if let value = ax(element, attribute) as? String { node[attribute] = value }
            if let value = ax(element, attribute) as? NSNumber { node[attribute] = value }
        }
        if let frame = geometry(element) {
            node["rect"] = [frame.minX, frame.minY, frame.width, frame.height]
        }
        if let range = ax(element, kAXSelectedTextRangeAttribute), CFGetTypeID(range) == AXValueGetTypeID() {
            var selection = CFRange()
            if AXValueGetValue(range as! AXValue, .cfRange, &selection) {
                node["selection"] = [selection.location, selection.length]
            }
        }
        result.append(node)
        if let children = ax(element, kAXChildrenAttribute) as? [AXUIElement] {
            for child in children { visit(child, depth: depth + 1) }
        }
    }
    // The application-level AX tree also includes macOS's global Recent Items
    // menu, even with an isolated home. Only walk windows owned by our PID.
    for window in ax(root, kAXWindowsAttribute) as? [AXUIElement] ?? [] {
        visit(window, depth: 0)
    }
    return result
}

func descendant(_ root: AXUIElement, id: String, depth: Int = 0) -> AXUIElement? {
    if ax(root, kAXIdentifierAttribute) as? String == id { return root }
    guard depth < 24, let children = ax(root, kAXChildrenAttribute) as? [AXUIElement] else { return nil }
    for child in children {
        if let match = descendant(child, id: id, depth: depth + 1) { return match }
    }
    return nil
}

func windows() -> [[String: Any]] {
    CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements],
                               kCGNullWindowID) as? [[String: Any]] ?? []
}

func bounds(_ window: [String: Any]) -> CGRect? {
    guard let values = window[kCGWindowBounds as String] as? NSDictionary else { return nil }
    return CGRect(dictionaryRepresentation: values as CFDictionary)
}

func owner(at point: CGPoint, including extra: pid_t = -1) -> pid_t? {
    for window in windows() {
        // WindowServer includes above-window compositor surfaces that span the
        // whole display and never receive clicks. Consider normal app windows
        // and the one explicitly owned by our synthetic floating source.
        guard let pid = window[kCGWindowOwnerPID as String] as? pid_t,
              window[kCGWindowLayer as String] as? Int == 0 || pid == extra,
              (window[kCGWindowAlpha as String] as? Double ?? 0) > 0,
              bounds(window)?.contains(point) == true else { continue }
        return pid
    }
    return nil
}

func mouse(_ kind: CGEventType, _ point: CGPoint) {
    guard let event = CGEvent(mouseEventSource: nil, mouseType: kind,
                              mouseCursorPosition: point, mouseButton: .left) else { fail("No mouse event") }
    event.setIntegerValueField(.mouseEventClickState, value: 1)
    event.post(tap: .cghidEventTap)
}

func key(_ code: CGKeyCode, flags: CGEventFlags = [], text: String? = nil, pid: pid_t) {
    let source = CGEventSource(stateID: .hidSystemState)
    for down in [true, false] {
        guard let event = CGEvent(keyboardEventSource: source, virtualKey: code, keyDown: down)
        else { fail("No keyboard event") }
        event.flags = flags
        if let text {
            let units = Array(text.utf16)
            units.withUnsafeBufferPointer {
                event.keyboardSetUnicodeString(stringLength: $0.count, unicodeString: $0.baseAddress)
            }
        }
        event.postToPid(pid)
        Thread.sleep(forTimeInterval: 0.035)
    }
}

final class FileDragView: NSView, NSDraggingSource {
    let file: URL
    var started = false
    init(file: URL, frame: CGRect) {
        self.file = file
        super.init(frame: frame)
        wantsLayer = true
        layer?.backgroundColor = NSColor.controlAccentColor.cgColor
    }
    required init?(coder: NSCoder) { nil }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    override func mouseDragged(with event: NSEvent) {
        guard !started else { return }
        started = true
        let item = NSDraggingItem(pasteboardWriter: file as NSURL)
        item.setDraggingFrame(bounds.insetBy(dx: 4, dy: 4), contents: NSWorkspace.shared.icon(forFile: file.path))
        beginDraggingSession(with: [item], event: event, source: self)
    }
    func draggingSession(_ session: NSDraggingSession, sourceOperationMaskFor context: NSDraggingContext) -> NSDragOperation {
        .copy
    }
    func draggingSession(_ session: NSDraggingSession, endedAt screenPoint: NSPoint, operation: NSDragOperation) {
        if operation != .copy { fail("Native dragging session did not finish as a copy") }
        exit(0)
    }
}

func drag(windowID: Int, pid: pid_t, target: CGPoint, file: URL, capture: String) -> Never {
    guard let rect = windows().first(where: {
        $0[kCGWindowNumber as String] as? Int == windowID && $0[kCGWindowOwnerPID as String] as? pid_t == pid
    }).flatMap(bounds), let screen = NSScreen.screens.first, rect.contains(target), owner(at: target) == pid
    else { fail("Drop point is outside the visible fixture window") }
    // Float a stand-alone synthetic file source inside a corner of the fixture
    // window. No Finder window, clipboard, or user file is touched.
    let app = NSApplication.shared
    app.setActivationPolicy(.accessory)
    let source = CGPoint(x: rect.minX + 30, y: rect.maxY - 38)
    guard owner(at: source) == pid else { fail("Drag source corner is occluded") }
    let box = CGRect(x: source.x - 12, y: screen.frame.maxY - source.y - 12, width: 24, height: 24)
    let panel = NSPanel(contentRect: box, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
    panel.level = .floating
    panel.hasShadow = false
    panel.contentView = FileDragView(file: file, frame: CGRect(origin: .zero, size: box.size))
    panel.orderFrontRegardless()
    DispatchQueue.global().asyncAfter(deadline: .now() + 0.35) {
        let sourcePID = ProcessInfo.processInfo.processIdentifier
        guard owner(at: source, including: sourcePID) == sourcePID else { fail("Synthetic drag source is not visible") }
        mouse(.mouseMoved, source)
        mouse(.leftMouseDown, source)
        Thread.sleep(forTimeInterval: 0.1)
        for step in 1...36 {
            let fraction = CGFloat(step) / 36
            mouse(.leftMouseDragged, CGPoint(x: source.x + (target.x - source.x) * fraction,
                                            y: source.y + (target.y - source.y) * fraction))
            Thread.sleep(forTimeInterval: 0.018)
        }
        Thread.sleep(forTimeInterval: 0.25)
        let probe = Process()
        probe.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
        probe.arguments = ["-x", "-o", "-a", "-l\(windowID)", capture]
        var saved = false
        do {
            try probe.run()
            probe.waitUntilExit()
            saved = probe.terminationStatus == 0
        } catch { /* release the mouse before reporting failure */ }
        mouse(.leftMouseUp, target)
        if !saved { fail("Could not capture the native drag") }
    }
    DispatchQueue.global().asyncAfter(deadline: .now() + 12) {
        mouse(.leftMouseUp, target)
        fail("No AppKit dragging-session completion")
    }
    app.run()
    fail("Drag source exited unexpectedly")
}

let args = Array(CommandLine.arguments.dropFirst())
guard let command = args.first else { fail("Expected a native probe command") }
// Native Quick Look and file dragging require a key window. Run these probes
// only in a dedicated macOS VM, never on a developer's physical desktop.
if ["vm-desktop", "activate", "press", "key", "text", "click", "move", "drag"].contains(command) {
    var virtual: Int32 = 0
    var length = MemoryLayout.size(ofValue: virtual)
    guard sysctlbyname("kern.hv_vmm_present", &virtual, &length, nil, 0) == 0,
          virtual == 1, ProcessInfo.processInfo.environment["INBOX_DEDICATED_TEST_VM"] == "1"
    else { fail("Native desktop input requires a dedicated macOS VM. Use covered checks on a shared Mac.") }
    if command == "vm-desktop" { exit(0) }
}
if command == "isolated-exec" {
    // Keep an app that defers Quit alive if the invoking terminal closes or
    // its runner cleans up its own process group. Exec keeps the tracked PID.
    guard args.count >= 2, args[1].hasPrefix("/"), setsid() != -1
    else { fail("Could not establish a private fixture process group") }
    let executable = args[1]
    var argv = Array(args.dropFirst()).map { strdup($0) } + [nil]
    argv.withUnsafeMutableBufferPointer { _ = execv(executable, $0.baseAddress!) }
    fail("Could not start fixture process")
}
if command == "fixture" {
    guard args.count == 3 else { fail("Expected a fixture path and variant") }
    let first = args[2] == "before"
    let rect = CGRect(x: 0, y: 0, width: 640, height: 380)
    let image = NSImage(size: rect.size, flipped: false) { _ in
        NSColor(srgbRed: 0.96, green: 0.96, blue: 0.94, alpha: 1).setFill()
        rect.fill()
        let title = first ? "Build 184  /  Before" : "Build 184  /  After"
        let label = first ? "Preview latency · 290 ms" : "Preview latency · 105 ms"
        (title as NSString).draw(at: CGPoint(x: 48, y: 302), withAttributes: [
            .font: NSFont.systemFont(ofSize: 28, weight: .semibold), .foregroundColor: NSColor.darkGray,
        ])
        (label as NSString).draw(at: CGPoint(x: 48, y: 58), withAttributes: [
            .font: NSFont.monospacedSystemFont(ofSize: 18, weight: .medium), .foregroundColor: NSColor.darkGray,
        ])
        for (index, height) in (first ? [74, 108, 132, 124, 166] : [70, 53, 61, 58, 60]).enumerated() {
            (first ? NSColor.systemOrange : NSColor.systemTeal).setFill()
            CGRect(x: 50 + index * 103, y: 106, width: 66, height: height).fill()
        }
        return true
    }
    guard let tiff = image.tiffRepresentation,
          let data = NSBitmapImageRep(data: tiff)?.representation(using: .png, properties: [:])
    else { fail("Could not encode synthetic PNG") }
    do { try data.write(to: URL(fileURLWithPath: args[1])) }
    catch { fail("Could not write synthetic PNG") }
    exit(0)
}
if command == "permissions" {
    let scale = NSScreen.screens.first?.backingScaleFactor ?? 0
    emit(["accessibility": AXIsProcessTrusted(), "post": CGPreflightPostEventAccess(),
          "screenCapture": CGPreflightScreenCaptureAccess(), "scale": scale])
    exit(0)
}
if command == "resident" {
    guard args.count == 3 else { fail("Expected the installed bundle ID and executable path") }
    let path = URL(fileURLWithPath: args[2]).resolvingSymlinksInPath().path
    let pids = NSWorkspace.shared.runningApplications.filter {
        $0.bundleIdentifier == args[1] || $0.executableURL?.resolvingSymlinksInPath().path == path
    }.map(\.processIdentifier)
    emit(pids)
    exit(0)
}
guard args.count >= 2, let pid = pid_t(args[1]), pid > 1 else { fail("Fixture PID is unavailable") }
let app = AXUIElementCreateApplication(pid)
switch command {
case "tree":
    AXUIElementSetMessagingTimeout(app, 0.7)
    emit(snapshot(app))
case "press":
    AXUIElementSetMessagingTimeout(app, 0.7)
    guard args.count == 3,
          let control = (ax(app, kAXWindowsAttribute) as? [AXUIElement])?
            .lazy.compactMap({ descendant($0, id: args[2]) }).first,
          AXUIElementPerformAction(control, kAXPressAction as CFString) == .success
    else { fail("Fixture control did not accept AX Press") }
case "range":
    AXUIElementSetMessagingTimeout(app, 0.7)
    guard args.count == 5, let start = Int(args[3]), let count = Int(args[4]),
          let field = (ax(app, kAXWindowsAttribute) as? [AXUIElement])?
            .lazy.compactMap({ descendant($0, id: args[2]) }).first
    else { fail("Missing field or UTF-16 range") }
    var range = CFRange(location: start, length: count)
    var value: CFTypeRef?
    guard let parameter = AXValueCreate(.cfRange, &range),
          AXUIElementCopyParameterizedAttributeValue(field, kAXBoundsForRangeParameterizedAttribute as CFString,
                                                    parameter, &value) == .success,
          let value, CFGetTypeID(value) == AXValueGetTypeID() else { fail("Field did not expose AXBoundsForRange") }
    var rect = CGRect.zero
    guard AXValueGetValue(value as! AXValue, .cgRect, &rect), rect.width > 0, rect.height > 0
    else { fail("AX text range did not have a visible rectangle") }
    emit([rect.minX, rect.minY, rect.width, rect.height])
case "windows":
    emit(windows().compactMap { window -> [String: Any]? in
        guard window[kCGWindowOwnerPID as String] as? pid_t == pid,
              let id = window[kCGWindowNumber as String] as? Int, let frame = bounds(window),
              frame.width >= 100, frame.height >= 90 else { return nil }
        return ["id": id, "name": window[kCGWindowName as String] ?? "",
                "rect": [frame.minX, frame.minY, frame.width, frame.height]]
    })
case "activate":
    guard let target = NSRunningApplication(processIdentifier: pid), target.activate()
    else { fail("Could not activate fixture app") }
case "focused-window":
    let window = ax(app, kAXFocusedWindowAttribute)
    emit(["title": window.flatMap { ax($0 as! AXUIElement, kAXTitleAttribute) as? String } ?? ""])
case "focused-element":
    let element = ax(app, kAXFocusedUIElementAttribute)
    emit(["id": element.flatMap { ax($0 as! AXUIElement, kAXIdentifierAttribute) as? String } ?? ""])
case "quit":
    guard args.count == 4, let target = NSRunningApplication(processIdentifier: pid),
          target.bundleIdentifier == args[2],
          target.executableURL?.resolvingSymlinksInPath().path ==
          URL(fileURLWithPath: args[3]).resolvingSymlinksInPath().path
    else { fail("Fixture PID no longer matches the installed app; no quit requested") }
    guard target.terminate() else { fail("macOS did not accept the normal quit request for the fixture PID") }
case "key", "text":
    guard args.count == 3, NSWorkspace.shared.frontmostApplication?.processIdentifier == pid
    else { fail("Fixture is not frontmost; no key event posted") }
    if command == "text" {
        for character in args[2] {
            key(0, text: String(character), pid: pid)
            Thread.sleep(forTimeInterval: 0.01)
        }
    } else {
        let keys: [String: (CGKeyCode, CGEventFlags)] = [
            "escape": (53, []), "undo": (6, .maskCommand), "send": (36, .maskCommand)
        ]
        guard let (code, flags) = keys[args[2]] else { fail("Unsupported fixture key") }
        key(code, flags: flags, pid: pid)
    }
case "click", "move", "drag":
    guard args.count >= 4, let x = Double(args[2]), let y = Double(args[3]),
          x.isFinite, y.isFinite else { fail("Missing event point") }
    let p = CGPoint(x: x, y: y)
    guard NSWorkspace.shared.frontmostApplication?.processIdentifier == pid,
          owner(at: p) == pid else { fail("Fixture is not frontmost or is occluded at the event point") }
    if command == "move" {
        mouse(.mouseMoved, p)
    } else if command == "click" {
        mouse(.mouseMoved, p)
        mouse(.leftMouseDown, p)
        mouse(.leftMouseUp, p)
    } else {
        guard args.count == 7, let id = Int(args[4]) else { fail("Missing drag fixture arguments") }
        drag(windowID: id, pid: pid, target: p, file: URL(fileURLWithPath: args[5]), capture: args[6])
    }
default:
    fail("Unknown native probe command")
}
