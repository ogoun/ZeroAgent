"""Disposable SSH/SFTP + Chromium. No host configuration, shell or real login."""
import argparse
import contextlib
import hashlib
import io
import json
import logging
import os
from pathlib import Path
import secrets
import socket
import subprocess
import tempfile
import threading

from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
import paramiko as ssh
from playwright.sync_api import sync_playwright, expect

DIR = "ZeroAgent-Operator"
EXE = "bfg.exe" if os.name == "nt" else "bfg"
FILE = DIR + "/" + EXE
logging.getLogger("paramiko").disabled = True
logging.getLogger("paramiko.transport").disabled = True


def key_pair():
    key = Ed25519PrivateKey.generate()
    data = key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.OpenSSH,
                             serialization.NoEncryption())
    return ssh.Ed25519Key.from_private_key(io.StringIO(data.decode())), data


def check(ok, reason):
    if not ok:
        raise AssertionError(reason)


class Files(ssh.SFTPServerInterface):
    """Only the new directory in this test and one regular file beneath it."""

    def mkdir(self, path, attr):
        if path != DIR:
            return ssh.SFTP_PERMISSION_DENIED
        try:
            self.folder.mkdir()
            return ssh.SFTP_OK
        except FileExistsError:
            return ssh.SFTP_FAILURE

    def chattr(self, path, attr):
        return ssh.SFTP_OK if path == DIR else ssh.SFTP_PERMISSION_DENIED

    def rmdir(self, path):
        if path == DIR:
            self.folder.rmdir()
            return ssh.SFTP_OK
        return ssh.SFTP_PERMISSION_DENIED

    def remove(self, path):
        if path == FILE:
            (self.folder / EXE).unlink()
            return ssh.SFTP_OK
        return ssh.SFTP_PERMISSION_DENIED

    def open(self, path, flags, attr):
        if path != FILE:
            return ssh.SFTP_PERMISSION_DENIED
        handle = ssh.SFTPHandle(flags)
        if flags & os.O_WRONLY and flags & os.O_EXCL:
            handle.writefile = (self.folder / EXE).open("xb")
        elif flags == os.O_RDONLY:
            handle.readfile = io.BytesIO(b"short transfer") if self.short() else (self.folder / EXE).open("rb")
        else:
            return ssh.SFTP_PERMISSION_DENIED
        return handle


class Host(ssh.ServerInterface):
    def __init__(self, base, agent, env, password, identity, method):
        self.base, self.agent, self.env = base, agent, env
        self.password, self.identity, self.method = password, identity, method
        self.attempts = self.enrolled = 0
        self.truncate = False

    def get_allowed_auths(self, username):
        return self.method

    def check_auth_password(self, username, password):
        self.attempts += 1
        if self.method == "password" and username == "fixture" and password == self.password:
            return ssh.AUTH_SUCCESSFUL
        return ssh.AUTH_FAILED

    def check_auth_publickey(self, username, key):
        self.attempts += 1
        if self.method == "publickey" and username == "fixture" and key == self.identity:
            return ssh.AUTH_SUCCESSFUL
        return ssh.AUTH_FAILED

    def check_channel_request(self, kind, chanid):
        return ssh.OPEN_SUCCEEDED if kind == "session" else ssh.OPEN_FAILED_ADMINISTRATIVELY_PROHIBITED

    def check_channel_exec_request(self, channel, command):
        path = (".\\" + FILE.replace("/", "\\")) if os.name == "nt" else "./" + FILE
        if command != f"{path} operator join --agent {self.agent}".encode():
            return False
        threading.Thread(target=self.complete, args=(channel,), daemon=True).start()
        return True

    def complete(self, channel):
        data = bytearray()
        channel.settimeout(15)
        while len(data) < 12291:
            chunk = channel.recv(4096)
            if not chunk:
                break
            data.extend(chunk)
        local = self.base / DIR / EXE
        if os.name != "nt":
            local.chmod(0o700)
        if hashlib.sha256(local.read_bytes()).digest() != self.digest:
            channel.send_exit_status(1)
            return
        result = subprocess.run([local, "operator", "join", "--agent", self.agent],
                                env=self.env, cwd=self.base, input=bytes(data),
                                timeout=25, capture_output=True)
        self.enrolled += int(result.returncode == 0)
        # A committed registration must survive a missing exit status.
        if self.method == "password":
            channel.send_exit_status(result.returncode)
        channel.close()


@contextlib.contextmanager
def serve(host, host_key):
    class TemporaryFiles(Files):
        folder = host.base / DIR

        def short(self):
            return host.truncate

    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        sock.listen(2)
        sock.settimeout(.2)
        stop = threading.Event()

        def run():
            while not stop.is_set():
                try:
                    client, _ = sock.accept()
                except TimeoutError:
                    continue
                with client, ssh.Transport(client) as tx:
                    tx.add_server_key(host_key)
                    tx.set_subsystem_handler("sftp", ssh.SFTPServer, TemporaryFiles)
                    try:
                        tx.start_server(server=host)
                        channels = []
                        while tx.is_active() and not stop.is_set():
                            channel = tx.accept(.1)
                            if channel:
                                channels.append(channel)
                    except (ssh.SSHException, EOFError, OSError):
                        pass

        worker = threading.Thread(target=run, daemon=True)
        worker.start()
        try:
            yield f"127.0.0.1:{sock.getsockname()[1]}"
        finally:
            stop.set()
            worker.join(3)


