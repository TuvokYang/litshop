#!/usr/bin/env python3
"""Fixed OS-only synthetic acceptance, never runtime authorization.

No browser is started and no arbitrary program/path is admitted. A successful
probe is useful isolation evidence only, not proof that a real browser's
nested sandbox, resource policy, IPC, or complete descendant lifetime works.
"""
from __future__ import annotations
import json, os, pathlib, selectors, socket, stat, subprocess, sys, tempfile, time, uuid

def result(status,reason):
    print(json.dumps({"status":status,"reason":reason,"nativeIsolationAccepted":False,"interactiveRuntimeEnabled":False},sort_keys=True))
    return 2 # always held; no issued runtime capability
def read_event(selector,timeout):
    events=selector.select(timeout)
    if not events:return None
    return os.read(events[0][0].fd,4096)
def probe():
    if not sys.platform.startswith("linux"):return result("held","platform_not_supported")
    bwrap=pathlib.Path("/usr/bin/bwrap")
    try: mode=bwrap.stat().st_mode
    except OSError:return result("held","bubblewrap_missing")
    if not stat.S_ISREG(mode) or mode&0o022:return result("held","bubblewrap_not_fixed")
    source=pathlib.Path(__file__).with_name("linux_probe.c")
    with tempfile.TemporaryDirectory(prefix="litshop-artifact-isolation-") as temp:
        root=pathlib.Path(temp);program=root/"probe";canary=root/"host-canary";canary.write_bytes(b"SYNTHETIC ONLY")
        try:
            build=subprocess.run(["/usr/bin/cc","-static","-Os","-s",str(source),"-o",str(program)],
                 env={"PATH":"/usr/bin:/bin"},stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,timeout=20)
        except (OSError,subprocess.TimeoutExpired):return result("held","static_probe_compiler_unavailable")
        if build.returncode:return result("held","static_probe_build_failed")
        sandbox=[str(bwrap),"--unshare-all","--die-with-parent","--new-session","--clearenv","--cap-drop","ALL",
                 "--ro-bind",str(program),"/probe","--proc","/proc","--dev","/dev","--tmpfs","/tmp","--chdir","/tmp"]
        # This fixed startup-only child creates no authority. If it cannot
        # start, do not skip network unshare or loosen any sandbox setting.
        try:
            started=subprocess.run([*sandbox,"/probe","--startup"],env={"PATH":"/usr/bin:/bin"},
                       stdin=subprocess.DEVNULL,stdout=subprocess.PIPE,stderr=subprocess.PIPE,
                       close_fds=True,timeout=3)
        except (OSError,subprocess.TimeoutExpired):return result("held","sandbox_startup_unavailable")
        if started.returncode!=0 or started.stdout!=b"STARTED\n":
            if b"NETLINK_ROUTE" in started.stderr and b"Operation not permitted" in started.stderr:
                return result("held","bubblewrap_loopback_netlink_denied")
            return result("held","sandbox_startup_failed")
        names=["net","mnt","pid","ipc","user"]
        prior=[os.readlink("/proc/self/ns/"+n) for n in names]
        try:port=socket.socket(socket.AF_INET,socket.SOCK_STREAM)
        except OSError:return result("held","host_tcp_canary_unavailable")
        try:abstract=socket.socket(socket.AF_UNIX,socket.SOCK_STREAM)
        except OSError:port.close();return result("held","host_abstract_canary_unavailable")
        abs_name="litshop-artifact-"+uuid.uuid4().hex
        try:
            try:port.bind(("127.0.0.1",0));port.listen(1);port.setblocking(False)
            except OSError:return result("held","host_tcp_canary_unavailable")
            try:abstract.bind("\0"+abs_name);abstract.listen(1);abstract.setblocking(False)
            except OSError:return result("held","host_abstract_canary_unavailable")
            cli=[*sandbox,"/probe",str(canary),str(port.getsockname()[1]),abs_name,*prior]
            child=subprocess.Popen(cli,env={"PATH":"/usr/bin:/bin","LITSHOP_PROBE_SECRET":"SYNTHETIC","HOME":str(root),"HTTP_PROXY":"SYNTHETIC"},
                        stdin=subprocess.DEVNULL,stdout=subprocess.PIPE,stderr=subprocess.PIPE,close_fds=True,start_new_session=True)
            sel=selectors.DefaultSelector();sel.register(child.stdout,selectors.EVENT_READ)
            evidence=b"";deadline=time.monotonic()+3
            try:
                while time.monotonic()<deadline and (b"READY\n" not in evidence or b"D\n" not in evidence):
                    data=read_event(sel,.15)
                    if data is None:
                        if child.poll() is not None:break
                        continue
                    if data==b"":break
                    evidence+=data
                    if len(evidence)>8192:return result("held","unexpected_probe_output")
                if b"READY\n" not in evidence or b"D\n" not in evidence:
                    try:child.wait(timeout=.2)
                    except subprocess.TimeoutExpired:return result("held","sandbox_probe_timed_out")
                    err=child.stderr.read(4096)
                    if b"NETLINK_ROUTE" in err and b"Operation not permitted" in err:return result("held","bubblewrap_loopback_netlink_denied")
                    return result("held","kernel_probe_start_or_negative_check_failed")
                for listener in (port,abstract):
                    try: conn,_=listener.accept();conn.close();return result("held","host_socket_access_detected")
                    except BlockingIOError:pass
                if canary.read_bytes()!=b"SYNTHETIC ONLY":return result("held","host_canary_changed")
                child.terminate()
                try: child.wait(timeout=1)
                except subprocess.TimeoutExpired:return result("held","owner_teardown_timeout")
                before=time.monotonic();closed=False
                while time.monotonic()-before<.5:
                    data=read_event(sel,.1)
                    if data==b"":closed=True;break
                if not closed:return result("held","descendant_pipe_not_closed")
                # EOF before the descendant's bounded natural lifetime is
                # a minimal observation, not complete process tree proof.
                return result("synthetic_containment_observed","renderer_process_not_tested")
            finally:
                sel.close()
                if child.poll() is None:
                    try:child.kill();child.wait(timeout=1)
                    except (ProcessLookupError,subprocess.TimeoutExpired):pass
                child.stdout.close();child.stderr.close()
        finally:port.close();abstract.close()
if __name__=="__main__":
    try:code=probe()
    except (OSError,ValueError):code=result("held","native_probe_prerequisite_unavailable")
    sys.exit(code)
