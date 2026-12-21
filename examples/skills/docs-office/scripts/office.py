"""Generate and inspect short local reports. No templates, macros, URLs or uploads."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import textwrap

FORMATS = ("docx", "pdf", "pptx", "xlsx")
NAVY, TEAL, MINT, INK = "162E43", "06736B", "E4F3EE", "243E50"
FONT = "Liberation Sans"


def require(ok, message):
    if not ok:
        raise ValueError(message)


def project_file(value, limit):
    root = Path.cwd().resolve()
    name = Path(value)
    require(not name.anchor and ".." not in name.parts and ":" not in str(name), "relative project path required")
    path = name.resolve(strict=True)
    require(path.is_relative_to(root) and path.is_file() and path.stat().st_size <= limit,
            "expected a small file inside this project")
    return path


def text(s, limit):
    require(isinstance(s, str) and s.strip() and len(s) <= limit and s.isprintable(),
            f"expected a nonempty single line of up to {limit} printable characters")


def validate(data):
    require(isinstance(data, dict) and {"title", "sections"} <= data.keys() <= {"title", "sections", "table"},
            "expected title, sections and optional table")
    text(data["title"], 76)
    sections = data["sections"]
    require(isinstance(sections, list) and 1 <= len(sections) <= 16, "expected 1 to 16 sections")
    for section in sections:
        require(isinstance(section, dict) and set(section) == {"heading", "points"}, "bad section")
        text(section["heading"], 64)
        points = section["points"]
        require(isinstance(points, list) and 1 <= len(points) <= 4, "expected 1 to 4 points")
        for point in points:
            text(point, 135)
    if "table" in data:
        rows = data["table"]
        require(isinstance(rows, list) and 2 <= len(rows) <= 9 and isinstance(rows[0], list)
                and 2 <= len(rows[0]) <= 4, "expected table with 2 to 4 columns and 2 to 9 rows")
        for i, row in enumerate(rows):
            require(isinstance(row, list) and len(row) == len(rows[0]), "unequal row sizes")
            for item in row:
                if i and type(item) in (float, int):
                    require(abs(item) < 10**12 and math.isfinite(item)
                            and len(str(item)) <= 15, "invalid number")
                else:
                    text(item, 28)
    return data


def document(title):
    from docx import Document
    from docx.shared import Cm, Pt, RGBColor
    doc = Document()
    page = doc.sections[0]
    page.page_width, page.page_height = Cm(21), Cm(29.7)
    page.left_margin = page.right_margin = Cm(2.2)
    page.top_margin = page.bottom_margin = Cm(2.1)
    for name, size, color in [("Normal", 12, INK), ("Title", 29, NAVY), ("Heading 1", 17, TEAL)]:
        font = doc.styles[name].font
        font.name, font.size, font.color.rgb = FONT, Pt(size), RGBColor.from_string(color)
    doc.core_properties.title = title
    doc.core_properties.author = "ZeroAgent"
    doc.add_heading(title, 0)
    return doc


def write_docx(file, data):
    from docx.shared import Pt
    doc = document(data["title"])
    for section in data["sections"]:
        doc.add_heading(section["heading"], 1)
        for point in section["points"]:
            doc.add_paragraph(point, style="List Bullet")
    if "table" in data:
        doc.add_paragraph().paragraph_format.keep_with_next = True
        table = doc.add_table(rows=0, cols=len(data["table"][0]))
        table.style = "Light Shading Accent 1"
        for i, row in enumerate(data["table"]):
            for cell, value in zip(table.add_row().cells, row):
                cell.text = str(value)
                for run in cell.paragraphs[0].runs:
                    run.font.size = Pt(11)
                    run.bold = i == 0
    doc.save(file)


def write_slides(file, data):
    from pptx import Presentation
    from pptx.dml.color import RGBColor
    from pptx.enum.text import MSO_ANCHOR
    from pptx.util import Inches, Pt
    deck = Presentation()
    deck.slide_width, deck.slide_height = Inches(13.333), Inches(7.5)
    rgb = RGBColor.from_string

    def box(slide, label, x, y, w, h, size, color, bold=False, centered=False):
        frame = slide.shapes.add_textbox(*map(Inches, (x, y, w, h))).text_frame
        frame.vertical_anchor = MSO_ANCHOR.MIDDLE if centered else MSO_ANCHOR.TOP
        frame.word_wrap = True
        frame.margin_left = frame.margin_top = frame.margin_bottom = frame.margin_right = 0
        frame.auto_size = None
        run = frame.paragraphs[0].add_run()
        run.text = label
        run.font.name, run.font.size, run.font.bold = FONT, Pt(size), bold
        run.font.color.rgb = rgb(color)

    def new(background):
        slide = deck.slides.add_slide(deck.slide_layouts[6])
        fill = slide.background.fill
        fill.solid()
        fill.fore_color.rgb = rgb(background)
        return slide

    cover = new(NAVY)
    box(cover, data["title"], .85, 1.05, 11.6, 5.4, 44, "FFFFFF", True, centered=True)
    for i, part in enumerate(data["sections"], 1):
        slide = new("FFFFFF")
        box(slide, f"{i:02}", .72, .62, .8, .65, 24, TEAL, True)
        box(slide, part["heading"], 1.65, .55, 11, 1.32, 32, NAVY, True)
        for j, point in enumerate(part["points"]):
            y = 2.02 + 1.28*j
            box(slide, str(j+1), .75, y, .65, .5, 20, TEAL, True)
            box(slide, point, 1.65, y, 10.85, 1.24, 19, INK)
    if rows := data.get("table"):
        slide = new(MINT)
        box(slide, data["title"], .74, .44, 11.8, 1.03, 26, NAVY, True)
        table = slide.shapes.add_table(len(rows), len(rows[0]), Inches(.75), Inches(1.54),
                                       Inches(11.8), Inches(.58*len(rows))).table
        for i, row in enumerate(rows):
            for j, value in enumerate(row):
                cell = table.cell(i, j)
                cell.fill.solid()
                cell.fill.fore_color.rgb = rgb("FFFFFF" if i else TEAL)
                cell.margin_bottom = cell.margin_top = Inches(.04)
                cell.vertical_anchor = MSO_ANCHOR.MIDDLE
                cell.text = str(value)
                font = cell.text_frame.paragraphs[0].runs[0].font
                font.name, font.size, font.bold = FONT, Pt(15), i == 0
                font.color.rgb = rgb(INK if i else "FFFFFF")
    deck.save(file)


def write_sheet(file, data):
    import xlsxwriter
    with xlsxwriter.Workbook(str(file), {"strings_to_formulas": False, "strings_to_urls": False,
                                          "tmpdir": str(file.parent)}) as book:
        sheet = book.add_worksheet("Report")
        sheet.hide_gridlines(2)
        sheet.set_paper(9)
        sheet.set_landscape()
        sheet.fit_to_pages(1, 0)
        sheet.center_horizontally()
        sheet.set_margins(.35, .35, .45, .45)

        def style(size, color, fill, bold=False):
            return book.add_format(dict(font_name=FONT, font_size=size, font_color="#"+color,
                                        bg_color="#"+fill, bold=bold, text_wrap=True, valign="vcenter", indent=1))

        def banner(row, label, fmt):
            # Even array-formula syntax such as {=...} must stay literal.
            sheet.merge_range(row, 0, row, cols-1, "", fmt)
            sheet.write_string(row, 0, label, fmt)

        title = style(19, "FFFFFF", NAVY, True)
        sub = style(13, "FFFFFF", TEAL, True)
        plain = [style(11, INK, fill) for fill in ["FFFFFF", MINT]]
        rows = data.get("table", [])
        cols = len(rows[0]) if rows else 3
        sheet.set_column(0, cols-1, 118/cols)
        banner(0, data["title"], title)
        sheet.set_row(0, 56)
        sheet.freeze_panes(1, 0)
        r = 1
        for i, row in enumerate(rows):
            sheet.set_row(r, 36)
            for col, value in enumerate(row):
                put = sheet.write_string if isinstance(value, str) else sheet.write_number
                put(r, col, value, plain[i%2] if i else sub)
            r += 1
        for section in data["sections"]:
            banner(r, section["heading"], sub)
            sheet.set_row(r, 33)
            r += 1
            for i, point in enumerate(section["points"]):
                banner(r, point, plain[i%2])
                sheet.set_row(r, 22 * max(1, len(textwrap.wrap(point, 84))))
                r += 1
        sheet.print_area(0, 0, r-1, cols-1)


def preview(source, prefix, output, required, *, exact=False):
    import pypdfium2 as pdfium
    pages, words = [], []
    with pdfium.PdfDocument(source) as pdf:
        require(0 < len(pdf) <= 64, "invalid page count")
        for i in range(len(pdf)):
            page = pdf[i]
            w, h = page.get_size()
            require(10 <= w <= 1600 and 10 <= h <= 1600, "unexpected page dimensions")
            textpage = page.get_textpage()
            content = textpage.get_text_bounded()
            textpage.close()
            require(content.strip(), f"empty page in {prefix}")
            words.append(content)
            bitmap = page.render(scale=1.5)
            name = f"{prefix}-{i+1:02}.png"
            image = bitmap.to_pil()
            image.save(output/name)
            image.close()
            bitmap.close()
            page.close()
            pages.append(name)
    if exact:
        require("".join("".join(words).split()) == "".join("".join(required).split()),
                "rendered report text or citations changed")
        return pages
    flat = lambda s: "".join(s.split()).casefold()
    rendered = flat(" ".join(words))
    absent = [i for i, item in enumerate(required) if flat(item) not in rendered]
    require(not absent, f"missing rendered text in {prefix}, items {absent[:8]}")
    return pages


def staging():
    # Deep Windows project paths can overflow LibreOffice's nested profile paths.
    # Only the operator can choose a shorter parent, never the source document.
    parent = Path(os.environ.get("BFG_OFFICE_WORK") or Path.cwd())
    require(parent.is_absolute() and parent.is_dir() and parent.resolve(strict=True) == parent,
            "BFG_OFFICE_WORK must be an existing absolute directory without links")
    return tempfile.TemporaryDirectory(dir=parent, prefix=".office-")


def convert(binary, profile, source, output):
    # Only open our own generated documents, in a fresh, private profile.
    args = [str(binary), "-env:UserInstallation="+profile.as_uri(), "--headless", "--norestore",
            "--convert-to", "pdf", "--outdir", str(output), str(source)]
    env = {k: v for k, v in os.environ.items() if k.upper() in
           ("PATH", "SYSTEMROOT", "WINDIR", "SYSTEMDRIVE", "LANG", "PROGRAMFILES", "PROGRAMFILES(X86)")}
    env.update(TEMP=str(profile.parent), TMP=str(profile.parent), TMPDIR=str(profile.parent),
               USERPROFILE=str(profile.parent), HOME=str(profile.parent))
    try:
        subprocess.run(args, cwd=profile.parent, env=env, stdin=subprocess.DEVNULL, capture_output=True,
                       check=True, timeout=90, creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    except subprocess.CalledProcessError as e:
        if os.name == "nt" and e.returncode == 0xC0000409:
            raise ValueError("LibreOffice failed. Try a short, private BFG_OFFICE_WORK path.") from None
        raise
    pdf = output/(source.stem+".pdf")
    require(pdf.is_file() and pdf.stat().st_size, "LibreOffice did not produce a PDF")
    return pdf


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def brief(path):
    source = project_file(path, 256*1024)
    require(source.suffix.lower() == ".json", "expected a local JSON file")
    content = source.read_bytes()
    return content, validate(json.loads(content.decode("utf-8-sig")))


def new_folder(dest):
    require(re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_-]{0,62}", dest) and
            not re.fullmatch(r"(?i:con|prn|aux|nul|com\d|lpt\d)", dest), "choose a simple new folder name")
    target = Path.cwd()/dest
    require(not target.exists() and not target.is_symlink(), "output already exists")
    return target


def artifact(path, dest, previous=None):
    from runpy import run_path
    _, data = brief(path)
    target = new_folder(dest)
    # -I excludes the script directory from imports. Load only the renderer next to this file.
    render = run_path(str(Path(__file__).resolve().with_name("artifact.py")))["render"]
    versions = []
    if previous is not None:
        history = project_file(Path(previous)/"history.json", 1024*1024)
        old = json.loads(history.read_bytes().decode("utf-8"))
        require(isinstance(old, list) and 1 <= len(old) < 12, "expected 1 to 11 previous versions")
        versions = [validate(item) for item in old]
        index = project_file(Path(previous)/"index.html", 8*1024*1024)
        require(index.read_bytes() == render(versions), "previous HTML does not match the history")
    versions.append(data)
    page = render(versions)
    history = json.dumps(versions, ensure_ascii=False, separators=(",", ":")).encode()
    require(len(history) <= 1024*1024 and len(page) <= 8*1024*1024, "report too large")
    target.mkdir()
    for name, raw in [("history.json", history), ("index.html", page)]:
        with (target/name).open("xb") as f:
            f.write(raw)
    return dict(file=f"{dest}/index.html", versions=len(versions), sha256=digest(target/"index.html"))


def build(path, dest, formats, binary):
    content, data = brief(path)
    target = new_folder(dest)
    require(binary.is_absolute() and binary.is_file(), "supply an absolute path to the LibreOffice program")
    require(formats and set(formats) <= set(FORMATS), "unsupported format")
    labels = [data["title"]]
    for part in data["sections"]:
        labels.extend([part["heading"], *part["points"]])
    for row in data.get("table", []):
        labels.extend(s for s in row if isinstance(s, str))
    with staging() as tmp:
        base = Path(tmp)
        stage = base/"output"
        images = stage/"preview"
        images.mkdir(parents=True)
        report = dict(source_sha256=hashlib.sha256(content).hexdigest(), files={}, previews={})
        for ext, make in [("docx", write_docx), ("pptx", write_slides), ("xlsx", write_sheet)]:
            if ext not in formats and not (ext == "docx" and "pdf" in formats):
                continue
            doc = base/("report."+ext)
            make(doc, data)
            pdf = convert(binary, base/"profile", doc, base)
            pages = preview(pdf, ext, images, labels)
            if ext in formats:
                shutil.copyfile(doc, stage/doc.name)
                report["files"][doc.name] = digest(doc)
                report["previews"][doc.name] = pages
            if ext == "docx" and "pdf" in formats:
                shutil.copyfile(pdf, stage/pdf.name)
                report["files"][pdf.name] = digest(pdf)
                report["previews"][pdf.name] = pages
            pdf.unlink()
        return publish(stage, target, report)


def publish(stage, target, report):
    (stage/"receipt.json").write_text(json.dumps(report, indent=2)+"\n", encoding="utf8")
    # Never replace an existing destination, including on a racing create.
    target.mkdir()
    (target/"preview").mkdir()
    for p in sorted(stage.rglob("*"), key=lambda item: item.name == "receipt.json"):
        if p.is_file():
            with (target/p.relative_to(stage)).open("xb") as out:
                out.write(p.read_bytes())
    return report


def study_source(study_id):
    """Only the fixed Markdown file produced by /study. No arbitrary input paths."""
    import stat
    require(re.fullmatch(r"[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}", study_id), "invalid study ID")
    root = Path.cwd().resolve()
    path = root
    for name in (".zero-agent", "work", "studies", study_id, "report.md"):
        path /= name
        info = path.lstat()
        require(not getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
                and (stat.S_ISDIR(info.st_mode) if name != "report.md" else stat.S_ISREG(info.st_mode)),
                "expected an ordinary project report without links")
    limit = 256 * 1024
    require(info.st_nlink == 1 and info.st_size <= limit and path.resolve(strict=True) == path,
            "expected one local report up to 256 KiB")
    with path.open("rb") as stream:
        opened = os.fstat(stream.fileno())
        require(os.path.samestat(info, opened) and opened.st_nlink == 1, "report changed")
        data = stream.read(limit + 1)
    require(len(data) == info.st_size and data.endswith(b"\n"), "incomplete report")
    return data


def study_lines(data):
    lines = data.decode("utf8").split("\n")
    require(lines[:2] == ["# Сверка источников", ""] and 6 <= len(lines) <= 2000, "invalid study report")
    body = []
    for raw in lines[2:]:
        if not raw:
            continue
        require(raw.startswith("    ") and 4 < len(raw) <= 1400 and raw.isprintable(),
                "expected literal study lines")
        body.append(raw[4:])
    count = re.fullmatch(r"Проверено источников (\d+) из (\d+)", body[0]) if body else None
    require(count and 0 < int(count[1]) <= int(count[2]) <= 500, "invalid study count")
    digests = [i for i, line in enumerate(body) if re.fullmatch(r"BLAKE3 всего входного файла [0-9a-f]{64}", line)]
    require(len(digests) == 1 and 2 <= digests[0] < len(body)-1, "invalid study digest")
    return body, digests[0]


def study(study_id, dest, binary):
    raw = study_source(study_id)
    lines, boundary = study_lines(raw)
    target = new_folder(dest)
    require(binary.is_absolute() and binary.is_file(), "supply an absolute path to the LibreOffice program")
    from docx import Document
    from docx.shared import Pt, RGBColor
    title = "Сверка источников"
    doc = document(title)
    for i, line in enumerate(lines):
        if i > boundary and not line.startswith(" "):
            doc.add_heading(line, 1)
            continue
        p = doc.add_paragraph()
        p.paragraph_format.space_after = Pt(4)
        p.paragraph_format.keep_together = True
        run = p.add_run(line)
        if i == 0:
            run.bold = True
            run.font.color.rgb = RGBColor.from_string(TEAL)
        elif i >= boundary - 2:
            run.font.size = Pt(10)
            if line.startswith("  «"):
                run.italic = True
                run.font.color.rgb = RGBColor.from_string(TEAL)
        if i > boundary and line.startswith("  «"):
            p.paragraph_format.keep_with_next = True
    with staging() as tmp:
        base = Path(tmp)
        stage = base/"publish"
        images = stage/"preview"
        images.mkdir(parents=True)
        source = stage/"report.docx"
        doc.save(source)
        expected = [title, *lines]
        require([p.text for p in Document(source).paragraphs] == expected, "DOCX text changed")
        pdf = convert(binary, base/"profile", source, stage)
        pages = preview(pdf, "study", images, expected, exact=True)
        require(study_source(study_id) == raw, "report changed while rendering")
        report = dict(study=study_id, source_sha256=hashlib.sha256(raw).hexdigest(),
                      files={p.name: digest(p) for p in (source, pdf)},
                      previews={p.name: pages for p in (source, pdf)})
        return publish(stage, target, report)


def extract(path):
    """Read bounded plain text without invoking Office or resolving linked content."""
    source = project_file(path, 16 << 20)
    ext = source.suffix.lower()
    if ext == ".pdf":
        import pypdfium2 as pdfium
        with pdfium.PdfDocument(source) as pdf:
            require(0 < len(pdf) <= 64, "expected up to 64 PDF pages")
            for i in range(len(pdf)):
                page = pdf[i]
                tp = page.get_textpage()
                require(tp.count_chars() <= 100000, "oversize PDF page")
                yield tp.get_text_bounded()
                tp.close()
                page.close()
        return
    if ext in {".jpg", ".jpeg", ".png"}:
        from PIL import Image
        with Image.open(source, formats=("JPEG", "PNG")) as image:
            yield f"{image.format} {image.width}x{image.height} {image.mode}"
            image.verify()
        return
    import zipfile
    from defusedxml.ElementTree import fromstring
    require(ext in {".docx", ".pptx", ".xlsx"}, "unsupported input")
    with zipfile.ZipFile(source) as z:
        names = z.namelist()
        require(0 < len(names) <= 2048 and len(set(names)) == len(names)
                and sum(info.file_size for info in z.infolist()) <= 24 << 20, "bad archive size or duplicates")

        def xml(name):
            return fromstring(z.read(name), forbid_dtd=True)

        def ordered(pattern):
            items = [(int(m[1]), n) for n in names if (m := re.fullmatch(pattern, n))]
            return [n for _, n in sorted(items)]

        def texts(node):
            return "".join(t.text or "" for t in node.iterfind(".//{*}t"))

        if ext == ".xlsx":
            strings = [texts(item) for item in xml("xl/sharedStrings.xml")] if "xl/sharedStrings.xml" in names else []
            for name in ordered(r"xl/worksheets/sheet(\d+)\.xml"):
                yield name
                for cell in xml(name).iterfind(".//{*}c"):
                    v = cell.findtext("{*}v", "")
                    if cell.get("t") == "s":
                        require(v.isdecimal() and int(v) < len(strings), "bad string index")
                        v = strings[int(v)]
                    elif cell.get("t") == "inlineStr":
                        v = texts(cell)
                    if cell.find("{*}f") is not None:
                        v = "[formula, cached] "+v
                    yield f"{cell.get('r', '?')} {v}"
        else:
            parts = ["word/document.xml"] if ext == ".docx" else ordered(r"ppt/slides/slide(\d+)\.xml")
            for part in parts:
                for paragraph in xml(part).iterfind(".//{*}p"):
                    if content := texts(paragraph):
                        yield content


def windows_read(source, language, tool):
    require(os.name == "nt", "requires a Windows language pack")
    require(tool in ("ocr", "speech"), "unsupported reader")
    require(re.fullmatch(r"[a-zA-Z]{2,3}(?:-[a-zA-Z0-9]{2,8}){0,2}", language),
            "expected a language tag such as ru or en-US")
    shell = Path(os.environ["SystemRoot"])/"System32/WindowsPowerShell/v1.0/powershell.exe"
    script = Path(__file__).resolve().with_name(tool+".ps1")
    args = [str(shell), "-NoProfile", "-NonInteractive", "-File", str(script),
            "-SourceFile", str(source), "-LanguageTag", language]
    process = subprocess.run(args, stdin=subprocess.DEVNULL, capture_output=True, timeout=60,
                             creationflags=subprocess.CREATE_NO_WINDOW)
    require(process.returncode == 0, f"Windows {tool} failed, check language pack, script policy and input")
    result = process.stdout.decode("utf8").strip()
    require(len(result) <= 96000, "text exceeds 96000 characters")
    return result


def ocr(path, language):
    """Local Windows OCR with an explicit language. No online fallback."""
    source = project_file(path, 16 << 20)
    require(source.suffix.lower() in {".png", ".jpg", ".jpeg"}, "expected PNG or JPEG")
    from PIL import Image
    with Image.open(source, formats=("JPEG", "PNG")) as image:
        require(image.width*image.height <= 16_000_000, "image too large")
        image.verify()
    return dict(untrusted=True, ocr=language, text=windows_read(source, language, "ocr"))


def speech(path, language):
    import wave
    source = project_file(path, 4 << 20)
    require(source.suffix.lower() == ".wav", "expected a local WAV file")
    with wave.open(str(source), "rb") as wav:
        frames = wav.getnframes()
        require(wav.getcomptype() == "NONE" and wav.getnchannels() == 1 and wav.getsampwidth() == 2
                and wav.getframerate() == 16000 and 0 < frames <= 120*16000
                and len(wav.readframes(frames)) == frames*2, "expected 16 kHz 16-bit mono PCM, up to 120 s")
    output = windows_read(source, language, "speech")
    return dict(untrusted=True, speech=language, segments=[json.loads(line) for line in output.splitlines()])


def inspect(path):
    parts = []
    remaining = 96000
    for part in extract(path):
        remaining -= len(part)+1
        require(remaining >= 0, "text exceeds 96000 characters")
        parts.append(part)
    return dict(untrusted=True, text="\n".join(parts))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    cmd = parser.add_subparsers(dest="action", required=True)
    make = cmd.add_parser("build")
    make.add_argument("input")
    make.add_argument("--out", required=True)
    make.add_argument("--format", action="append", choices=FORMATS)
    default = "C:/Program Files/LibreOffice/program/soffice.com" if os.name == "nt" else "/usr/bin/soffice"
    make.add_argument("--soffice", type=Path, default=Path(default))
    export = cmd.add_parser("study", help="export a local /study report as DOCX and PDF")
    export.add_argument("id")
    export.add_argument("--out", required=True)
    export.add_argument("--soffice", type=Path, default=Path(default))
    html = cmd.add_parser("html", help="build a standalone report with versioned charts")
    html.add_argument("input")
    html.add_argument("--out", required=True)
    html.add_argument("--previous", help="folder of an earlier HTML report")
    read = cmd.add_parser("inspect")
    read.add_argument("input")
    mode = read.add_mutually_exclusive_group()
    mode.add_argument("--ocr", metavar="LANG", help="use installed Windows OCR on a PNG or JPEG")
    mode.add_argument("--speech", metavar="LANG", help="use Windows offline dictation on a local WAV file")
    args = parser.parse_args()
    if args.action == "html":
        result = artifact(args.input, args.out, args.previous)
    elif args.action == "study":
        result = study(args.id, args.out, args.soffice)
    elif args.action == "inspect":
        if args.speech is not None:
            result = speech(args.input, args.speech)
        else:
            result = ocr(args.input, args.ocr) if args.ocr is not None else inspect(args.input)
    else:
        result = build(args.input, args.out, args.format or FORMATS, args.soffice)
    print(json.dumps(result, ensure_ascii=False))


if __name__ == "__main__":
    main()
