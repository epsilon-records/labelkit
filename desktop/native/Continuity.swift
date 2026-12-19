import Foundation
#if canImport(CoreGraphics)
import CoreGraphics
#endif

// A bookmark contains no field text. Rust issues a fresh ID on every form
// selection, including reselection of the same action for another record.
struct Continuity {
    struct Bookmark {
        let key: String
        let range: NSRange?
        let offset: CGPoint

        func selection(length: Int) -> NSRange? {
            guard let range, range.location <= length,
                  range.length <= length - range.location else { return nil }
            return range
        }
    }

    private(set) var form = ""
    var dirty = false
    var bookmark: Bookmark?
    var submitting = false

    mutating func update(form next: String, busy: Bool, failed: Bool) {
        if next.isEmpty || next != form {
            self = Continuity()
            form = next
        } else if submitting && !busy {
            if !failed { dirty = false }
            submitting = false
        }
    }

    // Rust serialises the absence of an explicit focus request as an empty
    // string. It must not override a saved selection or default field.
    static func focusRequest(_ key: String?) -> String? {
        guard let key, !key.isEmpty else { return nil }
        return key
    }

    static func leavesForm(_ key: String) -> Bool {
        key.hasPrefix("nav-") || key.hasPrefix("choose-") || key == "no-advance"
            || key.hasPrefix("select-4-")
    }
}
