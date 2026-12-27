"""Check Rust clients against real local Python SDK servers, without credentials."""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import threading
import time
import uuid

import uvicorn
from a2a.server.agent_execution import AgentExecutor
from a2a.server.request_handlers import DefaultRequestHandler
from a2a.server.routes import create_agent_card_routes, create_jsonrpc_routes
from a2a.server.tasks import InMemoryTaskStore
from a2a.types import (AgentCapabilities, AgentCard, AgentInterface, AgentSkill,
                       Message, Part, Role)
from starlette.applications import Starlette

BINARY = Path(sys.argv[1] if len(sys.argv) > 1 else "target/debug/agent-agnostic-harness").resolve()


def run(*args, stdin=""):
    env = os.environ.copy()
    env.pop("HARNESS_CONFIG", None)
    return subprocess.check_output([BINARY, "--json", *args], text=True,
                                   input=stdin, timeout=20, env=env)


class Echo(AgentExecutor):
    async def execute(self, context, event_queue):
        text = context.message.parts[0].text
        await event_queue.enqueue_event(Message(
            message_id=str(uuid.uuid4()), role=Role.ROLE_AGENT,
            context_id=context.context_id, parts=[Part(text=f"Python received {text}")]
        ))

    async def cancel(self, context, event_queue):
        raise NotImplementedError


def check_a2a():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        url = f"http://127.0.0.1:{sock.getsockname()[1]}/"
        card = AgentCard(
            name="Test echo", version="1", description="Echo one string",
            supported_interfaces=[AgentInterface(url=url, protocol_binding="JSONRPC",
                                                 protocol_version="1.0")],
            default_input_modes=["text/plain"], default_output_modes=["text/plain"],
            capabilities=AgentCapabilities(streaming=True),
            skills=[AgentSkill(id="echo", name="Echo", description="Echo", tags=["test"])],
        )
        handler = DefaultRequestHandler(agent_executor=Echo(), agent_card=card,
                                        task_store=InMemoryTaskStore())
        routes = create_agent_card_routes(card) + create_jsonrpc_routes(handler, "/")
        server = uvicorn.Server(uvicorn.Config(Starlette(routes=routes), log_level="error"))
        thread = threading.Thread(target=server.run, kwargs={"sockets": [sock]}, daemon=True)
        thread.start()
        try:
            for _ in range(200):
                if server.started:
                    break
                time.sleep(0.025)
            assert server.started
            def request(*args):
                return json.loads(run("a2a", "--protocol", "1.0", *args))
            assert request("discover", url)["name"] == "Test echo"
            for method in ("send", "stream"):
                reply = request(method, url, "hello")
                assert reply["message"]["parts"][0]["text"] == "Python received hello"
            print("Rust client to Python A2A 1.0 server passed")
        finally:
            server.should_exit = True
            thread.join(timeout=5)


def check_mcp():
    server = """
from mcp.server.fastmcp import FastMCP
server = FastMCP("test")

@server.tool()
def add(a: int, b: int) -> int:
    return a + b

server.run(transport="stdio")
"""
    lines = run("mcp", sys.executable, "-c", server, stdin='add\n{"a":2,"b":3}\n/quit\n')
    tools, reply = map(json.loads, lines.splitlines())
    assert tools["tools"][0]["name"] == "add"
    assert reply["content"][0]["text"] == "5"
    print("Rust client to Python MCP stdio server passed")


check_a2a()
check_mcp()
