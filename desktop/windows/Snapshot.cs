using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.IO;
using System.Text;

namespace ZeroAgent.Desktop
{
    internal sealed class Snapshot
    {
        internal readonly string Tree;
        internal readonly byte[] Png;

        internal Snapshot(Bitmap picture, string tree)
        {
            if (String.IsNullOrWhiteSpace(tree) || Encoding.UTF8.GetByteCount(tree) > 8192)
                throw new InvalidDataException();
            Tree = tree;
            using (var data = new MemoryStream())
            {
                picture.Save(data, ImageFormat.Png);
                if (data.Length > 8 * 1024 * 1024) throw new InvalidDataException();
                Png = data.ToArray();
            }
        }

        internal Bitmap Preview()
        {
            using (var data = new MemoryStream(Png))
            using (var decoded = Image.FromStream(data))
                return new Bitmap(decoded);
        }

        // Export only to a folder chosen by the user. Both names must be new.
        internal string[] Export(string directory)
        {
            var prefix = Path.Combine(directory, "window-" + Guid.NewGuid().ToString("N").Substring(0, 10));
            return WritePair(prefix);
        }

        internal string[] WritePair(string prefix)
        {
            var files = new[] { prefix + ".png", prefix + ".txt" };
            using (var image = new FileStream(files[0], FileMode.CreateNew, FileAccess.Write, FileShare.None))
            using (var text = new FileStream(files[1], FileMode.CreateNew, FileAccess.Write, FileShare.None))
            {
                var utf8 = Encoding.UTF8.GetBytes(Tree);
                text.Write(utf8, 0, utf8.Length);
                image.Write(Png, 0, Png.Length);
            }
            return files;
        }
    }
}
