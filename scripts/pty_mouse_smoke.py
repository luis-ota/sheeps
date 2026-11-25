#!/usr/bin/env python3
"""Real-PTY smoke test for the Sheeps TUI mouse and leader key.

Runs the actual binary inside a pseudo-terminal, feeds SGR mouse sequences and
the leader key, and asserts the visible reactions. Synthetic Rust tests cover
the hit map and gesture reducer; this script covers the terminal integration
(capture sequences, raw-mode decoding, redraw and leader configuration).
"""

from __future__ import annotations

import fcntl
import os
import pty
import re
import select
import struct
import subprocess
import sys
import termios
import time

CSI = re.compile(rb"\x1b\[[0-?]*[ -/]*[@-~]")
OSC = re.compile(rb"\x1b\][^\x07]*(?:\x07|\x1b\\)")
OTHER = re.compile(rb"\x1b[@-_]")
ROWS = 32
COLS = 120
CTRL_SPACE = b"\x00"
CTRL_B = b"\x02"
ESC = b"\x1b"


def clean(data: bytes) -> str:
    data = OSC.sub(b"", data)
    data = CSI.sub(b"", data)
    data = OTHER.sub(b"", data)
    return data.decode("utf-8", "replace")


class PtySession:
    def __init__(self, binary: str, env: dict[str, str] | None = None) -> None:
        master, slave = pty.openpty()
        fcntl.ioctl(
            slave,
            termios.TIOCSWINSZ,
            struct.pack("HHHH", ROWS, COLS, 0, 0),
        )
        child_env = os.environ.copy()
        child_env.update(
            {
                "TERM": "xterm-256color",
                "SHEEPS_NO_ANIMATION": "1",
                "SHEEPS_REDUCE_MOTION": "1",
                "SHEEPS_COLOR": "none",
            }
        )
        if env:
            child_env.update(env)
        self.proc = subprocess.Popen(
            [binary, "tui"],
            stdin=slave,
            stdout=slave,
            stderr=slave,
            env=child_env,
            close_fds=True,
            start_new_session=True,
        )
        os.close(slave)
        self.master = master
        self.raw = bytearray()

    def pump(self, seconds: float) -> None:
        deadline = time.monotonic() + seconds
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                return
            ready, _, _ = select.select([self.master], [], [], min(0.05, remaining))
            if not ready:
                continue
            try:
                chunk = os.read(self.master, 65536)
            except OSError:
                return
            if not chunk:
                return
            self.raw.extend(chunk)

    def wait_for(self, needle: str, timeout: float) -> None:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            self.pump(0.05)
            if needle in clean(bytes(self.raw)):
                return
        raise AssertionError(f"timed out waiting for {needle!r}")

    def wait_for_absence(self, needle: str, seconds: float) -> None:
        mark = len(self.raw)
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            self.pump(0.05)
        text = clean(bytes(self.raw[mark:]))
        if needle in text:
            raise AssertionError(f"unexpected {needle!r} after {seconds:.1f}s")

    def send(self, data: bytes) -> None:
        os.write(self.master, data)

    def click(self, button: int, column: int, row: int) -> None:
        self.send(f"\x1b[<{button};{column};{row}M".encode())
        self.send(f"\x1b[<{button};{column};{row}m".encode())

    def close(self) -> None:
        try:
            if self.proc.poll() is None:
                self.proc.terminate()
                try:
                    self.proc.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    self.proc.kill()
                    self.proc.wait(timeout=3)
        finally:
            os.close(self.master)


def run_default(binary: str) -> None:
    session = PtySession(binary)
    try:
        session.wait_for("no bots connected", 15)
        raw = bytes(session.raw)
        assert (
            b"\x1b[?1000h" in raw or b"\x1b[?1006h" in raw
        ), "the TUI must enable SGR mouse capture in a real PTY"

        # Right click on the empty state opens the background context menu.
        session.click(2, 60, 20)
        session.wait_for("context menu", 5)
        session.wait_for("search sheep", 2)

        # Close the menu, then prove ctrl+b is not the default leader.
        session.send(ESC)
        time.sleep(0.2)
        session.send(CTRL_B + b"g")
        session.wait_for_absence("go to sheep", 0.6)

        # ctrl+space is the default leader.
        session.send(CTRL_SPACE + b"g")
        session.wait_for("go to sheep", 5)
        session.send(ESC)
        time.sleep(0.2)

        # Left click and wheel must be accepted without breaking the app.
        session.click(0, 40, 20)
        session.send(b"\x1b[<64;40;20M")
        session.pump(0.3)

        session.send(CTRL_SPACE + b"q")
        session.proc.wait(timeout=5)
    finally:
        session.close()


def run_configured(binary: str) -> None:
    session = PtySession(binary, {"SHEEPS_LEADER": "ctrl+b"})
    try:
        session.wait_for("no bots connected", 15)
        session.send(CTRL_B + b"g")
        session.wait_for("go to sheep", 5)
        session.send(ESC)
        time.sleep(0.2)
        session.send(CTRL_SPACE + b"g")
        session.wait_for_absence("go to sheep", 0.6)
        session.send(CTRL_B + b"q")
        session.proc.wait(timeout=5)
    finally:
        session.close()


def main() -> int:
    binary = sys.argv[1] if len(sys.argv) > 1 else "target/debug/sheeps"
    if not os.path.exists(binary):
        print(f"pty smoke: binary not found: {binary}", file=sys.stderr)
        return 2
    run_default(binary)
    run_configured(binary)
    print("pty smoke: ok")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
