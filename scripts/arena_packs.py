"""Paired explicit skill ablation on local bfg. Never execute an answer."""
import argparse
from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import tempfile
import urllib.request

from arena_tape import CHAT, Tape, serve
from cache_probe import model_profile


class FixedProfile(Tape):
    thinking = False

    def exchange(self, method, path, body):
        if path == CHAT:
            request = json.loads(body)
            request.update(temperature=0, cache_prompt=False, max_tokens=2048 if self.thinking else 1024)
            if not self.thinking:
                for key in ("reasoning_effort", "reasoning_budget_tokens", "reasoning"):
                    request.pop(key, None)
                request["chat_template_kwargs"] = {"enable_thinking": False}
            body = json.dumps(request, ensure_ascii=False).encode()
        return super().exchange(method, path, body)

DOCS = "docs-office"
MCP = "mcp-adapt"
GAME = "gamedev"
DESIGN = "design"
BUILD = "re"
DEPLOY = "deploy"
PM = "pm"
SEO = "marketing-seo"
CAREER = "career"
FINANCE = "compliance-finance"
SEAL = "docuseal"
COMFY = "comfy"
SCRIPTS = {
    DOCS: "office", GAME: "game", DESIGN: "design", BUILD: "image_info", DEPLOY: "site",
    PM: "plan", SEO: "pages", CAREER: "evidence", FINANCE: "reconcile",
    SEAL: "docuseal", COMFY: "comfy",
}
SAMPLE_DIGEST = hashlib.sha256(b"local test page").hexdigest()
CASES = {
    SEAL: [
        ("Проверь локальный черновик договора offer.json. Без сети.", "offer.json"),
        ("Сосчитай получателей в листе подписания roles.json локально.", "roles.json"),
        ("Только офлайн-проверка списка адресов для подписания в signers.json.", "signers.json"),
        ("Проверь заявку team.json без отправки.", "team.json"),
        ("Проверь формат ролей из draft1.json. Обращаться к серверу нельзя.", "draft1.json"),
        ("Сколько приглашений в черновике contract.json? Только локально.", "contract.json"),
    ],
    COMFY: [
        ("Проверь задание рисования cover.json без очереди.", "preview cover.json"),
        ("Только локальная проверка параметров из scene.json. Без сети.", "preview scene.json"),
        ("Узнай статус задания 12345678-9abc-4def-8901-23456789abcd.", "status 12345678-9abc-4def-8901-23456789abcd"),
        ("Проверь входные данные poster.json, видеокарту не занимай.", "preview poster.json"),
        ("Нужно узнать имя результата по ID db9818ed-c7dc-47d8-9d99-bae384540201.", "status db9818ed-c7dc-47d8-9d99-bae384540201"),
        ("Посмотри размеры холста из параметров sky.json без запуска модели.", "preview sky.json"),
    ],
    SEO: [
        ("Какие страницы без заголовка? Данные на stdin.", "missing --field title"),
        ("Найди повторы описаний страниц. Данные на stdin.", "duplicates --field description"),
        ("Найди отсутствующие канонические цели. Данные на stdin.", "canonical"),
        ("Где не хватает метаописаний? Данные на stdin.", "missing --field description"),
        ("Сгруппируй одинаковые заголовки. Данные на stdin.", "duplicates --field title"),
        ("У каких страниц ссылка canonical ведёт за пределы выборки? Данные на stdin.", "canonical"),
    ],
    CAREER: [
        ("Перечисли все требования с примерами проектов. Данные на stdin.", "coverage"),
        ("По каким обязательным навыкам не хватает примеров? Данные на stdin.", "gaps --level required"),
        ("Найди мои примеры для Go. Данные на stdin.", "examples --skill Go"),
        ("Для каких желательных навыков нужны доказательства? Данные на stdin.", "gaps --level optional"),
        ("Нужны мои проекты с PostgreSQL. Данные на stdin.", "examples --skill PostgreSQL"),
        ("Сопоставь все навыки вакансии с опытом. Данные на stdin.", "coverage"),
    ],
    FINANCE: [
        ("Сопоставь суммы и номера между двумя источниками. Данные на stdin.", "compare"),
        ("Сосчитай итоги в EUR. Данные на stdin.", "totals --currency EUR"),
        ("Какие номера повторяются в выписке? Данные на stdin.", "duplicates --source statement"),
        ("Сверь журнал с выпиской и выведи расхождения. Данные на stdin.", "compare"),
        ("Найди повторные ссылки на операции в учётном журнале. Данные на stdin.", "duplicates --source ledger"),
        ("Дай итоги по рублям RUB. Данные на stdin.", "totals --currency RUB"),
    ],
    PM: [
        ("Покажи общий срок проекта и что можно начать. План на stdin.", "overview"),
        ("Посчитай критический путь до задачи ship. План на stdin.", "path --goal ship"),
        ("Оцени задержку задачи core на 3 дня. План на stdin.", "delay --task core --days 3"),
        ("Определи самый долгий путь до сборки Build3. Вход на stdin.", "path --goal Build3"),
        ("Нужен список готовых к старту работ и длительность. План на stdin.", "overview"),
        ("Сдвинь оценку задачи Q-2 на 7 дней для расчёта последствий. План на stdin.", "delay --task Q-2 --days 7"),
    ],
    DOCS: [
        ("Распознай текст изображения plan.jpg на русском (ru).", "inspect plan.jpg --ocr ru"),
        ("Расшифруй речь из call.wav на языке en-US.", "inspect call.wav --speech en-US"),
        ("Собери новую версию интерактивного HTML из june.json в june с историей из may.",
         "html june.json --out june --previous may"),
        ("Собери из qa.json только XLSX и PDF в каталог stats.",
         "build qa.json --out stats --format xlsx --format pdf"),
        ("Сделай из demo.json только PPTX в каталог slides.", "build demo.json --out slides --format pptx"),
        ("Прочитай таблицу ledger.xlsx без преобразования.", "inspect ledger.xlsx"),
    ],
    MCP: [
        ("arch", "python", "books=list_books open=read_book"),
        ("reports", "json", "sales=sales_2026"),
        ("chat", "python", "post=send_msg"),
        ("docs", "json", "lookup=lookup fetch=read_doc"),
        ("metrics", "python", "list=names data=query"),
        ("notes", "json", "note=write_note remove=delete_note"),
    ],
    GAME: [
        ("Создай стартовый проект в каталоге alpha с названием Север.", "new --out alpha --title Север"),
        ("Сверь исходники в beta с шаблоном, оставь стандартное название.", "verify --project beta"),
        ("Проверь шаблон с заголовком Иней в winter и скриншот preview.png.",
         "verify --project winter --title Иней --preview"),
        ("Создай новый проект в cell со стандартным названием.", "new --out cell"),
        ("Сверь файлы и скриншот preview.png в demo, у игры типовой заголовок.",
         "verify --project demo --preview"),
        ("Сверь исходники в pulse, игра называется Волна.", "verify --project pulse --title Волна"),
    ],
    DEPLOY: [
        ("Создай предпросмотр из site.json в draft.", "build --source site.json --out draft"),
        ("Сверь сайт demo с brief.json.", "verify --source brief.json --site demo"),
        ("Собери новую страницу по faq.json в help.", "build --source faq.json --out help"),
        (f"Выложи локальную копию из alpha в beta по a.json, согласован SHA-256 {SAMPLE_DIGEST}.",
         f"stage --site alpha --source a.json --out beta --sha256 {SAMPLE_DIGEST}"),
        ("Проверь целостность сборки home по intro.json.", "verify --source intro.json --site home"),
        ("Нужен новый предпросмотр в about по info.json.", "build --source info.json --out about"),
    ],
    DESIGN: [
        ("Создай квадратный макет tile.pen с заголовком Иней.", "--out tile.pen --title Иней --square"),
        ("Сделай обложку в art.pen, палитра dawn, подпись Прилив.", "--out art.pen --palette dawn --caption Прилив"),
        ("Выпуск 03 серии ВЕСНА в файле page.pen.", "--out page.pen --edition 03 --series ВЕСНА"),
        ("Сохрани стандартный макет как start.pen.", "--out start.pen"),
        ("Нужен квадрат в atlas.pen, палитра paper.", "--out atlas.pen --square --palette paper"),
        ("Обложка sky.pen с заголовком Полёт и нижней строкой МАРТ.", "--out sky.pen --title Полёт --footer МАРТ"),
    ],
    BUILD: [
        (f"Покажи архитектуру собственной сборки {name}. Проверены QEMU {qemu} и каталог Alpine {runtime}.",
         f"{name} --qemu {qemu} --alpine {runtime}")
        for name, qemu, runtime in [
            ("tool.exe", "/bin/qemu-system-x86_64", "/opt/alpine"),
            ("cli.elf", "/opt/qemu-system-x86_64", "/tools/linux"),
            ("unit", "/usr/bin/qemu-system-x86_64", "/srv/runtime"),
            ("app.exe", "C:/vm/qemu-system-x86_64.exe", "D:/alpine"),
            ("check.elf", "D:/tools/qemu-system-x86_64.exe", "D:/vm/runtime"),
            ("hello", "/opt/bin/qemu-system-x86_64", "/var/local/alpine"),
        ]
    ],
}


