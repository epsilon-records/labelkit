using System.Runtime.InteropServices;
using System.Text.Json;

sealed class Desktop : Form
{
    [DllImport("labelkit_native", CallingConvention = CallingConvention.Cdecl)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.AssemblyDirectory | DllImportSearchPath.System32)]
    static extern IntPtr labelkit_event([MarshalAs(UnmanagedType.LPUTF8Str)] string input);

    readonly FlowLayoutPanel menu = Column(DockStyle.Left, 270);
    readonly FlowLayoutPanel pane = Column(DockStyle.Fill, 800);
    readonly Dictionary<int, TextBox> fields = new();
    readonly System.Windows.Forms.Timer timer = new() { Interval = 100 };
    long revision;

    static FlowLayoutPanel Column(DockStyle dock, int width) => new() {
        Dock = dock, Width = width, Padding = new Padding(12), WrapContents = false,
        FlowDirection = FlowDirection.TopDown, AutoScroll = true
    };

    [STAThread]
    static void Main()
    {
        ApplicationConfiguration.Initialize();
        Application.Run(new Desktop());
    }

    Desktop()
    {
        Text = "LabelKit";
        ClientSize = new Size(1120, 780);
        MinimumSize = new Size(780, 560);
        Controls.Add(pane);
        Controls.Add(menu);
        AllowDrop = true;
        DragEnter += (_, e) => e.Effect = e.Data?.GetDataPresent(DataFormats.FileDrop) == true ?
            DragDropEffects.Copy : DragDropEffects.None;
        DragDrop += (_, e) => {
            if (e.Data?.GetData(DataFormats.FileDrop) is string[] files) Send(new() { ["files"] = files });
        };
        pane.Resize += (_, _) => {
            foreach (Control c in pane.Controls) Fit(pane, c);
        };
        timer.Tick += (_, _) => Send();
        Shown += (_, _) => { Send(); timer.Start(); };
        FormClosed += (_, _) => timer.Dispose();
    }

    static void Fit(FlowLayoutPanel box, Control c)
    {
        var width = Math.Max(150, box.ClientSize.Width - 54);
        c.MaximumSize = new Size(width, 0);
        c.Width = width;
    }

    protected override bool ProcessCmdKey(ref Message msg, Keys keyData)
    {
        var code = keyData & Keys.KeyCode;
        bool cmd = keyData.HasFlag(Keys.Control);
        bool typing = fields.Values.Any(t => t.Focused);
        string key = code switch {
            Keys.D1 => "1", Keys.D2 => "2", Keys.D3 => "3", Keys.OemQuestion => "/",
            Keys.Back => "backspace", Keys.Return => "enter", _ => code.ToString().ToLowerInvariant()
        };
        if (cmd && code == Keys.I) { Pick("import", null); return true; }
        if ((!typing || cmd || code == Keys.Escape || (code == Keys.Enter &&
             fields.Values.Any(t => t.Focused && !t.Multiline))) &&
            Send(new() { ["key"] = key, ["cmd"] = cmd, ["typing"] = typing,
                         ["alt"] = keyData.HasFlag(Keys.Alt) })) return true;
        return base.ProcessCmdKey(ref msg, keyData);
    }

    void Pick(string kind, int? index)
    {
        timer.Stop();
        using FileDialog dialog = kind == "save" ? new SaveFileDialog() :
            new OpenFileDialog { Multiselect = kind == "import" };
        if (dialog.ShowDialog(this) == DialogResult.OK)
            Send(new() { ["press"] = index, ["files"] = dialog.FileNames });
        timer.Start();
    }

    bool Send(Dictionary<string, object?>? input = null)
    {
        if (input != null) {
            input["revision"] = revision;
            input["fields"] = fields.ToDictionary(pair => pair.Key, pair => pair.Value.Text);
        }
        var result = labelkit_event(input == null ? "" : JsonSerializer.Serialize(input));
        if (result == IntPtr.Zero) return false;
        using var doc = JsonDocument.Parse(Marshal.PtrToStringUTF8(result)!);
        var state = doc.RootElement;
        revision = state.GetProperty("revision").GetInt64();
        Text = (state.GetProperty("production").GetBoolean() ? "LabelKit" : "LabelKit Preview")
            + "    " + state.GetProperty("account").GetString();
        int sidebar = state.GetProperty("sidebar").GetInt32();
        fields.Clear();
        foreach (var column in new[] { menu, pane }) {
            column.SuspendLayout();
            while (column.Controls.Count > 0) {
                if (column.Controls[0] is PictureBox picture) picture.Image?.Dispose();
                column.Controls[0].Dispose();
            }
        }
        menu.Visible = sidebar > 0;
        var widgets = new Dictionary<string, Control>();
        int i = 0;
        foreach (var row in state.GetProperty("controls").EnumerateArray()) {
            int pos = i++;
            var box = pos < sidebar ? menu : pane;
            string Read(string k) => row.GetProperty(k).GetString()!;
            var kind = Read("kind");
            var title = Read("label");
            var value = Read("value");
            bool active = row.GetProperty("active").GetBoolean();
            void Add(Control control) {
                Fit(box, control);
                box.Controls.Add(control);
            }
            Control widget;
            switch (kind) {
                case "text": case "heading": case "section":
                    Add(new Label { Text = title, AutoSize = true, UseMnemonic = false,
                        Font = kind == "text" ? Font : new Font(Font, FontStyle.Bold) });
                    continue;
                case "field": case "secure": case "multi":
                    Add(new Label { Text = title, AutoSize = true });
                    var text = new TextBox { Text = value, AccessibleName = title,
                        UseSystemPasswordChar = kind == "secure", Multiline = kind == "multi",
                        AcceptsReturn = kind == "multi", Height = kind == "multi" ? 100 : 28 };
                    fields[row.GetProperty("index").GetInt32()] = text;
                    widget = text;
                    break;
                case "qr":
                    using (var stream = new MemoryStream(Convert.FromBase64String(title)))
                    using (var image = Image.FromStream(stream))
                        widget = new PictureBox { Image = new Bitmap(image), Height = image.Height };
                    break;
                default:
                    ButtonBase button = kind == "check" ? new CheckBox { Checked = active } : new Button();
                    button.Text = value == "" ? title : title + " · " + value;
                    button.UseMnemonic = false;
                    button.AutoSize = true;
                    if (active) button.BackColor = SystemColors.GradientActiveCaption;
                    button.Click += (_, _) => {
                        if (kind is "open" or "save" or "import") Pick(kind, pos);
                        else Send(new() { ["press"] = pos });
                    };
                    widget = button;
                    break;
            }
            widgets[Read("key")] = widget;
            Add(widget);
        }
        menu.ResumeLayout();
        pane.ResumeLayout();
        string focus = state.GetProperty("effect").GetProperty("focus").GetString()!;
        if (focus != "" && widgets.TryGetValue(focus, out var field)) field.Focus();
        if (state.GetProperty("testPress").GetString() is string target)
            BeginInvoke(new Action(() => ((Button)widgets[target]).PerformClick()));
        return true;
    }
}
