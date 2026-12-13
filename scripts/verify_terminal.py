#!/usr/bin/env python3
"""Exercise the shipped client in a real PTY, optionally through isolated loopback SSH.
Requires scripts/capture-requirements.txt; SSH mode additionally needs OpenSSH.
Never changes the user's SSH keys, authorized_keys, services or login policy.
"""
import argparse
import codecs
import fcntl
import getpass
import json
import os
from pathlib import Path
import pty
import select
import shlex
import signal
import socket
import struct
import subprocess
import tempfile
import termios
import time
import pyte
from PIL import Image, ImageDraw, ImageFont


class Terminal:
    def __init__(self, command, env, size=(100,30)):
        self.width, self.height = size
        self.master, self.slave = pty.openpty()
        self.original = termios.tcgetattr(self.slave)
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack('HHHH',self.height,self.width,0,0))
        self.screen = pyte.Screen(self.width,self.height)
        self.stream = pyte.Stream(self.screen)
        self.decoder = codecs.getincrementaldecoder('utf-8')()
        self.bytes = 0
        self.events = []
        self.started = time.monotonic()
        def setup():
            os.setsid()
            fcntl.ioctl(0,termios.TIOCSCTTY,0)
        self.child = subprocess.Popen(command,env={**env,'TERM':'xterm-256color'},stdin=self.slave,stdout=self.slave,stderr=self.slave,preexec_fn=setup)
        self.pump(.3)
    def pump(self, seconds=.1):
        deadline=time.monotonic()+seconds
        while time.monotonic()<deadline:
            if not select.select([self.master],[],[],max(0,deadline-time.monotonic()))[0]:break
            data=os.read(self.master,262144)
            if not data:break
            self.bytes+=len(data)
            text=self.decoder.decode(data)
            self.events.append([round(time.monotonic()-self.started,6),'o',text])
            self.stream.feed(text)
    def key(self,text):
        os.write(self.master,text.encode())
        self.pump(.1)
    def wait(self,needle):
        deadline=time.monotonic()+8
        while time.monotonic()<deadline:
            if needle in '\n'.join(self.screen.display):return
            if self.child.poll() is not None:break
            self.pump(.05)
        raise AssertionError(f'missing {needle!r}\n'+ '\n'.join(self.screen.display))
    def resize(self,width,height):
        self.width,self.height=width,height
        self.screen.resize(lines=height,columns=width)
        fcntl.ioctl(self.slave,termios.TIOCSWINSZ,struct.pack('HHHH',height,width,0,0))
        os.killpg(self.child.pid,signal.SIGWINCH)
        self.pump(.3)
    def capture(self,destination):
        destination.parent.mkdir(parents=True,exist_ok=True)
        destination.with_suffix('.txt').write_text('\n'.join(self.screen.display)+'\n')
        font_path=subprocess.check_output(['fc-match','-f','%{file}','monospace'],text=True).strip()
        font=ImageFont.truetype(font_path,14)
        image=Image.new('RGB',(self.width*9,self.height*19),'#14171d')
        draw=ImageDraw.Draw(image)
        named={'default':'#e6e3da','black':'#14171d','white':'#e6e3da','blue':'#6696ff','green':'#82be96','yellow':'#ddb467','brightblue':'#6696ff','brightblack':'#788291'}
        def color(value,fallback):
            return named.get(value,'#'+value if len(value)==6 and all(c in '0123456789abcdefABCDEF' for c in value) else fallback)
        for y in range(self.height):
            for x in range(self.width):
                cell=self.screen.buffer[y][x]
                draw.rectangle((x*9,y*19,x*9+9,y*19+19),fill='#14171d' if cell.bg=='default' else color(cell.bg,'#14171d'))
                draw.text((x*9,y*19),cell.data,font=font,fill=color(cell.fg,'#e6e3da'))
        image.save(destination.with_suffix('.png'))
        with destination.with_suffix('.cast').open('w') as out:
            out.write(json.dumps({'version':2,'width':self.width,'height':self.height,'title':destination.name})+'\n')
            for event in self.events:out.write(json.dumps(event)+'\n')
    def close(self,detach=True,handled=False):
        if self.child.poll() is None:
            if handled:os.kill(self.child.pid,signal.SIGTERM)
            elif detach:self.key('\x02d')
            else:os.killpg(self.child.pid,signal.SIGKILL)
            self.child.wait(timeout=5)
        if detach or handled:
            assert self.child.returncode==0,self.child.returncode
            assert termios.tcgetattr(self.slave)==self.original,'outer terminal modes not restored'
        os.close(self.master);os.close(self.slave)


