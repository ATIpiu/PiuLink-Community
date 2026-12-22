import os,subprocess as sp,re,time,secrets,json,sys
from pathlib import Path
from contextlib import ExitStack
live='--live' in sys.argv
root=Path(__file__).parent/'target'/('release' if live else 'debug')
env=os.environ.copy()
if not live: env.update(ASSIST_LOCAL='1',ASSIST_KEY=secrets.token_hex(32))
def start(name,*args,**changes):
 p=sp.Popen([root/(name+'.exe'),*args],stdin=sp.PIPE,stdout=sp.PIPE,stderr=sp.PIPE,encoding='utf8',env={**env,**changes},creationflags=sp.CREATE_NO_WINDOW)
 stack.callback(p.kill)
 return p
def join(code,**changes):return start('assist-cli',code,**changes)
with ExitStack() as stack:
 if not live:
  relay=start('relay')
  time.sleep(.6)
  assert relay.poll() is None
 for mode in ('accept','deny','close'):
  user=start('PiuLink-Assist',ASSIST_KEY='')
  user.stdout.readline();user.stdout.readline()
  line=user.stdout.readline()
  m=re.search(r'[0-9]{8}',line)
  assert m,line+user.stdout.readline()
  code=m[0]
  if mode=='accept':
   assert 'unauthorized' in join(code,ASSIST_KEY='bad').communicate(timeout=15)[1]
  cli=join(code)
  for i in range(12):
   line=user.stdout.readline()
   assert line,line
   if 'YES' in line: break
  assert 'YES' in line and cli.poll() is None
  if mode=='close':user.kill()
  else:
   result=user.communicate(('YES' if mode=='accept' else 'NO')+'\n\n',timeout=15)
   if mode=='accept':assert '报告已转发' in result[0],result
  out,err=cli.communicate(timeout=15)
  if mode=='accept':
   data=json.loads(out)
   assert data['windows_build'] and len(data)==5
   print(data)
  else:assert not out and cli.returncode and (mode=='close' or 'denied' in err), (out,err)
  assert 'invalid' in join(code).communicate(timeout=15)[1]
  print(mode,'+ replay PASS',flush=True)

