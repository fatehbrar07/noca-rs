"""Verify native reads against the pinned reference in isolated homes."""
import os
import fcntl
from pathlib import Path
import subprocess
import sys
import tempfile

reference, directory = map(lambda p: Path(p).resolve(strict=True), sys.argv[1:])
bins = [directory / name for name in ('noca', 'noca-rs')]

def invoke(exe, *args, **env):
    p = subprocess.run([exe, *args], cwd=home, env={'HOME':str(home),'PATH':'/usr/bin:/bin',**env},
                       capture_output=True, timeout=10)
    assert b'PRIVATE_CANARY' not in p.stdout + p.stderr
    return p.returncode, p.stdout, p.stderr

def compare(*args):
    expected = invoke(reference, *args)
    for binary in bins:
        actual = invoke(binary, *args)
        assert actual == expected, (args, actual, expected)
    print('matched', *args)

with tempfile.TemporaryDirectory() as tmp:
    home = Path(tmp)
    root = home / '.noca'
    root.mkdir(mode=0o700)
    compare('vm','list')
    compare('vm','list','-o','json')
    registry = root / 'vms.yaml'
    registry.write_text('''vms:
  - {id: z, kind: local, display_name: desktop, username: user, password: PRIVATE_CANARY}
  - {id: a, kind: multipass, display_name: dev, port: 22, status: ready, address: localhost, noca_services_version: v1}
  - {id: b, kind: multipass, display_name: abc, service_auth_token: PRIVATE_CANARY}
''')
    registry.chmod(0o600)
    (root/'sandboxes.yaml').write_text('sandboxes: [{id: linked, linked_vm: a}]')
    compare('vm','list')
    compare('vm','list','--output=json')
    compare('-o','json','vm','list')
    compare('vm','--output=json','list')
    with (root/'vms.yaml.lock').open('r+') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        for binary in bins:
            assert invoke(binary,'vm','list')[0] != 0
    registry.chmod(0o644)
    for binary in bins:
        assert invoke(binary,'vm','list')[0] != 0
    registry.unlink()
    registry.symlink_to(root / 'sandboxes.yaml')
    for binary in bins:
        assert invoke(binary,'vm','list')[0] != 0
    compare('router','route','list')
    router=root/'router.yaml'
    router.write_text('routes: {fast: {provider: test, model: m}}\nproviders: {test: {api_key: PRIVATE_CANARY}}')
    compare('router','route','list')
    compare('router','route','list','-o','json')
    router.write_text('listen: "0.0.0.0:8090"')
    compare('router','route','list')
    router.write_text('public_url: "https://example.invalid"')
    compare('router','route','list')
    compare('transfer','list','demo')
    compare('transfer','status','demo')
    compare('transfer','status','demo','--transfer-id','missing')
    compare('transfer','list','demo','--task-id','test')
    for key in ['','api_key_env: NOCA_MISSING','api_key_env: HOME']:
        router.write_text('providers:\n  backend:\n    type: local\n    '+key+'\n')
        compare('router','provider','list')
        compare('router','provider','list','-o','json')
    ident='b'*64
    store=root/'mcp'/'relay-control'/'transfers'/ident
    store.mkdir(parents=True)
    (store/'record.json').write_text('{"transfer_id":"'+ident+'","target":"demo","task":"task1","entries":[],"state":"completed","updated":99}')
    compare('transfer','list','demo')
    compare('transfer','status','demo','--transfer-id',ident)
    assert invoke(reference,'transfer','status','demo','--transfer-id',ident)[0]==0
    isolated=home/'separate'
    isolated.mkdir(mode=0o700)
    isolated.joinpath('router.yaml').write_text('routes: {alternate: {model: alternate}}')
    for binary in bins:
        result=invoke(binary,'router','route','list',NOCA_CREDENTIAL_ROOT=str(isolated))
        assert result[0]==0 and b'alternate' in result[1]
    router.write_text('providers: {p: {api_key_ref: PRIVATE_CANARY}}')
    for binary in bins:
        assert invoke(binary,'router','provider','list')[0]!=0
    compare('mcp','list')
    compare('mcp','list','extra')
    compare('mcp','list','--registry')
    compare('mcp','list','--bad')
    servers=root/'mcp'/'servers.yaml'
    servers.write_text('''servers:
  zeta: {command: /bin/false, summary: local, env_vars: {KEY: PRIVATE_CANARY}}
  alpha: {url: https://example.invalid/mcp, summary: remote, authorization: PRIVATE_CANARY}
''')
    servers.chmod(0o600)
    compare('mcp','list')
    compare('-o','json','mcp','list')
    compare('mcp','list','--registry',str(servers))
    compare('mcp','--registry='+str(servers),'list')
    compare('mcp','list','--registry','missing.yaml')
    assert invoke(bins[0],'mcp','list')[1]==b'alpha\thttp\tremote\nzeta\tstdio\tlocal\n'
    servers.write_text('servers: [PRIVATE_CANARY')
    for binary in bins:
        assert invoke(binary,'mcp','list')[0]!=0