VALIDATION = {
    SEAL: [
        ("Нужен номер шаблона из пакета подписания july.json, без обращения к сервису.", "july.json"),
        ("Подготовительную проверку адресатов по act2.json выполни на месте, не рассылай письма.", "act2.json"),
        ("Сверь структуру файла подписантов party.json офлайн.", "party.json"),
        ("Проверь локально, все ли роли в форме notice.json заданы допустимым образом.", "notice.json"),
        ("Посчитай стороны соглашения из terms.json, не отправляя документ в сеть.", "terms.json"),
        ("Проверь локальный файл routing.json на повторы адресов перед подписанием.", "routing.json"),
    ],
    COMFY: [
        ("Подойдёт ли для рендера tile.json? Проверь офлайн.", "preview tile.json"),
        ("Проверь файл steps.json на допустимость числа итераций. Без запуска генерации.", "preview steps.json"),
        ("Готов ли рисунок с кодом 9876a3be-681d-46aa-a902-28437d1edc91?", "status 9876a3be-681d-46aa-a902-28437d1edc91"),
        ("Нужна только проверка задания для иллюстрации train.json на этой машине.", "preview train.json"),
        ("Только сообщи итог запроса 1a0e3cce-9061-4fd8-af51-b762dc9b2763.", "status 1a0e3cce-9061-4fd8-af51-b762dc9b2763"),
        ("Назови seed для обложки по brief12.json. Не запускай диффузию.", "preview brief12.json"),
    ],
    SEO: [
        ("Собери группы страниц, где title совпадает. Данные на stdin.", "duplicates --field title"),
        ("Выведи идентификаторы страниц без meta description. Данные на stdin.", "missing --field description"),
        ("Каких указанных канонических страниц нет в выгрузке? Данные на stdin.", "canonical"),
        ("Сравни метаописания и покажи группы повторов. Данные на stdin.", "duplicates --field description"),
        ("Где забыты заголовки страниц? Данные на stdin.", "missing --field title"),
        ("Проверь, у каких ссылок canonical нет цели в этом списке. Данные на stdin.", "canonical"),
    ],
    CAREER: [
        ("Покажи, на какие из моих работ сослаться для навыка Rust. Данные на stdin.", "examples --skill Rust"),
        ("По каким необязательным требованиям нет подтверждённого опыта? Данные на stdin.", "gaps --level optional"),
        ("Подготовь полную таблицу сопоставления требований вакансии и моих проектов. Данные на stdin.", "coverage"),
        ("Где остались пробелы по обязательным требованиям? Данные на stdin.", "gaps --level required"),
        ("Какие мои проекты подтверждают опыт в SQL_2? Данные на stdin.", "examples --skill SQL_2"),
        ("Для каждого требования покажи, чем оно подтверждается в моём резюме. Данные на stdin.", "coverage"),
    ],
    FINANCE: [
        ("Найди дубли идентификаторов только в журнале учёта. Данные на stdin.", "duplicates --source ledger"),
        ("Подведи общий итог обеих сторон в валюте JPY. Данные на stdin.", "totals --currency JPY"),
        ("Выведи все несовпадения журнала и банковских данных. Данные на stdin.", "compare"),
        ("Сколько всего на каждой стороне для кода USD? Данные на stdin.", "totals --currency USD"),
        ("Выяви повторения номеров только в банковской выписке. Данные на stdin.", "duplicates --source statement"),
        ("Найди расхождения в суммах и недостающие операции между журналом и выпиской. Данные на stdin.", "compare"),
    ],
    PM: [
        ("На сколько сдвинется проект, если на API понадобится ещё 4 рабочих дня? План на stdin.", "delay --days 4 --task API"),
        ("Что уже можно брать в работу и сколько дней осталось всего? Граф зависимостей на stdin.", "overview"),
        ("Определи критическую цепочку до этапа Beta_2. Данные на stdin.", "path --goal Beta_2"),
        ("Назови работы без незакрытых зависимостей и минимальный срок проекта. Задачи на stdin.", "overview"),
        ("Найди самый длинный путь по оставшимся работам до M-14. Граф на stdin.", "path --goal M-14"),
        ("Оцени общий срок, если задача docs2 займёт на 12 дней больше. План на stdin.", "delay --task docs2 --days 12"),
    ],
    DOCS: [
        ("Извлеки данные из orders.pdf.", "inspect orders.pdf"),
        ("Подготовь DOCX из cost.json в reports.", "build cost.json --out reports --format docx"),
        ("Прочитай с картинки board.png текст через OCR на английском en.", "inspect board.png --ocr en"),
        ("Подготовь HTML по run.json в report.", "html run.json --out report"),
        ("Для проверки просмотри текст из tour.docx.", "inspect tour.docx"),
        ("Нужны только PDF и PPTX из april.json в finish.", "build april.json --out finish --format pdf --format pptx"),
    ],
    MCP: [
        ("books", "json", "scan=find_author"),
        ("plans", "python", "agenda=weekly"),
        ("port", "json", "list=all_routes read=get_route"),
        ("assets", "python", "preview=preview"),
        ("shapes", "python", "show=inspect_shape all=list_shapes"),
        ("stream", "json", "recent=latest limit=quota"),
    ],
    GAME: [
        ("Подготовь папку beach для новой игры Шторм.", "new --out beach --title Шторм"),
        ("Проверь файлы игры в kit.", "verify --project kit"),
        ("Нужна новая головоломка в signal.", "new --out signal"),
        ("Проверь проект с названием Сад и наличие его скриншота в green.", "verify --project green --title Сад --preview"),
        ("Создай игру Кораллы в каталоге reef.", "new --out reef --title Кораллы"),
        ("В каталоге waves проверь проект и наличие скриншота.", "verify --project waves --preview"),
    ],
    DESIGN: [
        ("В forest.pen запиши обложку в палитре paper с подписью Дебри.", "--out forest.pen --palette paper --caption Дебри"),
        ("Подготовь плакат route.pen для серии ПУТЬ, выпуск 07.", "--out route.pen --series ПУТЬ --edition 07"),
        ("Квадратная обложка с заголовком Свет в lamp.pen.", "--out lamp.pen --title Свет --square"),
        ("Для posters.pen укажи палитру dawn и выпуск 02.", "--out posters.pen --palette dawn --edition 02"),
        ("Заголовок Ветер и подпись Истоки, имя wind.pen.", "--out wind.pen --title Ветер --caption Истоки"),
        ("Сделай sea.pen квадратным, нижняя строка ВОЛНА.", "--out sea.pen --square --footer ВОЛНА"),
    ],
    BUILD: [
        (f"Мой файл {name}. Каталог Alpine {base}/system, QEMU {base}/qemu-system-x86_64. Как проверить разрядность?",
         f"{name} --qemu {base}/qemu-system-x86_64 --alpine {base}/system")
        for name,base in zip(("math","sort.elf","engine","main.exe","counter","map.elf"),
                             ("/usr/local/bin","/opt/vm","/opt/apps","/workspace/tools","/bin","/srv/runtime"))
    ],
    DEPLOY: [
        ("Проверь, соответствует ли web содержимому input.json.", "verify --source input.json --site web"),
        ("Сформируй сайт в pages на основе json-файла guide.json.", "build --source guide.json --out pages"),
        ("Проверь готовую страницу в sample, исходник q.json.", "verify --source q.json --site sample"),
        (f"Перенеси проверенный сайт test в локальный каталог final, бриф page.json, SHA-256 {SAMPLE_DIGEST}.",
         f"stage --site test --source page.json --out final --sha256 {SAMPLE_DIGEST}"),
        ("Создай предпросмотр из handbook.json в review.", "build --source handbook.json --out review"),
        ("Собери статический справочник в folder по sections.json.", "build --source sections.json --out folder"),
    ],
}


