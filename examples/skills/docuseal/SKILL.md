---
name: docuseal
description: Check signature requests and signer roles offline. Подпись документов, проверка ролей шаблона и адресов получателей. Локальный черновик на подпись.
---

Аргументы docuseal.py. Если просят только argv, сразу верни JSON-массив из одной строки с точным именем файла из задания. Это подбор аргументов. Не вызывай инструменты, не открывай файл, не добавляй флаги, команды или пояснения.

Все локальные проверки выполняются при одном и том же вызове. Номер шаблона, число получателей, формат ролей и проверка адресов входят в него автоматически. Примеры для разных входных файлов

* «Узнай номер шаблона в copy3.json» → ["copy3.json"]
* «Проверь список подписантов из letter.json» → ["letter.json"]

Only validate an existing local draft or prepare a local draft explicitly requested by the user. Work from a trusted project in a private location. Never upload a document or make a network call. Never run inspect or send_documents, fill in approvals, read an API key, or ask for one in chat. Network operations belong to the operator in a separate terminal.

The draft is a UTF-8 JSON object with a positive integer template_id and submitters, an ordered array of one to ten objects with role and email. Use the existing template ID and the role order supplied by the user. No guessed recipients, implicit copies, flags, links, messages, credentials, signing fields or auto-signing. Do not copy addresses into logs or your answer. If details are missing, explain the required fields without requesting private data in chat.

When the user requests actual execution, use Python 3.11+ with -I -B -X utf8 and .zero-agent/skills/docuseal/scripts/docuseal.py followed only by the actual draft filename. Only use the default offline preview.

Report only the template ID and recipient count. Offline validation cannot confirm a remote template, authorization or delivery. Ask the operator to check the document, automation settings and all recipients in DocuSeal before any send. An uncertain result requires human verification, never automatic retry.
