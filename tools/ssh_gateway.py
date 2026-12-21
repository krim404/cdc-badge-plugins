#!/usr/bin/env python3
"""
Serial-to-SSH gateway for the badge's ssh plugin: the badge holds the SSH
session, this script turns the local terminal into its keyboard and screen
over USB serial (`PLUGIN CMD ssh ...`).

Start the SSH app on the badge first. The login happens on the badge: a
password profile asks for the password on the badge screen, a key profile
shows the firmware confirmation (and PIN) on the badge.

    BADGE_PIN=123456 ssh_gateway.py lab
    ssh_gateway.py --serial /dev/cu.usbmodem1101 2

The profile is a slot number or a profile name (see `--list`). The session
gets a PTY of the local terminal's size with TERM=xterm. `~.` at the start of
a line ends the gateway and closes the session; `~~` sends one `~`.

Requires: pyserial. Exit codes: 0 session ended, 1 badge or session error,
2 usage error.
"""

import argparse
import glob
import os
import re
import select
import shutil
import sys
import termios
import time
import tty

SERIAL_BAUD = 115200
REPLY_PREFIX = "| "
PLUGIN = "ssh"
# A plugin that is not running loads first, with its WiFi prerequisite.
CMD_TIMEOUT_S = 20.0
AUTH_TIMEOUT_S = 5.0
LOGIN_TIMEOUT_S = 300.0
LOGIN_POLL_S = 0.5
# `PLUGIN CMD` answers `ERR start <StartResult> <id>`: Busy (10) when the
# plugin's call lock stays taken for 1 s, Locked (13) on a locked badge. A
# busy command does not reach the plugin. The badge main loop stalls for up
# to ~10 s.
START_BUSY = 10
START_LOCKED = 13
BUSY_RETRY_S = 15.0
BUSY_BACKOFF_MIN_S = 0.1
BUSY_BACKOFF_MAX_S = 1.0
NOT_AUTHENTICATED = "Not authenticated"
NO_SESSION = "no session"
SESSION_GONE = "badge locked or shell session ended; SSH session closed"
# Raw bytes per `send`: escaped (at most 4 chars each) they stay below the
# console's 256-byte line.
SEND_CHUNK = 48
POLL_MIN_S = 0.02
POLL_MAX_S = 0.5
POLL_BACKOFF = 1.5
LOGIN_HINTS = {
    "password": "type the password on the badge",
    "hostkey": "check the host key on the badge",
    "signing": "confirm the key login on the badge",
    "connecting": "connecting",
    "login": "logging in",
}
HEX_ESCAPE = re.compile(rb"\\(x[0-9a-fA-F]{2}|[rnt\\])")
SHORT_UNESCAPE = {b"r": b"\r", b"n": b"\n", b"t": b"\t", b"\\": b"\\"}
SHORT_ESCAPE = {0x0D: "\\r", 0x0A: "\\n", 0x09: "\\t", 0x5C: "\\\\"}


class GatewayError(Exception):
    """User-facing failure; message printed to stderr, no traceback."""

    def __init__(self, message: str, exit_code: int = 1):
        super().__init__(message)
        self.exit_code = exit_code


def escape(data: bytes) -> str:
    """C-style escape for `send`: printable ASCII except space and backslash
    as is, every other byte as an escape (the console trims spaces at the
    line ends)."""
    out = []
    for b in data:
        if b in SHORT_ESCAPE:
            out.append(SHORT_ESCAPE[b])
        elif 0x21 <= b <= 0x7E:
            out.append(chr(b))
        else:
            out.append(f"\\x{b:02x}")
    return "".join(out)


def unescape(text: str) -> bytes:
    """Bytes of an `SSH OUT` payload."""
    def one(m):
        code = m.group(1)
        if code[:1] == b"x":
            return bytes([int(code[1:], 16)])
        return SHORT_UNESCAPE[code]
    return HEX_ESCAPE.sub(one, text.encode("latin-1"))


def detect_serial():
    try:
        from serial.tools import list_ports

        for p in list_ports.comports():
            if any(k in p.device for k in ("ACM", "USB", "usbmodem", "COM")):
                return p.device
    except ImportError:
        pass
    for pat in ("/dev/ttyACM*", "/dev/ttyUSB*", "/dev/cu.usbmodem*"):
        hits = glob.glob(pat)
        if hits:
            return hits[0]
    return None


