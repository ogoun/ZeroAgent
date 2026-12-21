# Verify the format of your own build

[Documentation](../README.md) · **English** · [Русский](../build-info.md)

The `re` package lets you find out which architecture your file was built for. Install it in the project with the `bfg skills install re` command. For example, write to the agent "/re Determine the architecture of my hello.exe from the samples directory" and specify the paths to QEMU and to the Alpine directory.

You need Python 3.11 or later, a local copy of QEMU system x86_64, and a [prepared Alpine virt x86_64 directory](linux-guest.md). `boot/vmlinuz-virt`, `bin/busybox`, and `lib/ld-musl-x86_64.so.1` are used from Alpine. Check the origin of these files. Keep them separate from the samples. The skill installer downloads nothing.

## Windows example

Place a copy of your build in the `samples` subdirectory. Specify existing absolute paths in the first two lines. Run the commands from the project root.

```powershell
$qemu = 'D:\vm\qemu\qemu-system-x86_64.exe'
$alpine = 'D:\vm\alpine'
$inspect = (Resolve-Path .zero-agent/skills/re/scripts/image_info.py).Path
Push-Location samples
try {
    python -I -B -X utf8 $inspect hello.exe --qemu $qemu --alpine $alpine
} finally {
    Pop-Location
}
```

The script accepts a single regular file in the current directory, up to 64 MiB. Use a Latin-character name without spaces or path separators. Links are not accepted. The guest system boots into memory without a network or shared disks. The script transfers a read-only copy there and parses up to 64 KiB from the beginning of the file. It does not run the build.

The JSON will contain the PE or ELF format, bitness, architecture number and name, number of sections, size, SHA-256, and the `tainted: true` untrusted-data flag. Standard 32- and 64-bit headers with the least significant byte first are supported. ELF requires a section table and an EXEC or DYN type. Overly long or unsupported headers and inconsistent sizes may cause a failure with exit code 2. A header matching the expected format does not yet confirm that the file works.

To verify the package itself, run `python -I -B -X utf8 scripts/test_image_info.py -v` in the ZeroAgent repository. With the `BFG_TEST_QEMU` and `BFG_TEST_ALPINE` variables set, the test includes seven separate virtual machine boots.
