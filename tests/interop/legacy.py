"""Two-way check against a2a-sdk 0.3.0 and the official Hello World sample."""
import asyncio
import json
import os
from pathlib import Path
import runpy
import socket
import subprocess
import sys
import threading
import time
from uuid import uuid4

import httpx
import uvicorn
from a2a.client import A2ACardResolver, A2AClient
from a2a.types import MessageSendParams, SendMessageRequest

SAMPLE = Path(sys.argv[1]).resolve()
BINARY = Path(sys.argv[2] if len(sys.argv) > 2 else "target/debug/agent-agnostic-harness").resolve()
ENV = os.environ.copy()
ENV.pop("HARNESS_CONFIG", None)


def check_sample(app, **_):
    # Override the sample's wildcard listener. Use a pre-bound loopback socket.
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        url = f"http://127.0.0.1:{sock.getsockname()[1]}/"
        server = uvicorn.Server(uvicorn.Config(app, log_level="error"))
        thread = threading.Thread(target=server.run, kwargs={"sockets": [sock]}, daemon=True)
        thread.start()
        try:
            for _ in range(200):
                if server.started:
                    break
                time.sleep(0.025)
            assert server.started
            def request(*args):
                raw = subprocess.check_output([BINARY, "a2a", *args], timeout=10, env=ENV)
                return json.loads(raw)
            assert request("discover", url)["name"] == "Hello World Agent"
            assert request(url, "Hello")["parts"][0]["text"] == "Hello World"
            assert request("send", url, "Hello")["parts"][0]["text"] == "Hello World"
            print("A2A 0.3 Hello World passed for discovery, legacy and explicit send")
        finally:
            server.should_exit = True
            thread.join(timeout=5)


async def check_rust():
    proc = subprocess.Popen([BINARY, "serve", "echo", "--port", "0", "--json"],
                            stdout=subprocess.PIPE, env=ENV)
    try:
        url = json.loads(proc.stdout.readline())["url"]
        async with httpx.AsyncClient() as http:
            card = await A2ACardResolver(httpx_client=http, base_url=url).get_agent_card()
            client = A2AClient(httpx_client=http, agent_card=card)
            params = MessageSendParams(message={
                "role": "user", "parts": [{"kind": "text", "text": "SDK 0.3"}],
                "messageId": str(uuid4())
            }, configuration={"blocking": True})
            result = await client.send_message(SendMessageRequest(id=str(uuid4()), params=params))
            task = result.root.result
            assert task.artifacts[0].parts[0].root.text == "SDK 0.3"
            print("Official A2A 0.3 client to Rust server passed")
    finally:
        proc.terminate()
        proc.wait(timeout=5)


asyncio.run(check_rust())
sys.path.insert(0, str(SAMPLE))
uvicorn.run = check_sample
runpy.run_path(str(SAMPLE / "__main__.py"), run_name="__main__")
