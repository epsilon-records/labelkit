// Confirm a visible, normal window belongs to the launched process. No screen pixels or
// accessibility permissions are needed. A successful build alone cannot exercise the window server.
import CoreGraphics
import Foundation

guard let pid = Int(CommandLine.arguments[1]) else { exit(2) }
let logPath = CommandLine.arguments.count > 2 ? CommandLine.arguments[2] : "launch.log"
let expected = CommandLine.arguments.count > 3 ? CommandLine.arguments[3] : "LabelKit native catalogue ready"
for _ in 0..<90 {
    let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements],
                                              kCGNullWindowID) as? [[String: Any]] ?? []
    let visible = windows.contains { window in
        window[kCGWindowOwnerPID as String] as? Int == pid &&
        window[kCGWindowLayer as String] as? Int == 0
    }
    let log = try String(contentsOfFile: logPath, encoding: .utf8)
    if visible && log.contains(expected) {
        exit(0)
    }
    Thread.sleep(forTimeInterval: 1)
}
print("No visible LabelKit window with a ready catalogue")
exit(1)
