import AppKit

struct Configuration {
    let bun: String
    let checkout: String
}

// Template alpha is applied to the glyph alone, leaving the numeric title and
// accessibility text at normal contrast. The SVGs use original geometric shapes.
struct StatusGlyphs {
    let idle: NSImage
    let waiting: NSImage
    let unavailable: NSImage

    init?(idleURL: URL, waitingURL: URL) {
        guard let idle = NSImage(contentsOf: idleURL),
              let waiting = NSImage(contentsOf: waitingURL) else { return nil }
        let size = NSSize(width: 18, height: 18)
        idle.size = size
        waiting.size = size
        let unavailable = NSImage(size: size, flipped: false) { rect in
            idle.draw(in: rect, from: .zero, operation: .sourceOver, fraction: 0.4)
            return true
        }
        idle.isTemplate = true
        waiting.isTemplate = true
        unavailable.isTemplate = true
        self.idle = idle
        self.waiting = waiting
        self.unavailable = unavailable
    }

    func image(for state: CountState, readinessError: Bool) -> NSImage {
        guard state.available, !readinessError else { return unavailable }
        return (state.lastGood?.blockers ?? 0) > 0 ? waiting : idle
    }
}

final class InboxStatusItem: NSObject {
    var item: NSStatusItem!
    var timer: Timer?
    var config: Configuration!
    var state = CountState()
    var polling = false
    let countsQueue = DispatchQueue(label: "async-inbox.counts")
    var countsWorker: CountsWorker?
    var terminating = false
    var openNative: (@convention(c) () -> Void)?
    var readinessError: String?
    var glyphs: StatusGlyphs?
    var isolated = false

    // Keep launch configuration separate from AppKit so the worker can be tested headlessly.
    func configure(_ env: [String: String]) {
        isolated = env["ASYNC_INBOX_INSTANCE_ID"].map { $0 != "dev.opencode.async-inbox.native" } ?? false
        if let bun = env["ASYNC_INBOX_BUN"], !bun.isEmpty,
           let checkout = env["ASYNC_INBOX_CHECKOUT"], !checkout.isEmpty {
            config = Configuration(bun: bun, checkout: checkout)
            let sourceKeys = ["ASYNC_INBOX_SERVICE_FILE", "ASYNC_INBOX_SOURCES_FILE"]
            let keys: [String]
            let cwd: String
            let missingConfiguration: String
            if env["ASYNC_INBOX_NATIVE_ROUTE_FILE"] != nil {
                // Rust has already validated the route and exported its resolved values.
                // A native launch must never fall back to the checkout or default Core discovery.
                missingConfiguration = "Missing resolved native route configuration."
                guard let root = env["INBOX_PROJECT_ROOT"], !root.isEmpty else {
                    readinessError = missingConfiguration
                    return
                }
                cwd = root
                keys = sourceKeys + ["INBOX_PROJECT_ROOT", "AH_PILOT_FILES", "AH_PILOT_SERVICE"]
            } else {
                missingConfiguration = "Missing the dev instance's private service or sources configuration."
                cwd = isolated ? (env["INBOX_PROJECT_ROOT"] ?? checkout) : checkout
                keys = isolated ? sourceKeys : []
            }
            let workerEnvironment = env.filter { keys.contains($0.key) && !$0.value.isEmpty }
            guard workerEnvironment.count == keys.count else {
                readinessError = missingConfiguration
                return
            }
            countsWorker = CountsWorker(bun, [checkout + "/src/menubar/worker.ts"],
                                        cwd: cwd, environment: workerEnvironment)
        } else {
            readinessError = "Missing ASYNC_INBOX_BUN or ASYNC_INBOX_CHECKOUT."
        }
    }

