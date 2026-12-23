"""Differential CLI checks with disposable homes and no implicit Go fallback."""
import json, os, pathlib, subprocess, sys, tempfile
Path = pathlib.Path
reference = Path(sys.argv[1]).resolve(strict=True)
directory = Path(sys.argv[2]).resolve(strict=True)
cases = [[],['--help'],['version'],['version','-o','json'],['version','extra'],['version','--bad'],['--version'],['actions'],['actions','-v'],['--config','missing','version']]
for line in (Path(__file__).resolve().parents[1]/'crates/cli/assets/help.rs').read_text().splitlines():
    if line.startswith('    ('):
        topic = json.JSONDecoder().raw_decode(line[5:])[0].split()
        cases.extend([['help',*topic],[*topic,'--help']])
for target in ['codex','claude','agents','all']:
    for op in ['install','uninstall']:
        cases.append(['agent-skill',op,'--agent',target,'--dry-run'])
def run(binary, args, home):
    cmd = [binary,*args]
    if os.environ.get('RUNNER') and binary != reference:
        cmd.insert(0,os.environ['RUNNER'])
    p = subprocess.run(cmd,env={'HOME':str(home),'PATH':'/usr/bin:/bin','LC_ALL':'C'},cwd=home,capture_output=True,timeout=10)
    return (p.returncode,p.stdout,p.stderr)
def snapshot(home):
    return {str(p.relative_to(home)):(p.stat().st_mode & 0o777,p.read_bytes()) for p in home.rglob('*') if p.is_file()}
errors=0
with tempfile.TemporaryDirectory() as tmp:
    home=Path(tmp)
    for args in cases:
        expected=run(reference,args,home)
        for name in ['noca','noca-rs']:
            actual=run(directory/name,args,home)
            if expected!=actual:
                errors+=1
                if errors<=10: print(name,args,expected[0],actual[0])
    for name in ['noca','noca-rs']:
        states=[]
        for binary in [reference,directory/name]:
            with tempfile.TemporaryDirectory() as root:
                root=Path(root)
                steps=[]
                for op in ['install','install','uninstall']:
                    status,out,err=run(binary,['agent-skill',op],root)
                    assert status==0,(op,err)
                    steps.append((out.replace(os.fsencode(root),b'HOME'),err,snapshot(root)))
                states.append(steps)
        if states[0]!=states[1]:
            print(name,'skill filesystem or output mismatch')
            errors+=1
print(len(cases),'cases per binary plus install/reinstall/uninstall, mismatches',errors)
sys.exit(bool(errors))