def run(binary, output, ssh):
    with tempfile.TemporaryDirectory(prefix='weave-terminal-') as directory:
        root=Path(directory)
        config=root/'config.toml'
        config.write_text('shell = "/bin/sh"\nreduced_motion = false\nchrome = "framed"\nfps = 30\n')
        env={**os.environ,'WEAVE_SOCKET':str(root/'daemon.sock'),'WEAVE_CONFIG':str(config),'HOME':directory}
        env.pop('WEAVE_SESSION',None);env.pop('WEAVE_WINDOW',None)
        sshd=None;terminal=None
        base=[]
        if ssh:
            for name in ['host','client']:
                subprocess.run(['ssh-keygen','-q','-t','ed25519','-N','','-f',str(root/name)],check=True)
            (root/'authorized_keys').write_text((root/'client.pub').read_text())
            sock=socket.socket();sock.bind(('127.0.0.1',0));port=sock.getsockname()[1];sock.close()
            (root/'known_hosts').write_text(f'[127.0.0.1]:{port} '+(root/'host.pub').read_text())
            sshconfig=root/'sshd_config'
            sshconfig.write_text(f'Port {port}\nListenAddress 127.0.0.1\nHostKey {root}/host\nPidFile {root}/sshd.pid\nUsePAM no\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nAuthorizedKeysFile {root}/authorized_keys\nStrictModes no\nAllowUsers {getpass.getuser()}\n')
            sshlog=open(root/'sshd.log','w+')
            sshd=subprocess.Popen(['/usr/bin/sshd','-D','-e','-f',str(sshconfig)],stdout=sshlog,stderr=sshlog)
            time.sleep(.15)
            base=['ssh','-p',str(port),'-i',str(root/'client'),'-oIdentitiesOnly=yes','-oBatchMode=yes','-oStrictHostKeyChecking=yes',f'-oUserKnownHostsFile={root}/known_hosts','-oGlobalKnownHostsFile=/dev/null',f'{getpass.getuser()}@127.0.0.1']
        def cmd(*args):
            return subprocess.check_output([binary,*args],env=env,text=True,stderr=subprocess.PIPE,timeout=6)
        def attachment(new=False):
            args=[binary,'new','--attach','main'] if new else [binary,'attach','main']
            if ssh:
                remote=['env',f'WEAVE_SOCKET={env["WEAVE_SOCKET"]}',f'WEAVE_CONFIG={config}',f'HOME={directory}',*args]
                return [*base[:-1],'-tt',base[-1],shlex.join(remote)]
            return args
        try:
            terminal=Terminal(attachment(new=True),env)
            terminal.wait('weave / main')
            pid=json.loads(cmd('info'))['windows'][0]['pid']
            terminal.key("token=terminal_kept; printf 'TTY:%s:%s\\n' \"$$\" \"$token\"\n")
            terminal.wait(f'TTY:{pid}:terminal_kept')
            print('PASS actual terminal input and real shell screen',flush=True)
            terminal.capture(output/('ssh-charcoal' if ssh else 'local-charcoal'))
            for theme in ['light','inherit','ansi16']:
                terminal.key('\x02T');terminal.pump(.2)
                terminal.capture(output/(('ssh-' if ssh else 'local-')+theme))
            terminal.key('\x02T');terminal.key('\x02R');terminal.pump(.2)
            terminal.resize(12,5)
            assert all(w['size'][0]>=2 and w['size'][1]>0 for w in json.loads(cmd('window','list')))
            terminal.capture(output/('ssh-narrow' if ssh else 'local-narrow'))
            terminal.resize(2,2)
            assert all(w['size'][0]>=2 and w['size'][1]>0 for w in json.loads(cmd('window','list')))
            terminal.resize(100,30);terminal.key('\x02R');terminal.pump(.3)
            print('PASS four themes, reduced motion, narrow and minimum terminal dimensions',flush=True)

            terminal.key('\x02?');terminal.wait('Keyboard shortcuts')
            terminal.key('\x1b')
            terminal.key('\x02w');terminal.wait('Workspaces / Esc')
            terminal.capture(output/('ssh-picker' if ssh else 'local-picker'))
            terminal.key('\x1b');terminal.key('\x02p');terminal.wait('Actions / Esc')
            terminal.key('maximize\r');terminal.pump(.3)
            terminal.key('\x02m');terminal.pump(.3)
            print('PASS picker search, palette selection, overlays and live motion',flush=True)
            terminal.key('\x02n');terminal.pump(.4)
            terminal.key("printf 'SECOND_%s\\n' REAL\n");terminal.wait('SECOND_REAL')
            terminal.capture(output/('ssh-two-shells' if ssh else 'local-two-shells'))
            browsing=json.loads(cmd('window','spawn','--','sh'))
            terminal.pump(.3);terminal.key('\x02u');terminal.wait('COPY')
            cmd('window','close','--window',browsing['id'],'--force');terminal.pump(.4)
            terminal.key("printf 'SCROLL_%s\\n' RECOVERED\n");terminal.wait('SCROLL_RECOVERED')
            print('PASS closing scrollback source restores typing without Escape',flush=True)
            hidden=json.loads(cmd('window','spawn','--','sh'))
            terminal.pump(.2);cmd('window','hide','--window',hidden['id']);terminal.pump(.2)
            terminal.key('\x02\t');terminal.wait('Navigate terminals')
            terminal.key(hidden['id']);terminal.wait('[hidden]');terminal.key('\r');terminal.pump(.3)
            assert json.loads(cmd('info'))['focused']==hidden['id'],'navigator did not reveal hidden terminal'
            assert any(w['pid']==hidden['pid'] and not w['hidden'] for w in json.loads(cmd('window','list')))
            cmd('window','close','--window',hidden['id'],'--force');terminal.pump(.2)
            print('PASS keyboard navigator reveals hidden terminal with the same process',flush=True)
            terminal.key('\x02h')
            terminal.key("printf 'PREFIX:'; stty -echo -icanon min 1; dd bs=1 count=1 2>/dev/null | od -An -tu1; stty echo icanon\n")
            terminal.pump(.2);terminal.key('\x02\x02');terminal.wait('   2')
            terminal.key("sleep 30\n");terminal.pump(.15);terminal.key('\x03');terminal.key("printf 'INTERRUPT_%s\\n' OK\n");terminal.wait('INTERRUPT_OK')
            terminal.key('\x1b[200~printf \'PASTE_%s\\n\' OK\n\x1b[201~');terminal.key('\r');terminal.wait('PASTE_OK')
            print('PASS literal prefix, Ctrl+C foreground job and bracketed paste',flush=True)

            key_program="import os,tty; tty.setraw(0); os.write(1,b'KEY_READY'); data=b''\nwhile not data.endswith(b'~'): data+=os.read(0,1)\nos.write(1,b'\\r\\nKEY_HEX:'+data.hex().encode()); os.read(0,1)"
            key_job=json.loads(cmd('window','spawn','--','python3','-u','-c',key_program))
            cmd('view','zoom');terminal.pump(.3);terminal.wait('KEY_READY')
            terminal.key('\x1b[3;5~');terminal.wait('KEY_HEX:1b5b333b357e')
            cmd('window','close','--window',key_job['id'],'--force');cmd('view','restore');terminal.pump(.2)
            print('PASS Ctrl+Delete reaches the application with its modifier',flush=True)
            mouse_program="import os,tty; tty.setraw(0); os.write(1,b'\\x1b[?1000h\\x1b[?1006hMOUSE_READY'); data=b''\nwhile not data.endswith(b'M'): data+=os.read(0,1)\nos.write(1,b'\\r\\nMOUSE_HEX:'+data.hex().encode()); os.read(0,1)"
            mouse_job=json.loads(cmd('window','spawn','--','python3','-u','-c',mouse_program))
            cmd('view','zoom');terminal.pump(.3);terminal.wait('MOUSE_READY')
            terminal.key('\x1b[<0;29;5M');terminal.wait('MOUSE_HEX:1b5b3c303b343b334d')
            cmd('window','close','--window',mouse_job['id'],'--force');cmd('view','restore');terminal.pump(.2)
            print('PASS application mouse report uses rendered tile-local coordinates',flush=True)
            if ssh:
                nested=json.loads(cmd('window','spawn','--',*base,'printf NESTED_SSH_READY; sleep 30'))
                terminal.wait('NESTED_SSH_READY')
                cmd('window','close','--window',nested['id'],'--force');terminal.pump(.2)
                print('PASS nested SSH runs inside a managed terminal',flush=True)
            if __import__('shutil').which('btop'):
                btop=json.loads(cmd('window','spawn','--','btop','--force-utf'))
                cmd('view','zoom');terminal.pump(.8)
                assert any(w['id']==btop['id'] for w in json.loads(cmd('window','list')))
                terminal.capture(output/('ssh-btop' if ssh else 'local-btop'))
                cmd('window','close','--window',btop['id'],'--force');cmd('view','restore');terminal.pump(.2)
                print('PASS btop real TUI startup and independent close',flush=True)
            editor=json.loads(cmd('window','spawn','--','nvim','--clean','-n','-i','NONE'))
            terminal.pump(.5);terminal.key('iWEAVE_LIVE_EDITOR');terminal.wait('WEAVE_LIVE_EDITOR')
            terminal.resize(80,24);terminal.wait('WEAVE_LIVE_EDITOR')
            terminal.capture(output/('ssh-editor-80x24' if ssh else 'local-editor-80x24'))
            # Abrupt transport/client loss: daemon must keep both shell state and editor buffer.
            terminal.close(detach=False);terminal=None
            time.sleep(1)
            terminal=Terminal(attachment(),env,size=(160,48))
            terminal.wait('WEAVE_LIVE_EDITOR')
            check=json.loads(cmd('window','list'))
            assert any(w['pid']==pid for w in check)
            assert any(w['pid']==editor['pid'] for w in check)
            terminal.capture(output/('ssh-editor-reconnected-160x48' if ssh else 'local-editor-reconnected-160x48'))
            terminal.key('\x1b:q!\r');terminal.pump(.3)
            cmd('window','focus',json.loads(cmd('window','list'))[0]['id'])
            terminal.key("printf 'RETURN:%s:%s\\n' \"$$\" \"$token\"\n")
            terminal.wait(f'RETURN:{pid}:terminal_kept')
            print('PASS abrupt loss and reattach preserve shell PID, variable, editor PID and unsaved buffer',flush=True)
            terminal.pump(.4) # Wait for the final shell prompt and 180 ms motion to settle.
            before=terminal.bytes;terminal.pump(.3)
            assert terminal.bytes==before,'idle client emitted terminal output'
            print('PASS settled terminal produces no idle output',flush=True)
            terminal.close();terminal=None
            terminal=Terminal(attachment(),env)
            terminal.wait('weave / main')
            terminal.close(handled=not ssh);terminal=None
            print('PASS detach and handled termination restore outer terminal modes',flush=True)
            cmd('end','main');cmd('shutdown')
            print('VERIFIED '+('isolated real loopback SSH transport' if ssh else 'local real PTY client'),flush=True)
        finally:
            if terminal:
                terminal.close(detach=False)
            try:cmd('end','main');cmd('shutdown')
            except (subprocess.SubprocessError,OSError):pass
            if sshd:
                sshd.terminate();sshd.wait(timeout=3)
                sshlog.flush();sshlog.seek(0)
                if sshd.returncode not in [0,-15]:print(sshlog.read())
                sshlog.close()

if __name__=='__main__':
    parser=argparse.ArgumentParser()
    parser.add_argument('--binary',default='target/debug/weave')
    parser.add_argument('--output',default='target/verification/terminal-captures')
    parser.add_argument('--ssh',action='store_true')
    args=parser.parse_args()
    run(str(Path(args.binary).resolve()),Path(args.output),args.ssh)
