# Vector cover

[Documentation](../README.md) · **English** · [Русский](../design.md)

The [design skill](../../examples/skills/design/SKILL.md) creates a local layout with five text layers, a mountain landscape, and three palettes. You can edit the `.pen` file or obtain `.fig` and export the image via [OpenPencil CLI](https://github.com/open-pencil/open-pencil/blob/master/packages/cli/README.md).

![Example layout in OpenPencil](../research/2026-12-19-cover.png)

## Through the agent

In the project folder, run `bfg skills install design`, review the instructions, and confirm the installation with `y`. Open `bfg`, confirm trust for the modified project, and enter

```text
/design Сделай квадратную обложку в палитре dawn. Название «Север», подпись «Три станции на льду». Сохрани исходник, редактируемый макет и PNG. Проверь слои.
```

The installer copies the script and the instructions. A local Python 3.11+ is required to prepare the layout. For conversion, prepare an approved copy of OpenPencil CLI. Version 0.18.0 has been verified with Node.js 22.22.0. The example uses the `openpencil` command in PATH.

## From the terminal

Use free file names. The script refuses to overwrite the source. An external editor may overwrite the file during export.

```powershell
$script = ".zero-agent/skills/design/scripts/design.py"
python -I -B -X utf8 $script --out cover.pen --title "Север" --caption "Три станции на льду" --palette dawn --square
if ($LASTEXITCODE) { throw "Design failed" }
openpencil convert cover.pen -o cover.fig
if ($LASTEXITCODE) { throw "Conversion failed" }
openpencil info cover.fig --json
openpencil export cover.fig --format png -o preview.png
openpencil export cover.fig --format svg -o cover.svg
```

The palettes are set by the `ice`, `dawn`, and `paper` values. The default size is 1080×720. The `--square` key sets 1080×1080. In the layout, you can change the series name (`--series`, up to 22 characters), the title (`--title`, up to 14), the caption (`--caption`, up to 28), the bottom line (`--footer`, up to 32), and the issue number (`--edition`, up to 12). Replace the demo captions with your own before publishing. Check line breaks, contrast, and the presence of all characters on the exported page.

In the example, the editor works with the specified local file. Use trusted documents. Loading external layouts, publishing, accessing the editor's current tabs, and running code from files are not part of this scenario.
