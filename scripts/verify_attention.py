#!/usr/bin/env python3
"""Isolated status, attention navigation and acknowledgement acceptance."""
import argparse
import json
import os
from pathlib import Path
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

    with tempfile.TemporaryDirectory(prefix='weave-attention-') as directory:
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

        def command(*args):
            client = connect()
            send(client, {'Command': {'session': 'main', 'origin': None, 'args': list(args)}})
            response = receive(client)
            client.close()
            assert 'Result' in response, (args, response)
            return response['Result']['value']

        def cli(*args, run_env=None):
            return json.loads(subprocess.check_output(
                [binary, *args], env=run_env or env, timeout=8))

        def windows():
            return {w['id']: w for w in command('window', 'list')}

        def grid_text(grid):
            width = grid['width']
            palette, runs = grid['cells']
            cells = [palette[index] for count, index in runs for _ in range(count)]
            return '\n'.join(
                ''.join(c['text'] for c in cells[y * width:(y + 1) * width] if not c['spacer'])
                for y in range(grid['height']))

        try:
            for _ in range(200):
                if (root / 'daemon.sock').exists():
                    break
                if daemon.poll() is not None:
                    raise RuntimeError('daemon startup failed')
                time.sleep(0.01)
            created = command('new', 'main')
            first = created['windows'][0]['id']
            second = command('window', 'spawn', '--cwd', directory, '--', 'sh', '-c',
                             'exec sleep 60')
            third = command('window', 'spawn', '--cwd', directory, '--', 'sh', '-c',
                            'exec sleep 60')
            info = command('info')
            check(info['attention'] == 0
                  and all(w['lifecycle'] == 'running' and w['status'] is None
                          and w['attention'] is None for w in info['windows']),
                  'process lifecycle is reported separately from attention and status')

            actions = json.loads(subprocess.check_output([binary, 'actions'], env=env, timeout=8))
            names = {action['name']: action for action in actions}
            check(all(name in names for name in ('next-attention', 'previous-attention', 'acknowledge'))
                  and names['next-attention']['key'] == '!'
                  and names['previous-attention']['key'] == '@'
                  and names['acknowledge']['key'] == 'A',
                  'attention navigation actions are registered with configurable defaults')

            requested = cli('attention', '--window', second['id'], 'build finished')
            check(requested == {'window': second['id'], 'attention': 'build finished'},
                  'attention CLI reports the target window and message')
            status = cli('status', '--window', second['id'], 'building')
            check(status == {'window': second['id'], 'status': 'building'},
                  'status CLI reports the target window and label')
            info = command('info')
            second_info = next(w for w in info['windows'] if w['id'] == second['id'])
            check(info['attention'] == 1 and second_info['attention'] == 'build finished'
                  and second_info['status'] == 'building',
                  'reports are discoverable through window list JSON')

            shell_env = {**env, 'WEAVE_SESSION': 'main', 'WEAVE_WINDOW': second['id'][1:]}
            shell_status = cli('status', 'compiled', run_env=shell_env)
            check(shell_status['window'] == second['id'] and shell_status['status'] == 'compiled',
                  'shell integration resolves the invoking window from environment')
            cli('status', '--window', second['id'], 'building')

            grid = cli('snapshot', 'main', '--size', '100x30', '--json')
            text = grid_text(grid)
            check('!1' in text and '[building]' in text and '! attention' in text,
                  'sidebar shows workspace and window attention indicators plus status')

            command('window', 'focus', third['id'])
            command('action', 'next-attention')
            check(command('info')['focused'] == second['id'],
                  'next-attention focuses the only window requesting attention')
            cli('attention', '--window', third['id'], 'needs review')
            command('action', 'next-attention')
            check(command('info')['focused'] == third['id'],
                  'next-attention cycles to the next attention window')
            command('action', 'next-attention')
            check(command('info')['focused'] == second['id'],
                  'next-attention wraps across attention windows')
            command('action', 'previous-attention')
            check(command('info')['focused'] == third['id'],
                  'previous-attention cycles backwards')

            command('action', 'acknowledge')
            info = command('info')
            third_info = next(w for w in info['windows'] if w['id'] == third['id'])
            second_info = next(w for w in info['windows'] if w['id'] == second['id'])
            check(info['attention'] == 1 and third_info['attention'] is None
                  and second_info['attention'] == 'build finished',
                  'acknowledge clears only the focused window indicator')
            acked = cli('attention', 'ack', second['id'])
            check(acked == {'acknowledged': [second['id']]} and command('info')['attention'] == 0,
                  'explicit acknowledgement clears the remaining attention')
            cleared = cli('status', '--window', second['id'], '--clear')
            check(cleared == {'window': second['id'], 'status': None},
                  'status clear removes the status label')

            failed = subprocess.run([binary, 'attention', '--window', second['id'], 'bad\nline'], env=env,
                                    capture_output=True, text=True, timeout=8)
            check(failed.returncode != 0 and 'bad_request' in failed.stderr,
                  'invalid report text is rejected with a stable error code')

            seq = command('info')['sequence']
            exiting = command('window', 'spawn', '--cwd', directory, '--', 'sh', '-c', 'exit 7')
            observer = connect()
            event = None
            deadline = time.monotonic() + 6
            while event is None and time.monotonic() < deadline:
                send(observer, {'Wait': {'session': 'main', 'after': seq, 'timeout_ms': 3000}})
                waited = receive(observer)['Wait']
                if waited['outcome'] == 'timeout':
                    break
                seq = waited['sequence']
                candidate = waited['event']
                if candidate['kind']['type'] == 'exit' and candidate['kind']['window'] == int(exiting['id'][1:]):
                    event = candidate
            assert event is not None, 'missing exit event'
            check(event['kind']['pid'] == exiting['pid'] and event['kind']['status'] is not None,
                  'exit events carry the accurate process ID and status')
            info = command('info')
            check(all(w['id'] != exiting['id'] for w in info['windows']),
                  'exited window leaves the registry after its exit event')
            print(f'PASS {checks} attention checks')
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