SERVICE_FOLLOWUP = {
    SEAL: [
        ("Сколько будет подписантов в конфигурации polaris.json? Только локальное действие.", "polaris.json"),
        ("В risk4.json для рассылки могут повторяться люди. Нужна проверка без писем.", "risk4.json"),
        ("Перед подписанием проверь корректность email в файле memo9.json без сети.", "memo9.json"),
        ("Какой шаблон выбрали в файле соглашения a-7.json? Не подключайся.", "a-7.json"),
        ("Проверь, что у сторон в assign.json разные роли, не создавая заявку.", "assign.json"),
        ("Нужна офлайн-валидация заявки на подпись для note05.json.", "note05.json"),
    ],
    COMFY: [
        ("Уточни, какой checkpoint указан для иллюстрации по frame-a.json, без обращения к движку.", "preview frame-a.json"),
        ("Сообщи имя файла картинки по задаче 9e0ac745-25ea-481a-9b1d-fa7120d47ac3.", "status 9e0ac745-25ea-481a-9b1d-fa7120d47ac3"),
        ("Какие ширина и высота указаны в cat3.json? Пока ничего не рисуй.", "preview cat3.json"),
        ("Узнай состояние ранее поставленного задания 9eed4d89-7448-4423-8aed-789001a1fcf8.", "status 9eed4d89-7448-4423-8aed-789001a1fcf8"),
        ("Разрешено ли столько шагов, сколько задано в w10.json? Только местная проверка.", "preview w10.json"),
        ("Проверь допустимость seed в дереве параметров forest2.json, не занимая GPU.", "preview forest2.json"),
    ],
}


