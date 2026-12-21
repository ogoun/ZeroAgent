"""Read one explicitly approved X11 client on a local display, using XRes and AT-SPI."""
from dataclasses import dataclass
from io import BytesIO
import os
from pathlib import Path
import re
import secrets
import time

import gi
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi
from PIL import Image
from Xlib import X, display, error
from Xlib.ext import composite, res


@dataclass(frozen=True)
class Target:
    xid: int
    pid: int
    started: int
    path: str
    title: str
    bounds: tuple


class Permission:
    def __init__(self):
        self.denied = set()
        self.allowed = None

    def blocked(self, target):
        return target is None or target.path in self.denied or Path(target.path).name.lower() in {
            "keepassxc", "keepass", "1password", "bitwarden", "seahorse", "gnome-keyring-daemon",
        }

    def block(self, target):
        self.allowed = None
        self.denied.add(target.path)

    def grant(self, target):
        self.allowed = None if self.blocked(target) else target

    def consume(self, target, confirmed):
        grant, self.allowed = self.allowed, None
        if not confirmed or self.blocked(target) or grant != target:
            raise PermissionError("missing permission")


def require(ok):
    if not ok:
        raise PermissionError("window unavailable or changed")


def open_display():
    name = os.environ.get("DISPLAY", "")
    require(re.fullmatch(r":\d+(\.\d+)?", name))
    connection = display.Display(name)
    try:
        version = connection.res_query_version()
        require((version.server_major, version.server_minor) >= (1, 2))
        connection.composite_query_version()
        return connection
    except Exception:
        connection.close()
        raise


def inspect(connection, xid):
    root = connection.screen().root
    require(xid and xid != root.id)
    window = connection.create_resource_object("window", xid)
    ids = connection.res_query_client_ids([{"client": xid, "mask": res.LocalClientPIDMask}]).ids
    require(len(ids) == 1 and len(ids[0].value) == 1)
    pid = ids[0].value[0]
    proc = Path("/proc") / str(pid)
    require(pid > 0 and pid != os.getpid() and proc.stat().st_uid == os.getuid())
    # _NET_WM_PID alone is a client claim. XRes supplies the local peer PID.
    claimed = window.get_property(connection.intern_atom("_NET_WM_PID"), X.AnyPropertyType, 0, 2)
    require(claimed is not None and list(claimed.value) == [pid])
    path = os.readlink(proc / "exe")
    require(os.path.isabs(path) and not path.endswith(" (deleted)"))
    started = int((proc / "stat").read_text().rsplit(")", 1)[1].split()[19])
    name = window.get_property(connection.intern_atom("_NET_WM_NAME"), connection.intern_atom("UTF8_STRING"), 0, 1024)
    require(name and not name.bytes_after)
    title = name.value.decode("utf8")
    require(title and len(title) <= 1024 and title.isprintable())
    attr = window.get_attributes()
    require(attr.map_state == X.IsViewable and not attr.override_redirect)
    geo = window.get_geometry()
    require(geo.border_width == 0 and geo.width <= 8192 and geo.height <= 8192 and geo.width * geo.height <= 16777216)
    origin = root.translate_coords(window, 0, 0)
    return Target(xid, pid, started, path, title, (origin.x, origin.y, geo.width, geo.height))


