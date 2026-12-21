"""Local title card in editable .pen format. No editor, network or fonts needed to write it."""
import argparse
import json
from pathlib import Path
import re
import sys
import unicodedata

PALETTES = {
    "ice": ("#091C2D", "#F5EDD9", "#6AE6DA", "#184A60", "#FF9C69"),
    "dawn": ("#382438", "#FFF4DE", "#FFBB79", "#863B4D", "#E0EAAC"),
    "paper": ("#F2EEDD", "#112944", "#17636B", "#99C9C0", "#F06D4C"),
}


def clean(value, limit):
    if (not value or value != value.strip() or len(value) > limit or value.startswith("$")
            or any(unicodedata.category(c)[0] == "C" or not c.isprintable() for c in value)):
        raise ValueError(f"expected a single plain line of 1..{limit} characters")
    return value


def card(title, caption, series, palette, square, footer, edition):
    bg, fg, mint, ridge, sun = PALETTES[palette]
    h = 1080 if square else 720
    y0 = (h - 720) // 2
    nodes = []

    def node(kind, name, x, y, w, height, color, **props):
        nodes.append(dict(type=kind, id=f"p{len(nodes)+1}", name=name, x=x, y=y, width=w, height=height,
                          fill=color, **props))

    def text(name, value, x, y, width, size, weight, color):
        node("text", name, x, y, width, int(size * 1.5), color, content=value,
             textGrowth="fixed-width", fontFamily="Inter", fontSize=size, fontWeight=str(weight))

    def dot(name, x, y, r, color):
        node("ellipse", name, x-r, y-r, 2*r, 2*r, color)

    def peak(name, x, y, width, height, color):
        node("path", name, x, y, width, height, color, viewBox=[0,0,width,height],
             geometry=f"M 0 {height} L {width * 0.62} 0 L {width} {height} Z")

    dot("Mark", 80, 68, 18, mint)
    dot("Counter", 80, 68, 8, bg)
    text("Series", clean(series, 22), 113, 54, 700, 22, 650, fg)
    node("rectangle","Rule",62,114,956,2,ridge)
    for i in range(3):
        dot("Beacon", 950+i*27, 68, 6, sun if i == 2 else ridge)
    dot("Disc", 795, y0+332, 185, sun)
    for i in range(9):
        node("rectangle", "Horizon", 602, y0+314+21*i, 384, 2+i, bg)
    peak("East ridge", 710, y0+299, 308, 245, ridge)
    peak("West ridge", 514, y0+241, 391, 303, mint)
    peak("Shadow", 615, y0+355, 334, 189, bg)
    for i in range(4):
        dot("Light", 823+i*33, y0+505, 5, fg)
    title = clean(title, 14)
    text("Title", title, 60, y0+202, 510, min(91, 505 // len(title)), 760, fg)
    text("Caption", clean(caption, 28), 64, y0+356, 470, min(25, 470 // len(caption)), 480, fg)
    for i in range(4):
        node("rectangle", "Meter",64+i*30,y0+478-i*14,19,18+i*14,mint,cornerRadius=4)
    node("rectangle","Baseline",62,h-112,956,2,ridge)
    text("Footer", clean(footer, 32), 62, h-77, 720, 18, 520, mint)
    text("Edition", clean(edition, 12), 855, h-77, 178, 18, 620, fg)
    return dict(version="2.8", children=[
        dict(type="frame", id="cover", name="Cover", width=1080, height=h,
             x=0, y=0, layout="none", fill=bg, clip=True, children=nodes)])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", required=True, help="New .pen file in the project root")
    parser.add_argument("--title", default="Полюс")
    parser.add_argument("--caption", default="К северу от тишины")
    parser.add_argument("--series", default="ПОЛЯРНАЯ СВЯЗЬ")
    parser.add_argument("--footer", default="ПЕРВАЯ СТАНЦИЯ")
    parser.add_argument("--edition", default="01  /  03")
    parser.add_argument("--palette", choices=PALETTES, default="ice")
    parser.add_argument("--square", action="store_true")
    args = parser.parse_args()
    try:
        if (not re.fullmatch(r"[a-zA-Z][a-zA-Z0-9_-]{0,47}\.pen", args.out) or
                re.fullmatch(r"(?:con|prn|aux|nul|com[0-9]|lpt[0-9])\.pen", args.out, re.I)):
            raise ValueError("use a simple new filename ending in .pen")
        document = card(args.title, args.caption, args.series, args.palette, args.square,
                        args.footer, args.edition)
        with Path(args.out).open("x", encoding="utf-8") as file:
            json.dump(document, file, ensure_ascii=False, indent=2)
            file.write("\n")
        print(args.out)
    except (ValueError, OSError) as exc:
        print("design:", ascii(str(exc)), file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