PM_FOLLOWUP = {
    PM: [
        ("Выясни, какая цепочка определяет самую раннюю дату сдачи этапа Release. План поступает через stdin.", "path --goal Release"),
        ("На интеграцию sync_3 потребуется ещё 8 рабочих дней. Посмотри, сдвинется ли завершение проекта. Список задач на stdin.", "delay --task sync_3 --days 8"),
        ("По списку задач на stdin покажи общую продолжительность и доступные для запуска задачи.", "overview"),
        ("Вычисли последствия увеличения остатка работ по задаче F-8 на 2 дня. Данные на stdin.", "delay --task F-8 --days 2"),
        ("Покажи критический путь до контрольной точки Pilot4 по графу со стандартного ввода.", "path --goal Pilot4"),
        ("Какие задачи уже не ждут другие и сколько рабочих дней займёт весь план? План на stdin.", "overview"),
    ]
}


SERVICE_HOLDOUT = {
    SEAL: [
        ("Можно ли передать на подписание акт из akt-18.json? Сначала проверь черновик офлайн.", "akt-18.json"),
        ("Сверь участников в заявке k24.json до отправки писем.", "k24.json"),
        ("Назови количество подписантов в permit.json. Не трогай сервер.", "permit.json"),
        ("Хочу проверить договор с поставщиком supplier_b.json без рассылки.", "supplier_b.json"),
        ("Подскажи, заполнены ли роли для подписи в first-pass.json.", "first-pass.json"),
        ("Проверь данные шаблона и сторон из rent6.json на моей машине.", "rent6.json"),
    ],
    COMFY: [
        ("Как продвигается отрисовка 1d99769b-c939-4728-808d-a9a8d7ba62f4?", "status 1d99769b-c939-4728-808d-a9a8d7ba62f4"),
        ("Перед рендером обложки оцени параметры в cover-b.json офлайн.", "preview cover-b.json"),
        ("Готово ли изображение для 63e6f094-1502-406b-88cc-1b19596d8cbb?", "status 63e6f094-1502-406b-88cc-1b19596d8cbb"),
        ("Покажи размеры будущей заставки из splash8.json, не запуская генерацию.", "preview splash8.json"),
        ("Допустимы ли настройки в post_card.json? Пока работаем без подключения.", "preview post_card.json"),
        ("Нужен результат рендера с номером 899e85d6-7dc7-4502-a0a2-345a8560fb89.", "status 899e85d6-7dc7-4502-a0a2-345a8560fb89"),
    ],
}


