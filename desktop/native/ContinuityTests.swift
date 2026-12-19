import Foundation
#if canImport(CoreGraphics)
import CoreGraphics
#endif

@main
struct ContinuityTests {
    static func main() {
        precondition(Continuity.focusRequest("") == nil)
        precondition(Continuity.focusRequest(nil) == nil)
        precondition(Continuity.focusRequest("Create-2") == "Create-2")
        var state = Continuity()
        state.update(form: "one", busy: false, failed: false)
        state.dirty = true
        state.bookmark = .init(key: "Edit-1", range: NSRange(location: 3, length: 1), offset: .zero)
        state.submitting = true
        state.update(form: "one", busy: true, failed: false)
        state.update(form: "one", busy: false, failed: true)
        precondition(state.dirty && state.bookmark?.key == "Edit-1")
        precondition(state.bookmark?.selection(length: 4)?.location == 3)
        precondition(state.bookmark?.selection(length: 2) == nil)
        state.submitting = true
        state.update(form: "one", busy: false, failed: false)
        precondition(!state.dirty)
        state.dirty = true
        state.update(form: "two", busy: false, failed: true)
        precondition(!state.dirty && state.bookmark == nil)
        precondition(Continuity.leavesForm("nav-Search"))
        precondition(Continuity.leavesForm("choose-Entry-id"))
        precondition(!Continuity.leavesForm("run-Edit"))
        precondition(!Continuity.leavesForm("consent"))
    }
}
