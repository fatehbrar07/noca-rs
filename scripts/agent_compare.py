"""Compare read-only commands against the pinned agent in an isolated directory."""
import contextlib, io, json, os, sqlite3, subprocess, sys, tempfile
from pathlib import Path
from noca_agent.cli import main
from noca_agent.store import Store

binary = Path(sys.argv[1]).resolve(strict=True)
def compare(*args):
    argv = ["--state-dir", str(state), *args]
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = main(argv)
    actual = subprocess.run([binary,*argv],capture_output=True,text=True,timeout=10)
    assert (code,json.loads(out.getvalue()),err.getvalue()) == (actual.returncode,json.loads(actual.stdout),actual.stderr), (argv,out.getvalue(),err.getvalue(),actual)
    print("matched", *args)

with tempfile.TemporaryDirectory() as tmp:
    os.chdir(tmp)
    os.environ.clear()
    os.environ["HOME"] = tmp
    state=Path(tmp)/"state"
    compare("list")
    compare("events","--task-id","absent")
    store=Store(state,create=True)
    store.create_task("first","check café","parallel")
    store.create_task("second","read only","sequential")
    with sqlite3.connect(store.path) as db:
        db.execute("INSERT INTO events(task_id,kind,payload) VALUES(?,?,?)",("first","progress",'{"checkpoint":{"step":1}}'))
        db.execute("INSERT INTO requests(task_id,id,kind,payload) VALUES(?,?,?,?)",("first","req","question",'{"message":"continue?"}'))
    from noca_agent.store import ExecutionResult, RunUsage, encode_result
    step=ExecutionResult("s1","computer","completed",None,None,[],RunUsage(),0,[],archives=["missing.log"])
    with sqlite3.connect(store.path) as db:
        db.execute("INSERT INTO steps VALUES (?,?,?,?)", ("second","s1",1,encode_result(step)))
        db.execute("INSERT INTO steps VALUES (?,?,?,?)", ("second","s1",2,encode_result(step,history_dir=state/"history")))
    compare("status","--task-id","second")
    compare("result","--task-id","second")
    compare("list")
    for cmd in ("status","result","events"):
        compare(cmd,"--task-id","first")
        compare(cmd,"--task-id","absent")
    compare("events","--task-id","first","--after","1","--limit","1")
    with sqlite3.connect(store.path) as db:
        db.execute("PRAGMA user_version=2")
    compare("list")
