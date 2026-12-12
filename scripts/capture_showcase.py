#!/usr/bin/env python3
"""Capture the live TUI and its tiling animation in an isolated session."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
from PIL import Image
from verify_terminal import Terminal


def run(binary, output):
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='weave-showcase-') as directory:
        root = Path(directory)
        config = root/'config.toml'
        config.write_text('shell="/bin/sh"\nsidebar=true\nfps=60\nmotion_ms=220\n')
        env = {**os.environ, 'WEAVE_SOCKET':str(root/'daemon.sock'), 'WEAVE_CONFIG':str(config), 'HOME':directory}
        env.pop('NO_COLOR', None)
        env['COLORTERM'] = 'truecolor'
        env.pop('WEAVE_SESSION', None)
        env.pop('WEAVE_WINDOW', None)
        def cmd(*args):
            return json.loads(subprocess.check_output([binary,*args],env=env,text=True,stderr=subprocess.PIPE,timeout=8))
        terminal = Terminal([binary,'new','--attach','main'],env,size=(132,38))
        frames = []
        def capture(name):
            terminal.capture(output/name)
            with Image.open(output/(name+'.png')) as image:
                frames.append(image.copy())
        try:
            terminal.wait('weave / main')
            cmd('workspace','rename','main','dev')
            terminal.key("PS1='~/weave $ '; clear; git status --short; printf 'SHOWCASE_%s\\n' READY\n")
            terminal.wait('SHOWCASE_READY')
            terminal.pump(.3)
            capture('single')
            cmd('workspace','new','ops')
            cmd('window','spawn','--workspace','ops','--','sh')
            original = cmd('info')['focused']
            editor = cmd('window','spawn','--','nvim','--clean','-n','-i','NONE','src/ui.rs')
            for i in range(10):
                terminal.pump(.025)
                capture(f'opening-{i:02}')
            terminal.pump(.3)
            capture('tiled')
            # Sidebar rows focus the existing pane without restarting its process.
            terminal.key('\x1b[<0;5;6M')
            assert cmd('info')['focused'] == original, 'sidebar click did not focus the shell'
            terminal.key('\x02\t')
            terminal.wait('Navigate terminals')
            capture('navigator')
            terminal.key('\x1b[200~nvim\x1b[201~\r')
            terminal.pump(.3)
            assert cmd('info')['focused']==editor['id'], 'keyboard navigator did not focus editor'
            terminal.resize(80,24)
            terminal.key('\x02\t')
            terminal.wait('Navigate terminals')
            terminal.key(original+'\r')
            terminal.pump(.3)
            assert cmd('info')['focused']==original, 'navigator failed with sidebar collapsed'
            terminal.resize(132,38)
            terminal.key('\x02:')
            terminal.key("'\r")
            assert terminal.child.poll() is None, 'invalid command quoting exited the TUI'
            terminal.key('\x02?')
            terminal.wait('New terminal')
            terminal.wait('Toggle sidebar')
            capture('help')
            terminal.key('\x1b')
            terminal.key('\x02p')
            terminal.wait('Actions / Esc')
            capture('actions')
            terminal.key('\x1b')
            terminal.key('\x02B')
            terminal.pump(.3)
            assert all(w['size'][0]>45 for w in cmd('window','list') if w['workspace']=='w1'), 'sidebar toggle did not reclaim space'
            terminal.key('\x02B')
            cmd('window','focus',editor['id'])
            terminal.pump(.3)
            capture('workspace')
            cmd('window','close','--window',editor['id'],'--force')
            for i in range(10):
                terminal.pump(.025)
                capture(f'closing-{i:02}')
            # Use only the live opening/closing frames for the animation.
            animation = frames[1:11]+frames[-10:]
            animation[0].save(output/'tiling.gif',save_all=True,append_images=animation[1:],duration=50,loop=0)
            print('PASS sidebar click, sidebar toggle, complete help, recoverable command error, and live tiling animation')
            print(output)
        finally:
            terminal.close(detach=False)
            try:
                cmd('end','main')
                cmd('shutdown')
            except (subprocess.SubprocessError,OSError):
                pass


if __name__ == '__main__':
    parser=argparse.ArgumentParser()
    parser.add_argument('--binary',default='target/debug/weave')
    parser.add_argument('--output',type=Path,default=Path('target/verification/showcase'))
    args=parser.parse_args()
    run(str(Path(args.binary).resolve()),args.output.resolve())
