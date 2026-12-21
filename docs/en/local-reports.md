# Verify local data

[Documentation](../README.md) · **English** · [Русский](../local-reports.md)

Go to **Settings → Project → Install skill**, select the desired package, review the file list, and confirm the installation. For new files, folder trust must be verified again. Each command below uses only the export you provide. The scripts require Python 3.11 or later. Use anonymized data up to 1 MiB in UTF-8. If you send it in a conversation, it may end up in the journal and reach the selected model. For local verification, you can invoke the script directly.

## Page metadata

After installing `marketing-seo`, ask the agent `/marketing-seo Найди повторяющиеся заголовки в pages.csv`. Write short page identifiers into the `id` and `canonical` columns. Leave `canonical` empty if it is not set.

```csv
id,title,description,canonical
p1,Зима,Каталог,p1
p2,ЗИМА,,p3
```

The `duplicates --field title` command returns a group of `["p1","p2"]`. For comparison, the script normalizes case and whitespace to a common form. `missing --field description` finds an empty description on `p2`. Both commands work with `title` and `description`. The `canonical` command reports a missing `p3` target in the export. Checking whether it exists on the site must be done separately.

## Experience for a résumé

The `/career Покажи, какие обязательные требования из profile.json остались без примеров` request matches the job requirements against your projects. The `required` and `optional` lists contain different skill identifiers. Names, addresses, and full résumés are not needed here.

```json
{"required":["SQL","Rust"],"optional":["Go"],"projects":[{"id":"P1","skills":["SQL"]}]}
```

`coverage` shows all requirements and the related projects. `gaps --level required` returns `["Rust"]`; for desirable skills, specify `optional`. `examples --skill SQL` finds `P1`. An empty list means there is no confirmation in the provided data.

## Reconcile transactions

The `/compliance-finance Сопоставь операции из records.json и укажи расхождения` request compares the journal and the statement. Each row has three fields in this order — the transaction alias, the three-letter currency code, and the signed integer amount in the minor units of that currency. Use the same scale on both sides.

```json
{"ledger":[["A","RUB",10000]],"statement":[["A","RUB",9900]]}
```

`compare` detects a difference in amounts. `totals --currency RUB` returns a difference of 100 between the journal and the statement. The total includes all rows, including duplicates. `duplicates --source ledger` looks for duplicate identifiers within a single currency in the journal, and `statement` checks the statement. Reconciliation does not modify documents or make payments.

## Run from PowerShell

```powershell
$OutputEncoding = [System.Text.UTF8Encoding]::new($false)
Get-Content -Encoding UTF8 -Raw pages.csv | python -I -B -X utf8 .zero-agent/skills/marketing-seo/scripts/pages.py duplicates --field title
Get-Content -Encoding UTF8 -Raw profile.json | python -I -B -X utf8 .zero-agent/skills/career/scripts/evidence.py gaps --level required
Get-Content -Encoding UTF8 -Raw records.json | python -I -B -X utf8 .zero-agent/skills/compliance-finance/scripts/reconcile.py compare
```
