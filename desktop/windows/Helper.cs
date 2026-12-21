using System;
using System.Drawing;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows.Forms;

namespace ZeroAgent.Desktop
{
    internal sealed class Helper : Form
    {
        [DllImport("user32.dll")] static extern bool SetProcessDPIAware();

        [STAThread]
        static int Main(string[] args)
        {
            if (args.Length != 0 || !Environment.UserInteractive) return 2;
            SetProcessDPIAware();
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);
            Application.Run(new Helper());
            return 0;
        }

        readonly Permission permission = new Permission();
        readonly Button pick = new Button(), block = new Button(), capture = new Button();
        readonly Button save = new Button(), drag = new Button(), clear = new Button();
        readonly CheckBox allow = new CheckBox(), russian = new CheckBox(), dark = new CheckBox();
        readonly TextBox details = new TextBox(), tree = new TextBox();
        readonly Label status = new Label();
        readonly PictureBox image = new PictureBox();
        readonly FlowLayoutPanel commands = new FlowLayoutPanel();
        readonly SplitContainer split = new SplitContainer { Dock = DockStyle.Fill, Width = 900, SplitterDistance = 570 };
        readonly System.Windows.Forms.Timer timeout = new System.Windows.Forms.Timer { Interval = 10000 };
        Target target;
        Snapshot preview;
        string[] exported;
        bool selecting, busy;

        string T(string en, string ru) { return russian.Checked ? ru : en; }

