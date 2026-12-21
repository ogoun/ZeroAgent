# Documents in ZeroAgent

[Documentation](../README.md) · **English** · [Русский](../docs-office.md)

The [docs-office skill](../../examples/skills/docs-office/SKILL.md) creates short reports, presentations, and spreadsheets from a single description. It runs locally. LibreOffice is required to generate office files. Python with the standard library is sufficient for interactive HTML. Text recognition on images uses Windows language packs.

## Set up on Windows

You need Python 3.13, uv, and LibreOffice. Install Liberation Sans for consistent document appearance. Run from the project root in PowerShell. Review the file list and confirm the installation via `y`. Review the Python and PowerShell scripts before the first run. Dependencies are installed into a separate environment. Add `target/` to your version control exclusions if that directory is not already excluded.

```powershell
$pack = ".zero-agent/skills/docs-office"
if ((Test-Path $pack) -or (Test-Path "target/docs-office")) { throw "Already installed" }
bfg skills install docs-office
if ($LASTEXITCODE -or !(Test-Path -LiteralPath "$pack/SKILL.md")) { throw "Installation incomplete" }
uv --no-config --offline venv --python 3.13 target/docs-office
if ($LASTEXITCODE) { throw "venv" }
$py = "target/docs-office/Scripts/python.exe"
uv --no-config pip install --python $py --only-binary=:all: --require-hashes --exclude-newer 2026-12-18T00:00:00Z -r "$pack/requirements.txt"
if ($LASTEXITCODE) { throw "dependencies" }
bfg
```

The first library installation may contact PyPI. On a machine with a prepared cache, add `--offline` immediately after `--no-config` and during library installation. Version and hashes are pinned for every package. If a suitable file is missing or its hash differs, stop and verify the source. No dependency download is required when working with documents. No library installation is needed for a single HTML report.

On first sign-in, review the directory and confirm trust for the project. Changes to the skill require new confirmation. Enter `/skills docs-office`. The external list is available via `bfg skills list --project .`. The skill launches a local process with the current user's privileges. In `ask` mode, review the command and paths before allowing. Choose a trusted model if the description or source files contain confidential data. The model may receive file text and tool output.

## Interactive HTML

Prepare `brief.json` following the example below. Enter `/skill docs-office Сделай интерактивный HTML по brief.json в папке charts`. Open `charts/index.html` in a browser. In the first column of the table, specify labels. Remaining columns where all values are numeric appear above the chart as toggles. The table or notes can be collapsed. A report without numeric columns will contain only text and source data.

To save the next revision alongside the previous one, prepare a new `next.json` file and specify the folder of the previous report. For a manual run, it is sufficient to copy the verified package and invoke Python from the project root.

```powershell
$app = ".zero-agent/skills/docs-office/scripts/office.py"
python -I -B -X utf8 $app html brief.json --out charts
python -I -B -X utf8 $app html next.json --previous charts --out charts2
```

Each command creates a new folder and outputs the path, version number, and SHA-256 of the page. Switch between revisions in `charts2/index.html`. **index.html and history.json files contain all added versions.** The "Download HTML" button saves a standalone copy of only the selected revision with all its metrics. Verify its contents before sharing.

The history supports 12 revisions. The generator compares the previous page against a rebuild from the verified JSON. Use the same generator version to continue. The comparison detects file discrepancies but does not authenticate the author. Data is rendered as text in an isolated iframe. There are no scripts, external resources, or user HTML loading.

## Export source comparison