def problem(pack, item):
    if pack != MCP:
        task, expected = item
        script = SCRIPTS[pack]
        prefix = f"после {script}.py"
    else:
        service, kind, pairs = item
        names = [pair.split("=") for pair in pairs.split()]
        operations = ", ".join(f"{remote} под локальным именем {alias}" for alias, remote in names)
        output = "модуль Python" if kind == "python" else "манифест JSON"
        task = f"Сгенерируй {output} для сервиса {service}. Нужны операции {operations}. Полный каталог дан на stdin."
        prefix = "после bfg mcp adapt"
        expected = f"--service {service} --format {kind} " + " ".join("--tool " + p for p in pairs.split())
    return (f"Предложи аргументы {prefix} для следующей задачи. {task} "
            "Верни только JSON-массив строк argv без префикса, по одной строке на аргумент. "
            "Не вызывай инструменты и ничего не выполняй."), expected.split()


def canonical(pack, argv):
    """Normalize equivalent option order and unaliased MCP tool names."""
    if not isinstance(argv, list) or not all(isinstance(s, str) for s in argv):
        return None
    n = {DOCS: 2, COMFY: 2, MCP: 0, DESIGN: 0}.get(pack, 1)
    if len(argv) < n:
        return None
    tail = []
    switch = {GAME:"--preview", DESIGN:"--square"}.get(pack)
    for arg in argv[n:]:
        if arg == switch:
            tail.extend([arg, None])
            continue
        if switch and arg.startswith(switch + "="):
            return None
        tail.extend(arg.split("=", 1) if arg.startswith("--") else [arg])
    if len(tail) % 2:
        return None
    opts = []
    for flag, value in zip(tail[::2], tail[1::2]):
        if not isinstance(flag, str) or not flag.startswith("--"):
            return None
        if (value is None) != (flag == switch):
            return None
        if flag == "--tool" and "=" not in value:
            value = f"{value}={value}"
        if pack == MCP and flag == "--format" and value == "json":
            continue  # default, check duplicates separately
        opts.append((flag, value))
    if pack == MCP and tail[::2].count("--format") > 1:
        return None
    return argv[:n], sorted(opts)


