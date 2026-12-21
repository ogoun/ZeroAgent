#!/usr/bin/python3 -I
"""Interactive X11 helper. Arguments cannot select a window or authorize capture."""
import os
from pathlib import Path
import re
import subprocess
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gi
gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Gdk, GdkPixbuf, GLib, Gtk
from window import Permission, capture, export, inspect, open_display


class Helper(Gtk.Window):
    def __init__(self):
        super().__init__(title="ZeroAgent Desktop")
        self.set_border_width(18)
        self.permission = Permission()
        self.target = self.pair = self.paths = self.client = self.selector = None
        self.ru = Gtk.CheckButton(label="Русский")
        self.dark = Gtk.CheckButton(label="Dark")
        self.box = box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        self.add(box)
        buttons = Gtk.Box(spacing=10)
        box.add(buttons)
        self.pick = self.button(buttons, self.choose)
        self.block = self.button(buttons, self.forbid)
        self.clear = self.button(buttons, self.reset)
        buttons.add(self.ru)
        buttons.add(self.dark)
        self.status = Gtk.Label(xalign=0, wrap=True, max_width_chars=78)
        self.status.set_size_request(540, -1)
        box.add(self.status)
        self.details = Gtk.Label(xalign=0, wrap=True, max_width_chars=78, selectable=True)
        box.add(self.details)
        grant = Gtk.Box(spacing=10)
        box.add(grant)
        self.allow = Gtk.CheckButton()
        grant.add(self.allow)
        self.confirm = self.button(grant, self.request)
        self.preview = Gtk.Box(spacing=8)
        box.add(self.preview)
        self.image = Gtk.Image()
        self.preview.add(self.image)
        scroll = Gtk.ScrolledWindow()
        scroll.set_size_request(290, 300)
        self.tree = Gtk.Label(xalign=0, yalign=0, selectable=True)
        scroll.add(self.tree)
        self.preview.add(scroll)
        self.save = self.button(box, self.save_pair)
        self.drag = Gtk.Button()
        self.drag.drag_source_set(Gdk.ModifierType.BUTTON1_MASK, [], Gdk.DragAction.COPY)
        self.drag.drag_source_add_uri_targets()
        self.drag.connect("drag-data-get", self.drag_data)
        box.add(self.drag)
        self.ru.connect("toggled", self.labels)
        self.dark.connect("toggled", lambda btn: Gtk.Settings.get_default().set_property(
            "gtk-application-prefer-dark-theme", btn.get_active()))
        self.allow.connect("toggled", self.grant)
        self.connect("key-press-event", self.escape)
        self.connect("destroy", self.reset)
        box.show_all()
        self.labels()

    @staticmethod
    def button(row, action):
        button = Gtk.Button()
        button.connect("clicked", action)
        row.add(button)
        return button

    def tr(self, en, ru):
        return ru if self.ru.get_active() else en

    def labels(self, *_):
        self.dark.set_label(self.tr("Dark", "Тёмная тема"))
        self.pick.set_label(self.tr("Select a window", "Выбрать окно"))
        self.block.set_label(self.tr("Block this app", "Запретить приложение"))
        self.clear.set_label(self.tr("Clear (Esc)", "Очистить (Esc)"))
        self.allow.set_label(self.tr("Allow this app once", "Разрешить один раз для этого приложения"))
        self.confirm.set_label(self.tr("Capture…", "Сделать снимок…"))
        self.save.set_label(self.tr("Save PNG and TXT…", "Сохранить PNG и TXT…"))
        self.drag.set_label(self.tr("Drag both files to bfg", "Перетащите оба файла в bfg"))
        self.reset()

    def escape(self, _, event):
        if event.keyval == Gdk.KEY_Escape:
            self.reset()
            return True
        return False

    def reset(self, *_):
        if self.selector is not None:
            if self.selector.poll() is None:
                self.selector.terminate()
            self.selector.communicate()
            self.selector = None
        if self.client is not None:
            self.client.close()
            self.client = None
        self.permission.grant(None)
        self.target = self.paths = self.pair = None
        self.allow.set_active(False)
        self.image.clear()
        self.tree.set_text("")
        self.details.set_text("")
        self.pick.set_sensitive(True)
        for widget in (self.block, self.clear, self.allow, self.confirm, self.details,
                       self.save, self.drag, self.preview):
            widget.hide()
        self.status.set_text(self.tr("Select an X11 window. Nothing is sent automatically.",
                                     "Выберите окно X11. Автоматической отправки нет."))
        self.resize(1, 1)

    def failed(self):
        self.reset()
        self.status.set_text(self.tr("Window changed, protected, too large or unavailable. Check X11 and accessibility.",
                                     "Окно изменилось, защищено, слишком велико или недоступно. Проверьте X11 и службу доступности."))

    def choose(self, *_):
        self.reset()
        try:
            self.client = open_display()
            self.pick.set_sensitive(False)
            self.clear.show()
            self.status.set_text(self.tr("Click the window to inspect within 20 seconds.",
                                         "Щёлкните по нужному окну в течение 20 секунд."))
            self.selector = subprocess.Popen(
                ["/usr/bin/xwininfo", "-int"], env=dict(os.environ, LC_ALL="C"),
                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL)
            GLib.timeout_add(100, self.selected, self.selector, time.monotonic() + 20)
        except Exception:
            self.failed()

    def selected(self, child, deadline):
        if child is not self.selector:
            return False
        if child.poll() is None and time.monotonic() < deadline:
            return True
        try:
            if child.returncode != 0:
                raise ValueError()
            output, _ = child.communicate()
            self.selector = None
            xid = int(re.search(rb"xwininfo: Window id: (\d+)\b", output)[1])
            self.select(inspect(self.client, xid))
        except Exception:
            self.failed()
        return False

    def select(self, target):
        self.target = target
        self.pick.set_sensitive(True)
        self.clear.show()
        self.details.set_text(target.path + "\n" + target.title)
        self.details.show()
        if self.permission.blocked(target):
            self.status.set_text(self.tr("This application is blocked.", "Это приложение запрещено."))
        else:
            self.status.set_text(self.tr("Check the executable and title before granting permission.",
                                         "Сверьте путь и заголовок перед выдачей разрешения."))
            self.block.show()
            self.allow.show()

    def forbid(self, *_):
        self.permission.block(self.target)
        self.reset()
        self.status.set_text(self.tr("Blocked until you close this helper.",
                                     "Приложение запрещено до закрытия помощника."))

    def grant(self, button):
        self.permission.grant(self.target if button.get_active() else None)
        self.confirm.set_visible(self.permission.allowed is not None)

    def request(self, *_):
        if not self.allow.get_active() or self.target is None:
            return
        dialog = Gtk.MessageDialog(transient_for=self, modal=True, message_type=Gtk.MessageType.WARNING,
                                   buttons=Gtk.ButtonsType.YES_NO, text=self.tr(
                                       "Capture the window and its UI structure once? Check for sensitive content.",
                                       "Сделать один снимок окна и структуры интерфейса? Проверьте, нет ли личных данных."))
        dialog.format_secondary_text(self.details.get_text())
        dialog.set_default_response(Gtk.ResponseType.NO)
        response = dialog.run()
        dialog.destroy()
        if response != Gtk.ResponseType.YES:
            self.reset()
            return
        try:
            pair = capture(self.client, self.target, self.permission, True)
            self.reset()
            self.pair = pair
            loader = GdkPixbuf.PixbufLoader.new_with_type("png")
            loader.write(pair[0])
            loader.close()
            pix = loader.get_pixbuf()
            scale = min(1, 560 / pix.get_width(), 420 / pix.get_height())
            self.image.set_from_pixbuf(pix.scale_simple(max(1, round(pix.get_width() * scale)),
                                                       max(1, round(pix.get_height() * scale)),
                                                       GdkPixbuf.InterpType.BILINEAR))
            self.tree.set_text(pair[1].decode("utf8"))
            self.preview.show()
            self.save.show()
            self.clear.show()
            self.status.set_text(self.tr("Review both previews. Saving creates two files in a new private folder.",
                                         "Проверьте оба предпросмотра. Сохранение создаст два файла в новой личной папке."))
        except Exception:
            self.failed()

    def save_pair(self, *_):
        dialog = Gtk.FileChooserDialog(title=self.save.get_label(), transient_for=self, modal=True,
                                       action=Gtk.FileChooserAction.SELECT_FOLDER)
        dialog.add_buttons(self.tr("Cancel", "Отмена"), Gtk.ResponseType.CANCEL,
                           self.tr("Save", "Сохранить"), Gtk.ResponseType.OK)
        dialog.set_local_only(True)
        response = dialog.run()
        folder = dialog.get_filename()
        dialog.destroy()
        if response == Gtk.ResponseType.OK and folder:
            try:
                self.paths = export(folder, self.pair)
                self.save.hide()
                self.details.set_text(str(self.paths[0].parent))
                self.details.show()
                self.drag.show()
                self.status.set_text(self.tr("Drop both files in the bfg message box. Saved files remain on disk.",
                                             "Перетащите файлы в поле сообщения bfg. Файлы останутся на диске."))
            except OSError:
                self.status.set_text(self.tr("Save failed. Check the destination.", "Ошибка сохранения. Проверьте папку."))

    def drag_data(self, widget, context, selection, info, stamp):
        if self.paths:
            selection.set_uris([path.as_uri() for path in self.paths])


if __name__ == "__main__":
    if len(sys.argv) != 1:
        sys.exit(2)
    helper = Helper()
    helper.connect("destroy", Gtk.main_quit)
    helper.show()
    Gtk.main()
