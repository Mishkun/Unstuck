import AppKit
private var nativeOpens = 0
private func recordNativeOpen() { nativeOpens += 1 }

// Headless AppKit decode/raster test; never creates NSApplication or a status item.
@main
struct GlyphTests {
    static func raster(_ image: NSImage, scale: Int) -> NSBitmapImageRep {
        let pixels = 18 * scale
        let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: pixels,
            pixelsHigh: pixels, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
            isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        bitmap.size = NSSize(width: 18, height: 18)
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: bitmap)
        image.draw(in: NSRect(x: 0, y: 0, width: 18, height: 18),
                   from: .zero, operation: .copy, fraction: 1)
        NSGraphicsContext.restoreGraphicsState()
        return bitmap
    }

    static func alpha(_ bitmap: NSBitmapImageRep) -> [CGFloat] {
        (0..<bitmap.pixelsHigh).flatMap { y in
            (0..<bitmap.pixelsWide).map { x in bitmap.colorAt(x: x, y: y)!.alphaComponent }
        }
    }

    static func checkCountWorkerRoutes() throws {
        let files = FileManager.default
        let fixture = files.temporaryDirectory.resolvingSymlinksInPath()
            .appendingPathComponent("Inbox routes " + UUID().uuidString)
        defer { try? files.removeItem(at: fixture) }
        let checkout = fixture.appendingPathComponent("checkout")
        let workerDirectory = checkout.appendingPathComponent("src/menubar")
        try files.createDirectory(at: workerDirectory, withIntermediateDirectories: true)
        let worker = #"""
        import json, os, sys
        from pathlib import Path

        checkout = Path(__file__).parents[2]
        cwd = Path.cwd()
        assert "ASYNC_INBOX_NATIVE_ROUTE_FILE" not in os.environ
        scoped = ("INBOX_PROJECT_ROOT", "AH_PILOT_FILES", "AH_PILOT_SERVICE",
                  "ASYNC_INBOX_SERVICE_FILE", "ASYNC_INBOX_SOURCES_FILE")
        if cwd == checkout.resolve():
            assert all(key not in os.environ for key in scoped)
            blockers = 0
        else:
            profile = checkout.parent / cwd.name
            assert cwd == profile.resolve()
            assert os.environ["INBOX_PROJECT_ROOT"] == os.environ["AH_PILOT_FILES"] == str(profile)
            assert os.environ["AH_PILOT_SERVICE"] == str(profile / "writer.sock")
            service = Path(os.environ["ASYNC_INBOX_SERVICE_FILE"])
            sources = Path(os.environ["ASYNC_INBOX_SOURCES_FILE"])
            assert service == profile / "service.json" and sources == profile / "sources.json"
            assert json.loads(service.read_text())["auth"] == "fixture-" + cwd.name
            assert json.loads(sources.read_text())["remote"]["label"] == cwd.name
            blockers = {"layout-a": 1, "fixture-workspace": 2}[cwd.name]
        for line in sys.stdin:
            print(json.dumps({"status": "ok", "counts": {"blockers": blockers, "others": 0}}), flush=True)
        """#
        try worker.write(to: workerDirectory.appendingPathComponent("worker.ts"), atomically: true, encoding: .utf8)

        var env = [
            "ASYNC_INBOX_BUN": "/usr/bin/python3",
            "ASYNC_INBOX_CHECKOUT": checkout.path,
            "ASYNC_INBOX_INSTANCE_ID": "dev.opencode.async-inbox.native",
        ]
        func checkPoll(_ blockers: Int) throws {
            let component = InboxStatusItem()
            component.configure(env)
            precondition(!component.isolated && component.readinessError == nil)
            let worker = component.countsWorker!
            defer { worker.close() }
            let counts = try worker.poll(timeout: 3)
            precondition(counts == Counts(blockers: blockers, others: 0), "worker used the selected route")
        }

        for (name, blockers) in [("layout-a", 1), ("fixture-workspace", 2)] {
            let profile = fixture.appendingPathComponent(name)
            try files.createDirectory(at: profile, withIntermediateDirectories: true)
            let service = profile.appendingPathComponent("service.json")
            let sources = profile.appendingPathComponent("sources.json")
            try "{\"auth\":\"fixture-\(name)\"}".write(to: service, atomically: true, encoding: .utf8)
            try "{\"remote\":{\"label\":\"\(name)\"}}".write(to: sources, atomically: true, encoding: .utf8)
            // Simulate the environment after Rust has resolved the route. Swift must not read the pointer.
            env["ASYNC_INBOX_NATIVE_ROUTE_FILE"] = fixture.appendingPathComponent("route.json").path
            env["INBOX_PROJECT_ROOT"] = profile.path
            env["AH_PILOT_FILES"] = profile.path
            env["AH_PILOT_SERVICE"] = profile.appendingPathComponent("writer.sock").path
            env["ASYNC_INBOX_SERVICE_FILE"] = service.path
            env["ASYNC_INBOX_SOURCES_FILE"] = sources.path
            try checkPoll(blockers)
        }

        // A legacy production launch still ignores the scoped values.
        env.removeValue(forKey: "ASYNC_INBOX_NATIVE_ROUTE_FILE")
        try checkPoll(0)
        env["ASYNC_INBOX_NATIVE_ROUTE_FILE"] = fixture.appendingPathComponent("route.json").path
        env.removeValue(forKey: "ASYNC_INBOX_SOURCES_FILE")
        let incomplete = InboxStatusItem()
        incomplete.configure(env)
        precondition(incomplete.countsWorker == nil && incomplete.readinessError != nil,
                     "Incomplete native route cannot fall back to default discovery")
        print("Count worker routing: native A/B launches, legacy launch, and incomplete route passed")
    }

    static func main() throws {
        try checkCountWorkerRoutes()
        let originalName = ProcessInfo.processInfo.processName
        "Unstuck".withCString { asyncInboxSetProcessName($0) }
        precondition(ProcessInfo.processInfo.processName == "Unstuck")
        originalName.withCString { asyncInboxSetProcessName($0) }
        let component = InboxStatusItem()
        component.openNative = recordNativeOpen
        component.handleClick(secondary: false)
        precondition(nativeOpens == 1, "Primary click opens native inbox")
        component.terminating = true
        component.handleClick(secondary: false)
        precondition(nativeOpens == 1, "No callback after shutdown")
        let root = URL(fileURLWithPath: CommandLine.arguments[1])
        guard let glyphs = StatusGlyphs(
            idleURL: root.appendingPathComponent("inbox-tray.svg"),
            waitingURL: root.appendingPathComponent("inbox-tray-waiting.svg"))
        else { fatalError("Both SVG resources must decode in AppKit") }
        var state = CountState()
        precondition(state.description == "Unstuck unavailable. Open Unstuck.")
        precondition(glyphs.image(for: state, readinessError: false) === glyphs.unavailable)
        state.update(Counts(blockers: 2, others: 3))
        precondition(state.title == "!2")
        precondition(state.description == "Unstuck: 2 unread blockers, 3 other unread items. Open Unstuck.")
        precondition(glyphs.image(for: state, readinessError: false) === glyphs.waiting)
        precondition(glyphs.image(for: state, readinessError: true) === glyphs.unavailable)
        state.update(nil)
        precondition(state.title == "?")
        precondition(glyphs.image(for: state, readinessError: false) === glyphs.unavailable)
        state.update(Counts(blockers: 0, others: 7))
        precondition(state.title == "7")
        precondition(glyphs.image(for: state, readinessError: false) === glyphs.idle)
        state.update(Counts(blockers: 0, others: 0))
        precondition(state.title.isEmpty)
        precondition(glyphs.image(for: state, readinessError: false) === glyphs.idle)
        for image in [glyphs.idle, glyphs.waiting, glyphs.unavailable] {
            precondition(image.isTemplate && image.size == NSSize(width: 18, height: 18))
        }
        for scale in [1, 2] {
            let idle = alpha(raster(glyphs.idle, scale: scale))
            let waiting = alpha(raster(glyphs.waiting, scale: scale))
            let unavailable = alpha(raster(glyphs.unavailable, scale: scale))
            precondition(idle.max()! > 0.9 && idle.min()! == 0)
            precondition(waiting.max()! > 0.9 && waiting.min()! == 0)
            precondition(zip(idle, waiting).contains { abs($0 - $1) > 0.5 },
                         "Solid waiting dot must change the raster")
            for (normal, dimmed) in zip(idle, unavailable) {
                precondition(abs(dimmed - normal * 0.4) < 0.015,
                             "Unavailable must preserve the idle mask at 40% alpha")
            }
        }
        print("Status glyphs: SVG decode, 1x/2x raster, template alpha and count states passed")
    }
}
