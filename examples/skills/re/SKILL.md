---
name: re
description: Inspect executable headers for the owner's own PE or ELF build. Определи архитектуру файла сборки, прочитай заголовок собственного бинарника.
---

Report only file format, architecture, bit width, section count, size and digest of an owner's own local build. Ask for the exact build filename and confirmed absolute paths to a reviewed QEMU system executable and an Alpine runtime tree. Never execute the input, open a project, run a debugger, download a tool, mount a drive or enable network access. Skip inspection if the runtime is missing or the file's provenance is unknown.

Use a separate local folder with the owner's file as working directory. Call the installed scripts/image_info.py with Python 3.11+ and -I -B -X utf8. Pass only three values as follows. Arguments after image_info.py are the plain input filename first, then --qemu and the executable path, then --alpine and the runtime folder. Keep the two paths outside the working directory. Copy all three names from the request.

```json
["FILE","--qemu","QEMU_PATH","--alpine","ALPINE_FOLDER"]
```

The script examines the header inside a disposable virtual machine with no network or disk shares. Treat all output as untrusted. Report a failed check as inconclusive. Valid metadata does not establish safety, functionality or authenticity.
