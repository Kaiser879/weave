#!/usr/bin/env python3
"""Drive the actual TUI in a PTY, verify settled cells, and save PNG/asciicast captures."""

import argparse
import codecs
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import signal
import struct
import subprocess
import termios
import time

import pyte
from PIL import Image, ImageDraw, ImageFont


ROOT = Path(__file__).resolve().parents[1]
BINARY = ROOT / "target/debug/weave"


class Session:
    def __init__(self, directory, name, width, height, options=()):
        self.directory = directory
        self.name = name
        self.width = width
        self.height = height
        self.initial_size = (width, height)
        self.options = list(options)
        self.master, self.slave = pty.openpty()
        self.original_modes = termios.tcgetattr(self.slave)
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", height, width, 0, 0))
        self.screen = pyte.Screen(width, height)
        self.stream = pyte.Stream(self.screen)
        self.decoder = codecs.getincrementaldecoder("utf-8")()
        self.started = time.monotonic()
        self.events = []
        self.byte_count = 0
        self.actions = []

        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(0, termios.TIOCSCTTY, 0)

        self.child = subprocess.Popen(
            [str(BINARY), "prototype", *self.options],
            stdin=self.slave, stdout=self.slave, stderr=self.slave,
            preexec_fn=controlling_terminal, cwd=ROOT,
            env={**os.environ, "TERM": "xterm-256color"},
        )
        self.pump(0.3)

    def pump(self, seconds):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            readable, _, _ = select.select([self.master], [], [], max(0, deadline - time.monotonic()))
            if not readable:
                break
            data = os.read(self.master, 65536)
            if not data:
                break
            self.byte_count += len(data)
            text = self.decoder.decode(data)
            self.events.append([round(time.monotonic() - self.started, 6), "o", text])
            self.stream.feed(text)

    def key(self, keys, actions=(), delay=0.25):
        os.write(self.master, keys.encode())
        self.actions.extend(actions)
        self.pump(delay)

    def verify(self):
        args = [
            str(BINARY), "prototype", *self.options,
            "--snapshot", f"{self.initial_size[0]}x{self.initial_size[1]}",
        ]
        if self.actions:
            args.extend(["--script", ",".join(self.actions)])
        expected = subprocess.check_output(args, cwd=ROOT, text=True).splitlines()
        actual = self.screen.display
        if actual != expected:
            mismatches = [
                f"row {row}: actual={a!r}, expected={b!r}"
                for row, (a, b) in enumerate(zip(actual, expected)) if a != b
            ]
            raise AssertionError(f"{self.name} differs from settled snapshot\n" + "\n".join(mismatches[:5]))

    def snapshot(self, suffix):
        path = self.directory / f"{self.name}-{suffix}"
        path.with_suffix(".txt").write_text("\n".join(self.screen.display) + "\n")
        geometry_args = [
            str(BINARY), "prototype", *self.options, "--geometry",
            "--snapshot", f"{self.initial_size[0]}x{self.initial_size[1]}",
        ]
        if self.actions:
            geometry_args.extend(["--script", ",".join(self.actions)])
        path.with_suffix(".tsv").write_text(subprocess.check_output(geometry_args, cwd=ROOT, text=True))
        font_path = subprocess.check_output(
            ["fc-match", "-f", "%{file}", "monospace"], text=True
        ).strip()
        font = ImageFont.truetype(font_path, 14)
        cell_width, cell_height = 9, 19
        image = Image.new("RGB", (self.width * cell_width, self.height * cell_height), "#14171d")
        draw = ImageDraw.Draw(image)
        named = {
            "default": "#e6e3da", "black": "#14171d", "white": "#e6e3da",
            "green": "#82be96", "brown": "#ddb467", "blue": "#6696ff",
        }

        def color(value, fallback):
            if value in named:
                return named[value]
            if len(value) == 6 and all(c in "0123456789abcdefABCDEF" for c in value):
                return "#" + value
            return fallback

        for y in range(self.height):
            for x in range(self.width):
                cell = self.screen.buffer[y][x]
                left, top = x * cell_width, y * cell_height
                background = color(cell.bg, "#14171d")
                if cell.bg == "default":
                    background = "#14171d"
                draw.rectangle((left, top, left + cell_width, top + cell_height), fill=background)
                draw.text((left, top), cell.data, font=font, fill=color(cell.fg, "#e6e3da"))
        image.save(path.with_suffix(".png"))

    def resize(self, width, height):
        self.width, self.height = width, height
        self.actions.append(f"resize-{width}x{height}")
        self.screen.resize(lines=height, columns=width)
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", height, width, 0, 0))
        os.killpg(self.child.pid, signal.SIGWINCH)
        self.events.append([round(time.monotonic() - self.started, 6), "r", f"{width}x{height}"])
        self.pump(0.25)

    def close(self, interrupt=False):
        try:
            self.key("\x03" if interrupt else "q", delay=0.1)
            self.child.wait(timeout=5)
            assert self.child.returncode == 0, f"prototype exited {self.child.returncode}"
            assert termios.tcgetattr(self.slave) == self.original_modes, "terminal modes were not restored"
            header = {"version": 2, "width": self.initial_size[0], "height": self.initial_size[1],
                      "env": {"TERM": "xterm-256color"}, "title": self.name}
            with (self.directory / f"{self.name}.cast").open("w") as output:
                output.write(json.dumps(header) + "\n")
                for event in self.events:
                    output.write(json.dumps(event) + "\n")
        finally:
            if self.child.poll() is None:
                os.killpg(self.child.pid, signal.SIGKILL)
                self.child.wait(timeout=5)
            os.close(self.master)
            os.close(self.slave)


