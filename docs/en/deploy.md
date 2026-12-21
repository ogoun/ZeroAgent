# Preview and deploy the site

[Documentation](../README.md) · **English** · [Русский](../deploy.md)

Install the package with the `bfg skills install deploy` command. Confirm trust after reviewing the files. In the project you can write "/deploy Build a local directory from brief.json into preview, show the page and verify the files". Python 3.11 or later is required. Use a separate working folder outside the root of the live site.

## Local page

Save the text in `brief.json` in UTF-8. All four fields are required. From one to 24 sections are allowed. Markup in text fields is displayed literally.

```json
{
  "label": "Справочник",
  "title": "Станция",
  "intro": "Краткое руководство для группы наблюдателей.",
  "sections": [
    {"heading": "Начало работы", "text": "Выберите маршрут."},
    {"heading": "Завершение", "text": "Сохраните журнал наблюдений."}
  ]
}
```

PowerShell commands from the project root create the page and verify it before transfer. For names use Latin letters and digits, hyphen, dot and underscore. The first character must be a letter.

```powershell
$site = '.zero-agent/skills/deploy/scripts/site.py'
python -I -B -X utf8 $site build --source brief.json --out preview
python -I -B -X utf8 $site verify --source brief.json --site preview
```

Open `preview/index.html` in a browser. Check the text, the availability of all sections and the absence of closed data. Save the approved `sha256` value from the report. The `stage` command repeats the build in memory, compares it with the single file in `preview` and with the approved fingerprint. On a match it writes the verified bytes to a new directory. An existing directory is not overwritten.

```powershell
$digest = Read-Host 'SHA-256 проверенной страницы'
python -I -B -X utf8 $site stage --source brief.json --site preview --out release --sha256 $digest
```

The local result is `release/index.html`. It contains no external resources. No server is started. For an existing application with its own build, use its own verification and publishing process.

## Separate operation in Coolify

The `coolify.py` script manages an already configured remote application. It does not upload files from your computer. Before deploying, check in Coolify the command, environment, application UUID, source, revision, build settings and rollback method. The revision of the remote branch may change between the check and the run.

You need [MCP in Coolify](https://coolify.io/docs/mcp/setup) enabled, a verified server DNS name with HTTPS, and a separate Python environment with the `mcp==1.30.0` package. The skill installer does not install dependencies. The owner performs the operations in a separate interactive terminal. The agent profile and chat must not receive the token.

* To read status, use a separate token with only the `read` permission and the **deployment** identifier.
* To run a deployment, use a separate token with only `deploy` and the **application** identifier. The queue can start a build and replace the running version.

Permissions are described in the [Coolify access model](https://coolify.io/docs/mcp/how-mcp-works) and the [list of operations](https://coolify.io/docs/mcp/capabilities/deployments). The script checks the available catalog and rejects operations with access to journals or environment variables. The catalog does not provide a full guarantee of minimal permissions. Verify them when creating each token.

```powershell
$client = '.zero-agent/skills/deploy/scripts/coolify.py'
$deployment = Read-Host 'UUID развёртывания'
python -I -B -X utf8 $client get_deployment $deployment
```

To run a deployment after a separate decision to publish, use the application UUID.

```powershell
$application = Read-Host 'UUID приложения'
python -I -B -X utf8 $client deploy $application
```

Enter only the host name, without a path or port. Check the address before confirming the connection. The client uses HTTPS on the standard port with the path `/mcp`, without redirects or proxy variables. Enter the token in the terminal's hidden field. Before the operation the client shows the host, action and UUID again. Only `y` or `Y` in response to `[y/N]` continues the operation.

The client returns only limited metadata. `queued` status means the request has been queued. On `unverified`, an error or a connection drop, check the state in Coolify itself before any repeated actions. To verify readiness, open the required version of the application separately and make sure it works. The script does not support batch operations, forced rebuilds or automatic rollback.
