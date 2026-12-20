#!/usr/bin/env python3
"""Isolated public API acceptance: read, send, wait, subscribe, resume, slow readers."""
import argparse
import json
import os
from pathlib import Path
import select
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

    with tempfile.TemporaryDirectory(prefix='weave-api-') as directory:
        root = Path(directory)
        config = root / 'config.toml'
        config.write_text('shell = "/bin/sh"\nreduced_motion = true\nchrome = "minimal"\nfps = 60\n')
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

        def connect(version=3):
            client = socket.socket(socket.AF_UNIX)
            client.settimeout(6)
            client.connect(env['WEAVE_SOCKET'])
            send(client, {'Hello': {'version': version}})
            response = receive(client)
            if version == 3:
                assert response == {'Hello': {'version': 3}}, response
                clients.append(client)
            return client, response

        def one(request):
            client, _ = connect()
            send(client, request)
            response = receive(client)
            client.close()
            return response

        def command(*args, fail=False):
            client, _ = connect()
            send(client, {'Command': {'session': 'main', 'origin': None, 'args': list(args)}})
            result = receive(client)
            client.close()
            if fail:
                assert 'Error' in result, result
                return result['Error']
            assert 'Result' in result, (args, result)
            return result['Result']['value']

        def read_api(session='main'):
            response = one({'Read': {'session': session}})
            assert 'Read' in response, response
            return response['Read']

        def cli(*args, timeout=8):
            return json.loads(subprocess.check_output([binary, *args], env=env, timeout=timeout))

        def grid_text(grid):
            width = grid['width']
            palette, runs = grid['cells']
            cells = [palette[index] for count, index in runs for _ in range(count)]
            return '\n'.join(
                ''.join(c['text'] for c in cells[y * width:(y + 1) * width] if not c['spacer'])
                for y in range(grid['height'])
            )

        def wait_read(marker, timeout=6):
            deadline = time.monotonic() + timeout
            while time.monotonic() < deadline:
                result = read_api()
                if marker in result['text']:
                    return result
                time.sleep(0.03)
            raise AssertionError(f'read did not contain {marker!r}')

        def wait_frame(client, marker, timeout=6):
            deadline = time.monotonic() + timeout
            while time.monotonic() < deadline:
                response = receive(client)
                if 'Frame' in response:
                    text = grid_text(response['Frame']['grid'])
                    if marker in text:
                        return text
            raise AssertionError(f'frame did not contain {marker!r}')

        try:
            for _ in range(200):
                if (root / 'daemon.sock').exists():
                    break
                if daemon.poll() is not None:
                    raise RuntimeError('daemon startup failed')
                time.sleep(0.01)
            old, rejected = connect(version=2)
            old.close()
            check('Error' in rejected and rejected['Error'].get('code') == 'protocol',
                  'old protocol versions receive a stable protocol error code')

            created = command('new', 'main')
            first = created['windows'][0]['id']
            check(command('info')['sequence'] >= 0, 'info exposes the event sequence cursor')

            attached, hello = connect()
            send(attached, {'Attach': {'session': 'main', 'width': 80, 'height': 24, 'takeover': False}})
            attached_response = receive(attached)
            assert 'Attached' in attached_response, attached_response
            lease = attached_response['Attached']['lease']
            send(attached, {'Input': {'lease': lease, 'bytes': list(b"printf 'PANE_READY\\n'\r")}})
            pane = wait_read('PANE_READY')
            check(pane['session'] == 'main' and pane['width'] == 80 and pane['height'] == 24,
                  'read inspects an attached session without stealing the interactive lease')
            check('PANE_READY' in grid_text(pane['grid']), 'read returns both text and a typed grid')
            wait_frame(attached, 'PANE_READY')
            check(True, 'the original attachment keeps receiving frames after a read')

            read_cli = cli('read', 'main', '--json')
            check(read_cli['session'] == 'main' and read_cli['width'] == 80
                  and 'PANE_READY' in read_cli['text'],
                  'read CLI emits script-friendly JSON with the pane text')
            plain = subprocess.check_output([binary, 'read', 'main'], env=env, text=True, timeout=8)
            check('PANE_READY' in plain, 'read CLI prints plain text by default')
            fresh = cli('read', 'main', '--json')
            cli_timeout = cli('wait', 'main', '--after', str(fresh['sequence']), '--timeout', '100')
            check(cli_timeout['outcome'] in ('timeout', 'event')
                  and cli_timeout['sequence'] >= fresh['sequence'],
                  'wait CLI returns structured JSON with an outcome')
            if cli_timeout['outcome'] == 'timeout':
                check(cli_timeout['event'] is None, 'wait CLI timeout carries no event')

            prober, _ = connect()
            send(prober, {'Attach': {'session': 'main', 'width': 80, 'height': 24, 'takeover': False}})
            busy = receive(prober)
            prober.close()
            check('Error' in busy and busy['Error'].get('code') == 'busy' and 'busy' in busy['Error']['message'],
                  'a competing attachment still fails busy after concurrent reads')

            target = command(
                'window', 'spawn', '--cwd', directory, '--', 'python3', '-u', '-c',
                "import sys, time\n"
                "for line in sys.stdin:\n"
                "    if line.strip() == 'burst':\n"
                "        for i in range(240):\n"
                "            print(f'BURST={i}', flush=True)\n"
                "            time.sleep(0.01)\n"
                "    else:\n"
                "        print('GOT=' + line.rstrip(), flush=True)\n",
            )['id']
            target_number = int(target[1:])
            unsubmitted = one({'Send': {'session': 'main', 'target': target_number,
                                        'text': 'alpha', 'submit': False}})
            assert 'Sent' in unsubmitted, unsubmitted
            check(unsubmitted['Sent']['submitted'] is False and unsubmitted['Sent']['bytes'] == 5,
                  'targeted send without submit reports exact byte count and submission false')
            time.sleep(0.2)
            check('GOT=alpha' not in read_api()['text'],
                  'send does not execute text until submit is explicitly requested')

            submitted = one({'Send': {'session': 'main', 'target': target_number,
                                      'text': '', 'submit': True}})
            assert 'Sent' in submitted, submitted
            check(submitted['Sent']['bytes'] == 1 and submitted['Sent']['submitted'] is True,
                  'submit sends only the explicit carriage return')
            wait_read('GOT=alpha')
            check(True, 'target receives submitted input and produces its output')

            sent_cli = cli('send', 'main', target, 'cli_no_submit')
            check(sent_cli['sent'] is True and sent_cli['submitted'] is False
                  and sent_cli['target'] == target,
                  'send CLI targets a window and reports submission semantics')
            time.sleep(0.2)
            check('GOT=cli_no_submit' not in cli('read', 'main', '--json')['text'],
                  'send CLI does not submit without the explicit flag')
            cli('send', 'main', target, '', '--submit')
            wait_read('GOT=cli_no_submit')
            check(True, 'send CLI submits with the explicit flag')
            cli_event_base = read_api()['sequence']
            cli('send', 'main', target, 'cli_beta', '--submit')
            cli_waited = cli('wait', 'main', '--after', str(cli_event_base), '--timeout', '3000')
            check(cli_waited['outcome'] == 'event'
                  and cli_waited['sequence'] > cli_event_base,
                  'wait CLI returns the next sequenced event')
            wait_read('GOT=cli_beta')

            stream_base = read_api()['sequence']
            events_process = subprocess.Popen(
                [binary, 'events', 'main', '--after', str(stream_base)], env=env,
                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
            try:
                time.sleep(0.1)
                one({'Send': {'session': 'main', 'target': target_number,
                              'text': 'cli_event', 'submit': True}})
                streamed = None
                deadline = time.monotonic() + 5
                while streamed is None and time.monotonic() < deadline:
                    ready, _, _ = select.select([events_process.stdout], [], [], 0.5)
                    if not ready:
                        continue
                    line = events_process.stdout.readline()
                    if not line:
                        break
                    value = json.loads(line)
                    if 'sequence' in value and value['sequence'] > stream_base:
                        streamed = value
                assert streamed is not None
                check(streamed['kind']['type'] == 'output',
                      'events CLI streams resumed events as JSON lines')
            finally:
                events_process.terminate()
                events_process.wait(timeout=3)
            wait_read('GOT=cli_event')

            failed = subprocess.run([binary, 'send', 'main', 't9999', 'x'], env=env,
                                    capture_output=True, text=True, timeout=8)
            check(failed.returncode != 0 and 'unknown_target' in failed.stderr,
                  'CLI failures expose the stable error code')

            missing = one({'Send': {'session': 'main', 'target': 99999, 'text': 'x', 'submit': False}})
            check(missing.get('Error', {}).get('code') == 'unknown_target',
                  'send rejects an unknown target with a stable error code')
            missing_session = one({'Read': {'session': 'nope'}})
            check(missing_session.get('Error', {}).get('code') == 'unknown_session',
                  'read rejects an unknown session with a stable error code')
            bad_wait = one({'Wait': {'session': 'main', 'after': 0, 'timeout_ms': 999999}})
            check(bad_wait.get('Error', {}).get('code') == 'bad_request',
                  'wait rejects an out-of-range timeout with a stable error code')

            send(attached, {'Scroll': {'lease': lease, 'lines': 5}})
            time.sleep(0.05)
            blocked = one({'Send': {'session': 'main', 'target': target_number,
                                    'text': 'blocked', 'submit': True}})
            check(blocked.get('Error', {}).get('code') == 'invalid_state',
                  'send respects the history browsing input guard')
            send(attached, {'Live': {'lease': lease}})
            time.sleep(0.05)

            base = read_api()
            seq = base['sequence']
            one({'Send': {'session': 'main', 'target': target_number, 'text': 'beta', 'submit': True}})
            waiter, _ = connect()
            send(waiter, {'Wait': {'session': 'main', 'after': seq, 'timeout_ms': 3000}})
            waited = receive(waiter)
            waiter.close()
            assert 'Wait' in waited, waited
            check(waited['Wait']['outcome'] == 'event' and waited['Wait']['sequence'] > seq
                  and waited['Wait']['event']['sequence'] == waited['Wait']['sequence'],
                  'wait returns the next sequenced event after the requested cursor')
            wait_read('GOT=beta')
            check(True, 'waiting for output observes the submitted target output')

            idle = read_api()['sequence']
            timeoutter, _ = connect()
            start = time.monotonic()
            send(timeoutter, {'Wait': {'session': 'main', 'after': idle, 'timeout_ms': 150}})
            timed = receive(timeoutter)
            elapsed = time.monotonic() - start
            timeoutter.close()
            check(timed.get('Wait', {}).get('outcome') == 'timeout' and timed['Wait']['sequence'] == idle
                  and 0.1 <= elapsed < 1.5,
                  'wait times out cleanly with the unchanged cursor')

            canceller, _ = connect()
            send(canceller, {'Wait': {'session': 'main', 'after': idle, 'timeout_ms': 5000}})
            time.sleep(0.1)
            send(canceller, 'Cancel')
            cancelled = receive(canceller)
            acknowledged = receive(canceller)
            canceller.close()
            check(cancelled.get('Wait', {}).get('outcome') == 'cancelled'
                  and acknowledged == {'Cancelled': {'cancelled': True}},
                  'cancel completes a pending wait and acknowledges cancellation')
            response = one('Cancel')
            check(response == {'Cancelled': {'cancelled': False}},
                  'cancel without a pending wait reports false')

            resumer, _ = connect()
            send(resumer, {'Subscribe': {'session': 'main', 'after': None}})
            subscribed = receive(resumer)
            assert 'Subscribed' in subscribed, subscribed
            start_seq = subscribed['Subscribed']['sequence']
            one({'Send': {'session': 'main', 'target': target_number, 'text': 'gamma', 'submit': True}})
            last = None
            deadline = time.monotonic() + 6
            while last is None and time.monotonic() < deadline:
                message = receive(resumer)
                assert 'Event' in message, message
                event = message['Event']['event']
                assert event['sequence'] > start_seq
                if event['kind']['type'] == 'output':
                    last = event
            assert last is not None
            send(resumer, 'Unsubscribe')
            unsubscribed = receive(resumer)
            check(unsubscribed == {'Unsubscribed': {'unsubscribed': True}},
                  'unsubscribe stops an event subscription')
            resumer.close()
            wait_read('GOT=gamma')

            resumed, _ = connect()
            send(resumed, {'Subscribe': {'session': 'main', 'after': last['sequence']}})
            handshake = receive(resumed)
            assert handshake == {'Subscribed': {'session': 'main', 'sequence': last['sequence']}}, handshake
            one({'Send': {'session': 'main', 'target': target_number, 'text': 'delta', 'submit': True}})
            resumed_event = None
            deadline = time.monotonic() + 6
            while resumed_event is None and time.monotonic() < deadline:
                message = receive(resumed)
                assert 'Event' in message, message
                event = message['Event']['event']
                assert event['sequence'] > last['sequence'], event
                if event['kind']['type'] == 'output':
                    resumed_event = event
            assert resumed_event is not None
            resumed.close()
            wait_read('GOT=delta')
            check(True, 'a resumed subscription receives only events after its cursor')

            burst_base = read_api()['sequence']
            slow, _ = connect()
            send(slow, {'Subscribe': {'session': 'main', 'after': burst_base}})
            assert 'Subscribed' in receive(slow)
            one({'Send': {'session': 'main', 'target': target_number, 'text': 'burst', 'submit': True}})
            responsive_start = time.monotonic()
            wait_read('BURST=239', timeout=8)
            responsive = time.monotonic() - responsive_start
            check(responsive < 6, 'a slow subscriber does not stall PTY output or other reads')
            still = read_api()
            check(any('BURST=239' in line for line in still['text'].splitlines()),
                  'the PTY keeps processing while a subscriber queue is not drained')
            slow.close()
            check(still['sequence'] > burst_base + 128,
                  'the burst advanced the event log beyond its retained bound')

            after_gap, _ = connect()
            send(after_gap, {'Subscribe': {'session': 'main', 'after': burst_base}})
            assert 'Subscribed' in receive(after_gap)
            gap = receive(after_gap)
            assert 'Gap' in gap, gap
            check(gap['Gap']['after'] == burst_base and gap['Gap']['next'] > burst_base + 1,
                  'resuming past evicted events reports the skipped sequence range')

            race, _ = connect()
            send(race, {'Subscribe': {'session': 'main', 'after': read_api()['sequence']}})
            assert 'Subscribed' in receive(race)
            send(race, {'Attach': {'session': 'main', 'width': 80, 'height': 24, 'takeover': False}})
            conflict = receive(race)
            race.close()
            check('Error' in conflict and conflict['Error'].get('code') == 'invalid_state',
                  'attaching on a subscribed connection is rejected with a stable code')

            closed_wait, _ = connect()
            send(closed_wait, {'Wait': {'session': 'main', 'after': read_api()['sequence'],
                                        'timeout_ms': 5000}})
            closed_wait.close()
            time.sleep(0.1)
            check(read_api()['session'] == 'main', 'closing a connection cancels its pending wait')
            print(f'PASS {checks} API checks')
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
