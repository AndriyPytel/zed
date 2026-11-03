
import asyncio, json, sys, os, time
CAPS = json.loads(sys.argv[1])
OUT = sys.argv[2]
async def main():
    p = await asyncio.create_subprocess_exec(os.path.expanduser('~/.local/bin/prime-agent'),'--mode','acp',stdin=asyncio.subprocess.PIPE,stdout=asyncio.subprocess.PIPE,stderr=asyncio.subprocess.DEVNULL, limit=1<<26)
    log=[]
    nid=[0]
    pend={}
    def send(m):
        log.append(('>',m)); p.stdin.write((json.dumps(m)+'\n').encode())
    def req(method, params):
        nid[0]+=1; i=nid[0]; f=asyncio.get_event_loop().create_future(); pend[i]=f
        send({'jsonrpc':'2.0','id':i,'method':method,'params':params}); return f
    async def reader():
        while True:
            l=await p.stdout.readline()
            if not l: break
            try: m=json.loads(l)
            except Exception: continue
            log.append(('<',m))
            if 'id' in m and 'method' not in m and m['id'] in pend:
                pend[m['id']].set_result(m)
            elif 'method' in m and 'id' in m:
                if m['method']=='session/request_permission':
                    opts=m['params'].get('options',[])
                    send({'jsonrpc':'2.0','id':m['id'],'result':{'outcome':{'outcome':'selected','optionId':opts[0]['optionId']}}})
                else:
                    send({'jsonrpc':'2.0','id':m['id'],'error':{'code':-32601,'message':'unsupported'}})
    rt=asyncio.create_task(reader())
    r=await req('initialize',{'protocolVersion':1,'clientCapabilities':CAPS,'clientInfo':json.loads(os.environ.get('CI','{"name":"probe","version":"0"}')),**json.loads(os.environ.get('EXTRA','{}'))})
    sr=await req('session/new',{'cwd':os.getcwd(),'mcpServers':[],'_meta':json.loads(os.environ.get('EXTRA','{}')).get('_meta')})
    sid=sr['result']['sessionId']
    print(json.dumps(r['result'].get('_meta')), json.dumps({k:v for k,v in sr['result'].items() if k!='configOptions'})[:600])
    prompt=sys.argv[3]
    pr=req('session/prompt',{'sessionId':sid,'prompt':[{'type':'text','text':prompt}]})
    try: await asyncio.wait_for(pr, 240)
    except Exception as e: print('timeout',e)
    await asyncio.sleep(int(os.environ.get('WAIT','3')))
    lr=await req('session/list',{})
    await asyncio.sleep(1)
    p.kill()
    json.dump([{'dir':d,'msg':m} for d,m in log],open(OUT,'w'),indent=1)
asyncio.run(main())
