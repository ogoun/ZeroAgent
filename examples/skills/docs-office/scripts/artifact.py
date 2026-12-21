"""Static HTML for validated office briefs. Never copy markup from an earlier report."""
from base64 import b64encode
from html import escape

BASE = """
*{box-sizing:border-box}
body{margin:0;color:#163447;background:#f6f8f8;font:16px/1.5 system-ui,sans-serif;overflow-wrap:anywhere}
.switch{display:flex;flex-wrap:wrap;align-items:center;gap:6px;min-width:0}
input{position:absolute;width:1px;height:1px;opacity:0}
label,a{display:inline-block;border-radius:8px;cursor:pointer;padding:7px 12px;color:#0b4d51;
  background:#e4efee;font-weight:600;max-width:100%;font-size:14px}
input:checked+label{background:#086a64;color:white}
input:focus-visible+label,a:focus-visible,summary:focus-visible{outline:3px solid #c65a20;outline-offset:2px}
.panel{display:none;width:100%;min-width:0}
"""
REPORT = """
main{max-width:920px;padding:clamp(16px,5vw,46px);margin:auto}
h1{font-size:clamp(1.55rem,4vw,2.4rem);line-height:1.15;letter-spacing:-.03em;margin:4px 0 24px}
h2{font-size:1.1rem;margin:0 0 14px}
section,details{margin:14px 0;background:white;border:1px solid #d5e0df;border-radius:14px;padding:18px}
summary{font-weight:600;cursor:pointer;color:#11575a}
ul{padding-left:22px;margin-bottom:0}
li+li{margin-top:8px}
table{width:100%;table-layout:fixed;border-collapse:collapse;font-size:.9rem;margin-top:12px}
th,td{text-align:start;vertical-align:top;padding:7px 4px;border-bottom:1px solid #e1e9e9}
.row{margin-top:14px;font-size:.9rem}
.row div{display:flex;justify-content:space-between;gap:8px}
b,td{font-variant-numeric:tabular-nums}
.track{display:block;position:relative;background:#eff4f4;height:12px;margin-top:5px;border-radius:3px}
.track i{position:absolute;height:100%;background:#0b8075;border-radius:3px}
.track i.neg{background:#bc552c}
.track em{position:absolute;height:100%;border-left:1px solid #435867}
"""
SHELL = """
body{padding:10px 12px;background:#112f40;color:white}
header{margin-right:8px;font-size:14px;font-weight:650;letter-spacing:.02em}
a{margin-left:auto;text-decoration:none;background:#d3f0e2}
iframe{display:block;width:100%;height:calc(100dvh - 65px);min-height:320px;border:0;border-radius:10px}
body>iframe{margin-top:10px}
"""


def document(title, css, body, frames=False):
    policy = "default-src 'none'; base-uri 'none'; form-action 'none'; style-src 'unsafe-inline'"
    if frames:
        policy += "; frame-src 'self'"
    return ('<!doctype html><html lang="ru"><meta charset="utf-8">'
            f'<meta http-equiv="Content-Security-Policy" content="{policy}">'
            '<meta name="viewport" content="width=device-width,initial-scale=1">'
            f'<title>{escape(title)}</title><style>{BASE}{css}</style><body>{body}</body></html>')


def switch(group, items, selected, title, display="block"):
    css, choices, panels = [], [], []
    for n, (label, panel) in enumerate(items, 1):
        key = f"{group}{n}"
        checked = " checked" if n == selected else ""
        choices.append(f'<input type="radio" name="{group}" id="{key}"{checked}>'
                       f'<label for="{key}">{escape(label)}</label>')
        panels.append(f'<div class="panel" id="show{key}">{panel}</div>')
        css.append(f"#{key}:checked~#show{key}{{display:{display}}}")
    return "".join(css), (f'<div class="switch" role="group" aria-label="{title}">'
                          f'{"".join(choices)}{"".join(panels)}</div>')


def chart(rows, i):
    values = [row[i] for row in rows]
    scale = max(map(abs, values)) or 1
    # Reserve both sides of zero only for mixed signs.
    start = 0 if min(values) >= 0 else (100 if max(values) <= 0 else 50)
    span = 50 if start == 50 else 100
    bars = []
    for row, value in zip(rows, values):
        width = abs(value)/scale*span
        left = start-width if value < 0 else start
        sign = "neg" if value < 0 else "pos"
        bars.append(f'<div class="row"><div><span>{escape(str(row[0]))}</span><b>{value}</b></div>'
                    f'<span aria-hidden="true" class="track"><i class="{sign}" '
                    f'style="left:{left:.4f}%;width:{width:.4f}%"></i>'
                    f'<em style="left:{start}%"></em></span></div>')
    return "".join(bars)


def report(data):
    css = REPORT
    body = f'<main><h1>{escape(data["title"])}</h1>'
    if "table" in data:
        head, *rows = data["table"]
        items = [(head[i], chart(rows, i)) for i in range(1, len(head))
                 if all(type(row[i]) in (int, float) for row in rows)]
        if items:
            rules, charts = switch("metric", items, 1, "Показатель")
            css += rules
            body += f'<section><h2>{escape(head[0])}</h2>{charts}</section>'
        body += '<details open><summary>Данные</summary><table><thead><tr>'
        body += "".join(f'<th scope="col">{escape(h)}</th>' for h in head)
        body += "</tr></thead><tbody>"
        for row in rows:
            body += f'<tr><th scope="row">{escape(str(row[0]))}</th>'
            body += "".join(f"<td>{escape(str(v))}</td>" for v in row[1:]) + "</tr>"
        body += "</tbody></table></details>"
    for part in data["sections"]:
        body += f'<details open><summary>{escape(part["heading"])}</summary><ul>'
        body += "".join(f"<li>{escape(p)}</li>" for p in part["points"]) + "</ul></details>"
    return document(data["title"], css, body + "</main>")


def render(versions):
    items = []
    for number, data in enumerate(versions, 1):
        name = f"Версия {number}"
        frame = f'<iframe sandbox="" title="{name}" srcdoc="{escape(report(data))}"></iframe>'
        # Export a separate shell. It contains neither earlier drafts nor a link back to them.
        single = document(data["title"], SHELL, f"<header>{name}</header>{frame}", True)
        url = "data:text/html;charset=utf-8;base64," + b64encode(single.encode()).decode("ascii")
        export = f'<a download="report-v{number}.html" href="{url}">Скачать HTML</a>'
        items.append((name, export + frame))
    css, body = switch("version", items, len(items), "Версии отчёта", display="contents")
    return document(versions[-1]["title"], SHELL + css, body, True).encode()
