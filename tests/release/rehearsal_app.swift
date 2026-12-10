import AppKit

final class Rehearsal: NSObject, NSApplicationDelegate {
    private var window: NSWindow?

    func applicationDidFinishLaunching(_ notification: Notification) {
        guard ProcessInfo.processInfo.environment["ASYNC_INBOX_BACKGROUND_LAUNCH"] == "visible" else {
            return
        }
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 360, height: 140),
            styleMask: [.titled],
            backing: .buffered,
            defer: false
        )
        self.window = window
        window.title = "Inbox Release Rehearsal"
        window.center()
        window.orderBack(nil)
    }
}

let app = NSApplication.shared
let rehearsal = Rehearsal()
app.setActivationPolicy(.accessory)
app.delegate = rehearsal
app.run()