    func start(_ callback: @escaping @convention(c) () -> Void) {
        precondition(Thread.isMainThread)
        openNative = callback
        configure(ProcessInfo.processInfo.environment)
        item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        let bundled = Bundle.main.bundleURL.pathExtension == "app"
        func resource(_ name: String) -> URL? {
            Bundle.main.url(forResource: name, withExtension: "svg")
                ?? (!bundled ? config.map { URL(fileURLWithPath: $0.checkout + "/integrations/menubar/\(name).svg") } : nil)
        }
        if let idle = resource("inbox-tray"),
           let waiting = resource("inbox-tray-waiting"),
           let loaded = StatusGlyphs(idleURL: idle, waitingURL: waiting) {
            glyphs = loaded
        } else {
            readinessError = (readinessError.map { $0 + " " } ?? "") + "Missing inbox-tray.svg or inbox-tray-waiting.svg resource."
        }
        item.button?.imagePosition = .imageLeading
        item.button?.font = .monospacedDigitSystemFont(ofSize: 13, weight: .regular)
        item.button?.target = self
        item.button?.action = #selector(clicked)
        item.button?.sendAction(on: [.leftMouseUp, .rightMouseUp])
        render()
        poll()
        timer = Timer.scheduledTimer(withTimeInterval: 10, repeats: true) { [weak self] _ in self?.poll() }
        timer?.tolerance = 2
        NSWorkspace.shared.notificationCenter.addObserver(self, selector: #selector(woke),
            name: NSWorkspace.didWakeNotification, object: nil)
    }

    func render() {
        item.button?.image = glyphs?.image(for: state, readinessError: readinessError != nil)
        let title = readinessError == nil ? state.title : "?"
        let description = readinessError.map { "Unstuck unavailable. " + $0 } ?? state.description
        item.button?.title = title.isEmpty ? "" : " \(title)"
        let label = isolated ? (ProcessInfo.processInfo.environment["ASYNC_INBOX_APP_NAME"] ?? "Dev Inbox") + " · " + description : description
        item.button?.toolTip = label
        item.button?.setAccessibilityLabel(label)
        item.button?.setAccessibilityHelp(isolated ? "Press to open this dev Inbox." : "Press to open Unstuck. Right-click for options.")
    }

    @objc func woke() { poll() }
    func poll() {
        guard !polling, !terminating else { return }
        polling = true
        countsQueue.async {
            let counts = try? self.countsWorker?.poll()
            DispatchQueue.main.async {
                guard !self.terminating else { return }
                self.state.update(counts)
                self.render()
                self.polling = false
            }
        }
    }

    @objc func clicked() {
        handleClick(secondary: NSApp.currentEvent?.type == .rightMouseUp)
    }

    func handleClick(secondary: Bool) {
        guard !terminating else { return }
        if secondary {
            showMenu()
        } else { openNativeInbox() }
    }

