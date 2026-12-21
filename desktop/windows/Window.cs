// Optional interactive helper. No IPC, background service or capture arguments.
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Imaging;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Windows.Automation;

namespace ZeroAgent.Desktop
{
    internal sealed class Target
    {
        internal readonly IntPtr Handle;
        internal readonly int Pid;
        internal readonly long Started;
        internal readonly string Exe, Title;
        internal readonly Rectangle Bounds;

        internal Target(IntPtr handle, int pid, long started, string exe, string title, Rectangle bounds)
        {
            Handle = handle;
            Pid = pid;
            Started = started;
            Exe = exe;
            Title = title;
            Bounds = bounds;
        }

        internal bool Same(Target other)
        {
            return other != null && Handle == other.Handle && Pid == other.Pid &&
                Started == other.Started && Exe == other.Exe &&
                Title == other.Title && Bounds == other.Bounds;
        }
    }

    internal sealed class Permission
    {
        static readonly HashSet<string> Credentials = new HashSet<string>(StringComparer.OrdinalIgnoreCase)
        {
            "CredentialUIBroker.exe", "LogonUI.exe", "consent.exe", "KeePass.exe",
            "KeePassXC.exe", "1Password.exe", "Bitwarden.exe", "Dashlane.exe"
        };

        // Local additions apply to all instances at this path until the helper exits.
        internal readonly SortedSet<string> Denied = new SortedSet<string>(StringComparer.OrdinalIgnoreCase);
        Target allowed;

        internal bool Blocked(Target target)
        {
            return target == null || Denied.Contains(target.Exe) || Credentials.Contains(Path.GetFileName(target.Exe));
        }

        internal void Grant(Target target)
        {
            allowed = Blocked(target) ? null : target;
        }

        internal void Block(Target target)
        {
            Denied.Add(target.Exe);
            allowed = null;
        }

        internal void Consume(Target current, bool confirmed)
        {
            Target grant = allowed;
            allowed = null;
            if (!confirmed || Blocked(current) || grant == null || !grant.Same(current))
                throw new UnauthorizedAccessException();
        }
    }

    internal static class Window
    {
        [StructLayout(LayoutKind.Sequential)]
        struct Edges { public int Left, Top, Right, Bottom; }
        [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(Point point);
        [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr handle, uint flags);
        [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr handle, out int pid);
        [DllImport("user32.dll")] static extern bool IsIconic(IntPtr handle);
        [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr handle);
        [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr handle, out Edges edges);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)]
        static extern int GetWindowText(IntPtr handle, StringBuilder title, int count);
        [DllImport("user32.dll")] static extern bool GetWindowDisplayAffinity(IntPtr handle, out uint affinity);
        [DllImport("user32.dll")] static extern IntPtr GetShellWindow();
        [DllImport("user32.dll")] static extern IntPtr GetDesktopWindow();
        [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr handle, IntPtr dc, uint flags);
        [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr handle, int attribute, out int value, int size);

        internal static Target Pick(Point point)
        {
            return Inspect(GetAncestor(WindowFromPoint(point), 2)); // GA_ROOT
        }

        internal static Target Inspect(IntPtr handle)
        {
            int pid, cloaked;
            uint affinity;
            Edges edges;
            if (handle == IntPtr.Zero || handle == GetDesktopWindow() || handle == GetShellWindow() ||
                GetAncestor(handle, 2) != handle || !IsWindowVisible(handle) || IsIconic(handle) ||
                DwmGetWindowAttribute(handle, 14, out cloaked, 4) != 0 || cloaked != 0 ||
                !GetWindowDisplayAffinity(handle, out affinity) || affinity != 0 ||
                GetWindowThreadProcessId(handle, out pid) == 0 || !GetWindowRect(handle, out edges))
                throw new UnauthorizedAccessException();
            var size = Rectangle.FromLTRB(edges.Left, edges.Top, edges.Right, edges.Bottom);
            if (size.Width < 1 || size.Height < 1 || size.Width > 8192 || size.Height > 8192 ||
                (long)size.Width * size.Height > 16777216) throw new InvalidDataException();
            using (var self = Process.GetCurrentProcess())
            using (var app = Process.GetProcessById(pid))
            {
                if (pid == self.Id || self.SessionId != app.SessionId) throw new UnauthorizedAccessException();
                string path = app.MainModule.FileName;
                var title = new StringBuilder(1025);
                int n = GetWindowText(handle, title, title.Capacity);
                if (n <= 0 || n >= title.Capacity - 1 || !Path.IsPathRooted(path)) throw new InvalidDataException();
                return new Target(handle, pid, app.StartTime.ToUniversalTime().Ticks, path, title.ToString(), size);
            }
        }

