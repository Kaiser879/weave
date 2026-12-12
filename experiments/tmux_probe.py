#!/usr/bin/env python3
"""Disposable M0 experiment. Uses a private tmux server, never the user's server.

The native backend is compared against tmux's documented control interfaces:
capture-pane for screen text and style, separate primary/alternate screens,
child query handling, clipboard routing, hidden-window lifetime, and two flat
panes. tmux has no per-cell frame or nested-workspace control API, so those
checks are reported as OPEN rather than forced through a proxy.
"""

import os
import subprocess
import tempfile
import time


def run():
    with tempfile.TemporaryDirectory(prefix="weave-tmux-", dir="/tmp/opencode") as directory:
        base = ["tmux", "-f", "/dev/null", "-S", os.path.join(directory, "socket")]

        def tmux(*args, check=True):
            return subprocess.run(
                [*base, *args], check=check, capture_output=True, text=True, timeout=10
            ).stdout.strip()

        def send(pane, command):
            tmux("send-keys", "-t", pane, "-l", command)
            tmux("send-keys", "-t", pane, "Enter")

        def key(pane, name):
            tmux("send-keys", "-t", pane, name)

        def capture(pane, *options):
            return tmux("capture-pane", "-p", *options, "-t", pane)

        def wait_for(pane, marker, *options):
            deadline = time.monotonic() + 8
            while time.monotonic() < deadline:
                screen = capture(pane, *options)
                if marker in screen:
                    return screen
                time.sleep(0.02)
            raise RuntimeError(f"missing {marker!r} in {capture(pane, *options)!r}")

        def wait_alternate(pane, marker):
            deadline = time.monotonic() + 8
            while time.monotonic() < deadline:
                try:
                    primary = capture(pane, "-a")
                except subprocess.CalledProcessError:
                    time.sleep(0.02)
                    continue
                if marker in primary:
                    return primary
                time.sleep(0.02)
            raise RuntimeError(f"alternate screen never appeared for {marker!r}")

        def new_window(name):
            return tmux(
                "new-window", "-d", "-P", "-F", "#{pane_id}", "-t", "weave", name
            )

        try:
            first = tmux(
                "new-session", "-d", "-P", "-F", "#{pane_id}",
                "-x", "80", "-y", "24", "-s", "weave", "exec sh",
            )
            tmux("set-option", "-g", "window-size", "manual")
            tmux("set-option", "-g", "set-clipboard", "on")
            pid = tmux("display-message", "-p", "-t", first, "#{pane_pid}")
            send(first, "token=kept; printf 'FIRST:%s\\n' \"$$\"")
            wait_for(first, f"FIRST:{pid}")
            second = new_window("exec sh")
            send(second, "printf 'SECOND_%s\\n' SCREEN")
            wait_for(second, "SECOND_SCREEN")
            send(first, "printf 'HIDDEN:%s:%s\\n' \"$$\" \"$token\"")
            wait_for(first, f"HIDDEN:{pid}:kept")
            print("PASS tmux retains independent screens and hidden shell identity")

            tmux("resize-window", "-t", first, "-x", "97", "-y", "31")
            send(first, "printf 'SIZE:'; stty size")
            wait_for(first, "SIZE:31 97")
            print("PASS tmux owns and changes the child's PTY dimensions")

            control = subprocess.run(
                [*base, "-C", "attach-session", "-t", "weave"],
                input=f"capture-pane -p -e -t {first}\ndetach-client\n",
                capture_output=True, text=True, timeout=5, check=True,
            )
            if f"HIDDEN:{pid}:kept" not in control.stdout or "%begin" not in control.stdout:
                raise RuntimeError(f"control capture failed: {control.stdout!r}")
            print("PASS documented control mode returns a retained screen")

            send(first, r"printf '\033[1;31;44mSTY%s\033[0m\n' LED_TMUX")
            styled = wait_for(first, "STYLED_TMUX", "-e")
            if not all(code in styled for code in ("\x1b[1m", "\x1b[31m", "\x1b[44m")):
                raise RuntimeError(f"styled capture lost attributes: {styled!r}")
            print("PASS tmux capture-pane -e returns styled text")

            send(first, r"printf '\347\225\214e\314\201\n'")
            unicode = wait_for(first, "界e\u0301")
            if "界e\u0301" not in unicode:
                raise RuntimeError(f"combining text missing: {unicode!r}")
            print("PASS tmux capture-pane preserves wide and combining text")

            tmux("resize-pane", "-t", first, "-x", "10", "-y", "20")
            send(first, "printf 'ABCDEFGHIJKLM%s' NOP")
            wait_for(first, "MNOP", "-J")
            joined = capture(first, "-J")
            if "ABCDEFGHIJKLMNOP" not in joined:
                raise RuntimeError(f"soft wrap was not rejoined: {joined!r}")
            print("PASS tmux capture-pane -J rejoins a soft-wrapped row")
            tmux("resize-window", "-t", first, "-x", "97", "-y", "31")

            alternate = new_window("exec sh")
            send(alternate, r"printf 'PRIMARY_%s\n' TMUX")
            wait_for(alternate, "PRIMARY_TMUX")
            send(alternate, r"printf '\033[?1049hALT_%s\n' TMUX")
            primary = wait_alternate(alternate, "PRIMARY_TMUX")
            if "ALT_TMUX" in primary:
                raise RuntimeError(f"primary screen contains alternate content: {primary!r}")
            wait_for(alternate, "ALT_TMUX")
            send(alternate, r"printf '\033[?1049l'")
            wait_for(alternate, "PRIMARY_TMUX")
            if "ALT_TMUX" in capture(alternate):
                raise RuntimeError("alternate content survived leaving the alternate screen")
            print("PASS tmux keeps separate primary and alternate screens")

            modes = new_window("exec sh")
            send(modes, r"printf '\033[?1049h\033[?2004h\033[?1h\033[?1000h\033[?25lMODE_%s\n' READY")
            wait_for(modes, "MODE_READY")
            fields = tmux(
                "display-message", "-p", "-t", modes,
                "#{alternate_on}:#{cursor_flag}:#{cursor_x}:#{cursor_y}:#{keypad_cursor_flag}:#{mouse_standard_flag}:#{bracket_paste_flag}",
            ).split(":")
            if len(fields) != 7 or [fields[i] for i in (0, 1, 4, 5, 6)] != ["1", "0", "1", "1", "1"]:
                raise RuntimeError(f"tmux mode fields incorrect: {fields!r}")
            if not all(fields[i].isdigit() for i in (2, 3)):
                raise RuntimeError(f"tmux cursor fields incorrect: {fields!r}")
            print("PASS tmux format fields expose cursor position, visibility, alternate screen, paste, app cursor, and mouse modes")

            query = new_window("exec sh")
            query_script = (
                "saved=$(stty -g); stty raw -echo min 1 time 0; "
                "printf '\\033[6n'; reply=; "
                "while :; do byte=$(dd bs=1 count=1 2>/dev/null); reply=$reply$byte; "
                '[ "$byte" = R ] && break; done; stty "$saved"; '
                "case \"$reply\" in \"$(printf '\\033')[\"*R) printf '\\nQUERY_%s\\n' TMUX;; esac"
            )
            send(query, query_script)
            try:
                wait_for(query, "QUERY_TMUX")
                print("PASS tmux answers the child's cursor-position query")
            except (RuntimeError, subprocess.SubprocessError) as error:
                print(f"OPEN tmux cursor-position query: {error}")

            clipboard = new_window("exec sh")
            send(
                clipboard,
                r"printf '\033]52;c;d2VhdmU=\007'; printf 'CLIP_%s_DONE\n' TMUX",
            )
            wait_for(clipboard, "CLIP_TMUX_DONE")
            stored = tmux("show-buffer", check=False)
            if "weave" in stored:
                print("PASS tmux routes an OSC 52 clipboard request to its buffer")
            else:
                print(f"OPEN tmux clipboard: OSC 52 reached no tmux buffer ({stored!r})")

            editor = new_window("exec sh")
            editor_window = tmux("display-message", "-p", "-t", editor, "#{window_id}")
            first_window = tmux("display-message", "-p", "-t", first, "#{window_id}")
            send(editor, "nvim --clean -n -i NONE")
            wait_for(editor, "~")
            send(editor, "iWEAVE_TMUX_BUFFER")
            wait_for(editor, "WEAVE_TMUX_BUFFER")
            tmux("select-window", "-t", first_window)
            send(first, "printf 'HIDDEN_WINDOW_%s\\n' OUTPUT")
            wait_for(first, "HIDDEN_WINDOW_OUTPUT")
            tmux("select-window", "-t", editor_window)
            wait_for(editor, "WEAVE_TMUX_BUFFER")
            print("PASS tmux retains a hidden Neovim buffer across window switches")

            left = new_window("exec sh")
            right = tmux(
                "split-window", "-h", "-d", "-P", "-F", "#{pane_id}",
                "-t", left, "exec sh",
            )
            send(left, "printf 'FLAT_LEFT'")
            send(right, "printf 'FLAT_RIGHT'")
            wait_for(left, "FLAT_LEFT")
            wait_for(right, "FLAT_RIGHT")
            print("PASS tmux captures two flat panes independently")
            print("OPEN tmux structured cell frames: capture-pane -e is SGR text, not cells")
            print("OPEN tmux snapshot ordering: styled capture and mode fields require coordinated reads")
            print("OPEN tmux nested workspace composition: one split tree per window")
        finally:
            subprocess.run(
                [*base, "kill-server"], capture_output=True, timeout=5, check=False
            )


if __name__ == "__main__":
    run()