class Badge:
    """`PLUGIN CMD ssh` over the serial console."""

    def __init__(self, port: str):
        import serial  # pyserial

        try:
            self.s = serial.Serial(port, SERIAL_BAUD, timeout=0.2)
        except serial.SerialException as e:
            raise GatewayError(f"cannot open {port}: {e}")
        time.sleep(0.3)
        self.s.reset_input_buffer()

    def close(self):
        self.s.close()

    def auth(self, pin: str):
        self.s.write(f"AUTH {pin}\r\n".encode())
        end = time.monotonic() + AUTH_TIMEOUT_S
        while time.monotonic() < end:
            line = self.s.readline().decode(errors="replace").strip().lstrip(">").strip()
            if line.startswith("OK") or "Unknown command" in line:
                return
            if line.startswith("ERR"):
                raise GatewayError(f"AUTH rejected: {line}")
        raise GatewayError("AUTH: no answer from the badge")

    def cmd(self, args: str):
        """Run one command; return (ok, reply lines without the `| `). A busy
        plugin is asked again with a growing pause for up to BUSY_RETRY_S."""
        busy = f"ERR start {START_BUSY} {PLUGIN}"
        end = time.monotonic() + BUSY_RETRY_S
        delay = BUSY_BACKOFF_MIN_S
        while True:
            ok, lines = self.cmd_once(args)
            if ok or lines[-1:] != [busy] or time.monotonic() + delay > end:
                return ok, lines
            time.sleep(delay)
            delay = min(delay * 2, BUSY_BACKOFF_MAX_S)

    def cmd_once(self, args: str):
        self.s.write(f"PLUGIN CMD {PLUGIN} {args}\r\n".encode())
        lines = []
        end = time.monotonic() + CMD_TIMEOUT_S
        while time.monotonic() < end:
            raw = self.s.readline()
            if not raw:
                continue
            line = raw.decode("utf-8", errors="replace").rstrip("\r\n")
            if line.startswith(REPLY_PREFIX):
                lines.append(line[len(REPLY_PREFIX):])
            elif line == "OK" or line.startswith("OK "):
                return True, lines
            elif line.startswith("ERR"):
                return False, lines + [line]
        raise GatewayError(f"no answer to '{args.split()[0]}'")


def fields(lines, tag):
    """Payloads of the `SSH <tag> ...` lines."""
    head = f"SSH {tag}"
    return [l[len(head):].lstrip(" ") for l in lines if l == head or l.startswith(head + " ")]


def errors(lines):
    return "; ".join(fields(lines, "ERR")) or "; ".join(lines) or "error"


def check_session(what: str, ok: bool, lines):
    """Raise for a failed session command; a lock (which logs the console out
    and unloads the plugin) or a session that is gone gets SESSION_GONE."""
    if ok:
        return
    gone = (
        any(NOT_AUTHENTICATED in l for l in lines)
        or f"ERR start {START_LOCKED} {PLUGIN}" in lines
        or NO_SESSION in fields(lines, "ERR")
    )
    raise GatewayError(SESSION_GONE if gone else f"{what}: {errors(lines)}")


def state(badge: Badge):
    ok, lines = badge.cmd("status")
    if not ok:
        raise GatewayError(f"status: {errors(lines)}")
    st = fields(lines, "STATE")
    return (st[0] if st else "idle"), lines


def wait_for_login(badge: Badge):
    shown = None
    end = time.monotonic() + LOGIN_TIMEOUT_S
    while time.monotonic() < end:
        st, lines = state(badge)
        if st in ("open", "closed"):
            return st
        if st == "idle":
            raise GatewayError("login cancelled on the badge")
        if st != shown:
            print(f"[{LOGIN_HINTS.get(st, st)}]", file=sys.stderr)
            shown = st
        time.sleep(LOGIN_POLL_S)
    raise GatewayError("login timed out")


def send(badge: Badge, data: bytes):
    for i in range(0, len(data), SEND_CHUNK):
        ok, lines = badge.cmd("send " + escape(data[i:i + SEND_CHUNK]))
        check_session("send", ok, lines)


