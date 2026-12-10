import AppKit
import Quartz

private final class AttachmentPreview: NSResponder, QLPreviewPanelDataSource, QLPreviewPanelDelegate {
    static let shared = AttachmentPreview()

    weak var owner: NSWindow?
    var urls: [URL] = []
    var index = 0
    var closed: Int?
    var keyMonitor: Any?
    var source = NSRect.zero

    func show(_ paths: [String], index: Int, source: NSRect) -> Bool {
        guard paths.indices.contains(index), let window = NSApp.keyWindow,
              let panel = QLPreviewPanel.shared() else { return false }
        closed = nil
        urls = paths.map(URL.init(fileURLWithPath:))
        self.index = index
        self.source = source
        if owner !== window {
            detach()
            owner = window
            nextResponder = window.nextResponder
            window.nextResponder = self
        }
        panel.updateController()
        panel.reloadData()
        panel.currentPreviewItemIndex = index
        panel.makeKeyAndOrderFront(nil)
        return true
    }

    override func acceptsPreviewPanelControl(_ panel: QLPreviewPanel!) -> Bool {
        !urls.isEmpty
    }

    override func beginPreviewPanelControl(_ panel: QLPreviewPanel!) {
        panel.dataSource = self
        panel.delegate = self
        keyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak panel] event in
            guard let panel, event.window === panel, event.modifierFlags.intersection(.deviceIndependentFlagsMask).isEmpty,
                  event.keyCode == 49 || event.keyCode == 53 else { return event }
            panel.close()
            return nil
        }
    }

    override func endPreviewPanelControl(_ panel: QLPreviewPanel!) {
        panel.dataSource = nil
        panel.delegate = nil
        if let keyMonitor { NSEvent.removeMonitor(keyMonitor) }
        keyMonitor = nil
    }

    func numberOfPreviewItems(in panel: QLPreviewPanel!) -> Int { urls.count }

    func previewPanel(_ panel: QLPreviewPanel!, previewItemAt index: Int) -> QLPreviewItem! {
        guard urls.indices.contains(index) else { return nil }
        return urls[index] as NSURL
    }

    func previewPanel(_ panel: QLPreviewPanel!, sourceFrameOnScreenFor item: QLPreviewItem!) -> NSRect {
        guard !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion,
              !source.isEmpty, let owner, let content = owner.contentView,
              item.previewItemURL == urls[index] else { return .zero }
        let local = NSRect(x: source.minX, y: content.isFlipped ? source.minY : content.bounds.height - source.maxY,
                           width: source.width, height: source.height)
        return owner.convertToScreen(content.convert(local, to: nil))
    }

    func windowWillClose(_ notification: Notification) {
        guard let panel = notification.object as? QLPreviewPanel else { return }
        closed = urls.indices.contains(panel.currentPreviewItemIndex) ? panel.currentPreviewItemIndex : index
        let window = owner
        // Leave the objects alive through Quick Look's close animation. The Rust
        // lease is released on the next preview or when the process exits.
        DispatchQueue.main.async { [weak self, weak window] in
            self?.detach()
            if NSApp.isActive, let window, window.isVisible {
                window.makeKey()
            }
        }
    }

    private func detach() {
        if let owner, owner.nextResponder === self {
            owner.nextResponder = nextResponder
        }
        owner = nil
        nextResponder = nil
    }
}

@_cdecl("async_inbox_preview_attachments")
public func asyncInboxPreviewAttachments(_ paths: UnsafePointer<CChar>, _ index: Int,
                                         _ x: Double, _ y: Double, _ width: Double, _ height: Double) -> Bool {
    precondition(Thread.isMainThread)
    guard let decoded = try? JSONDecoder().decode([String].self, from: Data(String(cString: paths).utf8)) else {
        return false
    }
    return AttachmentPreview.shared.show(decoded, index: index, source: NSRect(x: x, y: y, width: width, height: height))
}

@_cdecl("async_inbox_closed_attachment_preview")
public func asyncInboxClosedAttachmentPreview() -> Int {
    precondition(Thread.isMainThread)
    let result = AttachmentPreview.shared.closed
    AttachmentPreview.shared.closed = nil
    return result ?? -1
}