def scenario(page, app, binary, root, env):
    def button(box, title):
        return box.get_by_role("button", name=title, exact=True)

    page.set_default_timeout(12000)
    page.goto(app.stdout.readline().decode().strip())
    import re
    pin = re.search(rb"\d{8}", app.stdout.readline()).group().decode()
    page.get_by_label("Одноразовый код").fill(pin)
    button(page, "Подключиться →").click()
    expect(page.locator(".badge")).to_have_text("Готов к работе")
    menu = page.get_by_label("Меню", exact=True)
    if menu.is_visible():
        menu.click()
    button(page, "Настройки").click()
    settings = page.get_by_role("dialog", name="Настройки", exact=True)
    button(settings, "Узлы").click()
    nodes = page.get_by_role("dialog", name="Узлы", exact=True)
    nodes.get_by_label("Адрес и порт агента").fill("127.0.0.1:0")
    button(nodes, "Включить приём").click()
    button(nodes, "Подтвердить").click()
    agent = nodes.get_by_text("Приём включён").text_content().split(" · ")[1]
    digest = hashlib.sha256(binary.read_bytes()).digest()
    password = secrets.token_urlsafe(27)
    identity, private = key_pair()
    for method in ("password", "publickey"):
        base = root / method
        base.mkdir()
        host_key, _ = key_pair()
        host = Host(base, agent, {**env, "ZA_HOME": str(base/"profile")}, password, identity, method)
        host.digest = digest
        with serve(host, host_key) as address:
            d = page.get_by_role("dialog", name="Установка по SSH")
            alias = "lab-" + method

            def submit(pin, target):
                if not d.is_visible():
                    button(nodes, "Установить по SSH").click()
                d.get_by_label("Имя узла").fill(target)
                d.get_by_label("Адрес SSH с портом").fill(address)
                d.get_by_label("Логин").fill("fixture")
                d.get_by_label("Отпечаток ключа хоста Ed25519").fill(pin)
                if method == "password":
                    d.get_by_label("Пароль", exact=True).fill(password)
                else:
                    button(d, "Ключ").click()
                    d.locator("input[type=file]").set_input_files({
                        "name": "fixture", "mimeType": "text/plain", "buffer": private})
                check(d.evaluate("x=>x.scrollWidth<=x.clientWidth+1"), "horizontal scroll")
                button(d, "Проверить параметры").click()
                expect(button(d, "Назад")).to_be_focused()
                button(d, "Установить").click()

            submit(identity.fingerprint, alias)
            expect(d.get_by_role("alert")).to_contain_text("отпечаток")
            check(host.attempts == 0, "authentication before host verification")
            check(d.locator("input[type=password]").evaluate_all("a=>a.every(x=>!x.value)"),
                  "password retained")
            check(d.locator("input[type=file]").evaluate("x=>!x.files.length"), "key retained")
            if method == "password":
                host.truncate = True
                submit(host_key.fingerprint, alias)
                expect(d.get_by_role("alert")).to_contain_text("проверка файла", timeout=60000)
                check(not (base / DIR).exists() and host.enrolled == 0, "partial installation")
                host.truncate = False
            submit(host_key.fingerprint, alias)
            expect(button(d, "Готово")).to_be_visible(timeout=90000)
            check(host.enrolled == 1, "wrong enrollment count")
            button(d, "Готово").click()
            expect(nodes.get_by_text(alias, exact=False).first).to_be_visible()
            submit(host_key.fingerprint, "duplicate")
            expect(d.get_by_role("alert")).to_contain_text("каталог")
            check(host.enrolled == 1, "registered twice")
            check(hashlib.sha256((base/FILE).read_bytes()).digest() == digest, "file replaced")
            page.keyboard.press("Escape")
            expect(d).to_have_count(0)
            expect(nodes).not_to_contain_text("duplicate")
            view = page.evaluate("JSON.stringify([localStorage,sessionStorage,document.body.innerText])")
            check(password not in view and private.decode() not in view, "secret exposed")
    return password.encode(), private.splitlines()[1], address.encode()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--chromium", type=Path, required=True)
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    target = Path(__file__).resolve().parents[1] / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target, prefix="install-") as work, sync_playwright() as pw:
        root = Path(work)
        cwd = root / "project"
        cwd.mkdir()
        env = {k: v for k, v in os.environ.items() if not k.startswith(("ZA_", "ZAM_", "LLAMA_"))}
        env.update(TEMP=work, TMP=work, TMPDIR=work, ZA_HOME=str(root/"agent"))
        browser = pw.chromium.launch(executable_path=str(args.chromium), headless=True,
                                     args=["--no-proxy-server","--disable-background-networking"])
        try:
            page = browser.new_page(viewport={"width":390, "height":760})
            with subprocess.Popen([binary, "ui"], cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                                  stderr=subprocess.PIPE, stdout=subprocess.PIPE) as app:
                try:
                    markers = scenario(page, app, binary, root, env)
                finally:
                    if app.poll() is None:
                        app.terminate()
                    out, err = app.communicate(timeout=10)
        finally:
            browser.close()
        for marker in markers:
            check(marker not in out + err, "secret in terminal")
            for folder in (root/"agent", cwd):
                for f in folder.rglob("*"):
                    if f.is_file():
                        check(marker not in f.read_bytes(), "secret persisted")
        print(json.dumps(dict(width=390, auth=["password","ed25519"], refused_host=True,
                              refused_replace=True, rollback=True, lost_status=True, clean=True,
                              sha256=hashlib.sha256(binary.read_bytes()).hexdigest())))


if __name__ == "__main__":
    main()
