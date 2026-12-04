import AppKit
import CoreGraphics
import Darwin
import Foundation
import Metal

let mode = CommandLine.arguments[1]
let bundle = URL(fileURLWithPath: CommandLine.arguments[2])
let keys = [
    "HOME", "CFFIXED_USER_HOME", "USER", "LOGNAME", "PATH", "SHELL", "TMPDIR", "LANG",
    "XDG_CONFIG_HOME", "XDG_DATA_HOME", "TERMY_INSTANCE_HOME", "TERMY_LAUNCH_PROBE_FILE",
    "TERMY_STARTUP_TRACE_FILE", "TERMY_CRASH_LOG_PATH", "RUST_LOG",
]
let environment = ProcessInfo.processInfo.environment.filter { keys.contains($0.key) }

func outputFile(_ envKey: String) {
    if let path = environment[envKey], let contents = try? String(contentsOfFile: path, encoding: .utf8) {
        print(contents)
    } else {
        print("\(envKey): no file produced")
    }
}

func windows(_ pid: pid_t, onScreen: Bool) -> [[String: Any]] {
    let options: CGWindowListOption = onScreen
        ? [.optionOnScreenOnly, .excludeDesktopElements] : [.excludeDesktopElements]
    let records = CGWindowListCopyWindowInfo(options, kCGNullWindowID) as? [[String: Any]] ?? []
    return records.filter { ($0[kCGWindowOwnerPID as String] as? Int) == Int(pid) }
}

func usable(_ window: [String: Any]) -> Bool {
    guard (window[kCGWindowLayer as String] as? Int) == 0,
          let bounds = window[kCGWindowBounds as String] as? [String: Any],
          let width = bounds["Width"] as? CGFloat,
          let height = bounds["Height"] as? CGFloat else { return false }
    return width >= 100 && height >= 100
}

@MainActor func observe(_ pid: pid_t) async -> Bool {
    for attempt in 0..<60 {
        if let window = windows(pid, onScreen: true).first(where: usable) {
            print("Visible window \(window[kCGWindowNumber as String] ?? "unknown"): \(window[kCGWindowBounds as String] ?? "unknown")")
            try? await Task.sleep(nanoseconds: 500_000_000)
            return true
        }
        if kill(pid, 0) != 0 && errno == ESRCH { break }
        if attempt == 0 || attempt == 20 || attempt == 40 {
            let app = NSRunningApplication(processIdentifier: pid)
            print("pid=\(pid) active=\(app?.isActive == true) hidden=\(app?.isHidden == true) finished=\(app?.isFinishedLaunching == true)")
        }
        try? await Task.sleep(nanoseconds: 500_000_000)
    }
    for window in windows(pid, onScreen: false) {
        print("Window: layer=\(window[kCGWindowLayer as String] ?? "?") bounds=\(window[kCGWindowBounds as String] ?? "?")")
    }
    return false
}

@MainActor func sample(_ pid: pid_t) async {
    guard kill(pid, 0) == 0, let trace = environment["TERMY_STARTUP_TRACE_FILE"] else { return }
    let path = trace + ".sample"
    let sampler = Process()
    sampler.executableURL = URL(fileURLWithPath: "/usr/bin/sample")
    sampler.arguments = [String(pid), "3", "10", "-file", path]
    do {
        try sampler.run()
    } catch {
        print("Cannot sample app: \(error)")
        return
    }
    for _ in 0..<80 where sampler.isRunning { try? await Task.sleep(nanoseconds: 100_000_000) }
    if sampler.isRunning {
        sampler.terminate()
        print("sample exceeded the 8-second collection budget")
        return
    }
    guard sampler.terminationStatus == 0,
          let report = try? String(contentsOfFile: path, encoding: .utf8) else {
        print("sample did not produce a report (exit \(sampler.terminationStatus))")
        return
    }
    print("=== Main-thread sample ===")
    let callGraph = report.components(separatedBy: "Call graph:").dropFirst().first ?? ""
    var mainThread = false
    var count = 0
    for line in callGraph.split(separator: "\n") {
        if line.contains("Thread_") && !line.contains("+") {
            if mainThread { break }
            mainThread = line.contains("com.apple.main-thread")
        }
        if mainThread { print(line); count += 1 }
        if count == 120 { break }
    }
    if count == 0 { print(callGraph.split(separator: "\n").prefix(45).joined(separator: "\n")) }
}

@MainActor func run() async throws -> Bool {
    print("Metal: \(MTLCreateSystemDefaultDevice()?.name ?? "NONE"); CG session: \(CGSessionCopyCurrentDictionary() != nil); active display: \(CGDisplayIsActive(CGMainDisplayID()) != 0)")
    if mode == "stock" {
        let app = NSApplication.shared
        app.setActivationPolicy(.regular)
        app.finishLaunching()
        let window = NSWindow(contentRect: NSRect(x: 120, y: 120, width: 420, height: 280),
            styleMask: [.titled, .closable], backing: .buffered, defer: false)
        window.title = "AppKit window control"
        window.makeKeyAndOrderFront(nil)
        app.activate()
        let visible = await observe(getpid())
        window.orderOut(nil)
        return visible
    }

    if mode == "direct" {
        let process = Process()
        process.executableURL = bundle.appendingPathComponent("Contents/MacOS/termy")
        process.environment = environment
        try process.run()
        defer { if process.isRunning { process.terminate() } }
        let visible = await observe(process.processIdentifier)
        print("Direct process alive: \(process.isRunning)")
        if !process.isRunning { print("Direct exit status: \(process.terminationStatus)") }
        return visible
    }

    let config = NSWorkspace.OpenConfiguration()
    config.environment = environment
    config.activates = true
    config.createsNewApplicationInstance = true
    config.allowsRunningApplicationSubstitution = false
    let app = try await NSWorkspace.shared.openApplication(at: bundle, configuration: config)
    guard app.bundleURL?.resolvingSymlinksInPath().path == bundle.resolvingSymlinksInPath().path else {
        print("LaunchServices did not launch the supplied app")
        return false
    }
    let visible = await observe(app.processIdentifier)
    print("LaunchServices process alive: \(!app.isTerminated); active: \(app.isActive); hidden: \(app.isHidden)")
    if !visible { await sample(app.processIdentifier) }
    app.terminate()
    for _ in 0..<10 where !app.isTerminated { try? await Task.sleep(nanoseconds: 100_000_000) }
    if !app.isTerminated { app.forceTerminate() }
    return visible
}

do {
    let visible = try await run()
    if mode != "stock" {
        outputFile("TERMY_STARTUP_TRACE_FILE")
        outputFile("TERMY_LAUNCH_PROBE_FILE")
        if !visible { outputFile("TERMY_CRASH_LOG_PATH") }
    }
    exit(visible ? 0 : 1)
} catch {
    print("App launch error: \(error)")
    exit(1)
}
