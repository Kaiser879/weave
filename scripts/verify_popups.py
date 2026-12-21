#!/usr/bin/env python3
"""Isolated popup acceptance: geometry, rendering, input, images, lifetimes and focus."""
import argparse
import json
import os
from pathlib import Path
import re
import socket
import struct
import subprocess
import tempfile
import time


def run(binary):
    checks = 0

    def check(condition, description):
        nonlocal checks
        assert condition, description
        checks += 1
        print('PASS', description, flush=True)

    with tempfile.TemporaryDirectory(prefix='weave-popups-') as directory:
        root = Path(directory)
        config = root / 'config.toml'
        config.write_text('shell = "/bin/sh"\nreduced_motion = true\nfps = 60\n')
        env = {**os.environ, 'WEAVE_SOCKET': str(root / 'daemon.sock'),
               'WEAVE_CONFIG': str(config), 'HOME': directory}
        env.pop('WEAVE_SESSION', None)
        env.pop('WEAVE_WINDOW', None)
        log = open(root / 'daemon.log', 'w+')
        daemon = subprocess.Popen([binary, 'daemon'], env=env, stdout=log, stderr=log)
        clients = []

        def send(client, value):
            body = json.dumps(value).encode()
            client.sendall(struct.pack('!I', len(body)) + body)

        def exact(client, length):
            out = b''
            while len(out) < length:
                part = client.recv(length - len(out))
                if not part:
                    raise EOFError('daemon closed connection')
                out += part
            return out

        def receive(client):
            length, = struct.unpack('!I', exact(client, 4))
            assert 0 < length <= 16 * 1024 * 1024
            return json.loads(exact(client, length))

        def connect():
            client = socket.socket(socket.AF_UNIX)
            client.settimeout(6)
            client.connect(env['WEAVE_SOCKET'])
            send(client, {'Hello': {'version': 3}})
            assert receive(client) == {'Hello': {'version': 3}}
            clients.append(client)
            return client

        def one(request):
            client = connect()
            send(client, request)
            response = receive(client)
            client.close()
            return response

        def command(*args):
            response = one({'Command': {'session': 'main', 'origin': None, 'args': list(args)}})
            assert 'Result' in response, (args, response)
            return response['Result']['value']

        def cli(*args, fail=False, run_env=None):
            result = subprocess.run([binary, *args], env=run_env or env,
                                    capture_output=True, text=True, timeout=8)
            if fail:
                assert result.returncode != 0, (args, result.stdout)
                return result.stderr
            assert result.returncode == 0, (args, result.stdout, result.stderr)
            return json.loads(result.stdout)

        def attach(width=80, height=24):
            client = connect()
            send(client, {'Attach': {'session': 'main', 'width': width,
                                     'height': height, 'takeover': False}})
            response = receive(client)
            assert 'Attached' in response, response
            return client, response['Attached']['lease']

        def read_api():
            response = one({'Read': {'session': 'main'}})
            assert 'Read' in response, response
            return response['Read']

        def grid_text(grid):
            width = grid['width']
            palette, runs = grid['cells']
            cells = [palette[index] for count, index in runs for _ in range(count)]
            return '\n'.join(
                ''.join(c['text'] for c in cells[y * width:(y + 1) * width] if not c['spacer'])
                for y in range(grid['height']))

        def wait_read(marker, timeout=6):
            deadline = time.monotonic() + timeout
            while time.monotonic() < deadline:
                result = read_api()
                if marker in grid_text(result['grid']):
                    return result
                time.sleep(0.03)
            raise AssertionError(f'read did not contain {marker!r}')

        def wait_until(predicate, description, timeout=6):
            deadline = time.monotonic() + timeout
            while time.monotonic() < deadline:
                value = predicate()
                if value:
                    return value
                time.sleep(0.03)
            raise AssertionError(description)

        def wait_exit(after, window, timeout=6):
            observer = connect()
            seq = after
            deadline = time.monotonic() + timeout
            try:
                while time.monotonic() < deadline:
                    send(observer, {'Wait': {'session': 'main', 'after': seq,
                                             'timeout_ms': 1000}})
                    waited = receive(observer)['Wait']
                    if waited['outcome'] == 'timeout':
                        continue
                    seq = waited['sequence']
                    kind = waited['event']['kind']
                    if kind['type'] == 'exit' and kind['window'] == window:
                        return kind
            finally:
                observer.close()
            raise AssertionError(f'missing exit event for t{window}')

        def popup_region(grid, window):
            return next((r for r in grid['regions'] if r['window'] == window), None)

        def tiled_sizes():
            return {w['id']: w['size'] for w in command('window', 'list')}

        def popup_list():
            return command('popup', 'list')

        try:
            for _ in range(200):
                if (root / 'daemon.sock').exists():
                    break
                if daemon.poll() is not None:
                    raise RuntimeError('daemon startup failed')
                time.sleep(0.01)
            command('new', 'main')
            second = command('window', 'spawn', '--cwd', directory, '--',
                             'sh', '-c', 'exec sleep 60')
            base_focus = command('info')['focused']
            base_sizes = tiled_sizes()
            actions = json.loads(subprocess.check_output([binary, 'actions'], env=env,
                                                         text=True, timeout=8))
            names = {action['name']: action for action in actions}
            check(names['popup']['key'] == 'e' and names['dismiss-popup']['key'] == 'E',
                  'popup actions are registered with configurable defaults')

            opened = cli('popup', 'open', '--width', '50', '--height', '14',
                         '--cwd', directory, '--', 'sh')
            popup_id, popup_num, popup_pid = opened['id'], int(opened['id'][1:]), opened['pid']
            check(opened['lifetime'] == 'transient' and opened['size'] == [48, 12]
                  and popup_pid > 0,
                  'popup CLI reports floating geometry, lifetime and process identity')
            info = command('info')
            check(tiled_sizes() == base_sizes,
                  'opening a popup does not resize tiled applications')
            check(all(w['id'] != popup_id for w in command('window', 'list'))
                  and any(p['id'] == popup_id and p['focused'] for p in info['popups'])
                  and info['focused'] == popup_id and info['layout_focused'] == base_focus,
                  'popup is separate from tiling membership and takes effective focus')

            client, lease = attach(80, 24)
            send(client, {'Input': {'lease': lease,
                                    'bytes': list(b"printf 'POPUP_KEY\\n'\r")}})
            result = wait_read('POPUP_KEY')
            grid = result['grid']
            region = popup_region(grid, popup_num)
            check(grid['focused'] == popup_num and region is not None
                  and region['width'] == 48 and region['height'] == 12
                  and region['x'] >= 0 and region['y'] >= 0
                  and region['x'] + region['width'] <= grid['width']
                  and region['y'] + region['height'] <= grid['height'],
                  'keyboard input routes to the focused popup inside floating bounds')
            send(client, {'Paste': {'lease': lease, 'target': popup_num,
                                    'bytes': list(b"printf 'PASTE_OK\\n'\r")}})
            wait_read('PASTE_OK')
            check(True, 'paste routes to the focused popup')

            send(client, {'Scroll': {'lease': lease, 'lines': 5}})
            wait_until(lambda: read_api()['grid']['scrollback'] == popup_num,
                       'popup did not enter copy mode')
            failure = one({'Send': {'session': 'main', 'target': popup_num,
                                    'text': 'blocked', 'submit': True}})
            check(failure.get('Error', {}).get('code') == 'invalid_state',
                  'copy mode input guard blocks sending to a popup')
            send(client, {'Live': {'lease': lease}})
            wait_until(lambda: read_api()['grid']['scrollback'] is None,
                       'popup did not return live')
            check(read_api()['grid']['focused'] == popup_num,
                  'returning live keeps focus on the popup')
            closed = cli('popup', 'close')
            check(closed == {'closed': popup_id} and popup_list() == []
                  and command('info')['focused'] == base_focus
                  and tiled_sizes() == base_sizes,
                  'explicit dismissal restores previous focus without tiling changes')
            wait_until(lambda: not Path(f'/proc/{popup_pid}').exists(),
                       'dismissed popup process was not cleaned up')
            check(True, 'dismissed popup PTY process exits')

            mouse_program = (
                "import os,sys,tty,time\n"
                "tty.setraw(0)\n"
                "os.write(1,b'MOUSE_READY\\r\\n')\n"
                "os.write(1,b'\\x1b[?1000h\\x1b[?1006h')\n"
                "data=b''\n"
                "while b'M' not in data and b'm' not in data:\n"
                "    c=os.read(0,64)\n"
                "    if not c: sys.exit(0)\n"
                "    data+=c\n"
                "os.write(1,b'MOUSE:'+data.hex().encode()+b'\\r\\n')\n"
                "time.sleep(10)\n"
            )
            opened = cli('popup', 'open', '--width', '40', '--height', '10', '--',
                         'python3', '-u', '-c', mouse_program)
            mouse_id, mouse_num = opened['id'], int(opened['id'][1:])
            wait_read('MOUSE_READY')
            grid = read_api()['grid']
            region = popup_region(grid, mouse_num)
            send(client, {'Mouse': {'lease': lease, 'target': mouse_num,
                                    'x': region['source_x'] + 2,
                                    'y': region['source_y'] + 2,
                                    'button': 0, 'release': False}})
            mouse_text = grid_text(wait_read('MOUSE:')['grid'])
            match = re.search(r'MOUSE:([0-9a-f]+)', mouse_text)
            check(match is not None and b'[<0;2;2M' in bytes.fromhex(match.group(1)),
                  'mouse reports reach the popup with popup-local coordinates')
            cli('popup', 'close')
            wait_until(lambda: popup_list() == [], 'mouse popup did not dismiss')

            image_program = (
                "import os,time\n"
                "os.write(1,b'\\x1b_Ga=T,i=7,f=24,s=1,v=1,c=20,r=8,C=1,q=2;/wAA\\x1b\\\\')\n"
                "time.sleep(10)\n"
            )
            opened = cli('popup', 'open', '--width', '20', '--height', '6', '--',
                         'python3', '-c', image_program)
            image_num = int(opened['id'][1:])
            wait_read('▀')
            grid = wait_until(
                lambda: (lambda g: g if g['image_placements'] else None)(read_api()['grid']),
                'popup image placements missing')
            region = popup_region(grid, image_num)
            check(region is not None and grid['image_assets']
                  and all(p['x'] >= region['x'] and p['y'] >= region['y']
                          and p['x'] + p['columns'] <= region['x'] + region['width']
                          and p['y'] + p['rows'] <= region['y'] + region['height']
                          for p in grid['image_placements']),
                  'popup images clip to the floating content bounds')
            cli('popup', 'close', '--force')
            wait_until(lambda: popup_list() == [], 'image popup did not dismiss')
            print('PASS', checks, 'popup checks so far', flush=True)

            opened = cli('popup', 'open', '--width', '60%', '--height', '70%', '--', 'sh')
            narrow_id, narrow_num = opened['id'], int(opened['id'][1:])
            cli('send', 'main', narrow_id, "printf 'NARROW_OK\\n'", '--submit')
            wait_read('NARROW_OK')
            send(client, {'Resize': {'lease': lease, 'width': 24, 'height': 8}})
            wait_until(lambda: read_api()['grid']['width'] == 24
                       and read_api()['grid']['height'] == 8,
                       'resize did not reach the session')
            grid = read_api()['grid']
            region = popup_region(grid, narrow_num)
            check(region is not None and region['x'] >= 0 and region['y'] >= 0
                  and region['x'] + region['width'] <= 24
                  and region['y'] + region['height'] <= 8
                  and len(popup_list()) == 1,
                  'narrow resize clamps the popup inside the viewport')
            send(client, {'Resize': {'lease': lease, 'width': 80, 'height': 24}})
            wait_until(lambda: read_api()['grid']['width'] == 80,
                       'resize back did not reach the session')
            check(popup_region(read_api()['grid'], narrow_num) is not None,
                  'popup remains rendered after resizing back')
            cli('popup', 'close')
            wait_until(lambda: popup_list() == [], 'narrow popup did not dismiss')

            sequence = read_api()['sequence']
            opened = cli('popup', 'open', '--', 'sh', '-c',
                         "printf 'T_DONE\\n'; sleep 0.3")
            transient_id, transient_num = opened['id'], int(opened['id'][1:])
            kind = wait_exit(sequence, transient_num)
            check(kind['pid'] == opened['pid'] and kind['status'] is not None,
                  'transient popup exit event carries accurate process identity')
            wait_until(lambda: popup_list() == [], 'transient popup did not auto-dismiss')
            check(command('info')['focused'] == base_focus
                  and tiled_sizes() == base_sizes,
                  'transient exit restores previous focus and leaves tiling unchanged')

            sequence = read_api()['sequence']
            opened = cli('popup', 'open', '--persistent', '--', 'sh', '-c',
                         "printf 'P_DONE\\n'; sleep 0.2")
            persistent_id, persistent_num = opened['id'], int(opened['id'][1:])
            kind = wait_exit(sequence, persistent_num)
            wait_until(lambda: (lambda p: p and p[0]['lifecycle'] == 'exited'
                                and p[0]['status'] is not None)(popup_list()),
                       'persistent popup did not retain exit state')
            check(kind['pid'] == opened['pid'] and command('info')['focused'] == persistent_id
                  and 'P_DONE' in grid_text(read_api()['grid']),
                  'persistent popup stays visible and focused after process exit')
            cli('popup', 'close')
            check(popup_list() == [] and command('info')['focused'] == base_focus,
                  'persistent popup dismisses explicitly and restores focus')

            first = cli('popup', 'open', '--', 'sh', '-c', "printf 'A_READY\\n'; exec sleep 30")
            second_popup = cli('popup', 'open', '--', 'sh', '-c',
                               "printf 'B_READY\\n'; exec sleep 30")
            check(command('info')['focused'] == second_popup['id'],
                  'new popup takes focus above older popups')
            cli('popup', 'close', '--window', second_popup['id'])
            check(command('info')['focused'] == first['id'],
                  'closing top popup restores focus to the previous popup')
            cli('popup', 'close')
            check(command('info')['focused'] == base_focus and popup_list() == [],
                  'closing the last popup restores tiled focus')

            cli('action', 'popup')
            check(len(popup_list()) == 1 and command('info')['focused'] == popup_list()[0]['id'],
                  'popup action opens a default transient popup')
            cli('action', 'dismiss-popup')
            check(popup_list() == [] and command('info')['focused'] == base_focus,
                  'dismiss-popup action closes the focused popup')

            opened = cli('popup', 'open', '--', 'sh', '-c',
                         "printf 'DETACH_OK\\n'; exec sleep 30")
            detach_id, detach_num, detach_pid = (opened['id'], int(opened['id'][1:]),
                                                 opened['pid'])
            wait_read('DETACH_OK')
            client.close()
            time.sleep(0.05)
            client, lease = attach(90, 26)
            grid = read_api()['grid']
            popups = popup_list()
            check(len(popups) == 1 and popups[0]['id'] == detach_id
                  and popups[0]['pid'] == detach_pid and popups[0]['focused']
                  and command('info')['focused'] == detach_id
                  and 'DETACH_OK' in grid_text(grid)
                  and popup_region(grid, detach_num) is not None,
                  'popup survives detach and resized reattach with identity and focus')
            before = tiled_sizes()
            cli('popup', 'close')
            check(popup_list() == [] and command('info')['focused'] == base_focus
                  and tiled_sizes() == before,
                  'reattached popup dismissal restores focus without tiling changes')
            print(f'PASS {checks} popup checks')
        finally:
            for client in clients:
                try:
                    client.close()
                except OSError:
                    pass
            if daemon.poll() is None:
                daemon.terminate()
                try:
                    daemon.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    daemon.kill()
            log.close()


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', default='target/debug/weave')
    run(str(Path(parser.parse_args().binary).resolve()))
