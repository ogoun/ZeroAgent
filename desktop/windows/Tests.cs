// Compiled into desktop-tests.exe only. The fixture never opens on the user's desktop.
using System;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows.Forms;

namespace ZeroAgent.Desktop
{
    internal static class Tests
    {
        [DllImport("user32.dll", CharSet = CharSet.Unicode)]
        static extern IntPtr CreateDesktop(string name, IntPtr device, IntPtr devmode, int flags, uint access, IntPtr attributes);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)]
        static extern IntPtr OpenDesktop(string name, int flags, bool inherit, uint access);
        [DllImport("user32.dll", SetLastError = true)] static extern bool SetThreadDesktop(IntPtr desktop);
        [DllImport("user32.dll")] static extern bool CloseDesktop(IntPtr desktop);
        const uint Rights = 0x0083; // read objects, create windows, write objects. Never switch desktops.
        static int passed;

        static void Check(bool success, string label)
        {
            if (!success) throw new Exception(label);
            Console.WriteLine("OK " + label);
            passed++;
        }

        static void Denied(Action operation, string label)
        {
            try { operation(); }
            catch (UnauthorizedAccessException) { Check(true, label); return; }
            throw new Exception("accepted " + label);
        }

        static void Policy()
        {
            var a = new Target(new IntPtr(7), 12, 123, @"C:\Demo\App.exe", "Demo", new Rectangle(1, 2, 300, 240));
            var p = new Permission();
            Denied(delegate { p.Consume(a, true); }, "explicit permission required");
            p.Grant(a);
            Denied(delegate { p.Consume(a, false); }, "cancel");
            Denied(delegate { p.Consume(a, true); }, "cancel consumes grant");
            p.Grant(a);
            p.Consume(a, true);
            Denied(delegate { p.Consume(a, true); }, "single use");
            foreach (var b in new[] {
                new Target(new IntPtr(8), a.Pid, a.Started, a.Exe, a.Title, a.Bounds),
                new Target(a.Handle, 13, a.Started, a.Exe, a.Title, a.Bounds),
                new Target(a.Handle, a.Pid, 124, a.Exe, a.Title, a.Bounds),
                new Target(a.Handle, a.Pid, a.Started, @"D:\App.exe", a.Title, a.Bounds),
                new Target(a.Handle, a.Pid, a.Started, a.Exe, "Other", a.Bounds),
                new Target(a.Handle, a.Pid, a.Started, a.Exe, a.Title, Rectangle.Empty) })
            {
                p.Grant(a);
                Denied(delegate { p.Consume(b, true); }, "changed identity or bounds");
            }
            p.Grant(a);
            p.Block(a);
            Denied(delegate { p.Consume(a, true); }, "block revokes grant");
            var other = new Target(new IntPtr(9), 19, 456, a.Exe.ToLowerInvariant(), a.Title, a.Bounds);
            p.Grant(other);
            Denied(delegate { p.Consume(other, true); }, "block covers other instances");
            var credential = new Target(a.Handle, a.Pid, a.Started, @"D:\KEEPASSXC.exe", a.Title, a.Bounds);
            Check(p.Blocked(credential), "built-in block");
            using (var picture = new Bitmap(12, 10))
            {
                try { new Snapshot(picture, new string('я', 4097)); throw new Exception("text limit"); }
                catch (InvalidDataException) { Check(true, "text byte limit"); }
            }
        }

        static void Layout()
        {
            using (var helper = new Helper())
            {
                helper.Show();
                var panel = (TableLayoutPanel)helper.Controls[0];
                var top = panel.GetControlFromPosition(0, 0).Controls;
                var grant = panel.GetControlFromPosition(0, 2).Controls;
                var export = panel.GetControlFromPosition(0, 4).Controls;
                if (grant[0].Enabled || grant[1].Enabled || top[1].Enabled || export[0].Enabled || export[1].Enabled)
                    throw new Exception("sensitive actions enabled before selection");
                foreach (bool ru in new[] { false, true })
                {
                    ((CheckBox)top[3]).Checked = ru;
                    ((CheckBox)top[4]).Checked = ru;
                    string lang = ru ? "ru" : "en";
                    if (helper.Height >= 300 || grant[0].Visible || export[0].Visible)
                        throw new Exception("selection should be compact");
                    Draw(helper, lang);
                    helper.SelectWindow(new Target(new IntPtr(7), 12, 123, @"C:\Demo\App.exe", "Demo", new Rectangle(1, 2, 300, 240)));
                    if (!grant[0].Visible || grant[1].Visible || export[0].Visible)
                        throw new Exception("grant controls");
                    ((CheckBox)grant[0]).Checked = true;
                    if (!grant[1].Visible) throw new Exception("confirmation missing");
                    Draw(helper, lang + "-selected");
                    using (var picture = new Bitmap(160, 90))
                    {
                        using (var g = Graphics.FromImage(picture)) g.Clear(Color.Navy);
                        helper.ShowPreview(new Snapshot(picture, "UI Automation\r\n Button  20,30 60x40"));
                    }
                    var split = panel.GetControlFromPosition(0, 3);
                    if (!export[0].Visible || export[1].Visible || split.Height < 300 || split.Right > panel.ClientSize.Width)
                        throw new Exception("preview or export hidden");
                    Draw(helper, lang + "-preview");
                    ((Button)top[2]).PerformClick();
                    if (export[0].Visible || ((CheckBox)grant[0]).Checked)
                        throw new Exception("permission retained");
                }
                helper.Close();
            }
        }

        static void Draw(Form helper, string suffix)
        {
            helper.PerformLayout();
            using (var bitmap = new Bitmap(helper.Width, helper.Height))
            {
                helper.DrawToBitmap(bitmap, new Rectangle(0, 0, bitmap.Width, bitmap.Height));
                bitmap.Save(Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "layout-" + suffix + ".png"));
            }
        }

        static int Fixture(string name)
        {
            var desktop = OpenDesktop(name, 0, false, Rights);
            if (desktop == IntPtr.Zero || !SetThreadDesktop(desktop))
            {
                Console.Error.WriteLine("Unable to isolate fixture " + Marshal.GetLastWin32Error());
                return 3;
            }
            Application.EnableVisualStyles();
            Layout();
            using (var form = new Form { Text = "Synthetic only", BackColor = Color.Navy, ClientSize = new Size(540, 300) })
            using (var timer = new System.Windows.Forms.Timer { Interval = 20000 })
            {
                var field = new TextBox { Text = "private-example", Left = 25, Top = 190 };
                form.Controls.Add(new Button { Text = "Sample", Left = 25, Top = 110, Width = 120 });
                form.Controls.Add(new Label { Text = "Order 9624", ForeColor = Color.White,
                    Font = new Font("Arial", 38, FontStyle.Bold), Left = 20, Top = 20, AutoSize = true });
                form.Controls.Add(field);
                form.Shown += delegate
                {
                    timer.Start();
                    Console.WriteLine(form.Handle.ToInt64());
                    var reader = new Thread(delegate()
                    {
                        while (Console.ReadLine() == "password")
                            form.Invoke(new Action(delegate { field.UseSystemPasswordChar = true; Console.WriteLine("ready"); }));
                        form.BeginInvoke(new Action(form.Close));
                    });
                    reader.IsBackground = true;
                    reader.Start();
                };
                timer.Tick += delegate { form.Close(); };
                Application.Run(form);
            }
            return 0;
        }

        static void Capture(string name)
        {
            var setup = new ProcessStartInfo(typeof(Tests).Assembly.Location, name)
            {
                UseShellExecute = false, CreateNoWindow = true,
                RedirectStandardInput = true, RedirectStandardOutput = true
            };
            using (var child = Process.Start(setup))
            {
                try
                {
                    string value = child.StandardOutput.ReadLine();
                    if (value == null) throw new Exception("fixture failed to open");
                    var handle = new IntPtr(Int64.Parse(value));
                    Target chosen = Window.Inspect(handle);
                    Check(chosen.Pid == child.Id && chosen.Title == "Synthetic only", "private desktop fixture");
                    var p = new Permission();
                    p.Grant(chosen);
                    var snapshot = Window.Capture(chosen, p, true);
                    Check(snapshot.Tree.Contains("Button") && snapshot.Tree.Contains("Edit"), "UIA roles");
                    Check(!snapshot.Tree.Contains("private-example") && !snapshot.Tree.Contains("9624"), "no values");
                    using (var image = snapshot.Preview())
                        Check(image.GetPixel(image.Width / 2, image.Height / 2).ToArgb() == Color.Navy.ToArgb(), "window pixels");
                    string directory = AppDomain.CurrentDomain.BaseDirectory;
                    var pair = snapshot.Export(directory);
                    Check(File.ReadAllText(pair[1]) == snapshot.Tree && File.ReadAllBytes(pair[0]).Length == snapshot.Png.Length, "export pair");
                    Console.WriteLine("Pair " + Path.GetFileNameWithoutExtension(pair[0]));
                    try { snapshot.WritePair(Path.ChangeExtension(pair[0], null)); throw new Exception("overwrite"); }
                    catch (IOException) { Check(true, "no overwrite"); }
                    child.StandardInput.WriteLine("password");
                    Check(child.StandardOutput.ReadLine() == "ready", "password fixture");
                    p.Grant(chosen);
                    Denied(delegate { Window.Capture(chosen, p, true); }, "password control blocks capture");
                }
                finally
                {
                    child.StandardInput.Close();
                    child.WaitForExit(3000);
                }
            }
        }

        [MTAThread]
        static int Main(string[] args)
        {
            if (args.Length != 0)
            {
                Guid id;
                if (args.Length != 1 || !Guid.TryParseExact(args[0], "N", out id)) return 2;
                return Fixture(args[0]);
            }
            try
            {
                Policy();
                string name = Guid.NewGuid().ToString("N");
                IntPtr desktop = CreateDesktop(name, IntPtr.Zero, IntPtr.Zero, 0, Rights, IntPtr.Zero);
                Check(desktop != IntPtr.Zero, "created test desktop");
                Exception error = null;
                var worker = new Thread(delegate()
                {
                    try
                    {
                        if (!SetThreadDesktop(desktop)) throw new Exception("cannot isolate");
                        Capture(name);
                    }
                    catch (Exception ex) { error = ex; }
                });
                worker.IsBackground = true;
                worker.SetApartmentState(ApartmentState.MTA);
                worker.Start();
                if (!worker.Join(30000)) throw new TimeoutException();
                CloseDesktop(desktop);
                if (error != null) { Console.Error.WriteLine(error); return 1; }
                Console.WriteLine("Passed " + passed);
                return 0;
            }
            catch (Exception ex) { Console.Error.WriteLine(ex); return 1; }
        }
    }
}
