"""Fifty small closed-book read tasks. Each task has a single exact answer in one generated file."""
from random import Random


def fixtures():
    random = Random(31057)
    result = {}
    seen = set()

    def add(group, suffix, name, template, question, key):
        a, b, c = map(str, random.sample(range(10000, 100000), 3))
        text = template.format(a=a, b=b, c=c)
        expected = dict(a=a, b=b, c=c)[key]
        prompt = f"Read {name}. {question} Reply with just the five digits."
        assert expected not in prompt and text.count(expected) == 1
        assert suffix not in seen
        seen.add(suffix)
        result[group + "-" + suffix] = (name, text + "\n", prompt, expected)

    add("config", "active", "service.json", '{{"v1":{a},"v2":{c},"v3":{b},"active":"v3"}}',
        "What value belongs to the active version?", "b")
    add("config", "section", "config.ini", "[dev]\nport={a}\n[prod]\nport={c}\n[qa]\nport={b}",
        "What is the port for prod?", "c")
    add("config", "comment", "config.env", "#FROM={b}\nFROM={a}\nTO={c}",
        "What is the uncommented FROM value?", "a")
    add("config", "nested", "values.json", '{{"code":{b},"task":{{"code":{c},"ref":{a}}}}}',
        "What is the code inside task?", "c")
    add("config", "priority", "settings.toml", "size={a}\n[node]\nsize={b}\n[node.a]\nsize={c}",
        "What is the size directly under [node]?", "b")
    add("config", "enabled", "config.yml", "a: {{enabled: false, id: {b}}}\nb: {{enabled: true, id: {a}}}\nc: {{enabled: false, id: {c}}}",
        "Which id is enabled?", "a")
    add("config", "attribute", "jobs.xml", '<jobs><job ref="{a}" id="{b}"/><job id="{c}"/></jobs>',
        "What is the id of the job with a ref?", "b")
    add("config", "list", "ids.json", '[{a},{b},{c}]', "What is the last id?", "c")
    add("config", "inherit", "server.ini", "[default]\nquota={a}\n[test]\nquota={c}\n[east]\nport={b}",
        "If east inherits default unless overridden, what is its quota?", "a")
    add("config", "alias", "index.json", '{{"a":"c","b":{a},"c":{b},"d":{c}}}',
        "Follow the alias in a to its target. What is the target value?", "b")

    add("log", "error", "worker.log", "OK {a}\nERROR {c}\nOK {b}", "Which code is marked ERROR?", "c")
    add("log", "first", "start.log", "00:01 START {b}\n00:03 START {c}\n00:04 STOP {a}",
        "What is the first START code?", "b")
    add("log", "order", "events.log", "18:21 {a}\n07:10 {b}\n12:35 {c}",
        "What code has the latest clock time on the same day?", "a")
    add("log", "retry", "retry.log", "retry {b}\nretry {a}\naccepted {c}",
        "Which code was retried immediately before acceptance?", "a")
    add("log", "sensor", "metrics.log", "north temp {c}\nsouth temp {a}\nnorth pressure {b}",
        "Return the pressure reading from north.", "b")
    add("log", "tail", "tail.log", "done {b}\ndone {c}\npending {a}", "What was the last completed id?", "c")
    add("log", "duration", "timer.log", "{a} 120ms\n{b} 7ms\n{c} 32ms",
        "What id was fastest?", "b")
    add("log", "response", "access.log", "GET /home 200 {a}\nGET /home 404 {b}\nPOST /home 200 {c}",
        "What was the response size for a successful GET?", "a")
    add("log", "warning", "test.log", "warn {c}\ninfo {a}\nerror {b}", "What number follows warn?", "c")
    add("log", "return", "build.log", "build {c} code 1\nbuild {b} code 0\nbuild {a} code 2",
        "Which build returned zero?", "b")

    add("table", "lookup", "regions.csv", "area,id\nwest,{a}\neast,{c}\nnorth,{b}",
        "What is the id for east?", "c")
    add("table", "quote", "list.csv", 'title,id\n"red, green",{a}\nred,{b}\ngreen,{c}',
        "What is the id for the title containing two colors?", "a")
    add("table", "empty", "owners.csv", "owner,id\nLee,{c}\n,{b}\nFox,{a}",
        "What is the id of the row with an empty owner?", "b")
    add("table", "rank", "rank.tsv", "id\tplace\n{a}\t3\n{b}\t1\n{c}\t2",
        "What id took second place?", "c")
    add("table", "unit", "counts.csv", "item,pieces,boxes\nred,{a},{b}\nblue,{c},0",
        "How many pieces for red?", "a")
    add("table", "minimum", "prices.csv", "id,cost\n{a},5\n{c},2\n{b},11",
        "Which item has the lowest cost?", "c")
    add("table", "filter", "visits.csv", "day,site,id\nMon,A,{c}\nTue,A,{a}\nTue,B,{b}",
        "Which id belongs to site A on Tuesday?", "a")
    add("table", "right", "axes.csv", "x,y,z\n{c},{a},{b}",
        "Return the z coordinate.", "b")
    add("table", "zero", "balance.csv", "id,delta\n{b},-1\n{a},1\n{c},0",
        "What id has no change?", "c")
    add("table", "diagonal", "links.csv", "start,end,id\nA,B,{a}\nB,B,{b}\nB,C,{c}",
        "What is the id of the self-loop?", "b")

    add("source", "branch", "choose.py", "def code(x):\n    if x < 0: return {a}\n    if x == 0: return {b}\n    return {c}",
        "Without running code, what does code(0) return?", "b")
    add("source", "fallback", "read.js", "const code = x => x ?? {c};\nconst tags = [{b}, {a}];",
        "What is code(null) by inspection?", "c")
    add("source", "constant", "limits.rs", "const CUT:u32={b};\nconst MAX:u32={a};\nconst DELTA:u32={c};",
        "What integer is assigned to MAX?", "a")
    add("source", "switch", "mode.c", "int f(int x) {{switch(x){{case 2:return {a};case 4:return {c};default:return {b};}}}}",
        "By inspection, what does f(4) return?", "c")
    add("source", "default", "arg.py", "def run(code={a}, ref={b}):\n    return ref\nother = {c}",
        "What does run() return with no arguments, by inspection?", "b")
    add("source", "literal", "main.go", 'var release = "{c}"\nvar snapshot = "{b}"\nvar stable = "{a}"',
        "What digits appear in stable?", "a")
    add("source", "index", "index.py", "codes = [{b}, {c}, {a}]\nchosen = codes[-2]",
        "What is chosen, without executing the file?", "c")
    add("source", "override", "app.js", "const conf = {{ x: {c}, y: {a} }};\nconst next = {{...conf, y: {b}}};",
        "What is next.y, by inspection?", "b")
    add("source", "aliasing", "names.py", "a = {a}\nb = a\na = {b}\nc = {c}",
        "What is the final value of b, without running code?", "a")
    add("source", "params", "get.sql", "SELECT id FROM data WHERE tag = {a} AND value >= {b} LIMIT {c};",
        "What is the limit on returned records?", "c")

    add("notes", "accepted", "decision.md", "Proposed {b}. Approved {c}. Rejected {a}.",
        "Which number was approved?", "c")
    add("notes", "checked", "tasks.md", "- [ ] {a}\n- [x] {b}\n- [ ] {c}",
        "What number is checked off?", "b")
    add("notes", "author", "minutes.txt", "Nadia voted for {a}. Tom voted for {c}. Joe abstained on {b}.",
        "What did Nadia support?", "a")
    add("notes", "target", "release.md", "Move the release from {a} to {b}. Keep {c} in reserve.",
        "What is the new release number?", "b")
    add("notes", "reverse", "plan.md", "June: {a}\nApril: {c}\nMay: {b}",
        "Which number corresponds to the earliest month in the year?", "c")
    add("notes", "district", "places.txt", "Север — {c}\nВосток — {b}\nЮг — {a}",
        "What number is listed for the south (Юг)?", "a")
    add("notes", "link", "manual.md", "Read [primary](#{a}), [backup](#{b}) or [archive](#{c}).",
        "Which digits are in the target of the backup link?", "b")
    add("notes", "contact", "record.txt", "Owner {a}, reviewer {c}, observer {b}.",
        "Which number identifies the reviewer?", "c")
    add("notes", "old", "report.md", "The old price was {a}. It rose to {c} before settling at {b}.",
        "What was the original price?", "a")
    add("notes", "deadline", "todo.md", "After publishing: {c}\nBefore review: {b}\nBetween review and publishing: {a}",
        "Which task comes after review but before publishing?", "a")
    assert len(result) == 50
    return result
