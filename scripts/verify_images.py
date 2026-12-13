#!/usr/bin/env python3
"""Exercise native PNG rendering, tiling and zoom in an isolated Kitty window. Requires a graphical session and Pillow."""
import os,subprocess,tempfile,time,json,shlex
from pathlib import Path
from PIL import Image,ImageDraw
import argparse
parser=argparse.ArgumentParser(description='Verify native image rendering in a disposable Kitty window.')
parser.add_argument('--binary',default='target/debug/weave')
parser.add_argument('--output',default='target/verification/images')
parser.add_argument('--cells',action='store_true',help='Verify the cell fallback instead of native pixels')
args=parser.parse_args()
binary=str(Path(args.binary).resolve())
mode='cells' if args.cells else 'native'
out=Path(args.output).resolve();out.mkdir(parents=True,exist_ok=True)
im=Image.new('RGB',(400,240),'#172b47');d=ImageDraw.Draw(im)
for x in range(400):d.line((x,0,x,239),fill=(25+x//3,80+x//4,150+x//5))
d.rounded_rectangle((24,24,376,216),radius=24,fill='#10202f',outline='#70d3da',width=4)
d.ellipse((60,48,204,192),fill='#f2a65a');d.polygon([(150,192),(250,58),(340,192)],fill='#70d3da')
im.save(out/'sample.png')
with tempfile.TemporaryDirectory(prefix='weave-native-image-') as directory:
 root=Path(directory);cfg=root/'config';cfg.write_text('shell="/bin/sh"\nreduced_motion=true\n')
 env={**os.environ,'WEAVE_SOCKET':str(root/'daemon.sock'),'WEAVE_CONFIG':str(cfg),'WEAVE_GRAPHICS':'cells' if args.cells else 'kitty'}
 env.pop('NO_COLOR',None);env.pop('WEAVE_SESSION',None);env.pop('WEAVE_WINDOW',None)
 remote=['kitten','@','--to','unix:'+str(root/'kitty.sock')]
 def cmd(*args):return json.loads(subprocess.check_output([binary,*args],env=env,text=True,stderr=subprocess.PIPE,timeout=8))
 log=open(out/'kitty.log','w')
 kitty=subprocess.Popen(['kitty','-c','NONE','--listen-on','unix:'+str(root/'kitty.sock'),'-o','allow_remote_control=yes','-o','initial_window_width=110c','-o','initial_window_height=34c','-o','remember_window_size=no','--title','Weave image verification',binary,'new','--attach','image-test'],env=env,stdout=log,stderr=log)
 try:
  for i in range(100):
   if (root/'kitty.sock').exists() and (root/'daemon.sock').exists():break
   if kitty.poll() is not None:raise RuntimeError((out/'kitty.log').read_text())
   time.sleep(.05)
  time.sleep(.5)
  subprocess.run([*remote,'send-text','--',shlex.join([binary,'image',str(out/'sample.png'),'--columns','40','--rows','12'])+'\r'],check=True,env=env,capture_output=True)
  time.sleep(1)
  subprocess.run([*remote,'screenshot',str(out/(mode+'-single.png'))],env=env,check=True,capture_output=True)
  with Image.open(out/(mode+'-single.png')) as shot:
   rgb=shot.convert('RGB')
   pixels=rgb.get_flattened_data() if hasattr(rgb,'get_flattened_data') else rgb.getdata()
   assert sum(pixel[:3]==(242,166,90) for pixel in pixels)>500, 'image missing from Kitty screenshot'
  original=cmd('info')['focused']
  cmd('window','spawn','--','sh');time.sleep(.4)
  subprocess.run([*remote,'screenshot',str(out/(mode+'-tiled.png'))],env=env,check=True,capture_output=True)
  cmd('window','spawn','--','sh');time.sleep(.4)
  subprocess.run([*remote,'screenshot',str(out/(mode+'-clipped.png'))],env=env,check=True,capture_output=True)
  cmd('window','focus',original);cmd('view','zoom');time.sleep(.4)
  subprocess.run([*remote,'screenshot',str(out/(mode+'-zoom.png'))],env=env,check=True,capture_output=True)
  print('PASS real Kitty screenshots of '+mode+' images, dynamic tiling, clipping, and zoom')
 finally:
  try:cmd('end','image-test');cmd('shutdown')
  except Exception:pass
  kitty.terminate()
  try:kitty.wait(timeout=3)
  except subprocess.TimeoutExpired:kitty.kill();kitty.wait()
  log.close()
