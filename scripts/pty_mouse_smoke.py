#!/usr/bin/env python3
"""Real-PTY smoke test for the Sheeps TUI mouse, menu and leader key.

Runs the actual binary inside a pseudo-terminal, feeds SGR mouse sequences,
function keys and the leader key, and asserts the visible reactions. Synthetic
Rust tests cover the hit map and gesture reducer; this script covers the
terminal integration (capture sequences, raw-mode decoding, redraw, app menu
and leader configuration).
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
import tempfile
import termios
import time

CSI = re.compile(rb"\x1b\[[0-?]*[ -/]*[@-~]")
OSC = re.compile(rb"\x1b\][^\x07]*(?:\x07|\x1b\\)")
OTHER = re.compile(rb"\x1b[@-_]")
WS = re.compile(r"\s+")
ROWS = 32
COLS = 120
CTRL_SPACE = b"\x00"
CTRL_B = b"\x02"
ESC = b"\x1b"
F10 = b"\x1b[21~"
DOWN = b"\x1b[B"
ENTER = b"\r"


def clean(data: bytes) -> str:
    data = OSC.sub(b"", data)
    data = CSI.sub(b"", data)
    data = OTHER.sub(b"", data)
    return data.decode("utf-8", "replace")


def squash(text: str) -> str:
    """Ratatui skips unchanged blank cells, so match without whitespace."""
    return WS.sub("", text)


class PtySession:
    def __init__(self, binary: str, env: dict[str, str] | None = None) -> None:
        self._temp_dir = tempfile.TemporaryDirectory(prefix="sheeps-pty-smoke-")
        master: int | None = None
        slave: int | None = None
        try:
            home_dir = os.path.join(self._temp_dir.name, "home")
            xdg_config = os.path.join(self._temp_dir.name, "config")
            xdg_data = os.path.join(self._temp_dir.name, "data")
            xdg_state = os.path.join(self._temp_dir.name, "state")
            for path in (home_dir, xdg_config, xdg_data, xdg_state):
                os.makedirs(path, exist_ok=True)

            master, slave = pty.openpty()
            fcntl.ioctl(
                slave,
                termios.TIOCSWINSZ,
                struct.pack("HHHH", ROWS, COLS, 0, 0),
            )
            child_env = os.environ.copy()
            child_env.pop("SHEEPS_CONFIG_DIR", None)
            child_env.pop("SHEEPS_LEADER", None)
            child_env.update(
                {
                    "TERM": "xterm-256color",
                    "HOME": home_dir,
                    "XDG_CONFIG_HOME": xdg_config,
                    "XDG_DATA_HOME": xdg_data,
                    "XDG_STATE_HOME": xdg_state,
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
            slave = None
            self.master = master
            master = None
            self.raw = bytearray()
        except Exception:
            if slave is not None:
                os.close(slave)
            if master is not None:
                os.close(master)
            self._temp_dir.cleanup()
            raise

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
            if squash(needle) in squash(clean(bytes(self.raw))):
                return
        raise AssertionError(f"timed out waiting for {needle!r}")

    def mark(self) -> int:
        return len(self.raw)

    def wait_for_new(self, needle: str, timeout: float, since: int) -> None:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            self.pump(0.05)
            if squash(needle) in squash(clean(bytes(self.raw[since:]))):
                return
        tail = clean(bytes(self.raw[since:]))[-2000:]
        raise AssertionError(f"timed out waiting for new {needle!r}; screen tail:\n{tail}")

    def wait_for_absence(self, needle: str, seconds: float) -> None:
        mark = len(self.raw)
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            self.pump(0.05)
        text = squash(clean(bytes(self.raw[mark:])))
        if squash(needle) in text:
            raise AssertionError(f"unexpected {needle!r} after {seconds:.1f}s")

    def wait_for_redraw(
        self, since: int, timeout: float = 2.0, settle: float = 0.05
    ) -> None:
        """Wait for PTY output after an action and drain the redraw burst."""
        deadline = time.monotonic() + timeout
        saw_output = len(self.raw) > since
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                if not saw_output:
                    raise AssertionError(
                        f"timed out waiting for redraw after {timeout:.1f}s"
                    )
                return
            wait = min(settle if saw_output else 0.05, remaining)
            ready, _, _ = select.select([self.master], [], [], wait)
            if not ready:
                if saw_output:
                    return
                continue
            try:
                chunk = os.read(self.master, 65536)
            except OSError:
                return
            if not chunk:
                return
            self.raw.extend(chunk)
            saw_output = True

    def dismiss_overlay(self, timeout: float = 2.0) -> None:
        """Send ESC to close an active overlay and wait for its redraw."""
        mark = self.mark()
        self.send(ESC)
        self.wait_for_redraw(mark, timeout=timeout)

    def send(self, data: bytes) -> None:
        os.write(self.master, data)

    def click(self, button: int, column: int, row: int) -> None:
        self.send(f"\x1b[<{button};{column};{row}M".encode())
        self.send(f"\x1b[<{button};{column};{row}m".encode())

    def alive(self) -> bool:
        self.pump(0.2)
        return self.proc.poll() is None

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
            try:
                os.close(self.master)
            finally:
                self._temp_dir.cleanup()


def open_menu_with_mouse(session: PtySession) -> int:
    mark = session.mark()
    session.click(0, 15, 1)
    session.wait_for_new("detach", 5, mark)
    session.wait_for_new("settings", 2, mark)
    session.wait_for_new("quit", 2, mark)
    return mark


def run_default(binary: str) -> None:
    session = PtySession(binary)
    try:
        session.wait_for("no bots connected", 15)
        raw = bytes(session.raw)
        assert (
            b"\x1b[?1000h" in raw or b"\x1b[?1006h" in raw
        ), "the TUI must enable SGR mouse capture in a real PTY"

        # Right click on the empty state opens the background context menu
        # with background-only actions.
        mark = session.mark()
        session.click(2, 60, 20)
        session.wait_for_new("context menu", 5, mark)
        session.wait_for_new("search sheep", 2, mark)
        session.wait_for_new("reload", 2, mark)
        session.wait_for_new("about", 2, mark)
        session.dismiss_overlay()

        # The leader opens the same background menu; down + enter runs palette.
        mark = session.mark()
        session.send(CTRL_SPACE + b"m")
        session.wait_for_new("context menu", 5, mark)
        mark = session.mark()
        session.send(DOWN + ENTER)
        session.wait_for_new("command palette", 5, mark)
        session.dismiss_overlay()

        # Prove ctrl+b is not the default leader.
        session.send(CTRL_B + b"g")
        session.wait_for_absence("go to sheep", 0.6)

        # ctrl+space is the default leader.
        mark = session.mark()
        session.send(CTRL_SPACE + b"g")
        session.wait_for_new("go to sheep", 5, mark)
        session.dismiss_overlay()

        # The visible top button opens the app menu with detach first.
        open_menu_with_mouse(session)
        session.dismiss_overlay()

        # F10 opens the same menu; settings is the third entry.
        mark = session.mark()
        session.send(F10)
        session.wait_for_new("settings", 5, mark)
        session.click(0, 15, 5)
        mark = session.mark()
        session.wait_for_new("config file", 5, mark)
        session.dismiss_overlay()

        # about is the sixth entry.
        open_menu_with_mouse(session)
        session.click(0, 15, 8)
        mark = session.mark()
        session.wait_for_new("mouse and keyboard have parity", 5, mark)
        session.dismiss_overlay()

        # reload is the fourth entry and re-reads the snapshot. Its status
        # toast is drawn over existing cells, so the PTY diff stream is not a
        # reliable place to match it; reopening the card proves it closed.
        open_menu_with_mouse(session)
        session.click(0, 15, 6)
        session.pump(0.4)
        assert session.alive(), "reload must not stop the tui"

        # quit is the second entry and requires confirmation.
        open_menu_with_mouse(session)
        session.click(0, 15, 4)
        mark = session.mark()
        session.wait_for_new("quit stops the runtime", 5, mark)
        session.dismiss_overlay()
        assert session.alive(), "esc must cancel the quit confirmation"

        # Down + Enter also runs the second entry from the keyboard.
        open_menu_with_mouse(session)
        mark = session.mark()
        session.send(DOWN + ENTER)
        session.wait_for_new("quit stops the runtime", 5, mark)
        session.dismiss_overlay()

        # The menu detach entry closes only the TUI.
        open_menu_with_mouse(session)
        session.click(0, 15, 3)
        session.proc.wait(timeout=5)
    finally:
        session.close()


def run_configured(binary: str) -> None:
    session = PtySession(binary, {"SHEEPS_LEADER": "ctrl+b"})
    try:
        session.wait_for("no bots connected", 15)
        mark = session.mark()
        session.send(CTRL_B + b"g")
        session.wait_for_new("go to sheep", 5, mark)
        session.dismiss_overlay()
        session.send(CTRL_SPACE + b"g")
        session.wait_for_absence("go to sheep", 0.6)

        # The configured leader also detaches.
        session.send(CTRL_B + b"d")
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