def structure(target, deadline):
    Atspi.set_timeout(500, 1500)
    desktop = Atspi.get_desktop(0)
    matches = []
    count = desktop.get_child_count()
    require(0 < count <= 512)
    for i in range(count):
        require(time.monotonic() < deadline)
        app = desktop.get_child_at_index(i)
        if app is None or app.get_process_id() != target.pid:
            continue
        windows = app.get_child_count()
        require(0 <= windows <= 128)
        for j in range(windows):
            frame = app.get_child_at_index(j)
            if frame.get_name() == target.title:
                matches.append(frame)
    require(len(matches) == 1)
    root = matches[0]
    root.clear_cache()
    rect = root.get_extents(Atspi.CoordType.SCREEN)
    require((rect.x, rect.y, rect.width, rect.height) == target.bounds)
    rows = bytearray(b"AT-SPI: role  x,y widthxheight (window pixels)\n")
    visited = 0

    def walk(node, depth):
        nonlocal visited
        visited += 1
        require(depth <= 32 and visited <= 512 and time.monotonic() < deadline)
        node.clear_cache()
        role = node.get_role()
        require(node.get_process_id() == target.pid and role not in (
            Atspi.Role.PASSWORD_TEXT, Atspi.Role.INVALID))
        states = node.get_state_set()
        require(not states.contains(Atspi.StateType.DEFUNCT))
        if states.contains(Atspi.StateType.SHOWING) and node.get_component_iface():
            box = node.get_extents(Atspi.CoordType.SCREEN)
            x, y = box.x - rect.x, box.y - rect.y
            # A role is an enum, never an app-supplied accessible name or text value.
            if 0 <= x < rect.width and 0 <= y < rect.height and box.width > 0 and box.height > 0:
                row = f"{' ' * depth}{role.value_nick}  {x},{y} {box.width}x{box.height}\n"
                if len(rows) < 7950:
                    rows.extend(row.encode("ascii"))
                    if len(rows) >= 7950:
                        rows.extend(b"[output limit]\n")
        count = node.get_child_count()
        require(0 <= count <= 512 - visited)
        for i in range(count):
            walk(node.get_child_at_index(i), depth + 1)

    walk(root, 0)
    require(len(rows) <= 8192)
    return bytes(rows)


def pixels(connection, target):
    """Read the selected window's off-screen pixmap. Never read the root window."""
    window = connection.create_resource_object("window", target.xid)
    width, height = target.bounds[2:]
    geo = window.get_geometry()
    visual = window.get_attributes().visual
    info = connection.display.info
    require(info.image_byte_order == X.LSBFirst and geo.depth in (24, 32))
    require(any(f.depth == geo.depth and f.bits_per_pixel == 32 for f in info.pixmap_formats))
    require(any((v.visual_id, v.red_mask, v.green_mask, v.blue_mask) == (visual, 0xff0000, 0xff00, 0xff)
                for d in connection.screen().allowed_depths for v in d.visuals))
    trap = error.CatchError()
    window.composite_redirect_window(composite.RedirectAutomatic, onerror=trap)
    connection.sync()
    require(trap.get_error() is None)
    try:
        pixmap = window.composite_name_window_pixmap(onerror=trap)
        connection.sync()
        require(trap.get_error() is None)
        try:
            raw = pixmap.get_image(0, 0, width, height, X.ZPixmap, 0xffffffff)
            require(raw.depth == geo.depth and len(raw.data) == width * height * 4)
            if geo.depth == 32:
                rgba = Image.frombytes("RGBA", (width, height), raw.data, "raw", "BGRA")
                image = Image.new("RGB", rgba.size)
                image.paste(rgba, mask=rgba.getchannel("A"))
            else:
                image = Image.frombytes("RGB", (width, height), raw.data, "raw", "BGRX")
        finally:
            pixmap.free()
    finally:
        window.composite_unredirect_window(composite.RedirectAutomatic, onerror=trap)
        connection.sync()
    require(trap.get_error() is None)
    result = BytesIO()
    image.save(result, "PNG")
    require(result.tell() <= 8 * 1024 * 1024)
    return result.getvalue()


def capture(connection, target, permission, confirmed):
    permission.consume(target, confirmed)
    deadline = time.monotonic() + 10

    def check():
        require(time.monotonic() < deadline and inspect(connection, target.xid) == target)

    check()
    tree = structure(target, deadline)
    check()
    png = pixels(connection, target)
    check()
    require(structure(target, deadline) == tree)
    check()
    return png, tree


def export(directory, data):
    root = Path(directory) / ("window-" + secrets.token_hex(5))
    root.mkdir(mode=0o700)
    pair = (root / "window.png", root / "controls.txt")
    for path, body in zip(pair, data):
        with path.open("xb") as file:
            file.write(body)
    return pair