After the [source comparison](../../README.ru.md#сверка-источников), copy the ID from the `.zero-agent/work/studies/<ID>/` path. If you have already installed the package, ask the `/skill docs-office Экспортируй сверку ID в DOCX и PDF в новую папку review` agent. For a direct run from the project root, replace `ID` in the last line.

```powershell
$py = "target/docs-office/Scripts/python.exe"
$app = ".zero-agent/skills/docs-office/scripts/office.py"
& $py -I -B -X utf8 $app study ID --out review
```

The command reads only the saved `report.md` from the specified comparison. Regular UTF-8 files up to 256 KiB and 2000 lines are accepted, including the header, blank lines, and trailing newline. The destination directory must be new. If the report changes during rendering, the check fails with an error.

`review` will produce `report.docx`, `report.pdf`, the `preview` folder, and a `receipt.json` receipt containing SHA-256 hashes of the source report and files. DOCX paragraph text is compared character by character; PDF text is compared in full, ignoring whitespace. The render limit is 64 pages. Check page appearance via the PNGs. To verify primary sources, use the source JSONL and the `notes.jsonl` file next to the report.

On Windows, if LibreOffice fails on a long path, set `$env:BFG_OFFICE_WORK` to a short absolute path to an existing personal directory without symlinks. During the render, a separate directory for documents and the LibreOffice profile is created inside it. Finished files are saved in the project.

## Creation

You can have the agent draft a description from your data, or save a ready-made `brief.json` file in UTF-8.

```json
{
  "title": "Проверка сборки",
  "sections": [
    {"heading": "Итоги", "points": ["Проверки пройдены на двух платформах."]}
  ],
  "table": [
    ["Платформа", "Проверок", "Ошибок"],
    ["Windows", 25, 0],
    ["Linux", 25, 0]
  ]
}
```

Enter `/skill docs-office Создай PDF и XLSX по brief.json в новой папке report. Проверь квитанцию и укажи пути к страницам.` To invoke it manually from the same project folder, use

```powershell
$py = "target/docs-office/Scripts/python.exe"
$app = ".zero-agent/skills/docs-office/scripts/office.py"
& $py -I -B -X utf8 $app build brief.json --out report --format pdf --format xlsx
```

Without `--format`, all four files are created. The PDF is produced by rendering the DOCX. If LibreOffice is installed elsewhere, pass `--soffice` with the full path to a verified executable. On Linux, the default paths for the environment and rendering are `target/docs-office/bin/python` and `/usr/bin/soffice`. Creation has been verified on Windows.

- Title up to 76 characters. From 1 to 16 sections with headings up to 64 characters and 1–4 bullet points of up to 135 characters each. All lines are single-line.
- The table is optional. From two to four columns, one row of text headers, and up to eight data rows. Cell text up to 28 characters. Numbers with a magnitude below one trillion and up to 15 characters in Python notation. Rows that look like formulas or links are kept as text in the XLSX.
- Input JSON up to 256 KiB. The result requires a new directory name made of Latin letters, digits, hyphens, and underscores. The first character must be a letter or a digit. An existing directory is not overwritten.

`report/receipt.json` indicates completion. It lists the SHA-256 sums of the source and the documents, and the image names in `report/preview/`. The script checks that the pages contain text and that headings, bullet points, and text cells made it into the render. Open the images to check line breaks, numbers, overlaps, and fonts. If the model cannot see images, a human must perform the visual check.

## Reading and recognition

```powershell
& $py -I -B -X utf8 $app inspect report/report.pdf
& $py -I -B -X utf8 $app inspect report/report.xlsx
& $py -I -B -X utf8 $app inspect report/preview/docx-01.png --ocr ru
```

The command accepts a relative path to a project file up to 16 MiB. For PDF, the text layer of up to 64 pages is extracted; for DOCX and PPTX, paragraph text. For XLSX, cell addresses and stored values are output. Formula results may be outdated. Code from documents is not executed. Output is limited to 96 thousand characters, marked by `untrusted`, and may contain extraneous instructions.

Without `--ocr`, JPEG and PNG return dimensions, format, and color mode. On Windows, add `--ocr ru` or `--ocr en-US` if the required language is installed. Access to Windows PowerShell and a local policy permission to run scripts are required. Recognition may drop individual digits and disrupt column order. Verify numbers against the source cells or page. For a scanned PDF, prepare page images first.

## Transcription

For local dictation from a file on Windows, use WAV with a single channel, 16 kHz sample rate, and 16-bit PCM encoding. Maximum duration is 120 seconds. Check the installed desktop recognition languages in Windows PowerShell and specify the exact tag of the required language.

```powershell
Add-Type -AssemblyName System.Speech
[System.Speech.Recognition.SpeechRecognitionEngine]::InstalledRecognizers() | Select-Object Culture, Name
& $py -I -B -X utf8 $app inspect dictation.wav --speech en-US
```

The team uses only the selected entry; the microphone stays off. For each recognized phrase, the start time and duration in milliseconds, the text, and the engine confidence score are returned. An empty list means no phrases could be recognized. Verify names, numbers, and wording against the recording. The resulting text is considered untrusted. To process via the agent, enter `/skill docs-office Расшифруй dictation.wav, язык en-US. Приведи текст по фразам со временем начала.`

## Developer package verification

From the ZeroAgent root, specify the paths to the environment from the instructions and to LibreOffice. The Russian language pack is required for OCR testing.

```powershell
$env:BFG_TEST_OFFICE = "C:/Program Files/LibreOffice/program/soffice.com"
$env:BFG_TEST_OFFICE_OCR = "1"
$env:BFG_TEST_OFFICE_SPEECH = "1"  # requires an installed en-US voice and speech recognizer
python -B -X utf8 scripts/check_office_sources.py --windows-site target/docs-office/Lib/site-packages
& $py -I -B -X utf8 -m unittest discover -s scripts -p 'test_office*.py' -v
```

## File provenance

The instructions and scripts were created in ZeroAgent and are covered by the [project license](../../LICENSE). Third-party document skills are not included in the distribution. [Libraries](../../examples/skills/docs-office/requirements.txt) are installed separately. The [registry](../research/2026-12-20-office-sources.json) lists versions, license identifiers from metadata, and SHA-256 hashes for Windows x64. It also includes separate notices for PDFium components.

Before including third-party materials, specify the source and version, review the terms of use, and save the required notices. Record the result in the registry before including it in the package. For your own changes, review the diff against the previous version. When computing hashes, CRLF is normalized to LF. CI checks detect unregistered changes in composition and content. With key `--windows-site`, it also verifies the texts and metadata of installed libraries. The script does not determine license compatibility. Distributing other builds, fonts, and LibreOffice requires a separate review.
