"""Interactive smoke test for a compiled harness. Requires pyte and a POSIX PTY."""
from contextlib import contextmanager
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import time

import pyte

ROOT = Path(__file__).resolve().parents[2]
BINARY = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else ROOT / "target/debug/agent-agnostic-harness"


@contextmanager
def terminal(width=88, height=26, args=(), **extra_env):
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", height, width, 0, 0))
    env = dict(os.environ, TERM="xterm-256color")
    env.pop("HARNESS_CONFIG", None)
    env.pop("NO_COLOR", None)
    env.pop("HARNESS_DB", None)
    env.update(extra_env)
    proc = subprocess.Popen([BINARY, *args], stdin=slave, stdout=slave, stderr=slave, env=env)
    screen = pyte.Screen(width, height)
    stream = pyte.ByteStream(screen)

    def send(keys="", expect="", show=False, resize=None):
        if resize:
            columns, lines = resize
            screen.resize(lines=lines, columns=columns)
            fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", lines, columns, 0, 0))
            proc.send_signal(signal.SIGWINCH)
        if keys:
            os.write(master, keys.encode())
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            if proc.poll() is not None:
                raise AssertionError(f"Process exited {proc.returncode}\n" + "\n".join(screen.display))
            if select.select([master], [], [], 0.08)[0]:
                stream.feed(os.read(master, 65536))
                if not expect or select.select([master], [], [], 0.01)[0]:
                    continue
            display = "\n".join(row.rstrip() for row in screen.display)
            if expect in display:
                if show:
                    print(display)
                return display
        raise AssertionError(f"Missing {expect!r}\n" + "\n".join(screen.display))

    try:
        yield send
        os.write(master, b"\x03")
        assert proc.wait(timeout=3) == 0
        assert termios.tcgetattr(slave)[3] & termios.ICANON, "tty did not recover"
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait()
        os.close(master)
        os.close(slave)


with terminal() as send:
    send(expect="Echo repeats", show=True)
    menu = send("draft\x1b[D\x07", "Filter agents", show=True)
    assert menu.index("grok") < menu.index("agy") < menu.index("codex")
    send("antigravity", "1/1")
    send("\x1b", "› draft")
    send("!", "› draf!t")
    send("\x15")
    body = send("Hello\x0asecond line\r", "Last run", show=True)
    assert body.count("second line") == 2
    send("\x1b[200~aaa\r\nbbb\x1b[201~", "bbb")
    send("\x1b[A!", "aaa!")
    send("\x10", "second line")
    send("\x0e", "aaa!")
    assert "Next → lead" in send("\x15/demo\r", "MCP permission", show=True)
    send("y", "SHIP v2.4.1", show=True)
    send("/demo 2.4.0\r", "MCP permission")
    send("y", "HOLD v2.4.0")
    send("/demo\r", "MCP permission")
    send("n", "Approval was declined")
    send("/trace\r", "denied")
    send("\x1b[F\r", "lead · output")
    send("\x1b", "Last run")
    send("\x1b", "Approval was declined")
    send("/clear\r", "Echo repeats")
    assert "second line" not in send("\x1b[A")
    send("/demo invalid\r", "Choose 2.4.0")
    send("\x15//clear\r", "Last run")

with terminal(38, 14) as send:
    send(expect="/agents", show=True)
    send("/demo\r", "MCP permission", show=True)
    send("n", "declined", show=True)
    send("/demo\r", "MCP permission")
    send(expect="Enlarge", resize=(24, 8))
    send("y")
    send(expect="MCP permission", resize=(29, 10))
    send("\x1b[200~y\x1b[201~")
    send("\r")
    send(expect="MCP declined", resize=(42, 16))

with terminal(args=["--config", ROOT / "examples/local.toml"]) as send:
    send(expect="Capitalize ASCII")
    send("private\r", "PRIVATE")
    send("draft\x07", "Filter agents")
    screen = send("copy\r", "Switched to copy")
    assert "› draft" in screen and "PRIVATE" not in screen
    send("\x15")
    assert "private" not in send("\x1b[A")
    send("/run\r", "compare")
    send("\r", "upper + copy")
    result = send("example\r", "EXAMPLE")
    assert "upper + copy" in result and "example" in result

with tempfile.TemporaryDirectory() as directory:
    db = str(Path(directory) / "history.db")
    env = dict(os.environ, HARNESS_DB=db)
    env.pop("HARNESS_CONFIG", None)
    with terminal(args=["--session", "scratch"], HARNESS_DB=db) as send:
        send(expect="saving locally")
        send("first\r", "Last run")
        subprocess.run([BINARY, "--session", "scratch", "run", "second"], env=env,
                       check=True, capture_output=True, timeout=10)
        screen = send("conflict\r", "History not saved")
        assert "in memory" in screen and "saving locally" not in screen
        send("/session scratch\r", "Saving new turns")
        send("\x1b[A", "› second")
        send("\x15/clear\r", "Echo repeats")
        assert "second" not in send("\x1b[A")
    history = subprocess.check_output([BINARY, "--json", "sessions", "show", "scratch"],
                                      env=env, timeout=10)
    assert [run["prompt"] for run in json.loads(history)] == ["first", "second"]

    # An empty PATH guarantees no real provider can be started.
    with terminal(PATH=directory) as send:
        send(expect="Echo repeats")
        send("keep me\x07", "Filter agents")
        send("grok\r", "missing from PATH")
        send("\x1b", "› keep me")
        send("\x15")
    with terminal(args=["--trace", "chat", "grok"], PATH=directory) as send:
        send(expect="missing from PATH")
        send("retry me\r", "Could not start grok")
        send("\x10", "› retry me")
        send("\x07echo\r", "Switched to echo")
        send("\r", "Last run · 2 events")
        assert send("\x1b", "◆ echo").count("retry me") == 2

    # Two independent tools can request permission in the same stage. A single
    # burst of keystrokes must never approve the next request in the queue.
    program = """import sys
prompt = sys.stdin.read()
if "Operator declined" in prompt:
    print("tool declined")
elif "Tool result" in prompt:
    print("tool completed")
else:
    print('{"tool":"canary.release_stats","arguments":{"release":"2.4.1"}}')
"""
    fixture = Path(directory) / "pair.toml"
    fixture.write_text(f"""
[mcp.canary]
command = {json.dumps(str(BINARY))}
args = ["demo-mcp"]
[workflows.pair]
stages = [["left", "right"]]
[agents.slow]
provider = "command"
protocol = "1.0"
command = {{command = {json.dumps(sys.executable)}, args = ["-c", "import time; time.sleep(5)"]}}
[workflows.parallel]
via_a2a = true
stages = [["slow", "echo"], ["echo"]]
""" + "".join(f"""
[agents.{name}]
provider = "command"
command = {{command = {json.dumps(sys.executable)}, args = ["-c", {json.dumps(program)}]}}
tools = ["canary.release_stats"]
""" for name in ["left", "right"]))
    with terminal(args=["--config", fixture]) as send:
        send(expect="Echo repeats")
        send("/run pair check\r", "2 pending")
        assert "1 pending" in send("y" * 64)
        result = send("\r", "Last run")
        assert result.count("tool completed") == result.count("tool declined") == 1
        send("/run parallel wait\r", "Stage 1 of 2")
        progress = send(expect="Done")
        assert "Working" in progress and "A2A 0.3" in progress and "Next → echo" in progress
        send("\x1b", "Stopped")
        send("\x10", "› /run parallel wait")
        send("\x15")

print("Interactive checks passed.")
