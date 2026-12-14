#!/usr/bin/env python3
"""Real-PTY smoke test for the Sheeps TUI mouse, menu, palette, resize and leader key.

Runs the actual binary inside a pseudo-terminal, feeds SGR mouse sequences,
function keys, leader keys, command palette, and TIOCSWINSZ resizes, and
verifies the rendered VT100 screen buffer via `pyte` (when installed, e.g.
`uv run --with pyte scripts/pty_mouse_smoke.py`), with a raw-stream fallback.
"""

from __future__ import annotations

import fcntl
import os
import pty
import re
import select
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import time

try:
    import pyte  # type: ignore[import-not-found]

    HAS_PYTE = True
except ImportError:
    pyte = None
    HAS_PYTE = False

CSI = re.compile(rb"\x1b\[[0-?]*[ -/]*[@-~]")
OSC = re.compile(rb"\x1b\][^\x07]*(?:\x07|\x1b\\)")
OTHER = re.compile(rb"\x1b[@-_]")
WS = re.compile(r"\s+")
ROWS = 32
COLS = 120
CTRL_SPACE = b"\x00"
CTRL_B = b"\x02"
CTRL_K = b"\x0b"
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
            xdg_runtime = os.path.join(self._temp_dir.name, "runtime")
            for path in (home_dir, xdg_config, xdg_data, xdg_state):
                os.makedirs(path, exist_ok=True)
            os.makedirs(xdg_runtime, mode=0o700, exist_ok=True)

            master, slave = pty.openpty()
            fcntl.ioctl(
                slave,
                termios.TIOCSWINSZ,
                struct.pack("HHHH", ROWS, COLS, 0, 0),
            )
            child_env = os.environ.copy()
            for var in (
                "SHEEPS_CONFIG_DIR",
                "SHEEPS_LEADER",
                "HERDR_SOCKET",
                "HERDR_RUNTIME_DIR",
            ):
                child_env.pop(var, None)
            child_env.update(
                {
                    "TERM": "xterm-256color",
                    "HOME": home_dir,
                    "XDG_CONFIG_HOME": xdg_config,
                    "XDG_DATA_HOME": xdg_data,
                    "XDG_STATE_HOME": xdg_state,
                    "XDG_RUNTIME_DIR": xdg_runtime,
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
            self.rows = ROWS
            self.cols = COLS
            if HAS_PYTE:
                self.screen = pyte.Screen(COLS, ROWS)
                self.stream = pyte.ByteStream(self.screen)
            else:
                self.screen = None
                self.stream = None
        except Exception:
            if slave is not None:
                os.close(slave)
            if master is not None:
                os.close(master)
            self._temp_dir.cleanup()
            raise

    def _ingest(self, chunk: bytes) -> None:
        self.raw.extend(chunk)
        if self.stream is not None:
            self.stream.feed(chunk)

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
            self._ingest(chunk)

    def screen_lines(self) -> list[str]:
        if self.screen is not None:
            lines: list[str] = []
            for y in range(self.screen.lines):
                row = self.screen.buffer[y]
                lines.append(
                    "".join((row[x].data or " ") for x in range(self.screen.columns))
                )
            return lines
        return clean(bytes(self.raw)).splitlines()

    def screen_text(self) -> str:
        return "\n".join(self.screen_lines())

    def find_cell(self, needle: str) -> tuple[int, int] | None:
        """Return 1-based (col, row) of `needle` on the rendered VT100 screen."""
        if self.screen is None:
            return None
        for row_idx, line in enumerate(self.screen_lines()):
            col_idx = line.find(needle)
            if col_idx >= 0:
                return (col_idx + 1, row_idx + 1)
        return None

    def wait_for(self, needle: str, timeout: float) -> None:
        deadline = time.monotonic() + timeout
        target = squash(needle)
        while time.monotonic() < deadline:
            self.pump(0.05)
            haystack = (
                squash(self.screen_text())
                if self.screen is not None
                else squash(clean(bytes(self.raw)))
            )
            if target in haystack:
                return
        tail = self.screen_text() if self.screen is not None else clean(bytes(self.raw))[-2000:]
        raise AssertionError(f"timed out waiting for {needle!r}; screen:\n{tail}")

    def mark(self) -> int:
        return len(self.raw)

    def wait_for_new(self, needle: str, timeout: float, since: int) -> None:
        deadline = time.monotonic() + timeout
        target = squash(needle)
        while time.monotonic() < deadline:
            self.pump(0.05)
            if self.screen is not None:
                if target in squash(self.screen_text()):
                    return
            elif target in squash(clean(bytes(self.raw[since:]))):
                return
        tail = (
            self.screen_text()
            if self.screen is not None
            else clean(bytes(self.raw[since:]))[-2000:]
        )
        raise AssertionError(f"timed out waiting for new {needle!r}; screen:\n{tail}")

    def wait_for_absence(self, needle: str, seconds: float) -> None:
        mark = len(self.raw)
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            self.pump(0.05)
        if self.screen is not None:
            text = squash(self.screen_text())
        else:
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
            self._ingest(chunk)
            saw_output = True

    def resize(self, rows: int, cols: int) -> None:
        """Resize the PTY via TIOCSWINSZ and notify the child with SIGWINCH."""
        mark = self.mark()
        self.rows = rows
        self.cols = cols
        fcntl.ioctl(
            self.master,
            termios.TIOCSWINSZ,
            struct.pack("HHHH", rows, cols, 0, 0),
        )
        if self.proc.poll() is None:
            try:
                os.kill(self.proc.pid, signal.SIGWINCH)
            except ProcessLookupError:
                pass
        if self.screen is not None:
            self.screen.resize(rows, cols)
        self.wait_for_redraw(mark, timeout=2.0)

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

    def click_cell(self, needle: str, fallback: tuple[int, int]) -> None:
        pos = self.find_cell(needle)
        col, row = pos if pos is not None else fallback
        self.click(0, col, row)

    def drain(self, timeout: float = 1.0) -> None:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            ready, _, _ = select.select([self.master], [], [], 0.05)
            if not ready:
                if self.proc.poll() is not None:
                    break
                continue
            try:
                chunk = os.read(self.master, 65536)
            except OSError:
                break
            if not chunk:
                break
            self._ingest(chunk)

    def assert_pty_restored(self) -> None:
        self.drain(0.5)
        raw = bytes(self.raw)
        assert b"\x1b[?1049l" in raw, "the TUI must leave alternate screen on exit"
        assert (
            b"\x1b[?1000l" in raw or b"\x1b[?1006l" in raw
        ), "the TUI must disable mouse capture on exit"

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
    session.click_cell("menu", (15, 1))
    session.wait_for_new("detach", 5, mark)
    session.wait_for_new("settings", 2, mark)
    session.wait_for_new("integrations", 2, mark)
    session.wait_for_new("reload", 2, mark)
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

        # Direct ctrl+k opens the command palette.
        mark = session.mark()
        session.send(CTRL_K)
        session.wait_for_new("command palette", 5, mark)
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
        if session.screen is not None:
            integ_pos = session.find_cell("integrations")
            reload_pos = session.find_cell("reload")
            assert integ_pos is not None and reload_pos is not None
            assert (
                reload_pos[1] == integ_pos[1] + 1
            ), f"expected reload right below integrations, got {integ_pos} vs {reload_pos}"
        session.dismiss_overlay()

        # F10 opens the same menu; settings is the third entry (row 5).
        mark = session.mark()
        session.send(F10)
        session.wait_for_new("settings", 5, mark)
        session.click_cell("settings", (15, 5))
        mark = session.mark()
        session.wait_for_new("config file", 5, mark)
        session.dismiss_overlay()

        # integrations is the fourth entry (row 6).
        open_menu_with_mouse(session)
        session.click_cell("integrations", (15, 6))
        mark = session.mark()
        session.wait_for_new("integrations", 5, mark)
        session.dismiss_overlay()

        # reload is the fifth entry (row 7, after integrations at row 6).
        open_menu_with_mouse(session)
        session.click_cell("reload", (15, 7))
        session.pump(0.4)
        assert session.alive(), "reload must not stop the tui"

        # about is the seventh entry (row 9, after help at row 8).
        open_menu_with_mouse(session)
        session.click_cell("about", (15, 9))
        mark = session.mark()
        session.wait_for_new("mouse and keyboard have parity", 5, mark)
        session.dismiss_overlay()

        # quit is the second entry (row 4) and requires confirmation.
        open_menu_with_mouse(session)
        session.click_cell("quit", (15, 4))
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

        # TIOCSWINSZ resize to 24x80 and back to 32x120 keeps TUI healthy.
        session.resize(24, 80)
        session.wait_for("no bots connected", 5)
        assert session.alive(), "resize to 24x80 must not stop the tui"
        session.resize(32, 120)
        session.wait_for("no bots connected", 5)
        assert session.alive(), "resize back to 32x120 must not stop the tui"

        # The menu detach entry (row 3) closes only the TUI and restores PTY.
        open_menu_with_mouse(session)
        session.click_cell("detach", (15, 3))
        rc = session.proc.wait(timeout=5)
        assert rc == 0, f"expected clean exit 0 on detach, got {rc}"
        session.assert_pty_restored()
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

        # The configured leader also detaches cleanly.
        session.send(CTRL_B + b"d")
        rc = session.proc.wait(timeout=5)
        assert rc == 0, f"expected clean exit 0 on ctrl+b d detach, got {rc}"
        session.assert_pty_restored()
    finally:
        session.close()


def main() -> int:
    binary = sys.argv[1] if len(sys.argv) > 1 else "target/debug/sheeps"
    if not os.path.exists(binary):
        print(f"pty smoke: binary not found: {binary}", file=sys.stderr)
        return 2
    run_default(binary)
    run_configured(binary)
    mode = "pyte" if HAS_PYTE else "raw"
    print(f"pty smoke: ok ({mode})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
