# Files and checkpoints in ZeroAgent

[Documentation](../README.md) · **English** · [Русский](../project-window.md)

Open the web interface with the `bfg ui` command in the project folder. In a trusted project, press **Ctrl+Shift+F** or choose **Project → Files**. You can leave the question in the input field and return to it later. Browsing and search run locally.

## Find a file

Select a directory on the left. Its contents appear on the right. On a phone, you can open a folder right in the list. Tap a part of the path above the list to go up to the level you need.

![The Translation folder with a subfolder, image thumbnail, video, glossary and database](../project-window/project-files.png)

If you only remember the name, type part of it in the field above the list. **Enter** opens the first match in the folder. **Ctrl+Enter** searches the entire project.

Tap a file. Text can be viewed; supported images and videos open in an image viewer or player. For other binary files, file details are shown. Use the **←** and **→** keys to switch between files.

## Check a translation against the dictionary

Open `Словарь.md`. Markdown is displayed right away, with headings and lists. Above the text you can open the edit history, Git commits, or linked memory entries. For memory entries, connect the ZeroAIMemory solution and allow read access.

![Glossary with Geography and Characters sections and history controls](../project-window/project-markdown.png)

Press **Ctrl+F** and type `North Bay`. Search highlights the line in the source text. **Enter** and **Shift+Enter** cycle through matches. **Esc** returns you to your previous place in the document.

![Search finds North Bay on line 5 of the glossary](../project-window/project-find.png)

If a single line is enough for the question, press **Embed line** or **Ctrl+Enter**. The attachment appears in the draft. You can review and remove it before sending.

## Revert a single change

Suppose you fixed the translation of a bay's name and a character's name. To keep both edits, press **Edit**, make them in the editor, press **Ctrl+S**, and confirm the write. Before saving, ZeroAgent creates a copy of the file.

To restore the previous bay name, open **Change history → Find snapshot**. You go straight to the copy of this file. All copies can be found in the **Checkpoints** tab by path, number, or commit.

![Checkpoint before the glossary was saved, with a Compare action](../project-window/project-checkpoint.png)

Click **Compare**. Red lines marked “−” show the current text. Green lines marked “+” show the snapshot. Select just the first change and click **To editor**. This restores the original bay name (“North Bay”) and keeps the new character name.

![The first change containing the bay name selected for restoration](../project-window/project-diff.png)

Check the result. To write the entry, press **Ctrl+S** and confirm the action. To cancel, press **Esc** and confirm discarding the unsaved edits. Then **Esc** takes you back, step by step, to the snapshot, the file, and the list.

## Check database updates

This section is useful if your project stores data in SQLite and uses SQLx. If you only work with texts, you can skip it. Connecting ZeroAIMemory does not require this check.

A migration is a file with changes to the database structure. For example, a developer added a field for the chapter title. To find out whether the change has been applied, open the database file and choose **Check database updates → Check**. The path is filled in automatically.

![Local database check with one pending update](../project-window/project-db.png)

The snapshot shows one pending migration, number 1. The check compares the local copy of the database with the `migrations` folder. No scripts are run. Press **Esc** to return to the draft.

[Details and limitations of browsing](../../README.ru.md#файлы-контрольные-точки-и-база-в-веб-интерфейсе)
