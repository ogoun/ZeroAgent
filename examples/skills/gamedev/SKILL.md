---
name: gamedev
description: Create a playable Godot puzzle starter, verify game controls and export a screenshot. Проверка игры в Godot, уровней и управления.
---

For game.py select exactly one operation. Copy the folder literally from the user, never derive it from the game title. The word "tower" below is just a placeholder.

* «Сверь», «проверь» or verify an existing project → `["verify","--project","FOLDER"]`. To require a screenshot add `"--preview"` as a single extra argument. Never create a project for this operation.
* «Создай» or create a new project → `["new","--out","FOLDER"]`. No screenshot switch here.
* Both commands take `"--title","TITLE"` only for an explicitly specified custom game title. Leave both arguments out for a default title.

Confirm the intended project and engine first. For an existing game, work in the user's chosen engine and preserve their files. Use an existing reviewed test scene, check input and restart, and capture a screenshot on a permitted display. Do not execute third-party projects, plugins, installers or downloaded scripts. A headless test alone cannot establish that the scene looks right. Do not publish, upload or enable network play.

For a new local Godot 4.5 puzzle the pack provides an original playable three-level starter. Use a fresh project subdirectory and the approved local interpreter from the trusted project root. With Python 3.11+ run `python -I -B -X utf8 .zero-agent/skills/gamedev/scripts/game.py new --out tower`. To set the project title add `--title "Sky Link"`. Choose a simple ASCII folder name without separators. This creates a separate editable copy. Never open the template itself in the editor.

Verify the five starter files with `game.py verify --project tower` using the same interpreter and optional title. Add `--preview` when a preview.png is required. Verification compares starter sources and optionally reports PNG dimensions and digest. Review any extra files separately. If asked for arguments after game.py, return just the subcommand and arguments in the requested format.

After approval, use the reviewed Godot executable with `--headless --path tower --quit-after 10 --script res://check.gd`. Require exit 0, the line `POLAR_TEST stages=3 errors=0` and no script errors. Run the new copy with `--path tower` to play. For a first screenshot on a graphical desktop use `--path tower --audio-driver Dummy -- --capture` without headless mode. The game exits after one frame, refuses to replace preview.png and never records the desktop. Inspect the screenshot for readable instructions, alignment and all sixteen tiles. Report relative paths, engine version, observed test results and outstanding checks. Once the user changes the starter, verify their changes against their design instead of requiring byte equality.
