---
name: design
description: Create an editable vector poster in OpenPencil, inspect design layers and export a PNG preview or SVG. Макет афиши и экспорт графики.
---

Use the user's design brief. For an existing document, confirm its provenance and work on a copy. Do not fetch remote fonts, load pages, run embedded scripts or connect to a running editor without permission. Keep the original file and check every output name for conflicts before export. The CLI may overwrite output files.

When asked for arguments, include only explicitly requested fields. A filename needs --out. Omit --palette unless a palette was specified. For «выпуск» use --edition, for «серия» use --series, for «подпись» use --caption. Never derive a title or a caption from the series or edition.

For a new title card use a dedicated fresh working folder in the approved project. Run the local interpreter with `-I -B -X utf8` and the installed `.zero-agent/skills/design/scripts/design.py` from the project. Its arguments can be passed as an array, for example

```json
["--out","cover.pen","--title","North","--caption","A polar expedition","--series","FIELD NOTES","--palette","paper","--square"]
```

Choose plain text for title (14 characters), caption (28), series (22), footer (32) and edition (12). The last two flags are --footer and --edition. Use simple ASCII filenames ending in .pen. Use --palette ice, dawn or paper. The default card is 1080 by 720 pixels and --square changes it to 1080 by 1080. Use only confirmed content. Replace the sample labels for a real design. When asked for arguments after design.py, start at --out without repeating the interpreter or script.

With the approved OpenPencil CLI and the local file path, run `openpencil convert cover.pen -o cover.fig` and inspect the editable result via `openpencil info cover.fig --json`. For this starter expect one frame and five editable text nodes. Export from the saved document with `openpencil export cover.fig --format png -o preview.png`, or use `--format svg -o cover.svg` for vectors. Inspect the preview for missing glyphs, contrast, overflow, margins and layer order. Report the source, editable file, preview and any unverified details. Avoid eval, editor automation and online publishing.
