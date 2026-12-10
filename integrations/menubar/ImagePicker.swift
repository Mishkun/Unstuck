import AppKit

// Called only by the live Rune UI on the main thread. The modal AppKit loop
// keeps the native chooser responsive; no selected paths survive this call.
@_cdecl("async_inbox_pick_images")
public func asyncInboxPickImages() -> UnsafeMutablePointer<CChar>? {
    precondition(Thread.isMainThread)
    let panel = NSOpenPanel()
    panel.title = "Attach images to your private reply"
    panel.prompt = "Attach"
    panel.message = "PNG, JPEG or WebP · up to 4 images · 2 MiB total"
    panel.allowedFileTypes = ["png", "jpg", "jpeg", "webp"]
    panel.allowsOtherFileTypes = false
    panel.canChooseDirectories = false
    panel.canChooseFiles = true
    panel.allowsMultipleSelection = true
    guard panel.runModal() == .OK else { return nil }
    guard let data = try? JSONSerialization.data(withJSONObject: panel.urls.map { $0.path }),
          let json = String(data: data, encoding: .utf8) else { return nil }
    return strdup(json)
}

@_cdecl("async_inbox_free_image_paths")
public func asyncInboxFreeImagePaths(_ pointer: UnsafeMutablePointer<CChar>?) {
    free(pointer)
}
