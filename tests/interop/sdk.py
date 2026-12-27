"""Exercise the harness from official Python A2A 1.x and MCP clients."""
import asyncio
import json
import os
from pathlib import Path
import subprocess
import sys
import uuid

from a2a.client import ClientConfig, create_client
from a2a.types import (GetTaskRequest, ListTasksRequest, Message, Part, Role,
                       SendMessageRequest, TaskState)
from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client

BINARY = Path(sys.argv[1] if len(sys.argv) > 1 else "target/debug/agent-agnostic-harness").resolve()


async def a2a(url, streaming):
    async with await create_client(url, ClientConfig(streaming=streaming)) as client:
        text = "SDK streaming" if streaming else "SDK blocking"
        request = SendMessageRequest(message=Message(
            message_id=str(uuid.uuid4()), role=Role.ROLE_USER, parts=[Part(text=text)]
        ))
        events = [event async for event in client.send_message(request)]
        first = events[0].task
        assert first.id and first.context_id
        task = await client.get_task(GetTaskRequest(id=first.id))
        assert task.artifacts[0].parts[0].text == text
        assert task.status.state == TaskState.TASK_STATE_COMPLETED
        assert len(task.history) == 2
        tasks = await client.list_tasks(ListTasksRequest(context_id=first.context_id))
        assert tasks.total_size == 1 and tasks.tasks[0].id == first.id
        if streaming:
            assert events[1].artifact_update.artifact.parts[0].text == text
            assert events[-1].status_update.status.state == TaskState.TASK_STATE_COMPLETED
        print(f"A2A 1.0 passed for {text}, {len(events)} events")


async def mcp():
    params = StdioServerParameters(command=str(BINARY), args=["demo-mcp"])
    async with stdio_client(params) as (read, write):
        async with ClientSession(read, write) as client:
            await client.initialize()
            tools = await client.list_tools()
            assert [tool.name for tool in tools.tools] == ["release_stats"]
            result = await client.call_tool("release_stats", {"release": "2.4.1"})
            assert json.loads(result.content[0].text)["errors"] == 8
            print("MCP stdio passed")


async def main():
    env = os.environ.copy()
    env.pop("HARNESS_CONFIG", None)
    process = subprocess.Popen(
        [BINARY, "serve", "echo", "--port", "0", "--json"], env=env,
        stdout=subprocess.PIPE, text=True,
    )
    try:
        url = json.loads(process.stdout.readline())["url"]
        await a2a(url, False)
        await a2a(url, True)
        await mcp()
    finally:
        process.terminate()
        process.wait(timeout=5)


asyncio.run(main())