        // Never substitute a desktop rectangle, even for applications with a blank preview.
        internal static Bitmap Paint(Target target)
        {
            Bitmap pixels = new Bitmap(target.Bounds.Width, target.Bounds.Height, PixelFormat.Format24bppRgb);
            try
            {
                using (var graphics = Graphics.FromImage(pixels))
                {
                    var dc = graphics.GetHdc();
                    try
                    {
                        if (!PrintWindow(target.Handle, dc, 2)) throw new InvalidDataException();
                    }
                    finally { graphics.ReleaseHdc(dc); }
                }
                return pixels;
            }
            catch { pixels.Dispose(); throw; }
        }

        internal static Snapshot Capture(Target target, Permission permission, bool confirmed)
        {
            permission.Consume(target, confirmed);
            EnsureCurrent(target);
            string structure = Controls(target);
            EnsureCurrent(target);
            using (var picture = Paint(target))
            {
                EnsureCurrent(target);
                string after = Controls(target);
                EnsureCurrent(target);
                if (structure != after) throw new InvalidDataException();
                return new Snapshot(picture, structure);
            }
        }

        static void EnsureCurrent(Target target)
        {
            if (!target.Same(Inspect(target.Handle))) throw new UnauthorizedAccessException();
        }

        internal static string Controls(Target target)
        {
            var root = AutomationElement.FromHandle(target.Handle);
            if (root == null || root.Current.NativeWindowHandle != target.Handle.ToInt32())
                throw new InvalidDataException();
            var text = new StringBuilder("UI Automation: role  x,y widthxheight (window pixels)\r\n");
            int remaining = 512;
            Visit(root, target, 0, text, ref remaining);
            return text.ToString();
        }

        static void Visit(AutomationElement node, Target target, int depth, StringBuilder text, ref int remaining)
        {
            if (depth > 32 || --remaining < 0) throw new InvalidDataException();
            var info = node.Current;
            if (info.ProcessId != target.Pid || info.IsPassword) throw new UnauthorizedAccessException();
            // No names, values, text patterns, identifiers or absolute screen coordinates.
            System.Windows.Rect rect;
            try { rect = info.BoundingRectangle; }
            catch (InvalidOperationException)
            {
                // Some non-client controls (e.g. the title bar on a test desktop)
                // have no geometry. Still check permissions for all descendants.
                rect = System.Windows.Rect.Empty;
            }
            if (!rect.IsEmpty && !info.IsOffscreen && text.Length < 7950)
            {
                var visible = Rectangle.Intersect(target.Bounds,
                    new Rectangle((int)rect.X, (int)rect.Y, (int)rect.Width, (int)rect.Height));
                if (visible.Width > 0 && visible.Height > 0)
                {
                    var role = info.ControlType.ProgrammaticName.Replace("ControlType.", "");
                    text.Append(' ', depth).Append(role).AppendFormat("  {0},{1} {2}x{3}{4}\r\n",
                        visible.X - target.Bounds.X, visible.Y - target.Bounds.Y,
                        visible.Width, visible.Height, info.IsEnabled ? "" : " disabled");
                    if (text.Length >= 7950) text.Append("[output limit]\r\n");
                }
            }
            var tree = TreeWalker.ControlViewWalker;
            for (var child = tree.GetFirstChild(node); child != null; child = tree.GetNextSibling(child))
                Visit(child, target, depth + 1, text, ref remaining);
        }
    }
}
