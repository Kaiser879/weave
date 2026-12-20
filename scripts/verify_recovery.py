"""Exercise layout recovery against isolated foreground daemons."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager


def cli(*args):
    return json.loads(subprocess.check_output([binary, *args], env=env, timeout=5))


@contextmanager
def daemon():
    process = subprocess.Popen([binary, "daemon"], env=env)
    try:
        for _ in range(300):
            assert process.poll() is None
            if sock.exists():
                break
            time.sleep(.01)
        assert sock.exists()
        yield
    finally:
        process.terminate()
        assert process.wait(timeout=10) == 0


def layout(info):
    return (info["focused"], info["workspaces"],
            [[w[k] for k in ("id", "workspace", "column", "hidden")] for w in info["windows"]])


binary = sys.argv[1]
with tempfile.TemporaryDirectory() as directory:
    root = Path(directory)
    sock = root / "test.sock"
    snapshot = root / "test.sock.layout"
    config = root / "config.toml"
    marker = root / "launches"
    env = dict(os.environ, WEAVE_SOCKET=str(sock), WEAVE_CONFIG=str(config),
               HOME=directory, PRIVATE_TOKEN="environment-secret")
    for key in ("WEAVE_WINDOW", "WEAVE_SESSION"):
        env.pop(key, None)
    config.write_text('shell="/bin/sh"\n')
    with daemon():
        first = cli("new", "demo")["focused"]
        cli("workspace", "new", "tools")
        cli("window", "spawn", "--cwd", directory, "--", "sh", "-c",
            'echo once >> launches; exec sleep 90', "argument-secret")
        cli("window", "focus", first)
        cli("column", "consume")
        cli("column", "width", "30")
        hidden = cli("window", "spawn")["id"]
        cli("window", "hide", "--window", hidden)
        before = cli("info")
        assert before["windows"][0]["column"] == before["windows"][1]["column"]
        assert marker.read_text() == "once\n"
    original = snapshot.read_text()
    assert "secret" not in original and "PRIVATE_TOKEN" not in original
    assert snapshot.stat().st_mode & 0o777 == 0o600
    with daemon():
        after = cli("info")
        assert layout(before) == layout(after)
        assert all(w["pid"] is None for w in after["windows"])
        cli("window", "show", hidden)
        cli("window", "close", "--window", hidden)
        cli("window", "start", "--window", first)
        assert cli("window", "list")[0]["pid"]
        assert marker.read_text() == "once\n"
    data = json.loads(snapshot.read_text())
    column = data["sessions"][0]["model"]["workspaces"][0]["columns"][0]
    assert column["width"] == {"Cells": 30}
    column["width"] = {"Fraction": [1, 0]}
    for bad in ("{", json.dumps(data), original.replace('"version":1', '"version":2')):
        snapshot.write_text(bad)
        result = subprocess.run([binary, "daemon"], env=env, timeout=5, capture_output=True)
        assert result.returncode == 1 and snapshot.read_text() == bad
    snapshot.write_text(original)
    config.write_text('shell="/bin/sh"\nrestart_shells=true\n')
    with daemon():
        assert all(w["pid"] is None for w in cli("window", "list"))
        cli("window", "start", "--window", first, "--cwd", directory)
        cli("window", "spawn", "--", "sleep", "90")
    with daemon():
        windows = cli("window", "list")
        assert windows[0]["pid"] and all(w["pid"] is None for w in windows[1:])
        assert marker.read_text() == "once\n"