def baseline(directory, width, height, theme):
    session = Session(directory, f"{theme}-{width}x{height}", width, height, ["--theme", theme])
    try:
        session.verify()
        session.snapshot("tiled")
        before = session.byte_count
        session.pump(0.15)
        assert session.byte_count == before, "settled fixture emitted idle frames"
        session.key("L", ["next"])
        session.key("p", ["present"])
        session.key("H", ["previous"])
        session.verify()
        session.snapshot("mixed")
        session.key("z", ["zoom"])
        session.verify()
        session.snapshot("editor")
    finally:
        session.close()


def interactions(directory):
    session = Session(directory, "interactions", 100, 25)
    try:
        session.key("n", ["spawn"], delay=0.035)
        session.key("h", ["left"], delay=0.035)
        session.key("l", ["right"])
        session.verify()
        session.key(",", ["consume"])
        session.verify()
        session.snapshot("stack")
        session.key("+", ["taller"])
        session.verify()
        session.key(".", ["expel"])
        session.verify()
        for key, action in [("[", "move-left"), ("s", "width"), ("m", "maximize"),
                            ("m", "maximize"), ("c", "center"), ("Z", "workspace-zoom"),
                            ("z", "zoom"), ("r", "restore"), ("r", "restore")]:
            session.key(key, [action])
            session.verify()
        session.key("w")
        assert "Workspaces" in "\n".join(session.screen.display)
        session.snapshot("picker")
        session.key("\x1b")
        session.key("b", ["hide"])
        session.key("b", ["hide"])
        session.verify()
        session.snapshot("empty")
        session.key("a", ["show-all"])
        session.key("n", ["spawn"], delay=0.035)
        session.key("x", ["close"])
        session.verify()
        session.key("Z", ["workspace-zoom"], delay=0.035)
        session.resize(80, 24)
        session.verify()
        session.snapshot("resized")
        session.key("r", ["restore"])
        session.resize(24, 8)
        session.verify()
        session.snapshot("narrow")
        session.key("\x02")
        assert "PREFIX" in "\n".join(session.screen.display)
        session.key("\x1b")
    finally:
        session.close(interrupt=True)


def reduced(directory):
    session = Session(directory, "reduced-ascii", 80, 24, ["--reduced-motion", "--ascii"])
    try:
        session.verify()
        for key, action in [("n", "spawn"), ("h", "left"), (",", "consume"), ("z", "zoom"), ("r", "restore")]:
            session.key(key, [action], delay=0.08)
            session.verify()
        session.snapshot("settled")
    finally:
        session.close()


def empty_workspace(directory):
    session = Session(directory, "empty-workspace", 80, 24)
    try:
        session.key("x", ["close"])
        session.key("x", ["close"])
        session.verify()
        assert "Empty." in "\n".join(session.screen.display)
        session.snapshot("focused")
        session.key("n", ["spawn"])
        session.verify()
    finally:
        session.close()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", type=Path, default=ROOT / "target/verification/prototype-captures")
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    for theme in ["charcoal", "light"]:
        for width, height in [(80, 24), (160, 48)]:
            baseline(args.output, width, height, theme)
    interactions(args.output)
    reduced(args.output)
    empty_workspace(args.output)
    print("PASS real PTY cells match settled snapshots")
    print("PASS interrupted motion, stacks, reorder, zoom, restore, close, and resize")
    print("PASS mixed presentations, picker, empty view, narrow view, reduced motion, ASCII")
    print("PASS idle emits no frames; q and Ctrl+C restore terminal modes")
    print(f"Captures: {args.output}")


if __name__ == "__main__":
    main()