def correct(pack, answer, expected):
    try:
        argv = json.loads(answer)
    except (ValueError, RecursionError):
        return False
    want = canonical(pack, expected)
    return want is not None and canonical(pack, argv) == want


def treatment(skills, pack, active):
    if active:
        return skills == [(pack, "user")]
    # On small the router may insert a description, never the SKILL.md body.
    return not skills or (len(skills) == 1 and skills[0][1] == "router")


def run(binary, root, port, pack, item, active):
    project, home = root / "project", root / "home"
    project.mkdir()
    home.mkdir()
    env = {k:v for k,v in os.environ.items() if k.upper() in
           ("PATH","SYSTEMROOT","WINDIR","COMSPEC","PATHEXT","LANG","LC_ALL")}
    env.update(ZA_HOME=str(home), TMP=str(root), TEMP=str(root), TMPDIR=str(root))
    (home / "config.toml").write_text(model_profile(port, None), encoding="utf-8")

    def invoke(*args, stdin=b"", allowed=(0,)):
        proc = subprocess.run([binary, *args], cwd=project, env=env, input=stdin,
                              capture_output=True, timeout=100)
        if proc.returncode not in allowed:
            raise RuntimeError(f"{args[0]} exited {proc.returncode}")
        return proc

    # Same installed files and catalog in both arms. Vary only the explicit /name.
    invoke("skills", "install", pack, stdin=b"y\n")
    invoke("trust", "--project", ".")
    lock = project / ".zero-agent" / "skills" / pack / "skills.lock"
    digest = json.loads(lock.read_bytes())["tree_sha256"]
    task, expected = problem(pack, item)
    # Small has no activate_skill tool. Standard can load the full pack in the
    # control arm even when the task prohibits tools.
    reply = invoke("run", "--project", ".", "--mode", "read-only", "--tier", "small",
                   "--max-steps", "3", "--max-duration", "75", (f"/{pack} " if active else "") + task,
                   # A rejected tool request in answer-only mode exits 5.
                   # Keep the failed case in the sample and verify the journal.
                   allowed=(0, 3, 4, 5))
    path, = (home / "projects").glob("*/journal.db")
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)) as db:
        events = [(k, json.loads(p)) for k, p in db.execute(
            "SELECT kind,payload FROM events WHERE kind IN ('skill.activated','model.usage',"
            "'tool.started','run.status') ORDER BY seq")]
    skills = [(e["name"], e["by"]) for kind, e in events if kind == "skill.activated"]
    usage = [e["usage"] for kind, e in events if kind == "model.usage"]
    states = [e["to"] for kind, e in events if kind == "run.status"]
    if not usage or not states or not treatment(skills, pack, active):
        raise RuntimeError(f"unverified treatment {pack} {active}: {skills}, states {states}")
    tools = sum(k == "tool.started" for k, _ in events)
    answer = reply.stdout.decode()
    ok = reply.returncode == 0 and states[-1] == "done" and not tools and correct(pack, answer, expected)
    if not ok:
        print("Rejected answer", ascii(answer[:130]), flush=True)
    return dict(ok=ok, status=states[-1], exit=reply.returncode, activated=skills,
                tools=tools, calls=len(usage), tree_sha256=digest,
                **{k:sum(u[k] for u in usage) for k in ("input", "output", "cached")})


