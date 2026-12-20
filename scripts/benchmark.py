#!/usr/bin/env python3
"""Reproducible full-frame/PTY baseline; writes JSON, never changes host services."""
import argparse
import json
import os
from pathlib import Path
import platform
import shlex
import socket
import statistics
import struct
import subprocess
import tempfile
import time


def run(binary):
    results=[]
    with tempfile.TemporaryDirectory(prefix='weave-bench-') as d:
        root=Path(d)
        (root/'config').write_text('shell="/bin/sh"\nreduced_motion=true\nchrome="minimal"\nfps=30\n')
        env={**os.environ,'WEAVE_SOCKET':str(root/'socket'),'WEAVE_CONFIG':str(root/'config'),'HOME':d}
        log=open(root/'log','w')
        daemon=subprocess.Popen([binary,'daemon'],env=env,stdout=log,stderr=log)
        def send(s,value):
            body=json.dumps(value).encode();s.sendall(struct.pack('!I',len(body))+body)
        def exact(s,n):
            out=b''
            while len(out)<n:
                part=s.recv(n-len(out))
                if not part:raise EOFError()
                out+=part
            return out
        def receive(s):
            n,=struct.unpack('!I',exact(s,4));return json.loads(exact(s,n)),n+4
        def connect():
            s=socket.socket(socket.AF_UNIX);s.settimeout(5);s.connect(env['WEAVE_SOCKET']);send(s,{'Hello':{'version':3}});receive(s);return s
        def command(*args):
            with connect() as s:
                send(s,{'Command':{'session':'bench','origin':None,'args':list(args)}});r,_=receive(s);assert 'Result'in r,r;return r['Result']['value']
        def nextframe(s,needle=None):
            while True:
                result,n=receive(s)
                if 'Frame'in result:
                    palette,runs=result['Frame']['grid']['cells']
                    text=''.join(palette[index]['text']*count for count,index in runs)
                    if needle is None or needle in text:return n
        def rss():
            return int(next(line.split()[1] for line in Path(f'/proc/{daemon.pid}/status').read_text().splitlines() if line.startswith('VmRSS:')))
        def cpu():
            stat=Path(f'/proc/{daemon.pid}/stat').read_text().rsplit(')',1)[1].split();return int(stat[11])+int(stat[12])
        fixture="import os,tty; tty.setraw(0); os.write(1,b'READY'); n=0\nwhile os.read(0,1):\n n+=1; os.write(1,('\\x1b[HE%04d'%n).encode())"
        try:
            for _ in range(200):
                if (root/'socket').exists():break
                time.sleep(.01)
            baseline=rss()
            for width,height in [(80,24),(160,48)]:
                for windows in [1,4,20]:
                    command('new','bench')
                    for i in range(windows):
                        if i==0:
                            # Replace the bootstrap shell, retaining the PTY/PID.
                            attach=connect();send(attach,{'Attach':{'session':'bench','width':width,'height':height,'takeover':False}});reply,_=receive(attach);lease=reply['Attached']['lease'];nextframe(attach)
                            text='exec python3 -u -c '+shlex.quote(fixture)+'\n'
                            send(attach,{'Input':{'lease':lease,'bytes':list(text.encode())}});nextframe(attach,'READY');attach.close();time.sleep(.03)
                        else:command('window','spawn','--','python3','-u','-c',fixture)
                    time.sleep(.1)
                    start=time.monotonic();s=connect();send(s,{'Attach':{'session':'bench','width':width,'height':height,'takeover':False}});reply,_=receive(s);lease=reply['Attached']['lease'];bytes_first=nextframe(s,'READY');attach_ms=(time.monotonic()-start)*1000
                    samples=[]
                    for i in range(1,13):
                        start=time.monotonic();send(s,{'Input':{'lease':lease,'bytes':[120]}});nextframe(s,f'E{i:04d}');samples.append((time.monotonic()-start)*1000)
                    a=cpu();time.sleep(1);idle_percent=(cpu()-a)/os.sysconf('SC_CLK_TCK')*100
                    idle_rss=rss()
                    # Busy visible fixture: one bounded producer, all other windows idle.
                    busy=command('window','spawn','--','python3','-u','-c',"import time\nn=0\nwhile True:\n print('busy',n,flush=True);n+=1;time.sleep(.005)")
                    bytes_busy=0;frames=0;end=time.monotonic()+1
                    while time.monotonic()<end:
                        r,n=receive(s)
                        if 'Frame'in r:bytes_busy+=n;frames+=1
                    command('window','close','--window',busy['id'],'--force')
                    row={'width':width,'height':height,'windows':windows,'attach_ms':round(attach_ms,2),'echo_p50_ms':round(statistics.median(samples),2),'echo_p95_ms':round(sorted(samples)[-1],2),'daemon_rss_kib':idle_rss,'incremental_kib_per_window':round((idle_rss-baseline)/windows,1),'idle_daemon_cpu_percent':round(idle_percent,2),'first_frame_bytes':bytes_first,'busy_frame_bytes_per_second':bytes_busy,'busy_frames_per_second':frames}
                    results.append(row);print(json.dumps(row),flush=True)
                    s.close();command('end','bench');time.sleep(.05)
            command('shutdown');daemon.wait(timeout=5)
        finally:
            if daemon.poll() is None:daemon.terminate();daemon.wait(timeout=5)
            log.close()
    return {'platform':platform.platform(),'cpu':next((line.split(':',1)[1].strip() for line in Path('/proc/cpuinfo').read_text().splitlines() if line.startswith('model name')),platform.processor()),'transport':'local Unix socket, full JSON snapshots, 30 fps, reduced motion','samples_per_scenario':12,'results':results}

if __name__=='__main__':
    parser=argparse.ArgumentParser();parser.add_argument('--binary',default='target/release/weave');parser.add_argument('--output',default='target/verification/benchmark.json');args=parser.parse_args()
    output=Path(args.output);output.parent.mkdir(parents=True,exist_ok=True)
    result=run(str(Path(args.binary).resolve()));output.write_text(json.dumps(result,indent=2)+'\n')
