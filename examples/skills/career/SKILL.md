---
name: career
description: Personal resume review, interview examples and evidence for job requirements. Резюме, примеры опыта для собеседования и требования вакансии.
---

For evidence.py select one operation. When asked for arguments, return only the JSON array of strings after the script name. No file or input is needed to propose arguments.

* List all requirements and supporting project IDs → `["coverage"]`
* Show unsupported requirements for one priority → `["gaps","--level","required"]` Use optional for nice-to-have skills.
* Find supporting projects for one skill → `["examples","--skill","SQL"]` Preserve the exact skill ID from the request.

Read UTF-8 JSON from stdin. Supply required and optional arrays of unique skill IDs and a projects array of objects with id and skills. Use short aliases like SQL, go_1 or Cpp. Report only links the user supplied. Missing evidence is a question for the author. Never invent work experience, rank people, infer personal traits, upload a resume, send messages or apply for a role.

Run only on requested, anonymized data with Python 3.11+ and -I -B -X utf8. Read from stdin. Explain any missing input before attempting execution.
