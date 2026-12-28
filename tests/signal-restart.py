#!/usr/bin/env python3
"""Linux: python3 tests/signal-restart.py target/debug/pi-desktop

Uses Xvfb, Lavapipe, xdotool, ImageMagick and Tesseract to exercise the real
window, without inheriting the user's display, hub, config or service sockets.
"""

import ctypes
import json
import os
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

from fixtures.local_server import answer_hello

HOST = socket.gethostname()
HUB = Path(__file__).resolve().parent / "fixtures/fake_pi_server.py"


@contextmanager
def running(argv, env):
    with subprocess.Popen(argv, env=env, cwd=env["HOME"], stdout=subprocess.PIPE) as process:
        try:
            yield process
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()


def setup(home):
    (home / "pi").mkdir()
    config = home / ".config/pi-desktop"
    config.mkdir(parents=True)
    (config / "hub").write_text(HOST + "\n")
    sessions = [
        {
            "sessionId": name,
            "name": name,
            "cwd": "/fixture",
            "status": "running",
            "owner": "server",
            "attachment": "rpc",
            "runtimeInstanceId": "worker-" + name,
        }
        for name in ["other", "selected"]
    ]
    messages = {"selected": [{"role": "user", "content": "orchard history", "timestamp": 1700000000000}]}
    machine = {"sessions": sessions, "messages": messages}
    state = home / "hub.json"
    state.write_text(json.dumps({"hub": HOST, "machines": {HOST: machine}}))
    return {
        "HOME": str(home),
        "PATH": "/usr/bin:/bin",
        "LANG": "C.UTF-8",
        "XDG_RUNTIME_DIR": str(home),
        "PI_DESKTOP_PI": str(HUB),
        "FAKE_PI_STATE": str(state),
        "FAKE_PI_LOG": str(home / "commands"),
        "VK_DRIVER_FILES": "/usr/share/vulkan/icd.d/lvp_icd.json",
        "HTTPS_PROXY": "http://127.0.0.1:1",  # Keep update checks offline.
        "OMP_THREAD_LIMIT": "1",
    }


def wait_visible(env, expected):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        image = subprocess.check_output(["import", "-window", "root", "png:-"], env=env, timeout=5)
        text = subprocess.run(
            ["tesseract", "stdin", "stdout", "--psm", "11"],
            env=env,
            input=image,
            capture_output=True,
            check=True,
            timeout=5,
        ).stdout.decode()
        if expected in text:
            return
    raise AssertionError(f"{expected!r} missing from window: {text!r}")


@contextmanager
def open_draft(argv, env, server, previous, addition):
    log = Path(env["FAKE_PI_LOG"])
    log.write_text("")
    with running(argv, env) as app:
        answer_hello(server)
        wait_visible(env, "orchard history")
        if previous:
            wait_visible(env, previous)
        (window,) = subprocess.check_output(
            ["xdotool", "search", "--onlyvisible", "--pid", str(app.pid)], env=env, text=True, timeout=5
        ).splitlines()
        subprocess.run(
            ["xdotool", "windowfocus", window, "key", "End", "type", "--delay", "25", addition],
            env=env,
            check=True,
            timeout=5,
        )
        wait_visible(env, previous + addition)
        yield app
    commands = [json.loads(line) for line in log.read_text().splitlines()]
    assert [c["sessionId"] for c in commands if c["type"] == "attach_session"] == ["selected"], commands
    assert not any(c["command"]["type"] == "prompt" for c in commands if c["type"] == "session_rpc"), commands


def check_saved(app, action, state, expected):
    result = app.wait(timeout=10)
    assert result == 0, f"{action}: exit status {result}"
    (snapshot,) = state.glob("window-*/snapshot.json")
    assert stat.S_IMODE(snapshot.stat().st_mode) == 0o600
    data = json.loads(snapshot.read_text())
    selected = {"hub": HOST, "host": HOST, "session_id": "selected"}
    assert data["selected"] == selected, data
    (draft,) = data["drafts"]
    assert draft["owner"] == selected and draft["draft"]["text"] == expected, data
    print(f"{action}: selected, draft {expected!r}, clean exit, snapshot 0600")


def request_close(env, pid):
    # Xvfb has no window manager to relay a close request. Send the same
    # WM_DELETE_WINDOW message that a window manager sends to the client.
    window = subprocess.check_output(
        ["xdotool", "search", "--onlyvisible", "--pid", str(pid)], env=env, timeout=5
    )
    x11 = ctypes.CDLL("libX11.so.6")
    x11.XOpenDisplay.restype = ctypes.c_void_p
    display = ctypes.c_void_p(x11.XOpenDisplay(env["DISPLAY"].encode()))
    assert display
    try:
        protocols = x11.XInternAtom(display, b"WM_PROTOCOLS", 1)
        delete = x11.XInternAtom(display, b"WM_DELETE_WINDOW", 1)
        assert protocols and delete
        # XEvent is 24 longs; ClientMessage (33), 32-bit data, first word = protocol.
        event = (ctypes.c_long * 24)(33, 0, 1, display.value, int(window), protocols, 32, delete)
        assert x11.XSendEvent(display, int(window), 0, 0, ctypes.byref(event))
    finally:
        x11.XCloseDisplay(display)


def check_failed_save(app, state):
    # Break the path only after startup has successfully restored the SIGHUP draft.
    state.rename(state.with_name("saved"))
    state.touch()
    app.send_signal(signal.SIGTERM)
    result = app.wait(timeout=10)
    assert result > 0, f"failed save: expected an error exit, got {result}"
    print(f"SIGTERM: blocked snapshot path, exit status {result}")


def main(binary):
    # Disable GLX so Xvfb does not load hardware graphics drivers.
    display = [
        "Xvfb",
        "-displayfd",
        "1",
        "-nolisten",
        "tcp",
        "-screen",
        "0",
        "1440x960x24",
        "-extension",
        "GLX",
    ]
    with tempfile.TemporaryDirectory() as directory, socket.socket(socket.AF_UNIX) as server:
        home = Path(directory)
        env = setup(home)
        server.bind(str(home / "pi/server.sock"))
        server.listen(1)
        server.settimeout(15)
        with running(display, env) as xvfb:
            env["DISPLAY"] = f":{int(xvfb.stdout.readline())}"
            state = home / ".local/state/pi-desktop"
            first = [binary, "--session", HOST + ":selected"]
            with open_draft(first, env, server, "", "winter garden") as app:
                app.send_signal(signal.SIGTERM)
                check_saved(app, "SIGTERM", state, "winter garden")
            with open_draft([binary], env, server, "winter garden", " notes") as app:
                app.send_signal(signal.SIGHUP)
                check_saved(app, "SIGHUP", state, "winter garden notes")
            with open_draft([binary], env, server, "winter garden notes", " today") as app:
                request_close(env, app.pid)
                check_saved(app, "window close", state, "winter garden notes today")
            # A copy with its own state directory reads and writes only there.
            default, own = home / ".local/state", home / "own-state"
            default.rename(own)
            env["XDG_STATE_HOME"] = str(own)
            with open_draft([binary], env, server, "winter garden notes today", " here") as app:
                check_failed_save(app, own / "pi-desktop")
            assert not default.exists(), "the default state directory was used"


if __name__ == "__main__":
    (binary,) = sys.argv[1:]
    main(os.path.abspath(binary))
