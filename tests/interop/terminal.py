"""Interactive smoke test for a compiled harness. Requires pyte and a POSIX PTY."""
from contextlib import contextmanager
import fcntl
import os
import pty
import select
import struct
import subprocess
import sys
import termios
import time

import pyte

BINARY = sys.argv[1] if len(sys.argv) > 1 else "target/debug/agent-agnostic-harness"


@contextmanager
def terminal(width=88, height=26):
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", height, width, 0, 0))
    env = dict(os.environ, TERM="xterm-256color")
    env.pop("HARNESS_CONFIG", None)
    env.pop("NO_COLOR", None)
    proc = subprocess.Popen([BINARY], stdin=slave, stdout=slave, stderr=slave, env=env)
    screen = pyte.Screen(width, height)
    stream = pyte.ByteStream(screen)

    def send(keys="", expect="", show=False):
        if keys:
            os.write(master, keys.encode())
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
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
    send("\x07", "grok", show=True)
    send("\x1b", "commands")
    send("\x15")
    body = send("Hello\x0asecond line\r", "Last run", show=True)
    assert body.count("second line") == 2
    send("/demo\r", "MCP permission", show=True)
    send("y", "SHIP v2.4.1", show=True)
    send("/demo 2.4.0\r", "MCP permission")
    send("y", "HOLD v2.4.0")
    send("/demo\r", "MCP permission")
    send("n", "Approval was declined")
    send("/trace\r", "denied")
    send("/clear\r", "Echo repeats")

with terminal(38, 14) as send:
    send(expect="/agents", show=True)
    send("/demo\r", "MCP permission", show=True)
    send("n", "declined", show=True)
print("Interactive checks passed.")
