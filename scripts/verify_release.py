#!/usr/bin/env python3
"""Isolated daemon acceptance: real PTYs, protocol, identity, workflow and failures."""
import argparse
import json
import os
import fcntl
import pty
import termios
from pathlib import Path
import signal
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

    with tempfile.TemporaryDirectory(prefix='weave-test-') as directory:
        root = Path(directory)
        config = root / 'config.toml'
        config.write_text('shell = "/bin/sh"\nreduced_motion = true\nchrome = "minimal"\nfps = 60\n')
        env = {**os.environ, 'WEAVE_SOCKET': str(root/'daemon.sock'), 'WEAVE_CONFIG': str(config), 'HOME': directory}
        env.pop('WEAVE_SESSION', None)
        env.pop('WEAVE_WINDOW', None)
        log = open(root/'daemon.log', 'w+')
        daemon = subprocess.Popen([binary, 'daemon'], env=env, stdout=log, stderr=log)
        clients = []
        def send(client, value):
            body = json.dumps(value).encode()
            client.sendall(struct.pack('!I', len(body)) + body)
        def exact(client, length):
            out = b''
            while len(out) < length:
                part = client.recv(length-len(out))
                if not part:
                    raise EOFError('daemon closed connection')
                out += part
            return out
        def receive(client):
            length, = struct.unpack('!I', exact(client, 4))
            assert 0 < length <= 16*1024*1024
            return json.loads(exact(client, length))
        def connect():
            client = socket.socket(socket.AF_UNIX)
            client.settimeout(4)
            client.connect(env['WEAVE_SOCKET'])
            send(client, {'Hello': {'version': 2}})
            assert receive(client) == {'Hello': {'version': 2}}
            clients.append(client)
            return client
        def command(*args, session='main', origin=None, fail=False):
            client = connect()
            send(client, {'Command': {'session': session, 'origin': origin, 'args': list(args)}})
            result = receive(client)
            client.close()
            if fail:
                assert 'Error' in result, result
                return result['Error']['message']
            assert 'Result' in result, (args, result)
            return result['Result']['value']
        def attach(session='main', takeover=False, size=(100,25)):
            client = connect()
            send(client, {'Attach': {'session':session, 'width':size[0], 'height':size[1], 'takeover':takeover}})
            response = receive(client)
            assert 'Attached' in response, response
            return client, response['Attached']['lease']
        def frame(client, predicate=lambda frame: True, state=lambda grid: True):
            deadline = time.monotonic()+5
            text = "<no frame>"
            while time.monotonic() < deadline:
                try:
                    result = receive(client)
                except TimeoutError as error:
                    raise AssertionError("frame predicate timed out; last frame:\n"+text) from error
                assert 'Error' not in result, result
                if 'Frame' in result:
                    grid = result['Frame']['grid']
                    palette,runs=grid['cells']
                    grid['cells']=[palette[index] for count,index in runs for _ in range(count)]
                    text = '\n'.join(''.join(c['text'] for c in grid['cells'][y*grid['width']:(y+1)*grid['width']] if not c['spacer']) for y in range(grid['height']))
                    if predicate(text) and state(grid):
                        return text, grid
            raise AssertionError('frame predicate deadline')
        def input_(client, lease, text):
            send(client, {'Input': {'lease':lease, 'bytes':list(text.encode())}})
        try:
            for _ in range(200):
                if (root/'daemon.sock').exists(): break
                if daemon.poll() is not None: raise RuntimeError('daemon startup failed')
                time.sleep(.01)
            old = socket.socket(socket.AF_UNIX); old.settimeout(4); old.connect(env['WEAVE_SOCKET'])
            send(old,{'Hello':{'version':1}})
            check('Error' in receive(old),'old clients are rejected before entering an incompatible input mode')
            old.close()
            main = command('new','main')
            first = main['windows'][0]
            pid = first['pid']
            window = first['id']
            check(pid > 0, 'bootstrap owns one real shell')
            client, lease = attach()
            frame(client)
            def wait_widths(expected):
                deadline = time.monotonic() + 5
                while time.monotonic() < deadline:
                    info = command('info')
                    windows = info['windows']
                    shown = {w['id'] for w in info['workspaces'] if w['shown']}
                    if sorted(w['size'][0] for w in windows if not w['hidden'] and w['workspace'] in shown) == expected:
                        return windows
                    time.sleep(.01)
                raise AssertionError(('unexpected dynamic widths', expected, windows))
            wait_widths([100])
            second = command('window','spawn','--','sh')
            wait_widths([49,50])
            third = command('window','spawn','--','sh')
            wait_widths([32,33,33])
            command('window','hide','--window',third['id'])
            wait_widths([49,50])
            command('window','show',third['id'])
            wait_widths([32,33,33])
            command('column','width','30','--window',third['id'])
            wait_widths([30,34,34])
            command('column','width','auto','--window',third['id'])
            wait_widths([32,33,33])
            command('workspace','new','dynamic')
            command('window','move',third['id'],'dynamic')
            wait_widths([49,50])
            command('workspace','show','main','dynamic')
            wait_widths([24,25,49])
            command('workspace','hide','dynamic')
            wait_widths([49,50])
            command('workspace','delete','dynamic','--terminate')
            command('window','close','--window',second['id'],'--force')
            windows = wait_widths([100])
            check(windows[0]['pid'] == pid, 'dynamic open, hide, show, move, workspace sharing and close retain the original PTY')
            command('column','width','80','--window',window)
            wait_widths([80])
            command('column','width','auto','--window',window)
            wait_widths([100])
            command('window','spawn','--','sh','-c','sleep 0.3')
            wait_widths([49,50])
            wait_widths([100])
            check(True, 'natural application exit returns the remaining terminal to full width')
            frame(client)
            image_program = "import os,time; os.write(1,b'\\x1b_Ga=T,i=7,f=24,s=1,v=1,c=6,r=2,C=1,q=2;/wAA\\x1b\\\\'); time.sleep(10)"
            image_job = command('window','spawn','--','python3','-c',image_program)
            _, image_grid = frame(client,lambda text: '▀' in text)
            check(bool(image_grid['image_assets']) and bool(image_grid['image_placements']), 'Kitty upload produces native image assets and cell fallback')
            image_pid=image_job['pid']
            client.close();time.sleep(.03)
            client,lease=attach(size=(80,24))
            _, image_grid=frame(client,lambda text: '▀' in text)
            check(any(w['pid']==image_pid for w in command('window','list')), 'image process and graphics survive detach and resized reattach')
            for placement in image_grid['image_placements']:
                assert placement['x']+placement['columns']<=image_grid['width']
                assert placement['y']+placement['rows']<=image_grid['height']
            check(True,'image placements stay inside the resized terminal frame')
            command('window','close','--window',image_job['id'],'--force')
            deadline=time.monotonic()+3
            while any(w['id']==image_job['id'] for w in command('window','list')):
                assert time.monotonic()<deadline
                time.sleep(.01)
            client.close();time.sleep(.03)
            client,lease=attach()
            _, image_grid=frame(client)
            check(not image_grid['image_assets'] and not image_grid['image_placements'],'closing the image window removes its graphic layers')
            input_(client, lease, "token=weave_kept; printf 'IDENTITY:%s:%s\\n' \"$$\" \"$token\"\n")
            frame(client, lambda text: f'IDENTITY:{pid}:weave_kept' in text)
            check(True, 'real shell receives input and retains an unexported variable')
            client.close()
            time.sleep(.05)
            client, lease = attach(size=(120,30))
            text, grid = frame(client, lambda text: f'IDENTITY:{pid}:weave_kept' in text)
            check(grid['width'] == 120 and 'FIXTURE' not in text, 'disconnect and different-size reattach preserve real screen')
            input_(client, lease, "printf 'GEOM:'; stty size\n")
            frame(client, lambda text: 'GEOM:29 120' in text)
            check(True, 'application observes final layout PTY allocation')
            client.close();time.sleep(.03)
            master,slave=pty.openpty()
            fcntl.ioctl(slave,termios.TIOCSWINSZ,struct.pack('HHHH',25,100,0,0))
            def controlling_terminal():
                os.setsid();fcntl.ioctl(0,termios.TIOCSCTTY,0)
            interactive=subprocess.Popen([binary,'attach','main'],env={**env,'TERM':'xterm-256color'},stdin=slave,stdout=slave,stderr=slave,preexec_fn=controlling_terminal)
            time.sleep(.25)
            os.close(master);os.close(slave)
            try:
                interactive.wait(timeout=2)
            finally:
                if interactive.poll() is None:interactive.kill();interactive.wait()
            check(interactive.returncode==0,'closed outer PTY exits client without an EOF spin')
            client,lease=attach(size=(120,30));frame(client)

            busy = connect()
            send(busy, {'Attach': {'session':'main','width':80,'height':24,'takeover':False}})
            check('busy' in receive(busy)['Error']['message'], 'normal competing attachment is rejected')
            busy.close()
            replacement, newer = attach(takeover=True)
            frame(replacement)
            while receive(client) != 'Revoked': pass
            send(replacement, {'Input': {'lease':lease, 'bytes':[3]}})
            check('stale' in receive(replacement)['Error']['message'], 'takeover revokes the previous lease before new input')
            for action in [{'SetWidth':{'Fraction':[1,0]}},{'Column':2147483647}]:
                send(replacement,{'Act':{'lease':newer,'action':action}})
                check('Error' in receive(replacement),'untrusted action is rejected without crashing daemon')

            client.close()
            client, lease = replacement, newer
            for name in ['dev','ops'] + [f'project{i}' for i in range(18)]:
                command('workspace','new',name)
            check(len(command('workspace','list')) == 21, 'registry supports twenty user-created workspaces')
            before = command('info')
            command('workspace','show','dev','absent', fail=True)
            check(command('info')['workspaces'] == before['workspaces'], 'invalid displayed set leaves state unchanged')
            command('column','width','0/1','--workspace','dev',fail=True)
            check(command('info')['focused']==before['focused'],'rejected targeted command preserves global focus')
            command('workspace','current',origin=9999999,fail=True)
            check(True,'stale invoking-window identity is rejected')

            command('workspace','show','main','ops')
            command('workspace','rename','ops','services')
            command('window','move',window,'services')
            check(command('workspace','current',origin=int(window[1:]))['name']=='services','managed-shell target resolves current workspace after a move')

            check(command('window','list')[0]['pid'] == pid, 'moving and renaming preserve the original PTY PID')
            command('window','focus',window)
            input_(client,lease,"printf 'MOVED:%s:%s\\n' \"$$\" \"$token\"\n")
            frame(client, lambda text: f'MOVED:{pid}:weave_kept' in text)
            check(True, 'moved shell retains its private variable')
            command('window','hide','--window',window)
            check(command('window','list')[0]['hidden'], 'hidden window keeps runtime membership')
            command('window','show',window)
            command('workspace','show','services')
            command('workspace','width','services','1/1')
            command('column','width','1/2')
            two = command('window','spawn','--','sh','-c','printf SECOND_SCREEN; read answer')
            frame(client, lambda text: 'SECOND_SCREEN' in text)
            sizes = {w['id']:w['size'] for w in command('window','list')}
            command('column','focus','left')
            command('column','focus','right')
            check({w['id']:w['size'] for w in command('window','list')} == sizes, 'scrolling preserves committed PTY dimensions')
            command('column','focus','left')
            command('column','consume')
            check(len({w['column'] for w in command('window','list')}) == 1, 'consume stacks existing runtimes')
            command('column','expel')
            check(len({w['column'] for w in command('window','list')}) == 2, 'expel preserves both real runtimes')
            command('view','workspace-zoom')
            command('view','zoom')
            command('view','restore')
            command('view','restore')
            check({w['pid'] for w in command('window','list')} == {pid,two['pid']}, 'nested zoom and restore preserve process identities')
            command('workspace','delete','services','--to','dev')
            check(all(w['workspace'] == next(w['id'] for w in command('workspace','list') if w['name']=='dev') for w in command('window','list')), 'workspace deletion atomically reparents live windows')
            command('window','hide','--window',two['id'])
            _,hidden_grid=frame(client,state=lambda g:any(n['args']==['window','show',two['id']] for n in g['navigation']))
            hidden_row=next((n for n in hidden_grid['navigation'] if n['args']==['window','show',two['id']]),None)
            check(hidden_row is not None and 'hidden' in hidden_row['label'],'hidden live windows expose a reveal action in navigation')
            command(*hidden_row['args'])
            check(any(w['id']==two['id'] and w['pid']==two['pid'] and not w['hidden'] for w in command('window','list')),'navigator reveal action preserves the hidden process')
            command('workspace','show','dev')
            command('window','focus',window)
            input_(client,lease,"for i in $(seq 1 80); do printf 'HISTORY_%03d\\n' \"$i\"; done\n")
            frame(client,lambda text:'HISTORY_080' in text)
            send(client,{'Scroll':{'lease':lease,'lines':30}})
            frame(client,lambda text:'HISTORY_040' in text)
            check(True,'bounded terminal history remains readable while output continues')
            command('window','focus',two['id'])
            send(client,{'Scroll':{'lease':lease,'lines':1}})
            _,pinned=frame(client)
            check(pinned['focused']==int(window[1:]) and pinned['scrollback']==int(window[1:]),'scrollback frames expose the authoritative pinned source')
            forbidden=root/'copy-paste-bypass'
            send(client,{'Paste':{'lease':lease,'target':int(window[1:]),'bytes':list(f'touch {forbidden}\n'.encode())}})

            command('window','focus',window)
            send(client,{'Live':{'lease':lease}})
            _,live_grid=frame(client,lambda text:'HISTORY_080' in text)
            check(live_grid['scrollback'] is None and not forbidden.exists(),'copy mode blocks protocol paste and Live clears the frame mode')
            mouse_code="import os,tty; tty.setraw(0); os.write(1,b'\\x1b[?1000h\\x1b[?1006hGUARD_READY'); data=os.read(0,1); os.write(1,b'\\r\\nG:'+data.hex().encode()); os.read(0,1)"
            mouse=command('window','spawn','--','python3','-u','-c',mouse_code)
            frame(client,lambda text:'GUARD_READY' in text)
            command('scroll','1')
            _,copy_grid=frame(client,state=lambda g:g['scrollback']==int(mouse['id'][1:]))
            check(copy_grid['scrollback']==int(mouse['id'][1:]),'CLI scroll synchronizes authoritative client mode')
            input_(client,lease,'k')
            send(client,{'Paste':{'lease':lease,'target':int(mouse['id'][1:]),'bytes':[112]}})
            send(client,{'Mouse':{'lease':lease,'target':int(mouse['id'][1:]),'x':1,'y':1,'button':0,'release':False}})
            send(client,{'Live':{'lease':lease}})
            frame(client,state=lambda g:g['scrollback'] is None)
            input_(client,lease,'!')
            frame(client,lambda text:'G:21' in text)
            check(True,'daemon suppresses keyboard, paste and mouse while browsing history')
            command('window','close','--window',mouse['id'],'--force')
            command('window','focus',window)
            flood=command('window','spawn','--workspace','project0','--','sh','-c','yes HIDDEN_FLOOD')
            start=time.monotonic()
            input_(client,lease,"printf 'QUIET_%s\\n' RESPONSIVE\n")
            frame(client,lambda text:'QUIET_RESPONSIVE' in text)
            check(time.monotonic()-start<2,'hidden output flood does not starve a quiet terminal')
            command('window','close','--window',flood['id'],'--force')
            command('window','spawn','--','/does/not/exist',fail=True)
            check(all(w['pid'] for w in command('window','list')), 'failed spawn leaves no orphan layout tile')
            for length in [0, 262145, 0xffffffff]:
                bad=connect();bad.sendall(struct.pack('!I',length))
                check(bad.recv(1)==b'',f'malformed packet length {length} is disconnected')
                bad.close()
            other=command('new','other')
            command('end','other')
            check(command('info')['name']=='main','ending another session preserves the active one')
            command('window','close','--window',two['id'],'--force')
            for _ in range(100):
                if all(w['id']!=two['id'] for w in command('window','list')):break
                time.sleep(.01)
            check(all(w['id']!=two['id'] for w in command('window','list')),'closing a window removes only its runtime after exit')
            check(bool(command('exits')),'recent exits are available for diagnosis')
            client.close();time.sleep(.03)
            command('end','main')
            check(command('list')==[],'session shutdown clears the registry')
            for shellpid in [pid,other['windows'][0]['pid']]:
                check(not Path(f'/proc/{shellpid}').exists(),'owned shell is reaped on session end')

            # Exercise two automatic launchers racing on a fresh socket.
            race_env={**env,'WEAVE_SOCKET':str(root/'race.sock')}
            launchers=[subprocess.Popen([binary,'new',name],env=race_env,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True) for name in ['raceA','raceB']]
            outcomes=[p.communicate(timeout=6) for p in launchers]
            try:
                assert all(p.returncode==0 for p in launchers),outcomes
                check(True,'concurrent daemon startup creates both sessions')
                listing=json.loads(subprocess.check_output([binary,'list'],env=race_env,text=True,timeout=5))
                check(len(listing)==2,'startup lock produces one shared daemon')
            finally:
                for name in ['raceA','raceB']:
                    subprocess.run([binary,'end',name],env=race_env,capture_output=True,timeout=5)
                subprocess.run([binary,'shutdown'],env=race_env,capture_output=True,timeout=5)
            command('shutdown')
            daemon.wait(timeout=4)
            check(daemon.returncode==0 and not (root/'daemon.sock').exists(),'daemon shutdown removes socket and releases startup lock')
        except Exception:
            log.flush();log.seek(0);print(log.read())
            raise
        finally:
            for client in clients:client.close()
            if daemon.poll() is None:
                daemon.send_signal(signal.SIGTERM)
                daemon.wait(timeout=5)
            log.close()
    print(f'VERIFIED {checks} daemon acceptance checks')


if __name__ == '__main__':
    parser=argparse.ArgumentParser()
    parser.add_argument('--binary',default=str(Path(__file__).resolve().parents[1]/'target/debug/weave'))
    args=parser.parse_args()
    run(str(Path(args.binary).resolve()))
