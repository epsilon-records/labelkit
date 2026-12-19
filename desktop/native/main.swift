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

final class Desktop: NSObject, NSApplicationDelegate {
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
        NSApp.mainMenu = bar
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
        layout.dropped = { [weak self] files in _ = self?.send(["files":files]) }
        window.center()
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self = self, event.window === self.window, !self.picking else { return event }
            let cmd = event.modifierFlags.contains(.command)
            let typing = self.window.firstResponder is NSTextView
            let special:[UInt16:String] = [53:"escape",126:"up",125:"down",36:"enter",51:"backspace",117:"delete"]
            let key = special[event.keyCode] ?? event.charactersIgnoringModifiers?.lowercased() ?? ""
            if cmd && !"123neifl".contains(key) { return event }
            if !cmd && typing && key != "escape" { return event }
            if cmd && key == "i" { self.pick("import",nil); return nil }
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
        revision = version
        controls = rows
        let newAction = state["action"] as? String ?? ""
        let preserve = action == newAction && newAction == "Sheet"
        action = newAction
        let oldOffset = detail.contentView.bounds.origin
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
                    scroll.heightAnchor.constraint(equalToConstant: 105).isActive = true
                    fields[index] = text
                    widgets[key] = text
                    column.append(scroll)
                } else {
                    let field: NSTextField = kind == "secure" ? NSSecureTextField() : NSTextField()
                    field.stringValue = value
                    field.placeholderString = title
                    field.setAccessibilityLabel(title)
                    field.target = self
                    field.action = #selector(submitField)
                    fields[index] = field
                    widgets[key] = field
                    column.append(field)
                }
            case "text","heading","section":
                let label = NSTextField(wrappingLabelWithString: title)
                label.isSelectable = true
                label.font = kind == "heading" ? .boldSystemFont(ofSize: 24) : kind == "section" ? .boldSystemFont(ofSize: 13) : .systemFont(ofSize: 14)
                column.append(label)
            case "qr":
                guard let bytes = Data(base64Encoded: title), let image = NSImage(data: bytes) else { continue }
                let view = NSImageView(image:image)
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
                    if selected { button.bezelColor = .controlAccentColor }
                }
                button.toolTip = button.title
                button.setContentCompressionResistancePriority(.defaultLow, for:.horizontal)
                column.append(button)
                widgets[key] = button
            }
        }
        window.contentView?.layoutSubtreeIfNeeded()
        detail.contentView.scroll(to: preserve ? oldOffset : .zero)
        if let effect = state["effect"] as? Object, let id = effect["focus"] as? String, let field = widgets[id] {
            window.makeFirstResponder(field)
            field.scrollToVisible(field.bounds)
        }
        #if REHEARSAL
        if let key = state["testPress"] as? String {
            guard let button = widgets[key] as? NSButton else { fatalError("Missing rehearsal button") }
            DispatchQueue.main.async { button.performClick(nil) }
        }
        #endif
        return true
    }
    @objc func submitField() { send(["key":"enter","typing":true]) }
    @objc func press(_ sender: NSButton) {
        let i = sender.tag
        guard controls.indices.contains(i), let kind = controls[i]["kind"] as? String else { return }
        if ["open","save","import"].contains(kind) { pick(kind,i) }
        else { send(["press":i]) }
    }
    func pick(_ kind:String,_ index:Int?) {
        picking = true
        defer { picking = false }
        let panel: NSSavePanel = kind == "save" ? NSSavePanel() : NSOpenPanel()
        (panel as? NSOpenPanel)?.allowsMultipleSelection = kind == "import"
        guard panel.runModal() == .OK else { return }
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
