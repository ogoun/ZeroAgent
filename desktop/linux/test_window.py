"""Run in the disposable Xvfb session from desktop/README.md only."""
from dataclasses import replace
from io import BytesIO
from unittest.mock import patch
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest

from PIL import Image
import gi
gi.require_version("Gtk", "3.0")
from gi.repository import GLib, Gtk
from window import Permission, Target, capture, export, inspect, open_display


class Desktop(unittest.TestCase):
    def test_permission(self):
        target = Target(10, 11, 12, "/usr/bin/demo", "Demo", (5, 6, 90, 90))
        p = Permission()
        with self.assertRaises(PermissionError):
            p.consume(target, True)
        p.grant(target)
        with self.assertRaises(PermissionError):
            p.consume(target, False)
        with self.assertRaises(PermissionError):
            p.consume(target, True)
        for key, value in dict(xid=13, pid=14, started=15, path="/bin/other", title="B", bounds=(1, 2, 3, 4)).items():
            p.grant(target)
            with self.assertRaises(PermissionError):
                p.consume(replace(target, **{key: value}), True)
        p.grant(target)
        p.consume(target, True)
        with self.assertRaises(PermissionError):
            p.consume(target, True)
        p.grant(target)
        p.block(target)
        self.assertTrue(p.blocked(replace(target, pid=15)))
        with self.assertRaises(PermissionError):
            p.consume(target, True)
        self.assertTrue(p.blocked(replace(target, path="/usr/bin/keepassxc")))

    def test_pair(self):
        self.check_window(False)

    def test_dialog(self):
        self.check_window(False, dialog=True)

    def test_password(self):
        self.check_window(True)

    def check_window(self, password, dialog=False):
        c = open_display()
        self.addCleanup(c.close)
        with self.assertRaises(PermissionError):
            inspect(c, c.screen().root.id)
        with subprocess.Popen([sys.executable, "-B", __file__, "password" if password else "sample"],
                              stdout=subprocess.PIPE, text=True) as child:
            try:
                xid = int(child.stdout.readline())
                time.sleep(0.7)
                window = inspect(c, xid)
                self.assertEqual(window.pid, child.pid)
                if dialog:
                    self.dialog(window)
                    return
                permission = Permission()
                permission.grant(window)
                if password:
                    with self.assertRaises(PermissionError):
                        capture(c, window, permission, True)
                    return
                png, tree = capture(c, window, permission, True)
                self.assertIn(b"button  30,130", tree)
                self.assertNotIn(b"9624", tree)
                self.assertNotIn(b"private-example", tree)
                im = Image.open(BytesIO(png))
                self.assertEqual(im.size, window.bounds[2:])
                self.assertEqual(im.getpixel((40, 100)), (0, 0, 128))
                if os.environ.get("BFG_TEST_EXPORT_FIXTURE") == "1":
                    files = export(Path.cwd(), (png, tree))
                    print("Fixture", files[0].parent.name)
                with tempfile.TemporaryDirectory(dir=".") as home:
                    files = export(home, (png, tree))
                    self.assertEqual(files[0].read_bytes(), png)
                    self.assertEqual(files[1].read_bytes(), tree)
                    self.assertEqual(files[0].parent.stat().st_mode & 0o777, 0o700)
                with self.assertRaises(PermissionError):
                    capture(c, window, permission, True)
            finally:
                child.terminate()

    def dialog(self, window):
        from helper import Helper
        helper = Helper()
        self.addCleanup(helper.destroy)
        helper.show()
        self.assertFalse(helper.confirm.get_visible())
        for lang in [True, False]:
            helper.ru.set_active(lang)
            helper.dark.set_active(lang)
            helper.client = open_display()
            helper.selector = process = subprocess.Popen(
                ["/usr/bin/xwininfo", "-int", "-id", str(window.xid)], stdout=subprocess.PIPE)
            process.wait(timeout=3)
            helper.selected(process, time.monotonic() + 1)
            self.assertEqual(helper.target, window)
            self.assertTrue(helper.allow.get_visible())
            self.assertFalse(helper.confirm.get_visible())
            helper.allow.set_active(True)
            self.assertTrue(helper.confirm.get_visible())
            with patch.object(Gtk.MessageDialog, "run", return_value=Gtk.ResponseType.NO if lang else Gtk.ResponseType.YES):
                helper.request()
            self.assertIsNone(helper.permission.allowed)
            self.assertEqual(helper.preview.get_visible(), not lang)
            self.assertEqual(helper.pair is None, lang)
        helper.reset()
        self.assertIsNone(helper.pair)
        helper.select(window)
        helper.forbid()
        helper.select(window)
        self.assertFalse(helper.allow.get_visible())


def fixture(password):
    window = Gtk.Window(title="Synthetic order")
    window.set_default_size(540, 300)
    content = Gtk.Fixed()
    css = Gtk.CssProvider()
    css.load_from_data(b"window { background-color: navy; } label { color: white; font: bold 36px Sans; }")
    Gtk.StyleContext.add_provider_for_screen(window.get_screen(), css, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)
    content.put(Gtk.Label(label="Order 9624"), 30, 25)
    content.put(Gtk.Button(label="Sample"), 30, 130)
    entry = Gtk.Entry()
    entry.set_visibility(not password)
    entry.set_text("private-example")
    content.put(entry, 30, 220)
    window.add(content)
    window.show_all()
    print(window.get_window().get_xid(), flush=True)
    GLib.timeout_add_seconds(20, Gtk.main_quit)
    Gtk.main()


if __name__ == "__main__":
    if os.environ.get("BFG_TEST_XVFB") != "1":
        sys.exit("Run this only in the isolated test container")
    if len(sys.argv) == 2:
        fixture(sys.argv[1] == "password")
    else:
        unittest.main(verbosity=2)
