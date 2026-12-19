import AppKit

typealias Object = [String: Any]
final class Column: NSStackView {
    override var isFlipped: Bool { true }
    override init(frame: NSRect) {
        super.init(frame: frame)
        orientation = .vertical
        alignment = .leading
        spacing = 10
        edgeInsets = NSEdgeInsets(top: 18, left: 18, bottom: 18, right: 18)
    }
    required init?(coder: NSCoder) { fatalError() }

    func append(_ control: NSView) {
        addArrangedSubview(control)
        control.widthAnchor.constraint(equalTo: widthAnchor, constant: -36).isActive = true
    }

    func scroll() -> NSScrollView {
        let scroll = NSScrollView()
        scroll.hasVerticalScroller = true
        scroll.drawsBackground = false
        scroll.documentView = self
        translatesAutoresizingMaskIntoConstraints = false
        let clip = scroll.contentView
        NSLayoutConstraint.activate([widthAnchor.constraint(equalTo: clip.widthAnchor),
                                     leadingAnchor.constraint(equalTo: clip.leadingAnchor),
                                     topAnchor.constraint(equalTo: clip.topAnchor)])
        return scroll
    }
}

final class DropLayout: NSStackView {
    var dropped: ([String]) -> Void = { _ in }
    override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation { .copy }
    override func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
        guard let urls = sender.draggingPasteboard.readObjects(forClasses: [NSURL.self],
            options: [.urlReadingFileURLsOnly: true]) as? [URL], !urls.isEmpty else { return false }
        dropped(urls.map { $0.path })
        return true
    }
}

