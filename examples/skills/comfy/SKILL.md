---
name: comfy
description: Image generation with ComfyUI. Подготовка иллюстрации по описанию, генерация изображения, локальная проверка параметров рендера.
---

Аргументы comfy.py. Если просят только argv, сразу верни JSON-массив из двух строк. Первая строка — операция, вторая — точное имя файла или ID из задания. Не используй инструменты, не открывай файлы, не проверяй наличие сервиса, не добавляй флаги или пояснения.

* Любой вопрос о параметрах задания в JSON, включая размер, модель, шаги или seed, использует preview. Пример «Проверь параметры в card.json» → ["preview","card.json"]
* Любой вопрос о результате уже поставленной задачи по ID использует status. Пример «Какой статус у 558a18f8-8143-4596-8cd2-86f81c9060d9?» → ["status","558a18f8-8143-4596-8cd2-86f81c9060d9"]

Prepare a local UTF-8 JSON brief only when requested. Use exactly prompt (single-line text), checkpoint (an existing simple safetensors filename confirmed by the operator), seed (integer 0 to 4294967295) and optionally width and height (256 to 1024 in multiples of 64, default 512), steps (1 to 40, default 20). No custom nodes, URL, credentials, private data, paths, unrelated files or downloads. Do not select or fetch a model on your own.

When the user requests actual execution, use Python 3.11+ with -I -B -X utf8 and .zero-agent/skills/comfy/scripts/comfy.py. For offline validation use preview. To check a known local job with permission, use status.

Only the operator can start a GPU job with render FILE.json in a separate terminal after checking the actual prompt and current load. Never invoke render or approve a job. Do not resubmit on failure. Only report an output filename for a completed job. A successful preview does not indicate a running server or a finished image.
