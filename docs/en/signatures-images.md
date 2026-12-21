# Document signing and image generation

[Documentation](../README.md) · **English** · [Русский](../signatures-images.md)

In a trusted project, open **Settings → Project → Install skill**. Select **Document signing · docuseal** or **Images in ComfyUI · comfy**. `bfg skills install docuseal` and `bfg skills install comfy` are available in the terminal. Review the files before installing and confirm the change to the project composition. The scripts require only Python 3.11 or newer with the standard library.

## Signing via DocuSeal

Prepare a document template in DocuSeal. Check the content, signing order, and notification settings. In a private folder, create a local `draft.json` draft in UTF-8. Specify the template number, the roles in the same order, and the addresses. The values below are fictitious.

```json
{
  "template_id": 41,
  "submitters": [
    {"role": "First Party", "email": "left@example.invalid"},
    {"role": "Свидетель", "email": "right@example.invalid"}
  ]
}
```

The `/docuseal Проверь draft.json локально` command checks the structure and duplicates. The script returns the template number and the number of recipients. From one to ten distinct recipients are allowed, with unique roles and simple addresses with a lowercase domain. If the model must not see the data, work with the file only on your own, outside the chat and outside the directories accessible to the agent. Review the script itself before running it.

```powershell
$seal = ".zero-agent/skills/docuseal/scripts/docuseal.py"
python -I -B -X utf8 $seal draft.json
python -I -B -X utf8 $seal draft.json --action inspect
```

The first command works offline. The second reads the template through the [DocuSeal API](https://www.docuseal.com/docs/api) and verifies the role order. In a separate terminal, specify the DNS name of the API server with HTTPS on the standard port, for example `api.docuseal.com`. Confirm the connection and enter a separate key with minimal privileges in the hidden terminal field. Use read-only access for verification. Do not pass the key into the chat or in arguments.

**The next command can send real emails.** Run it yourself only when the document and the list have been fully verified.

```powershell
python -I -B -X utf8 $seal draft.json --action send_documents
```

Before sending, check the server, the template number and name, and all roles and addresses in signing order once more. Only `y` on the last `[y/N]` request allows creating a single submission with invitations by email. Enter cancels the send. SMS is disabled. The submission number and the number of recipients are printed. This confirms only that the submission was created; check delivery and signing in the service. If the response is lost, check the submission list first. There is no automatic retry.

Verification does not lock the document version on the server. Do not modify the template between verification and sending. Automatic notifications and copies configured separately on the server should be checked in DocuSeal itself. The script does not upload files, does not sign documents on behalf of a person, and does not start the DocuSeal service.

## Images via a local ComfyUI

You need a separately running [ComfyUI](https://docs.comfy.org/development/comfyui-server/comms_routes) on `127.0.0.1:8188`. Use a trusted instance with a model for the standard Stable Diffusion schema, including CLIP and the VAE. Create `scene.json`, replacing the file name with the name of an already installed model.

```json
{
  "prompt": "Зелёные холмы после дождя, акварель",
  "checkpoint": "landscape.safetensors",
  "seed": 29,
  "width": 512,
  "height": 512,
  "steps": 20
}
```

The `/comfy Проверь scene.json без запуска` command checks the parameters locally. Required: a one-line description of up to 1500 characters, a file name without a path, and an integer seed from 0 to 4294967295. Dimensions are set in multiples of 64, from 256 to 1024; the number of steps from 1 to 40. The example shows the default dimensions and number of steps. Custom graphs and model downloads are not supported.

```powershell
$comfy = ".zero-agent/skills/comfy/scripts/comfy.py"
python -I -B -X utf8 $comfy preview scene.json
```

Check that the GPU is available. In a separate terminal, run `python -I -B -X utf8 $comfy render scene.json`. Check the text and the parameters. After `y`, on the `[y/N]` request the script queues a single image and returns `prompt_id`. The ComfyUI history also stores the prompt text.

Pass the received identifier to `/comfy Проверь статус задания <ID>` or to `python -I -B -X utf8 $comfy status <ID>`. On success, the script shows the PNG name in the ComfyUI output directory. A `unknown` status means no confirmed result is available yet. Check the queue before running it again. The agent does not free GPU memory and does not stop other models.
