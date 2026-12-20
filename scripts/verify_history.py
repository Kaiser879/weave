#!/usr/bin/env python3
"""Exercise history through a private PTY. OSC 52 is captured, never forwarded."""
import argparse
import base64
import json
import os
from pathlib import Path
import subprocess
import tempfile
from verify_terminal import Terminal


def run(binary):
    with tempfile.TemporaryDirectory(prefix='weave-history-') as directory:
        root = Path(directory)
        config = root / 'config.toml'
        config.write_text('shell="/bin/sh"\nreduced_motion=true\nhistory_lines=50\n')
        env = dict(os.environ, WEAVE_SOCKET=str(root/'daemon.sock'), WEAVE_CONFIG=str(config),
                   HOME=directory, WEAVE_GRAPHICS='cells')
        env.pop('WEAVE_SESSION', None)
        env.pop('WEAVE_WINDOW', None)

        def cli(*args):
            return json.loads(subprocess.check_output([binary, *args], env=env, timeout=8))

        terminal = None
        try:
            cli('new', 'main')
            terminal = Terminal([binary, 'attach', 'main'], env)
            source = cli('window', 'spawn', '--cwd', directory, '--', 'python3', '-u', '-c', """
import os, time
print('one MARK_界e\\u0301 first')
print('two MARK_界e\\u0301 second')
print('alpha-' + 'b'*110 + '-omega')
print('HISTORY_READY')
while not os.path.exists('advance'):
    time.sleep(.02)
for i in range(150): print('evict', i)
open('evicted', 'w').close()
time.sleep(60)
""")
            terminal.wait('HISTORY_READY')
            terminal.key('\x02u/MARK_\r')
            terminal.wait('MATCH')
            terminal.key('nV')
            terminal.wait('SELECT')
            terminal.resize(40, 12)
            terminal.key('y')
            terminal.wait('Copied')
            expected = base64.b64encode('two MARK_界e\u0301 second'.encode()).decode()
            output = ''.join(event[2] for event in terminal.events)
            assert '\x1b]52;c;' + expected + '\x07' in output
            print('PASS Unicode match navigation, resize, exact OSC 52 payload')
            terminal.resize(100, 30)
            terminal.key('\x02u/alpha-\r')
            terminal.wait('MATCH')
            terminal.key('V')
            terminal.wait('SELECT')
            (root/'advance').touch()
            for _ in range(80):
                terminal.pump(.05)
                if (root/'evicted').exists():
                    break
            assert (root/'evicted').exists()
            terminal.pump(.3)
            terminal.wait('alpha-')
            terminal.key('Y')
            terminal.wait('Copied 122 bytes')
            assert ''.join(event[2] for event in terminal.events).count('\x1b]52;') == 1
            terminal.key('\x02u/evict 149\r')
            terminal.wait('MATCH')
            terminal.key('V')
            terminal.wait('SELECT')
            cli('window', 'close', '--window', source['id'], '--force')
            terminal.wait('Selection saved')
            terminal.key("printf 'RESULT=%s\\n' '")
            terminal.key('\x02y')
            terminal.key("'\r")
            terminal.wait('RESULT=evict 149')
            assert ''.join(event[2] for event in terminal.events).count('\x1b]52;') == 1
            terminal.close()
            terminal = None
            print('PASS soft wraps, eviction, buffer-only copy, source exit and local paste')
        finally:
            if terminal:
                terminal.close(detach=False)
            for args in [('end', 'main'), ('shutdown',)]:
                subprocess.run([binary, *args], env=env, capture_output=True, timeout=5)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', default='target/debug/weave')
    run(str(Path(parser.parse_args().binary).resolve()))
