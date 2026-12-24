"""Check all read-only commands in a disposable installation."""
import hashlib,json,os,re,shutil,stat,subprocess,sys,tempfile,time
from pathlib import Path
ROOT=Path(__file__).resolve().parents[1]
LAB=ROOT/'.scratch'
CORE={'rs':Path(os.environ['TEST_CORE'])}
VECTOR={'rs':Path(os.environ['TEST_VECTOR'])}
def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()
def snapshot(home):
    result={}
    assert home.is_relative_to(LAB)
    for here,dirs,files in os.walk(home,followlinks=False):
        for name in sorted(files+dirs):
            p=Path(here)/name
            s=p.lstat()
            if stat.S_ISDIR(s.st_mode):continue
            if stat.S_ISLNK(s.st_mode):h=hashlib.sha256(os.fsencode(os.readlink(p))).hexdigest()
            elif stat.S_ISREG(s.st_mode):h=sha(p)
            else:h='socket' if stat.S_ISSOCK(s.st_mode) else 'special'
            result[str(p.relative_to(home))]=[s.st_size,s.st_mtime_ns,h,stat.S_IMODE(s.st_mode)]
    return result
# A Unix socket path must fit in about 104 bytes, and the resident binds a
# staging socket below its own. The checkout can already be that deep (ATM
# clones), so sockets live in a short private directory, as in socket_dir.rs.
def sockets(home):
    return Path('/tmp')/f'roca-{home.name}'
def environment(home,side):
    tmp=home/'tmp'
    tmp.mkdir(exist_ok=True)
    sock=sockets(home)
    sock.mkdir(exist_ok=True,mode=0o700)
    v=home/'.local/bin'
    return dict(HOME=str(home),PATH=f'{v}:/usr/bin:/bin:/usr/sbin:/sbin',TMPDIR=str(tmp),
        ROCA_MODELS_ORDER='none',ROCA_RESIDENT_SOCKET=str(sock/'r'),ROCA_VECTOR_RESIDENT_SOCKET=str(sock/'v'),
        ROCA_VECTOR_RESIDENT_BINARY=str(VECTOR[side]),ROCA_VECTOR_ROCA_BINARY=str(CORE[side]),
        ROCA_VECTOR_OFFLINE='1',NO_COLOR='1',ROCA_READ_ONLY='1')
def init(home,side):
    assert home.resolve().is_relative_to(LAB)
    seed=CORE[side]
    e=environment(home,side)
    e.pop('ROCA_READ_ONLY')
    db=home/'.roca/roca.db'
    def go(*args):
        p=subprocess.run([seed,*args],env=e,cwd=home,capture_output=True,timeout=90)
        assert p.returncode==0,p.stderr[:350]
    go('init','--db-path',db,'--json')
    for layer in ['handoff','pill']:
        go('store','--project','demo','--layer',layer,'--content','fictional telescope at the harbour',
            '--metadata','{"pill_slug":"stars"}','--origin','agent','--agent','codex','--model','gpt-6-astra')
    (db.parent/'config.toml').write_text('[features]\nplugins=true\nroca_ops=true\ncron=true\nvector=true\nvector_consent=true\n')
    (db.parent/'models').mkdir(exist_ok=True)
    pos=home/'.local/bin'
    pos.mkdir(parents=True,exist_ok=True)
    (pos/'roca-vector').symlink_to(VECTOR[side])
    (pos/'roca').symlink_to(CORE[side])
    e=environment(home,side)
    # Exercise the flag on its own, without ROCA_READ_ONLY hiding a missing
    # propagation to a subprocess.
    if side=='rs':
        e.pop('ROCA_READ_ONLY')
    return e
def packet(i,q,k=20):
    return dict(jsonrpc='2.0',id=i,method='tools/call',params=dict(name='roca_vector_query',arguments=dict(query=q,k=k)))
HELLO=[dict(jsonrpc='2.0',id=1,method='initialize',params=dict(protocolVersion='2025-06-18',capabilities={},clientInfo=dict(name='comparison',version='1'))),dict(jsonrpc='2.0',method='notifications/initialized',params={})]
def frame(doc):return json.dumps(doc).encode()+b'\n'
def commands():
    for cmd in ['', 'version','help','doctor','doctor --report','health','schema status','migrate --status',
                'handoff latest --project demo','handoff latest --all-projects','pill --project demo','pill show stars --project demo',
                'plugins','remote list','mcp status','hooks run session --runtime codex --pills --handoff','cron list',
                'dedup sessions','_database-scope','_capabilities','vector status','vector query telescope 20','query telescope']:
        yield cmd or 'menu',cmd.split(),b''
    yield 'exec',['exec','SELECT count(*) AS n FROM plugin_roca_ops.memories'],b''
    yield '_vector-reader',['_vector-reader'],b'{"scope":true,"databases":"ops"}\n'
    yield 'mcp serve/vector',['mcp','serve'],b''.join(map(frame,[*HELLO,packet(2,'telescope')]))
def run(side,home):
    e=init(home,side)
    old=snapshot(home)
    data=dict(initial=old,steps=[])
    for label,args,stdin in commands():
        before=snapshot(home)
        p=subprocess.run([CORE[side],'--read-only',*args],input=stdin,capture_output=True,cwd=home,env=e,timeout=180)
        if stdin and args[0]=='mcp':time.sleep(1)
        after=snapshot(home)
        changes={k:[before.get(k),after.get(k)] for k in sorted(before.keys()|after.keys()) if before.get(k)!=after.get(k)}
        row=dict(command=label,code=p.returncode,changes=changes)
        if side=='rs' and label.startswith('vector '):
            assert b'vector search is off or not installed' in p.stderr
        if args[0:1]==['mcp'] and stdin:
            row['rpc']=json.loads(p.stdout.splitlines()[-1]) if p.stdout else {}
        data['steps'].append(row)
        print(side,label,p.returncode,list(changes),p.stderr[:180] if p.returncode else '',flush=True)
        if stdin and args[0]=='mcp':print('MCP',str(row['rpc'])[:320],flush=True)
        old=after
    return data

def allowed(name):
    return bool(re.fullmatch(r'(?:[.]roca/logs/(?:engine|executions)-[0-9]{4}-[0-9]{2}-[0-9]{2}[.]jsonl|[.]roca/logs/vector-resident[.]log|logs/resident[.]log|s/[rv](?:[.]lock)?)',name))
def check(data):
    assert len(data['steps'])==26
    for step in data['steps']:
        label=step['command']
        assert step['code']==int(label.startswith('vector ')),(label,step['code'])
        if label=='mcp serve/vector':
            reply=step['rpc']
            assert reply['id']==2 and reply.get('result',{}).get('content')
            if any(k.endswith('.vector.db') for k in data['initial']):
                doc=json.loads(reply['result']['content'][0]['text'])
                assert doc['vector_executed'] and doc['results']
        forbidden=[k for k in step['changes'] if not allowed(k)]
        assert not forbidden,(label,forbidden)
    print('26 commands, no changes outside process controls and usage logs')
if __name__=='__main__':
    # Dropping the private socket also retires the test resident.
    with tempfile.TemporaryDirectory(prefix='rs',dir=LAB) as folder:
        try:
            check(run('rs',Path(folder)))
        finally:
            shutil.rmtree(sockets(Path(folder)),ignore_errors=True)