        internal Helper()
        {
            Text = "ZeroAgent Desktop";
            Font = new Font("Segoe UI", 10);
            MinimumSize = new Size(810, 165);
            Size = new Size(890, 170);
            StartPosition = FormStartPosition.CenterScreen;
            KeyPreview = true;
            var panel = new TableLayoutPanel { Dock = DockStyle.Fill, Padding = new Padding(12), ColumnCount = 1 };
            panel.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 100));
            Controls.Add(panel);
            commands.AutoSize = true;
            commands.Dock = DockStyle.Fill;
            commands.Controls.AddRange(new Control[] { pick, block, clear, russian, dark });
            panel.Controls.Add(commands, 0, 0);
            details.Multiline = true;
            details.ReadOnly = true;
            details.Height = 74;
            details.ScrollBars = ScrollBars.Vertical;
            details.Dock = DockStyle.Fill;
            panel.Controls.Add(details, 0, 1);
            var grant = new FlowLayoutPanel { Dock = DockStyle.Fill, AutoSize = true };
            grant.Controls.AddRange(new Control[] { allow, capture });
            panel.Controls.Add(grant, 0, 2);
            split.FixedPanel = FixedPanel.Panel2;
            image.Dock = DockStyle.Fill;
            image.SizeMode = PictureBoxSizeMode.Zoom;
            tree.ReadOnly = true;
            tree.Multiline = true;
            tree.WordWrap = false;
            tree.ScrollBars = ScrollBars.Both;
            tree.Dock = DockStyle.Fill;
            tree.Font = new Font("Consolas", 9);
            split.Panel1.Controls.Add(image);
            split.Panel2.Controls.Add(tree);
            panel.Controls.Add(split, 0, 3);
            var export = new FlowLayoutPanel { Dock = DockStyle.Fill, AutoSize = true };
            export.Controls.AddRange(new Control[] { save, drag });
            panel.Controls.Add(export, 0, 4);
            status.Dock = DockStyle.Fill;
            status.Height = 60;
            status.UseMnemonic = false;
            panel.Controls.Add(status, 0, 5);
            for (int i = 0; i < 6; i++)
                panel.RowStyles.Add(new RowStyle(i == 3 ? SizeType.Percent : SizeType.AutoSize, 100));
            foreach (var bar in new[] { commands, grant, export })
                foreach (Control c in bar.Controls) { c.AutoSize = true; c.Padding = new Padding(5); }
            russian.Text = "Русский";
            russian.CheckedChanged += delegate { Reset(); Labels(); };
            dark.CheckedChanged += delegate { Theme(panel); };
            pick.MouseDown += delegate(object sender, MouseEventArgs e)
            {
                if (e.Button != MouseButtons.Left) return;
                Reset();
                selecting = true;
                pick.Capture = true;
                pick.Cursor = Cursors.Cross;
            };
            pick.MouseUp += delegate(object sender, MouseEventArgs e)
            {
                if (!selecting || e.Button != MouseButtons.Left) return;
                Reset();
                try
                {
                    SelectWindow(Window.Pick(Cursor.Position));
                }
                catch { Reset(); status.Text = Unavailable(); }
            };
            allow.CheckedChanged += delegate
            {
                permission.Grant(allow.Checked ? target : null);
                capture.Enabled = allow.Checked && !permission.Blocked(target);
                capture.Visible = capture.Enabled;
            };
            clear.Click += delegate { if (busy) Close(); else Reset(); };
            block.Click += delegate
            {
                permission.Block(target);
                Reset();
                status.Text = T("Blocked until you close this helper.", "Приложение запрещено до закрытия помощника.");
            };
            capture.Click += delegate { Confirm(); };
            timeout.Tick += delegate { timeout.Stop(); Close(); };
            save.Click += delegate { SavePair(); };
            drag.MouseDown += delegate(object sender, MouseEventArgs e)
            {
                if (e.Button == MouseButtons.Left && exported != null)
                    drag.DoDragDrop(new DataObject(DataFormats.FileDrop, exported), DragDropEffects.Copy);
            };
            Labels();
            Reset();
            Theme(panel);
        }

        internal void SelectWindow(Target selected)
        {
            target = selected;
            details.Text = target.Exe + Environment.NewLine + target.Title;
            block.Enabled = allow.Enabled = !permission.Blocked(target);
            status.Text = allow.Enabled
                ? T("Check the path and title. Permission applies to one capture of this window.",
                    "Сверьте путь и заголовок. Разрешение действует на один снимок этого окна.")
                : T("This application is blocked.", "Это приложение запрещено.");
            Stage();
        }

        void Stage()
        {
            SuspendLayout();
            block.Visible = allow.Visible = allow.Enabled;
            allow.Parent.Visible = allow.Enabled;
            save.Parent.Visible = preview != null;
            capture.Visible = capture.Enabled;
            clear.Visible = busy || target != null || preview != null;
            details.Visible = target != null || exported != null;
            save.Visible = save.Enabled;
            drag.Visible = drag.Enabled;
            split.Visible = preview != null;
            if (WindowState == FormWindowState.Normal)
            {
                int preferred = preview != null ? 620 : target != null ? 295 : 170;
                var area = Screen.FromControl(this).WorkingArea;
                Height = Math.Min((int)(preferred * DeviceScale()), area.Height);
                if (Visible && Bottom > area.Bottom) Top = Math.Max(area.Top, area.Bottom - Height);
            }
            ResumeLayout(true);
        }

        float DeviceScale()
        {
            return Math.Max(1f, Font.Height / 19f);
        }

        void Theme(Control root)
        {
            root.BackColor = dark.Checked ? Color.FromArgb(32, 36, 44) : Color.WhiteSmoke;
            root.ForeColor = dark.Checked ? Color.WhiteSmoke : Color.FromArgb(26, 34, 52);
            foreach (Control c in root.Controls) Theme(c);
            if (root == commands.Parent)
            {
                foreach (var b in new[] { pick, capture, save, drag })
                {
                    b.FlatStyle = FlatStyle.Flat;
                    b.FlatAppearance.BorderSize = 0;
                    b.BackColor = dark.Checked ? Color.FromArgb(110, 189, 255) : Color.FromArgb(20, 86, 164);
                    b.ForeColor = dark.Checked ? Color.FromArgb(12, 27, 47) : Color.White;
                }
            }
        }

        void Labels()
        {
            pick.Text = T("Drag onto a window", "Перетащите на окно");
            block.Text = T("Block this app", "Запретить приложение");
            clear.Text = T("Clear (Esc)", "Очистить (Esc)");
            dark.Text = T("Dark", "Тёмная тема");
            allow.Text = T("Allow this app once", "Разрешить один раз для этого приложения");
            capture.Text = T("Review capture…", "Сделать снимок…");
            save.Text = T("Save PNG and TXT…", "Сохранить PNG и TXT…");
            drag.Text = T("Drag both files to bfg", "Перетащите оба файла в bfg");
        }

        string Unavailable()
        {
            return T("Window unavailable, changed, protected or too large. Pick another window.",
                "Окно недоступно, изменилось, защищено или слишком велико. Выберите другое окно.");
        }

        void Reset()
        {
            selecting = false;
            pick.Capture = false;
            pick.Cursor = Cursors.Default;
            allow.Checked = false;
            block.Enabled = allow.Enabled = capture.Enabled = save.Enabled = drag.Enabled = false;
            permission.Grant(null);
            target = null;
            exported = null;
            preview = null;
            var previous = image.Image;
            image.Image = null;
            if (previous != null) previous.Dispose();
            details.Clear();
            tree.Clear();
            status.Text = T("Hold the first button and release it over the window you want to inspect. Nothing is sent automatically.",
                "Зажмите первую кнопку и отпустите её над нужным окном. Автоматической отправки нет.");
            Stage();
        }

        void Confirm()
        {
            if (busy || target == null || !allow.Checked) return;
            var chosen = target;
            bool yes = MessageBox.Show(this, T(
                "Capture this whole window and its UI structure once? Check for sensitive content first.",
                "Сделать один снимок всего выбранного окна и структуры интерфейса? Проверьте, нет ли личных данных.") +
                "\n\n" + chosen.Exe + "\n" + chosen.Title, Text, MessageBoxButtons.YesNo,
                MessageBoxIcon.Warning, MessageBoxDefaultButton.Button2) == DialogResult.Yes;
            if (!yes) { Reset(); return; }
            busy = true;
            pick.Enabled = allow.Enabled = block.Enabled = capture.Enabled = russian.Enabled = false;
            status.Text = T("Reading window…", "Чтение окна…");
            timeout.Start();
            // An unresponsive accessibility provider must not hang the main form.
            var worker = new Thread(delegate()
            {
                Snapshot result = null;
                try { result = Window.Capture(chosen, permission, true); }
                catch { /* No partial previews or details from a foreign process. */ }
                try { BeginInvoke(new Action(delegate { ShowPreview(result); })); }
                catch (InvalidOperationException) { /* closed */ }
            });
            worker.IsBackground = true;
            worker.SetApartmentState(ApartmentState.MTA);
            worker.Start();
        }

        internal void ShowPreview(Snapshot result)
        {
            timeout.Stop();
            busy = false;
            pick.Enabled = russian.Enabled = true;
            Reset();
            if (result == null) { status.Text = Unavailable(); return; }
            preview = result;
            image.Image = preview.Preview();
            tree.Text = preview.Tree;
            save.Enabled = true;
            Stage();
            status.Text = T("Review both previews. Saving creates two files in a folder you choose. Esc discards this preview.",
                "Проверьте оба предпросмотра. При сохранении в выбранной папке появятся два файла. Esc сбросит просмотр.");
        }

        void SavePair()
        {
            using (var folder = new FolderBrowserDialog { Description = T(
                "Choose a private folder for both files.", "Выберите личную папку для обоих файлов.") })
            {
                if (folder.ShowDialog(this) != DialogResult.OK) return;
                try
                {
                    exported = preview.Export(folder.SelectedPath);
                    details.Text = String.Join(Environment.NewLine, exported);
                    save.Enabled = false;
                    drag.Enabled = true;
                    Stage();
                    status.Text = T("Drop both files in the bfg message box. Review the attachments before sending. Saved files remain on disk.",
                        "Перетащите оба файла в поле сообщения bfg. Перед отправкой проверьте вложения. Файлы останутся на диске.");
                }
                catch { status.Text = T("Save failed. Check the destination.", "Ошибка сохранения. Проверьте выбранную папку."); }
            }
        }

        protected override bool ProcessCmdKey(ref Message msg, Keys key)
        {
            if (key != Keys.Escape) return base.ProcessCmdKey(ref msg, key);
            if (busy) Close(); else Reset();
            return true;
        }

        protected override void OnFormClosed(FormClosedEventArgs e)
        {
            timeout.Stop();
            if (image.Image != null) image.Image.Dispose();
            timeout.Dispose();
            base.OnFormClosed(e);
        }
    }
}
