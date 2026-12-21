# Share a single application window with ZeroAgent

[Русский](README.ru.md) · [ZeroAgent](../README.md)

Use the optional desktop helper when you want the local vision model to see **one window and its controls**. To share an existing screenshot, paste it into `bfg ui` or drop the file directly into the message box.

## Windows

If the helper is installed, run `za-desktop-helper`. To build the standalone program on Windows x64 with .NET Framework 4.8, run these commands from the repository root in PowerShell.

```powershell
.\scripts\build-desktop.ps1
.\target\desktop\za-desktop-helper.exe
```

Hold **Drag onto a window** and release over the desired window. Check the executable and title. Choose **Allow this app once** and **Review capture…**. The confirmation defaults to No. The helper uses UI Automation and asks the selected window to draw itself. Some applications render a blank image. Check the preview.

## Linux

Use a local X11 display with XRes, XComposite, the AT-SPI accessibility service and an accessible application. For Debian 13, install the following optional dependencies and launch the helper from the repository root.

```sh
sudo apt install python3-gi python3-xlib python3-pil gir1.2-gtk-3.0 gir1.2-atspi-2.0 at-spi2-core x11-utils librsvg2-common shared-mime-info
/usr/bin/python3 -I desktop/linux/helper.py
```

Click **Select a window** and click its content within 20 seconds. Check the executable and title, enable **Allow this app once** and confirm **Capture…**. The helper requires a local process with a matching X11 client ID, process ID, accessible window title and geometry. Native Wayland windows are unsupported.

## Review and send

1. Check both panes. The PNG shows the selected window. The text lists control roles and their positions relative to its top left corner. Text field values are omitted from this list. **Pixels may still reveal private information.** A reported password control blocks capture. Applications can omit this information.
2. Select **Save PNG and TXT…** and choose a private location. Drag **Drag both files to bfg** to the message box or select the two files with the paperclip. Ask, for example, “What error is visible and where is the button to retry?” Review the draft, then send it.
3. **Esc** clears the selection or preview. Saved files stay on disk. Remove them when no longer needed. No screenshot is attached, sent to a model or indexed in memory automatically.

**Block this app** denies all instances at the selected executable path until you close the helper. Built-in denials cover several credential and password programs. A new capture always needs a new grant and confirmation, including when `bfg` uses auto mode. Changes to the selected window's identity, title, size or position invalidate the request. The helper has no command to read a window by ID, operate another application or continuously record the screen.

Limits per snapshot are 8 MiB for PNG, 8,192 pixels per side, 16,777,216 pixels total and 8 KiB for the structure. Trees over 512 controls or 32 levels deep are rejected. The text may end with an output limit notice. Use a smaller window if needed.

## Isolated tests

PowerShell `.\scripts\build-desktop.ps1 -Test` builds an independent test executable and runs a synthetic fixture on a separate desktop. The Linux tests use a private virtual display in a disposable container. Run the following from the repository root.

```sh
docker build -t za-desktop-tests desktop/linux
docker run --rm --network=none --cap-drop=ALL --security-opt=no-new-privileges \
  --read-only --tmpfs /tmp:size=64m,mode=1777 --tmpfs /work:size=8m,uid=65534,gid=65534 \
  -v "$PWD/desktop/linux:/src:ro" -w /work -e BFG_TEST_XVFB=1 -e G_DEBUG=fatal-warnings \
  za-desktop-tests dbus-run-session -- xvfb-run -a python3 -B /src/test_window.py
```

For the Windows browser test, use the generated `Pair` name as `BFG_TEST_DESKTOP` and run the “desktop helper paired drop” tests in [web/images.spec.js](../web/images.spec.js) from the web directory. The live test also requires `BFG_TEST_LLAMA` for the local vision endpoint.
