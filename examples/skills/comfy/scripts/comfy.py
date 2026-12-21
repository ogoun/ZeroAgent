"""Preview one bounded image job, submit interactively, or inspect a local ComfyUI result."""
import argparse
import http.client
import json
from pathlib import Path
import re
import sys
import uuid

PORT = 8188
MAX_REPLY = 1024 * 1024


def require(ok):
    if not ok:
        raise ValueError("invalid input or service response")


def unique(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs))
    return result


def read_brief(path):
    require(path.is_file() and not path.is_symlink() and path.suffix == ".json")
    with path.open("rb") as stream:
        raw = stream.read(16385)
    require(len(raw) <= 16384)
    return json.loads(raw.decode("utf-8"), object_pairs_hook=unique)


def preview(brief):
    required = {"prompt", "checkpoint", "seed"}
    require(isinstance(brief, dict) and required <= set(brief) <= required | {"width", "height", "steps"})
    text = brief["prompt"]
    require(isinstance(text, str) and text.isprintable() and text.strip() and len(text) <= 1500)
    name = brief["checkpoint"]
    require(isinstance(name, str) and re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9._-]{0,95}\.safetensors", name))
    options = dict(width=512, height=512, steps=20)
    options.update(brief)
    del options["prompt"]
    for field in ("width", "height", "steps", "seed"):
        require(type(options[field]) is int)
    require(0 <= options["seed"] < 2**32 and 1 <= options["steps"] <= 40)
    for n in (options["width"], options["height"]):
        require(256 <= n <= 1024 and n % 64 == 0)
    return options


def request(path, data=None):
    connection = http.client.HTTPConnection("127.0.0.1", PORT, timeout=15)
    try:
        if data is None:
            connection.request("GET", path)
        else:
            body = json.dumps(data).encode()
            connection.request("POST", path, body, {"Content-Type": "application/json"})
        reply = connection.getresponse()
        require(reply.status == 200 and reply.headers.get_content_type() == "application/json")
        raw = reply.read(MAX_REPLY + 1)
        require(len(raw) <= MAX_REPLY)
        result = json.loads(raw.decode("utf-8"), object_pairs_hook=unique)
        require(isinstance(result, dict))
        return result
    finally:
        connection.close()


def job_id(value):
    require(isinstance(value, str) and len(value) == 36 and str(uuid.UUID(value)) == value)
    return value


def render(brief, ask):
    options = preview(brief)
    prompt = brief["prompt"]

    def node(kind, **inputs):
        return {"class_type": kind, "inputs": inputs}

    graph = {
        "1": node("CheckpointLoaderSimple", ckpt_name=options["checkpoint"]),
        "2": node("CLIPTextEncode", text=prompt, clip=["1", 1]),
        "3": node("CLIPTextEncode", text="", clip=["1", 1]),
        "4": node("EmptyLatentImage", width=options["width"], height=options["height"], batch_size=1),
        "5": node("KSampler", seed=options["seed"], steps=options["steps"], cfg=8,
                  sampler_name="euler", scheduler="normal", denoise=1, model=["1", 0],
                  positive=["2", 0], negative=["3", 0], latent_image=["4", 0]),
        "6": node("VAEDecode", samples=["5", 0], vae=["1", 2]),
        "7": node("SaveImage", images=["6", 0], filename_prefix="ZeroAgent"),
    }
    message = (f"ComfyUI 127.0.0.1:{PORT} / one image / {json.dumps(options)}\n"
               f"Prompt: {json.dumps(prompt, ensure_ascii=False)}\nQueue this GPU job? [y/N] ")
    if ask(message).strip().lower() != "y":
        return {"cancelled": True}
    reply = request("/prompt", {"prompt": graph})
    require(not reply.get("node_errors") and not reply.get("error"))
    return {"prompt_id": job_id(reply.get("prompt_id"))}


def status(uid):
    record = request("/history/" + job_id(uid)).get(uid)
    if record is None:
        return {"status": "unknown"}
    state = record["status"]
    if state["status_str"] == "error":
        return {"status": "error"}
    if state["completed"] is not True or state["status_str"] != "success":
        return {"status": "unknown"}
    image, = record["outputs"]["7"]["images"]
    require(image["type"] == "output" and image["subfolder"] == "")
    name = image["filename"]
    require(isinstance(name, str) and re.fullmatch(r"ZeroAgent_[0-9]{1,16}_\.png", name))
    return {"status": "success", "filename": name}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("action", choices=("preview", "render", "status"))
    parser.add_argument("source")
    args = parser.parse_args(argv)
    try:
        if args.action == "status":
            result = status(args.source)
        elif args.action == "render":
            require(all(stream.isatty() for stream in (sys.stdin, sys.stdout, sys.stderr)))
            result = render(read_brief(Path(args.source)), input)
        else:
            result = preview(read_brief(Path(args.source)))
        print(json.dumps(result, sort_keys=True))
        return 1 if result.get("cancelled") or result.get("status") == "error" else 0
    except (Exception, KeyboardInterrupt):
        print("Check brief, terminal and local service. Check the queue before any retry.", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
