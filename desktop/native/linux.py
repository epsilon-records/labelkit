#!/usr/bin/python3
"""GTK desktop host. Load the packaged library beside this file only."""
import base64
import ctypes
import json
from pathlib import Path
import gi

gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Gdk, GdkPixbuf, Gio, GLib, Gtk

event = ctypes.CDLL(str(Path(__file__).resolve().with_name("liblabelkit_native.so"))).labelkit_event
event.argtypes = [ctypes.c_char_p]
event.restype = ctypes.c_char_p


class Desktop(Gtk.Window):
    def __init__(self):
        super().__init__(title="LabelKit")
        self.set_default_size(1120, 780)
        self.connect("destroy", Gtk.main_quit)
        self.connect("key-press-event", self.key)
        self.drag_dest_set(Gtk.DestDefaults.ALL, [], Gdk.DragAction.COPY)
        self.drag_dest_add_uri_targets()
        self.connect("drag-data-received", self.drop)
        split = Gtk.Paned.new(Gtk.Orientation.HORIZONTAL)
        self.add(split)
        self.columns = []
        for i in range(2):
            scroll = Gtk.ScrolledWindow()
            scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
            split.add(scroll)
            box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=9, margin=18)
            scroll.add(box)
            self.columns.append((scroll, box))
        split.set_position(270)
        self.revision = 0
        self.fields = {}
        self.picking = False
        self.show_all()
        self.send()
        GLib.timeout_add(100, self.poll)

    def poll(self):
        if not self.picking:
            self.send()
        return True

    def key(self, _, e):
        cmd = bool(e.state & Gdk.ModifierType.CONTROL_MASK)
        name = Gdk.keyval_name(e.keyval) or ""
        if self.picking or (not cmd and name != "Escape" and
                            isinstance(self.get_focus(), (Gtk.Entry, Gtk.TextView))):
            return False
        key = {"Return": "enter", "slash": "/"}.get(name, name.lower())
        if cmd and key == "i":
            self.pick("import", None)
            return True
        return self.send(key=key, cmd=cmd, alt=bool(e.state & Gdk.ModifierType.MOD1_MASK))

    def drop(self, _, context, x, y, selection, info, time):
        files = [Gio.File.new_for_uri(u).get_path() for u in selection.get_uris()]
        if files and all(files):
            self.send(files=files)

    def pick(self, kind, i):
        save = kind == "save"
        self.picking = True
        panel = Gtk.FileChooserNative.new("Choose file", self,
            Gtk.FileChooserAction.SAVE if save else Gtk.FileChooserAction.OPEN, None, None)
        panel.set_select_multiple(kind == "import")
        panel.set_do_overwrite_confirmation(save)
        if panel.run() == Gtk.ResponseType.ACCEPT:
            self.send(press=i, files=panel.get_filenames())
        panel.destroy()
        self.picking = False

    def send(self, **payload):
        if payload:
            payload.update(revision=self.revision, fields={k: get() for k, get in self.fields.items()})
        raw = event(json.dumps(payload).encode() if payload else b"")
        if not raw:
            return False
        state = json.loads(raw)
        self.revision = state["revision"]
        self.set_title(("LabelKit" if state["production"] else "LabelKit Preview") + "   " + state["account"])
        self.fields.clear()
        widgets = {}
        for scroll, box in self.columns:
            for widget in box.get_children():
                widget.destroy()
        for i, row in enumerate(state["controls"]):
            box = self.columns[int(i >= state["sidebar"])][1]
            kind, key, title, value = (row[k] for k in ("kind", "key", "label", "value"))
            if kind in ("text", "heading", "section", "field", "secure", "multi"):
                label = Gtk.Label(xalign=0, selectable=True, wrap=True, max_width_chars=68)
                if kind in ("heading", "section"):
                    label.set_markup("<b>" + GLib.markup_escape_text(title) + "</b>")
                else:
                    label.set_text(title)
                label.set_line_wrap_mode(2)
                box.pack_start(label, False, False, 0)
                if kind in ("text", "heading", "section"):
                    continue
            if kind == "multi":
                widget = Gtk.TextView(wrap_mode=Gtk.WrapMode.WORD_CHAR)
                widget.set_size_request(-1, 100)
                buf = widget.get_buffer()
                buf.set_text(value)
                self.fields[row["index"]] = lambda b=buf: b.get_text(*b.get_bounds(), True)
            elif kind in ("field", "secure"):
                widget = Gtk.Entry(text=value, visibility=kind != "secure")
                widget.connect("activate", lambda _: self.send(key="enter", typing=True))
                self.fields[row["index"]] = widget.get_text
            elif kind == "qr":
                loader = GdkPixbuf.PixbufLoader.new_with_type("png")
                loader.write(base64.b64decode(title))
                loader.close()
                widget = Gtk.Image.new_from_pixbuf(loader.get_pixbuf())
            else:
                button = Gtk.CheckButton if kind == "check" else Gtk.Button
                widget = button(label=title + (" · " + value if value else ""))
                widget.get_child().set_line_wrap(True)
                if kind == "check":
                    widget.set_active(row["active"])
                elif row["active"]:
                    widget.get_style_context().add_class("suggested-action")
                if kind in ("save", "open", "import"):
                    widget.connect("clicked", lambda _, index=i, k=kind: self.pick(k, index))
                else:
                    widget.connect("clicked", lambda _, index=i: self.send(press=index))
            widgets[key] = widget
            box.pack_start(widget, False, False, 0)
        self.show_all()
        self.columns[0][0].set_visible(state["sidebar"] > 0)
        focus = state["effect"]["focus"]
        if focus and focus in widgets:
            widgets[focus].grab_focus()
        if state["testPress"]:
            GLib.idle_add(widgets[state["testPress"]].clicked)
        return True


desktop = Desktop()
Gtk.main()