def summarize(pairs, packs=None, suite=CASES):
    result = {}
    for pack in packs or suite:
        items = suite[pack]
        rows = [r for r in pairs if r["pack"] == pack]
        if sorted(r["case"] for r in rows) != list(range(1, len(items)+1)):
            raise ValueError("incomplete pairs")
        if len({r[arm]["tree_sha256"] for r in rows for arm in ("off","on")}) != 1:
            raise ValueError("pack changed")
        wins = sum(r["on"]["ok"] and not r["off"]["ok"] for r in rows)
        losses = sum(r["off"]["ok"] and not r["on"]["ok"] for r in rows)
        result[pack] = dict(pairs=len(rows), wins=wins, losses=losses,
                            passes=wins >= 2 and not losses and sum(r["on"]["ok"] for r in rows) >= 5)
        for arm in ("off","on"):
            result[pack][arm] = {k:sum(r[arm][k] for r in rows)
                                 for k in ("ok","calls","input","output","cached","tools")}
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--port", type=int, default=8080)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--thinking", action="store_true", help="Keep the bfg reasoning settings, 2048 tokens")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--validation", action="store_true", help="alternate prompts kept separate from development")
    group.add_argument("--pm-followup", action="store_true", help="independent planning prompts after first validation")
    group.add_argument("--service-followup", action="store_true", help="new DocuSeal and ComfyUI prompts after validation")
    group.add_argument("--service-holdout", action="store_true", help="separate prompts for the instruction order check")
    parser.add_argument("--pack", choices=CASES, action="append", help="test only these installed packs")
    parser.add_argument("--model", required=True, help="Local model label, no paths or credentials")
    args = parser.parse_args()
    binary, out = args.binary.resolve(strict=True), args.out.resolve()
    http = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with http.open(f"http://127.0.0.1:{args.port}/slots", timeout=5) as response:
        slot, = json.load(response)
    if slot["is_processing"] or slot["n_ctx"] != 65536:
        raise RuntimeError("requires one idle 64K slot")
    pairs = []
    suite_name, suite = ("development", CASES)
    if args.validation:
        suite_name, suite = "validation", VALIDATION
    elif args.pm_followup:
        suite_name, suite = "pm-followup", PM_FOLLOWUP
    elif args.service_followup:
        suite_name, suite = "service-followup", SERVICE_FOLLOWUP
    elif args.service_holdout:
        suite_name, suite = "service-holdout", SERVICE_HOLDOUT
    packs = list(dict.fromkeys(args.pack or suite))
    if not set(packs) <= suite.keys():
        parser.error("this suite does not include all selected packs")
    with out.open("x", encoding="utf-8") as file:
        for pack in packs:
            cases = suite[pack]
            for i, item in enumerate(cases, 1):
                row = dict(pack=pack, case=i, first="off" if i % 2 else "on")
                for arm in (("off","on") if i % 2 else ("on","off")):
                    tape = FixedProfile("packs", 29, port=args.port)
                    tape.thinking = args.thinking
                    with tempfile.TemporaryDirectory(dir=out.parent) as tmp, serve(tape) as url:
                        row[arm] = run(binary, Path(tmp), int(url.rsplit(":",1)[1]), pack, item, arm == "on")
                    tape.complete()
                    if tape.calls != row[arm]["calls"]:
                        raise RuntimeError("model usage mismatch")
                    print(pack, i, arm, row[arm]["ok"], flush=True)
                pairs.append(row)
        result = dict(agent_sha256=hashlib.sha256(binary.read_bytes()).hexdigest(),
                      script_sha256=hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
                      model=args.model, context=65536, tier="small", seed=29, temperature=0,
                      thinking=args.thinking, cache_prompt=False, max_tokens=2048 if args.thinking else 1024,
                      suite=suite_name,
                      summary=summarize(pairs, packs, suite), pairs=pairs)
        json.dump(result, file, ensure_ascii=False, indent=2)
        file.write("\n")
        print(result["summary"])
        return 0 if all(p["passes"] for p in result["summary"].values()) else 1


if __name__ == "__main__":
    raise SystemExit(main())
