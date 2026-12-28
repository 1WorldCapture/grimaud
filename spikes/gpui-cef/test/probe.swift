// 量内存、CPU 和“窗口什么时候出现”。编译：swiftc -O probe.swift -o probe
// probe launch <App.app> [参数…]   打开应用，等它的窗口出现，输出进程号和用时
// probe usage <pid>…               一组进程的内存（系统“活动监视器”同一口径）和累计 CPU 时间
// probe each <pid>…              同上，但每个进程分开列
// probe sandbox <pid>…             每个进程的程序名和是否在沙盒里
import AppKit
import Darwin

@_silgen_name("sandbox_check")
func sandboxCheck(_ pid: pid_t, _ operation: UnsafePointer<CChar>?, _ type: Int32) -> Int32

func path(of pid: pid_t) -> String {
    var buffer = [CChar](repeating: 0, count: 4096)
    return proc_pidpath(pid, &buffer, UInt32(buffer.count)) > 0 ? String(cString: buffer) : ""
}

func windowOwners() -> Set<pid_t> {
    let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
    return Set(list.compactMap { window in
        guard window[kCGWindowLayer as String] as? Int == 0,
              (window[kCGWindowAlpha as String] as? Double ?? 0) > 0,
              let bounds = window[kCGWindowBounds as String] as? [String: Double], (bounds["Height"] ?? 0) > 300
        else { return nil }
        return window[kCGWindowOwnerPID as String] as? pid_t
    })
}

func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(1)
}

let arguments = Array(CommandLine.arguments.dropFirst())
switch arguments.first {
case "launch":
    let bundle = URL(fileURLWithPath: arguments[1]).resolvingSymlinksInPath().path
    let before = Set(NSWorkspace.shared.runningApplications.map(\.processIdentifier)).union(windowOwners())
    let open = Process()
    open.executableURL = URL(fileURLWithPath: "/usr/bin/open")
    open.arguments = Array(arguments.dropFirst(2))
    let start = Date()
    try open.run()
    while Date().timeIntervalSince(start) < 30 {
        for pid in windowOwners().subtracting(before) where path(of: pid).hasPrefix(bundle + "/") {
            let shown = Date()
            print("{\"pid\":\(pid),\"startedAt\":\(start.timeIntervalSince1970 * 1000),\"windowMs\":\(shown.timeIntervalSince(start) * 1000)}")
            exit(0)
        }
        usleep(3000)
    }
    fail("30 秒内没有出现窗口")
case "usage":
    var timebase = mach_timebase_info_data_t()
    mach_timebase_info(&timebase)
    var memory: UInt64 = 0, cpu: UInt64 = 0
    for pid in arguments.dropFirst().compactMap({ pid_t($0) }) {
        var info = rusage_info_v4()
        let result = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) { proc_pid_rusage(pid, RUSAGE_INFO_V4, $0) }
        }
        guard result == 0 else { fail("读不到进程 \(pid)") }
        memory += info.ri_phys_footprint
        cpu += info.ri_user_time + info.ri_system_time
    }
    print("{\"memoryMB\":\(Double(memory) / 1_048_576),\"cpuMs\":\(Double(cpu) * Double(timebase.numer) / Double(timebase.denom) / 1e6)}")
case "each":
    var timebase = mach_timebase_info_data_t()
    mach_timebase_info(&timebase)
    let rows = arguments.dropFirst().compactMap { pid_t($0) }.compactMap { pid -> String? in
        var info = rusage_info_v4()
        let result = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) { proc_pid_rusage(pid, RUSAGE_INFO_V4, $0) }
        }
        guard result == 0 else { return nil }
        let cpu = Double(info.ri_user_time + info.ri_system_time) * Double(timebase.numer) / Double(timebase.denom) / 1e6
        let name = (path(of: pid) as NSString).lastPathComponent
        return "{\"pid\":\(pid),\"name\":\"\(name)\",\"memoryMB\":\(Double(info.ri_phys_footprint) / 1_048_576),\"cpuMs\":\(cpu)}"
    }
    print("[\(rows.joined(separator: ","))]")
case "sandbox":
    let rows = arguments.dropFirst().compactMap { pid_t($0) }.map { pid in
        "{\"name\":\"\((path(of: pid) as NSString).lastPathComponent)\",\"sandboxed\":\(sandboxCheck(pid, nil, 0) == 1)}"
    }
    print("[\(rows.joined(separator: ","))]")
default:
    fail("用法见文件开头")
}