def drain(badge: Badge, out):
    """Write buffered session output to `out`. Return (got output, more
    waiting, close reason or None)."""
    ok, lines = badge.cmd("out")
    check_session("out", ok, lines)
    got = False
    for lost in fields(lines, "LOST"):
        out.write(f"\r\n[ssh_gateway: {lost} bytes lost]\r\n".encode())
        got = True
    for chunk in fields(lines, "OUT"):
        out.write(unescape(chunk))
        got = True
    out.flush()
    closed = fields(lines, "CLOSED")
    return got, bool(fields(lines, "MORE")), (closed[0] if closed else None)


class EscapeFilter:
    """`~.` at the start of a line ends the gateway, `~~` types one `~`."""

    def __init__(self):
        self.line_start = True
        self.tilde = False

    def feed(self, data: bytes):
        """Return (bytes to send, quit)."""
        out = bytearray()
        for b in data:
            if self.tilde:
                self.tilde = False
                if b == ord("."):
                    return bytes(out), True
                if b != ord("~"):
                    out.append(ord("~"))
            elif self.line_start and b == ord("~"):
                self.tilde = True
                continue
            out.append(b)
            self.line_start = b in (0x0D, 0x0A)
        return bytes(out), False


def session_loop(badge: Badge):
    stdin = sys.stdin.fileno()
    out = sys.stdout.buffer
    esc = EscapeFilter()
    interval = POLL_MIN_S
    saved = termios.tcgetattr(stdin)
    tty.setraw(stdin)
    try:
        while True:
            ready, _, _ = select.select([stdin], [], [], interval)
            active = False
            if ready:
                data, quit_now = esc.feed(os.read(stdin, 1024))
                if data:
                    send(badge, data)
                    active = True
                if quit_now:
                    return None
            got, more, closed = drain(badge, out)
            if closed is not None:
                return closed
            active = active or got
            if more:
                interval = 0
            elif active:
                interval = POLL_MIN_S
            else:
                interval = min(max(interval, POLL_MIN_S) * POLL_BACKOFF, POLL_MAX_S)
    finally:
        termios.tcsetattr(stdin, termios.TCSADRAIN, saved)


def run(args) -> int:
    port = args.serial or detect_serial()
    if not port:
        raise GatewayError("no serial port found (pass --serial <device>)", 2)
    badge = Badge(port)
    try:
        pin = os.environ.get("BADGE_PIN")
        if pin:
            badge.auth(pin)
        if args.list:
            ok, lines = badge.cmd("profiles")
            for l in lines:
                if l.startswith("SSH ") and not l.startswith("SSH END"):
                    print(l[len("SSH "):])
            return 0 if ok else 1
        st, _ = state(badge)
        if st == "open":
            print("[attaching to the running session]", file=sys.stderr)
        else:
            cols, rows = shutil.get_terminal_size()
            ok, lines = badge.cmd(f"open {args.profile} {cols} {rows}")
            if not ok:
                raise GatewayError(f"open: {errors(lines)}")
            st = wait_for_login(badge)
        reason = session_loop(badge) if st == "open" else None
        if reason is None and st == "closed":
            _, lines = state(badge)
            reason = (fields(lines, "REASON") or ["closed"])[0]
        badge.cmd("close")
        print(f"\r\n[{reason or 'gateway closed'}]", file=sys.stderr)
        return 0
    finally:
        badge.close()


def main() -> int:
    ap = argparse.ArgumentParser(description="Use the badge's ssh plugin as a serial-to-SSH gateway.")
    ap.add_argument("profile", nargs="?", help="profile slot number or name")
    ap.add_argument("--serial", metavar="DEVICE", help="serial device (default: auto-detect)")
    ap.add_argument("--list", action="store_true", help="list the profiles and exit")
    args = ap.parse_args()
    if not args.list and not args.profile:
        ap.error("a profile is required (or --list)")
    if not sys.stdin.isatty() and not args.list:
        print("error: stdin is not a terminal", file=sys.stderr)
        return 2
    try:
        return run(args)
    except ImportError:
        print("error: pyserial is not installed (pip install pyserial)", file=sys.stderr)
        return 2
    except GatewayError as e:
        print(f"error: {e}", file=sys.stderr)
        return e.exit_code
    except KeyboardInterrupt:
        return 1


if __name__ == "__main__":
    sys.exit(main())