    func showMenu() {
        guard !terminating else { return }
        let menu = NSMenu()
        if let error = readinessError {
            let entry = menu.addItem(withTitle: error, action: nil, keyEquivalent: "")
            entry.isEnabled = false
            menu.addItem(.separator())
        }
        let native = menu.addItem(withTitle: "Open Unstuck", action: #selector(openNativeInbox), keyEquivalent: "")
        native.target = self
        let refresh = menu.addItem(withTitle: "Refresh", action: #selector(woke), keyEquivalent: "")
        refresh.target = self
        menu.addItem(.separator())
        let quit = menu.addItem(withTitle: "Quit Unstuck", action: #selector(quitApp), keyEquivalent: "")
        quit.target = self
        show(menu)
    }
    func show(_ menu: NSMenu) {
        guard !terminating else { return }
        // Keep AppKit's native menu tracking, including arrow/Return/Esc keys.
        item.menu = menu
        defer { item.menu = nil }
        item.button?.performClick(nil)
    }
    @objc func quitApp() {
        guard !terminating else { return }
        NSApp.terminate(nil)
    }

    @objc func openNativeInbox() {
        guard !terminating else { return }
        // A status button can receive a click while macOS still hides its
        // application. Reveal the app as well as asking Rune to open its window.
        NSApp?.unhide(nil)
        NSApp?.activate(ignoringOtherApps: true)
        openNative?()
    }

    // Called only after Rune accepts Quit (or tears down the display on error).
    // Do not stop polling when Rune defers Quit to protect an in-flight reply.
    func stop() {
        precondition(Thread.isMainThread)
        guard !terminating else { return }
        terminating = true
        item.menu?.cancelTracking()
        timer?.invalidate()
        NSWorkspace.shared.notificationCenter.removeObserver(self)
        countsQueue.sync { self.countsWorker?.close() }
        NSStatusBar.system.removeStatusItem(item)
        openNative = nil
    }
}

private var statusItem: InboxStatusItem?

// Winit uses this name when constructing the standard About, Hide and Quit menu.
@_cdecl("async_inbox_set_process_name")
public func asyncInboxSetProcessName(_ name: UnsafePointer<CChar>) {
    ProcessInfo.processInfo.processName = String(cString: name)
}

@_cdecl("async_inbox_sidebar_width")
public func asyncInboxSidebarWidth() -> Float {
    UserDefaults.standard.float(forKey: "InboxSidebarWidth")
}

@_cdecl("async_inbox_set_sidebar_width")
public func asyncInboxSetSidebarWidth(_ width: Float) {
    if width > 0 {
        UserDefaults.standard.set(width, forKey: "InboxSidebarWidth")
    } else {
        UserDefaults.standard.removeObject(forKey: "InboxSidebarWidth")
    }
}

@_cdecl("async_inbox_status_show_menu")
public func asyncInboxStatusShowMenu() {
    // Always enqueue: Rune must finish dispatching the shortcut before AppKit
    // enters its nested menu tracking loop or calls back into Rune.
    DispatchQueue.main.async {
        // Never create a status item for scenes/headless runs or after stop.
        statusItem?.showMenu()
    }
}

@_cdecl("async_inbox_status_start")
public func asyncInboxStatusStart(_ open: @escaping @convention(c) () -> Void) {
    precondition(Thread.isMainThread)
    guard statusItem == nil else { return }
    let component = InboxStatusItem()
    statusItem = component
    component.start(open)
}

@_cdecl("async_inbox_app_is_active")
public func asyncInboxAppIsActive() -> Bool {
    NSApp?.isActive ?? false
}

// Keep AppKit's dynamic window class intact. Override ordering only for the
// one background restore; all other receivers use the original implementation.
@_cdecl("async_inbox_prepare_background_restore")
public func asyncInboxPrepareBackgroundRestore(_ pointer: UnsafeMutableRawPointer) -> Bool {
    precondition(Thread.isMainThread)
    let view = Unmanaged<NSView>.fromOpaque(pointer).takeUnretainedValue()
    guard let window = view.window, !window.isVisible, !window.isKeyWindow,
          let cls = object_getClass(window) else { return false }
    let selector = #selector(NSWindow.orderFrontRegardless)
    guard let method = class_getInstanceMethod(cls, selector) else { return false }
    let original = method_getImplementation(method)
    typealias Order = @convention(c) (NSWindow, Selector) -> Void
    var pending = true
    let route: @convention(block) (NSWindow) -> Void = { [weak window] receiver in
        if receiver === window && pending {
            pending = false
            receiver.orderBack(nil)
        } else {
            unsafeBitCast(original, to: Order.self)(receiver, selector)
        }
    }
    class_replaceMethod(cls, selector, imp_implementationWithBlock(route), method_getTypeEncoding(method))
    return true
}

@_cdecl("async_inbox_prepare_covered_window")
public func asyncInboxPrepareCoveredWindow(_ pointer: UnsafeMutableRawPointer) -> Bool {
    precondition(Thread.isMainThread)
    let view = Unmanaged<NSView>.fromOpaque(pointer).takeUnretainedValue()
    guard let window = view.window, !window.isVisible, !window.isKeyWindow else { return false }
    // This fixture never needs OS keyboard input, even during startup.
    guard NSApp.setActivationPolicy(.prohibited), NSApp.activationPolicy() == .prohibited else { return false }
    guard let cls = object_getClass(window) else { return false }
    // The isolated inspector process owns only the synthetic test window.
    let neverKey: @convention(block) (NSWindow) -> Bool = { _ in false }
    let renderAsVisible: @convention(block) (NSWindow) -> UInt = { _ in
        NSWindow.OcclusionState.visible.rawValue
    }
    for (selector, implementation) in [
        (#selector(getter: NSWindow.canBecomeKey), imp_implementationWithBlock(neverKey)),
        (#selector(getter: NSWindow.canBecomeMain), imp_implementationWithBlock(neverKey)),
        (#selector(getter: NSWindow.occlusionState), imp_implementationWithBlock(renderAsVisible)),
    ] {
        guard let method = class_getInstanceMethod(cls, selector) else { return false }
        class_replaceMethod(cls, selector, implementation, method_getTypeEncoding(method))
    }
    window.alphaValue = 0
    window.ignoresMouseEvents = true
    window.hasShadow = false
    window.isExcludedFromWindowsMenu = true
    window.collectionBehavior.insert(.ignoresCycle)
    return asyncInboxPrepareBackgroundRestore(pointer)
}

@_cdecl("async_inbox_status_stop")
public func asyncInboxStatusStop() {
    precondition(Thread.isMainThread)
    statusItem?.stop()
    statusItem = nil
}
