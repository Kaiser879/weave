#!/usr/bin/env python3
"""Check effective bindings through the real client in an isolated outer PTY.
Requires scripts/capture-requirements.txt, like verify_terminal.py.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
import termios
from verify_terminal import Terminal


def run(binary):
    with tempfile.TemporaryDirectory(prefix='weave-bindings-') as directory:
        root = Path(directory)
        config = root/'config.toml'
        config.write_text('shell="/bin/sh"\nreduced_motion=true\nprefix=1\n[keybindings]\nspawn="v"\nhelp="F1"\npicker=""\n')
        env = {**os.environ, 'WEAVE_CONFIG': str(config), 'WEAVE_SOCKET': str(root/'daemon.sock'), 'WEAVE_GRAPHICS': 'cells'}
        env.pop('WEAVE_SESSION', None)
        env.pop('WEAVE_WINDOW', None)
        def cli(*args, success=True):
            result = subprocess.run([binary, *args], env=env, capture_output=True, text=True, timeout=8)
            assert result.returncode == (0 if success else 1), (args, result.stdout, result.stderr)
            return result.stdout if success else result.stderr
        terminal = None
        try:
            cli('new', 'main')
            rows = json.loads(cli('actions'))
            assert next(a for a in rows if a['name']=='spawn')['key']=='v'
            assert 'v            New terminal' in cli('help')
            terminal = Terminal([binary, 'attach', 'main'], env)
            terminal.key('\x01')
            terminal.wait('v shell')
            assert 'unbound' not in terminal.screen.display[-1]
            terminal.key('\x1bOP')
            terminal.wait('Keyboard shortcuts / Esc')
            terminal.wait('v            New terminal')
            terminal.resize(80, 24)
            terminal.key('\x1b[F')
            terminal.wait('Toggle sidebar')
            terminal.key('\x1b[H')
            terminal.wait('New terminal')
            terminal.key('\x1b')
            terminal.resize(100, 30)
            terminal.key('\x01p')
            terminal.key('find workspace\r')
            terminal.wait('Workspaces / Esc')
            terminal.key('\x1b')
            terminal.key('\x01n')  # Old default must be inactive.
            terminal.wait('Unknown binding')
            assert len(json.loads(cli('window', 'list', '--session', 'main')))==1
            terminal.key('\x01v')
            assert len(json.loads(cli('window', 'list', '--session', 'main')))==2
            terminal.key('\x01p')
            terminal.wait('Actions')
            terminal.key('new terminal')
            terminal.wait('New terminal  [v]')
            terminal.key('\r')
            assert len(json.loads(cli('window', 'list', '--session', 'main')))==3
            # Plain characters and the doubled prefix must reach a raw application exactly.
            program = "import os,tty; tty.setraw(0); os.write(1,b'KEY_READY'); d=b''\nwhile len(d)<4: d+=os.read(0,4-len(d))\nos.write(1,b'\\r\\nKEY_HEX:'+d.hex().encode()); os.read(0,1)"
            cli('window', 'spawn', '--session', 'main', '--', 'python3', '-c', program)
            terminal.wait('KEY_READY')
            terminal.key('vn\x01\x01!')
            terminal.wait('KEY_HEX:766e0121')
            terminal.key('q')
            terminal.key('\x01p')
            terminal.wait('Actions')
            terminal.key('keyboard shortcuts\r')
            terminal.wait('Keyboard shortcuts / Esc')
            terminal.key('\x1b')
            cli('action', 'spawn', '--session', 'main')
            assert len(json.loads(cli('window', 'list', '--session', 'main')))==4
            assert 'interactive client' in cli('action', 'help', '--session', 'main', success=False)
            terminal.wait('4 terminals')
            terminal.key('\x01d')
            terminal.pump(.5)
            terminal.child.wait(timeout=5)
            terminal.close()
            terminal = None
            print('PASS remapped keyboard, palette, help, named CLI actions, application input, doubled prefix')
            cli('end', 'main')
            cli('shutdown')
            config.write_text('[keybindings]\nspawn="x"\n')
            assert 'conflicts' in cli('config', 'check', success=False)
            terminal = Terminal([binary, 'new', '--attach', 'invalid'], env)
            terminal.child.wait(timeout=5)
            terminal.pump()
            assert terminal.child.returncode==1
            assert termios.tcgetattr(terminal.slave)==terminal.original
            assert not Path(env['WEAVE_SOCKET']).exists()
            terminal.close(detach=False)
            terminal = None
            print('PASS invalid configuration rejected before daemon startup and raw mode')
        finally:
            if terminal:
                terminal.close(detach=False)
            subprocess.run([binary, 'end', 'main'], env=env, capture_output=True, timeout=5)
            subprocess.run([binary, 'shutdown'], env=env, capture_output=True, timeout=5)


if __name__=='__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', default='target/debug/weave')
    args = parser.parse_args()
    run(str(Path(args.binary).resolve()))
