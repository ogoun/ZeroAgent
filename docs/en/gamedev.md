# Game in Godot

[Documentation](../README.md) · **English** · [Русский](../gamedev.md)

The [gamedev skill](../../examples/skills/gamedev/SKILL.md) creates a local game "Polar Link" for [Godot 4.5.1](https://github.com/godotengine/godot-builds/releases/tag/4.5.1-stable). Across three levels you must connect all sixteen nodes and the beacon on the right. It uses GDScript source code and drawing via the engine's built-in tools. The game requires no external libraries, images, network, or account.

![First level in Godot](../research/2026-12-19-polar.png)

## Getting started

Install Python 3.11 or later and Godot. Open your project directory. Run `bfg skills install gamedev`, review the instructions, and confirm the installation with `y`. Launch `bfg`, verify trust for the changed project, and enter

```text
/gamedev Создай новый проект Godot в папке tower. Проверь все уровни, сделай кадр и покажи результат.
```

Installing the skill copies files. Launching the editor or the game is done by a separate command with your user privileges. Verify the engine path and project contents before execution. Open the created copy in the editor. Godot service files in the skill's own directory will break its composition check.

## Running without a model

In PowerShell, from the project root, run the following commands. In the examples, the `godot` command points to the local engine executable. On Windows, use the `_console.exe` variant to output to the terminal. Folder names consist of Latin letters, digits, hyphens, and underscores, start with a letter, and contain no more than 48 characters.

```powershell
$game = ".zero-agent/skills/gamedev/scripts/game.py"
python -I -B -X utf8 $game new --out tower
if ($LASTEXITCODE) { throw "Creation failed" }
python -I -B -X utf8 $game verify --project tower
if ($LASTEXITCODE) { throw "Verification failed" }
godot --headless --path tower --quit-after 10 --script res://check.gd
```

The [control test](../../examples/skills/gamedev/template/check.gd) expects the string `POLAR_TEST stages=3 errors=0`, exit code 0, and no error messages. Import and running from the [Godot command line](https://docs.godotengine.org/en/stable/tutorials/editor/command_line_tutorial.html) are available separately.

```powershell
godot --headless --editor --path tower --import
godot --path tower
```

A click rotates the section by 90°. On the keyboard, use the arrow keys and space. The Z key undoes a move, R restarts the current level, and Enter after a win advances to the next station. After the third station, the cycle starts over.

## Frame and changes

For the first screenshot, use a graphical session. In `--headless` mode, a screenshot is unavailable. The command saves a frame of the game window and closes the game.

```powershell
godot --path tower --audio-driver Dummy -- --capture
if ($LASTEXITCODE) { throw "Capture failed" }
python -I -B -X utf8 $game verify --project tower --preview
```

The command will refuse to overwrite an existing `tower/preview.png`. For a series of frames in a new folder, you can use the built-in `godot --path tower --write-movie frames/frame.png --quit-after 2 --fixed-fps 30` mode. Create the `frames` folder beforehand. Check that labels are readable, the power indicator is visible, and there are no overlaps.

In `new` and `verify` you can pass the same project name via `--title "Север"`. The check compares five files against the template and, by the `--preview` key, prints dimensions from the PNG header and SHA-256. It does not check additional files, plugins, or image quality. After your own changes, a mismatch with the template is expected. The logic is in `grid.gd`, the interface and input in `board.gd`, and the verification scenarios in `check.gd`.