final class Desktop: NSObject, NSApplicationDelegate, NSWindowDelegate, NSTextFieldDelegate, NSTextViewDelegate {
    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1120, height: 780),
        styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: false)
    let nav = Column(frame: .zero), pane = Column(frame: .zero)
    var sidebar: NSScrollView!
    var detail: NSScrollView!
    var revision = 0
    var fields = [String: NSView]()
    var widgets = [String: NSView]()
    var controls = [Object]()
    var action = ""
    var picking = false

    var continuity = Continuity()
    var menuCommands = [NSMenuItem]()
    var lastAnnouncement = ""

    func rememberFocus() {
        let responder = window.firstResponder
        let key = widgets.first { _, view in
            if view === responder { return true }
            guard let editor = (view as? NSTextField)?.currentEditor() else { return false }
            return editor === responder
        }?.key
        let secure = key.flatMap { widgets[$0] } is NSSecureTextField
        let range = secure ? nil : (responder as? NSTextView)?.selectedRange()
        continuity.bookmark = .init(key: key ?? "", range: range, offset: detail.contentView.bounds.origin)
    }

    func restoreFocus(_ requested: String?) {
        let saved = continuity.bookmark
        detail.contentView.scroll(to: saved?.offset ?? .zero)
        guard let key = requested ?? saved?.key, let view = widgets[key] else { return }
        if window.makeFirstResponder(view), requested == nil, !(view is NSSecureTextField),
           let editor = window.firstResponder as? NSTextView,
           let selection = saved?.selection(length: editor.string.utf16.count) {
            editor.setSelectedRange(selection)
            editor.scrollRangeToVisible(selection)
        }
        view.scrollToVisible(view.bounds)
    }

    func allowDiscard() -> Bool {
        guard continuity.dirty else { return true }
        rememberFocus()
        let previous = picking
        picking = true
        defer { picking = previous }
        let alert = NSAlert()
        alert.messageText = "Discard your changes?"
        alert.informativeText = "The changes in this form haven’t been saved."
        alert.addButton(withTitle: "Keep Editing")
        alert.addButton(withTitle: "Discard Changes")
        #if REHEARSAL
        // Do not wait on a real modal in the unattended window-server run.
        // Exercise the same cancel branch with the safe default response.
        let response: NSApplication.ModalResponse = testingFocus ? .alertFirstButtonReturn : alert.runModal()
        #else
        let response = alert.runModal()
        #endif
        guard response == .alertSecondButtonReturn else {
            restoreFocus(nil)
            return false
        }
        // Only a new form or a confirmed save may clear the dirty flag.
        return true
    }

    func controlTextDidChange(_ notification: Notification) {
        if action != "Search" { continuity.dirty = true }
    }
    func textDidChange(_ notification: Notification) { continuity.dirty = true }
    func windowShouldClose(_ sender: NSWindow) -> Bool {
        guard allowDiscard() else { return false }
        continuity.dirty = false
        return true
    }
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        allowDiscard() ? .terminateNow : .terminateCancel
    }

    func installCommands(_ bar: NSMenu) {
        for (title, items) in [
            ("File", [("New Release", "n"), ("Import ERN…", "i"), ("Export Test ERN…", "e")]),
            ("View", [("Find Releases", "f"), ("Focus Release List", "l"), ("Catalogue", "1"),
                      ("Royalties", "2"), ("Connected Labels", "3")])
        ] {
            let item = bar.addItem(withTitle: title, action: nil, keyEquivalent: "")
            let menu = NSMenu(title: title)
            menu.autoenablesItems = false
            for (name, shortcut) in items {
                let command = menu.addItem(withTitle: name, action: #selector(routeCommand(_:)), keyEquivalent: shortcut)
                command.target = self
                command.isEnabled = false
                menuCommands.append(command)
            }
            item.submenu = menu
        }
        let help = bar.addItem(withTitle: "Help", action: nil, keyEquivalent: "")
        let menu = NSMenu(title: "Help")
        menu.addItem(withTitle: "Keyboard Shortcuts", action: #selector(shortcuts), keyEquivalent: "").target = self
        help.submenu = menu
    }

    @objc func shortcuts() {
        let alert = NSAlert()
        alert.messageText = "Keyboard shortcuts"
        alert.informativeText = """
        File and View list the available Command shortcuts.
        Outside text fields, / focuses search. ↑ and ↓ or K and J select rows.
        Return opens a release or edits a selected recording.
        Option with ↑ or ↓ moves an unlocked track. Delete reviews removal.
        Escape cancels supported edits or discards an import preview.
        """
        alert.runModal()
    }

    @objc func routeCommand(_ sender: NSMenuItem) {
        guard !picking, sender.isEnabled, NSApp.keyWindow === window else { return }
        if sender.keyEquivalent == "i" { pick("import", nil); return }
        guard allowDiscard() else { return }
        send(["key":sender.keyEquivalent, "cmd":true])
    }

    #if REHEARSAL
    var testingFocus: Bool {
        ProcessInfo.processInfo.environment["LABELKIT_TEST_PHASE"] == "window"
    }
    var pass = 0

    // Uses the signed disposable process. The worker deliberately rejects Create.
    func checkEditor(_ failed: Bool) {
        fputs("Editor rehearsal \(pass) \(action) failed=\(failed)\n", stderr)
        let compact = pass == 0
        if action == "Search" {
            window.appearance = NSAppearance(named: compact ? .aqua : .darkAqua)
            window.setContentSize(compact ? NSSize(width: 780, height: 560) : NSSize(width: 1120, height: 780))
            guard let command = menuCommands.first(where: { $0.keyEquivalent == "n" }),
                  command.isEnabled else { fatalError("Missing New Release shortcut") }
            window.makeKeyAndOrderFront(nil)
            guard NSApp.keyWindow === window else {
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) { self.checkEditor(false) }
                return
            }
            routeCommand(command)
            precondition(action == "Create")
            return
        }
        guard let field = widgets["Create-2"] as? NSTextField,
              field.accessibilityLabel() == "Title" else { fatalError("Unlabelled title") }
        let range = NSRange(location: 1, length: 2)
        if !failed {
            precondition(window.makeFirstResponder(field))
            guard let editor = field.currentEditor() as? NSTextView else { fatalError("No field editor") }
            editor.insertText("Draft", replacementRange: NSRange(location: 0, length: 0))
            editor.setSelectedRange(range)
            precondition(continuity.dirty)
            precondition(!windowShouldClose(window))
            precondition(editor.selectedRange() == range)
            guard let submit = widgets["run-Create"] as? NSButton else { fatalError("Missing submit") }
            fputs("Editor retained its selection after Keep Editing\n", stderr)
            submit.performClick(nil)
            return
        }
        precondition(continuity.dirty && field.stringValue == "Draft", "Rejected form lost its draft")
        precondition((field.currentEditor() as? NSTextView)?.selectedRange() == range, "Rejected form lost its selection")
        pass += 1
        // Discard the test-only input after its failed submission and exercise
        // the next appearance or the existing window-server check.
        continuity.dirty = false
        let key = pass == 1 ? "nav-Search" : "nav-About"
        guard let button = widgets[key] as? NSButton else { fatalError("Missing destination") }
        button.performClick(nil)
        precondition(!continuity.dirty && continuity.bookmark == nil)
    }
    #endif

    func applicationDidFinishLaunching(_ notification: Notification) {
        let bar = NSMenu()
        for (title, items) in [("LabelKit", [("Quit LabelKit", "q", "terminate:")]),
                               ("Edit", [("Undo","z","undo:"),("Cut","x","cut:"),("Copy","c","copy:"),
                                         ("Paste","v","paste:"),("Select All","a","selectAll:")])] {
            let item = bar.addItem(withTitle: title, action: nil, keyEquivalent: "")
            let menu = NSMenu(title: title)
            for (name, shortcut, selector) in items {
                menu.addItem(withTitle: name, action: NSSelectorFromString(selector), keyEquivalent: shortcut)
            }
            item.submenu = menu
        }
        installCommands(bar)
        NSApp.mainMenu = bar
        window.delegate = self
        sidebar = nav.scroll()
        detail = pane.scroll()
        sidebar.widthAnchor.constraint(equalToConstant: 255).isActive = true
        let layout = DropLayout(frame: .zero)
        layout.addArrangedSubview(sidebar)
        layout.addArrangedSubview(detail)
        layout.orientation = .horizontal
        layout.alignment = .top
        layout.spacing = 0
        for child in layout.arrangedSubviews {
            child.heightAnchor.constraint(equalTo: layout.heightAnchor).isActive = true
        }
        window.contentView = layout
        window.setContentSize(NSSize(width:1120,height:780))
        window.minSize = NSSize(width:780,height:560)
        window.isReleasedWhenClosed = false
        layout.registerForDraggedTypes([.fileURL])
        layout.dropped = { [weak self] files in
            guard let self, !self.picking, self.allowDiscard() else { return }
            self.send(["files":files])
        }
        window.center()
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self = self, event.window === self.window, !self.picking else { return event }
            let cmd = event.modifierFlags.contains(.command)
            let typing = self.window.firstResponder is NSTextView
            let special:[UInt16:String] = [53:"escape",126:"up",125:"down",36:"enter",51:"backspace",117:"delete"]
            let key = special[event.keyCode] ?? event.charactersIgnoringModifiers?.lowercased() ?? ""
            if cmd { return event } // The menu owns Command shortcuts.
            if typing && key != "escape" { return event }
            if key == "enter", let button = self.window.firstResponder as? NSButton {
                button.performClick(nil)
                return nil
            }
            if key == "/" || (key == "escape" && ["Create","Export","Import","Edit","Recording","Remove","Track","Attach"].contains(self.action)) {
                guard self.allowDiscard() else { return nil }
            }
            return self.send(["key":key,"cmd":cmd,"alt":event.modifierFlags.contains(.option)]) ? nil : event
        }
        Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { [weak self] _ in
            if self?.picking == false { self?.send(nil) }
        }
        send(nil)
    }
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }

    @discardableResult func send(_ input: Object?) -> Bool {
        var request = ""
        if var event = input {
            event["revision"] = revision
            event["fields"] = fields.mapValues { ($0 as? NSTextField)?.stringValue ?? ($0 as? NSTextView)?.string ?? "" }
            guard let bytes = try? JSONSerialization.data(withJSONObject: event) else { return false }
            request = String(decoding: bytes, as: UTF8.self)
        }
        guard let raw = request.withCString({ labelkit_event($0) }) else { return false }
        let data = Data(String(cString: raw).utf8)
        guard let state = (try? JSONSerialization.jsonObject(with: data)) as? Object,
              let rows = state["controls"] as? [Object], let version = state["revision"] as? Int,
              let count = state["sidebar"] as? Int else { fatalError("Invalid catalogue response") }
        let next = state["formId"] as? String ?? ""
        let busy = state["busy"] as? Bool == true
        let failed = state["failed"] as? Bool == true
        let sameForm = next == continuity.form
        if sameForm {
            if !fields.isEmpty || action == "Sheet" || (!continuity.submitting && window.firstResponder is NSButton) {
                rememberFocus()
            }
        } else {
            window.makeFirstResponder(nil)
            window.undoManager?.removeAllActions()
            lastAnnouncement = ""
        }
        continuity.update(form: next, busy: busy, failed: failed)
        for command in menuCommands {
            let required = command.keyEquivalent == "e" ? "nav-Export" : "nav-Search"
            command.isEnabled = !busy && rows.contains { $0["key"] as? String == required }
        }
        revision = version
        controls = rows
        let newAction = state["action"] as? String ?? ""
        action = newAction
        window.title = (state["production"] as? Bool == true ? "LabelKit" : "LabelKit Preview") + "    " + (state["account"] as? String ?? "")
        fields.removeAll()
        widgets.removeAll()
        for stack in [nav,pane] { stack.arrangedSubviews.forEach { $0.removeFromSuperview() } }
        sidebar.isHidden = count == 0
        for (i,row) in rows.enumerated() {
            let column = i < count ? nav : pane
            let kind = row["kind"] as? String ?? ""
            let key = row["key"] as? String ?? ""
            let title = row["label"] as? String ?? ""
            let value = row["value"] as? String ?? ""
            let selected = row["active"] as? Bool == true
            let index = String(row["index"] as? Int ?? 0)
            switch kind {
            case "field","secure","multi":
                column.append(NSTextField(labelWithString: title))
                if kind == "multi" {
                    let scroll = NSTextView.scrollableTextView()
                    let text = scroll.documentView as! NSTextView
                    text.isRichText = false
                    text.string = value
                    text.setAccessibilityLabel(title)
                    text.delegate = self
                    scroll.heightAnchor.constraint(equalToConstant: 105).isActive = true
                    fields[index] = text
                    widgets[key] = text
                    column.append(scroll)
                } else {
                    let field: NSTextField = kind == "secure" ? NSSecureTextField() : NSTextField()
                    field.stringValue = value
                    field.placeholderString = title
                    field.setAccessibilityLabel(title)
                    field.delegate = self
                    field.target = self
                    field.action = #selector(submitField)
                    fields[index] = field
                    widgets[key] = field
                    column.append(field)
                }
            case "text","heading","section":
                let label = NSTextField(wrappingLabelWithString: title)
                label.isSelectable = true
                if !title.isEmpty && title == state["message"] as? String {
                    label.setAccessibilityLabel((failed ? "Error. " : "Status. ") + title)
                }
                label.font = kind == "heading" ? .boldSystemFont(ofSize: 24) : kind == "section" ? .boldSystemFont(ofSize: 13) : .systemFont(ofSize: 14)
                column.append(label)
            case "qr":
                guard let bytes = Data(base64Encoded: title), let image = NSImage(data: bytes) else { continue }
                let view = NSImageView(image:image)
                view.setAccessibilityLabel("Private invitation QR code. Scan on the signer’s phone over trusted Wi-Fi.")
                view.heightAnchor.constraint(equalToConstant:image.size.height).isActive = true
                column.append(view)
            default:
                let button = NSButton(title:value.isEmpty ? title : title + " · " + value, target:self, action:#selector(press(_:)))
                button.tag = i
                button.identifier = NSUserInterfaceItemIdentifier(key)
                if kind == "check" {
                    button.setButtonType(.switch)
                    button.state = selected ? .on : .off
                } else {
                    button.bezelStyle = .rounded
                    if selected {
                        button.bezelColor = .controlAccentColor
                        if !key.hasPrefix("run-") { button.setAccessibilityLabel(button.title + ", selected") }
                    }
                }
                button.toolTip = button.title
                button.setContentCompressionResistancePriority(.defaultLow, for:.horizontal)
                column.append(button)
                widgets[key] = button
            }
        }
        window.contentView?.layoutSubtreeIfNeeded()
        let requested = Continuity.focusRequest((state["effect"] as? Object)?["focus"] as? String)
        if !busy {
            let first = rows.first { row in
                ["field", "secure", "multi"].contains(row["kind"] as? String ?? "")
            }?["key"] as? String
            restoreFocus(requested ?? (continuity.bookmark == nil ? first : nil))
        }
        let message = state["message"] as? String ?? ""
        let announcement = busy ? "Working" : failed ? "Error. Review the message in this form." : message.isEmpty ? "" : "Status updated. Review the message in this form."
        if !announcement.isEmpty && announcement != lastAnnouncement {
            NSAccessibility.post(element: window, notification: .announcementRequested,
                userInfo: [.announcement: announcement, .priority: NSAccessibilityPriorityLevel.medium.rawValue])
        }
        lastAnnouncement = announcement
        #if REHEARSAL
        if testingFocus && !busy && (action == "Search" || action == "Create") {
            DispatchQueue.main.async { self.checkEditor(failed) }
        }
        if let key = state["testPress"] as? String {
            guard let button = widgets[key] as? NSButton else { fatalError("Missing rehearsal button") }
            DispatchQueue.main.async { button.performClick(nil) }
        }
        #endif
        return true
    }
    @objc func submitField() {
        guard ["Search","Edit","Recording"].contains(action) else { return }
        continuity.submitting = true
        if !send(["key":"enter","typing":true]) { continuity.submitting = false }
    }
    @objc func press(_ sender: NSButton) {
        let i = sender.tag
        guard controls.indices.contains(i), let kind = controls[i]["kind"] as? String else { return }
        if ["open","save","import"].contains(kind) { pick(kind,i) }
        else {
            let key = controls[i]["key"] as? String ?? ""
            if (Continuity.leavesForm(key) || (action == "Campaign" && !key.hasPrefix("run-") && !key.hasPrefix("asset-"))) && !allowDiscard() { return }
            continuity.submitting = key == "run-" + action && action != "Preview"
            if !send(["press":i]) { continuity.submitting = false }
        }
    }
    func pick(_ kind:String,_ index:Int?) {
        picking = true
        defer { picking = false }
        let panel: NSSavePanel = kind == "save" ? NSSavePanel() : NSOpenPanel()
        (panel as? NSOpenPanel)?.allowsMultipleSelection = kind == "import"
        guard panel.runModal() == .OK else { return }
        if kind == "import" && !allowDiscard() { return }
        if kind == "open" { continuity.dirty = true }
        let urls = (panel as? NSOpenPanel)?.urls ?? [panel.url].compactMap { $0 }
        var event: Object = ["files":urls.map { $0.path }]
        if let i = index { event["press"] = i }
        send(event)
    }
}
let app = NSApplication.shared
let desktop = Desktop()
app.setActivationPolicy(.regular)
app.delegate = desktop
app.run()
