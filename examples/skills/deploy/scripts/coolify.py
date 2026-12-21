"""Interactive operator client for two narrow Coolify MCP operations."""
import argparse
import asyncio
from getpass import getpass, GetPassWarning
import json
import logging
import re
import sys
import warnings

ID = re.compile(r"[A-Za-z0-9][A-Za-z0-9_-]{0,63}")
HOST = re.compile(r"(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}")
DANGEROUS = {"get_env_values","get_logs","GetEnvValues"}
CHANGES = {"deploy","control","rollback_application","cancel_deployment","Deploy"}
STATUS = {"finished","success","failed","cancelled","canceled","queued","in_progress","running","pending"}


def require(ok):
    if not ok:
        raise ValueError("unexpected configuration or response")


def report(result, operation):
    require(not result.isError)
    body = result.structuredContent
    if not isinstance(body,dict) and len(result.content)==1 and result.content[0].type=="text":
        try:
            body = json.loads(result.content[0].text)
        except (ValueError, RecursionError):
            body = None
    data = body.get("data",body) if isinstance(body,dict) else None
    if isinstance(data,list) and len(data)==1:
        data = data[0]
    # Do not echo server prose, logs, URLs, environment or configuration fields.
    safe = dict(tainted=True,operation=operation,status="unverified")
    if isinstance(data,dict):
        status = data.get("status")
        if isinstance(status,str) and status in STATUS:
            safe["status"] = status
        if operation=="deploy":
            uid = data.get("deployment_uuid")
            if isinstance(uid,str) and ID.fullmatch(uid):
                safe["deployment_uuid"] = uid
    return safe


async def perform(session, host, operation, uid, ask):
    require(operation in ("deploy","get_deployment") and ID.fullmatch(uid))
    require(len(host)<=253 and HOST.fullmatch(host))
    catalog, cursor = {}, None
    for _ in range(8):
        page = await session.list_tools(cursor=cursor)
        for tool in page.tools:
            require(tool.name not in catalog and len(catalog)<256)
            catalog[tool.name] = tool
        cursor = page.nextCursor
        if not cursor:
            break
    require(not cursor and operation in catalog and not DANGEROUS.intersection(catalog))
    if operation=="get_deployment":
        require(not CHANGES.intersection(catalog))
    schema = catalog[operation].inputSchema
    props = schema["properties"]
    require(schema["type"]=="object" and isinstance(props,dict))
    field = "deployment_uuid" if operation=="get_deployment" and "deployment_uuid" in props else "uuid"
    require(props[field]["type"]=="string" and set(schema.get("required",[])) <= {field})
    target = "application" if operation=="deploy" else "deployment"
    if ask(f"{host} / {operation} / {target} {uid} [y/N] ").strip().lower()!="y":
        return {"cancelled":True}
    result = await session.call_tool(operation,{field:uid})
    return report(result,operation)


async def remote(host, operation, uid, token):
    import httpx
    from mcp import ClientSession
    from mcp.client.streamable_http import streamable_http_client

    url = httpx.URL(scheme="https",host=host,path="/mcp")
    sent = False

    async def guard(request):
        nonlocal sent
        require(request.url==url)
        if request.method=="POST":
            body = json.loads(await request.aread())
            method = body.get("method")
            require(method in ("initialize","notifications/initialized","tools/list","tools/call"))
            if method=="tools/call":
                require(not sent and body["params"]["name"]==operation)
                sent = True

    async with httpx.AsyncClient(headers={"Authorization":"Bearer "+token},follow_redirects=False,
            trust_env=False,timeout=30,event_hooks={"request":[guard]}) as client:
        async with streamable_http_client(str(url),http_client=client) as (rx,tx,_):
            async with ClientSession(rx,tx) as session:
                await session.initialize()
                return await perform(session,host,operation,uid,input)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=("get_deployment","deploy"))
    parser.add_argument("uuid")
    args = parser.parse_args()
    if not (sys.stdin.isatty() and sys.stdout.isatty() and sys.stderr.isatty()):
        print("An interactive operator terminal is required.",file=sys.stderr)
        return 2
    logging.disable(logging.CRITICAL)
    warnings.simplefilter("error",GetPassWarning)
    try:
        require(ID.fullmatch(args.uuid))
        host = input("Coolify host (DNS name only): ").strip().lower()
        require(len(host)<=253 and HOST.fullmatch(host))
        scope = "deploy" if args.operation=="deploy" else "read"
        if args.operation=="deploy":
            print("Queues the configured remote source. Local preview files are not uploaded.")
        if input(f"Connect to {host} /mcp with a dedicated {scope} token? [y/N] ").strip().lower()!="y":
            return 1
        token = getpass(f"Coolify token ({scope}): ")
        require(re.fullmatch(r"[!-~]{1,2048}",token))
        response = asyncio.run(asyncio.wait_for(remote(host,args.operation,args.uuid,token),90))
        print(json.dumps(response,sort_keys=True))
        return 1 if response.get("cancelled") else 0
    except (Exception,KeyboardInterrupt):
        print("No confirmed result. Check the service before any retry.",file=sys.stderr)
        return 2


if __name__=="__main__":
    raise SystemExit(main())
