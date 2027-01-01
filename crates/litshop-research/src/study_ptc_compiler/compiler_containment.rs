//! Test-only fixed Python compiler worker fence. This is not a general
//! sandbox, Agent process permission, or proof of filesystem isolation.
use anyhow::{bail,ensure,Result};
use std::{io::{self,Read,Write},os::{fd::AsRawFd,unix::process::CommandExt},process::{Child,Command,ExitStatus},time::{Duration,Instant}};

#[derive(Debug,Eq,PartialEq)]
pub(super) enum FileIsolationObservation{LandlockAbiOnly(u32),Unavailable}
/// Query-only kernel observation. An ABI result is NOT an installed
/// ruleset, verified filesystem allowlist, or authorization to launch.
pub(super) fn file_isolation_observation()->FileIsolationObservation{
    // LANDLOCK_CREATE_RULESET_VERSION, no ruleset or process state changed.
    let abi=unsafe{libc::syscall(libc::SYS_landlock_create_ruleset,std::ptr::null::<libc::c_void>(),0usize,1u32)};
    if abi>0&&abi<=u32::MAX as libc::c_long{FileIsolationObservation::LandlockAbiOnly(abi as u32)}else{FileIsolationObservation::Unavailable}
}

fn python_filter()->Vec<libc::sock_filter>{
    #[cfg(target_arch="x86_64")]const ARCH:u32=0xc000003e;
    #[cfg(target_arch="aarch64")]const ARCH:u32=0xc00000b7;
    const LD:u16=0x20;const JEQ:u16=0x15;const JSET:u16=0x45;const RET:u16=0x06;
    const KILL:u32=0x80000000;const ALLOW:u32=0x7fff0000;const DENY:u32=0x00050000|libc::EPERM as u32;
    let ins=|code,jt,jf,k|libc::sock_filter{code,jt,jf,k};
    let mut filter=vec![ins(LD,0,0,4),ins(JEQ,1,0,ARCH),ins(RET,0,0,KILL),
        ins(LD,0,0,0),ins(JSET,0,1,0x40000000),ins(RET,0,0,KILL)];
    // The fixed Python syntax driver is single-threaded. Deny every
    // process/thread creation entry (not a Node policy), socket and
    // io_uring entry. No inheritable socket or other ambient FD survives
    // exec. The initial held ELF exec is still allowed.
    let mut denied=vec![
        libc::SYS_socket,libc::SYS_socketpair,libc::SYS_connect,libc::SYS_accept,libc::SYS_accept4,
        libc::SYS_bind,libc::SYS_listen,libc::SYS_shutdown,libc::SYS_sendto,libc::SYS_sendmsg,
        libc::SYS_sendmmsg,libc::SYS_recvfrom,libc::SYS_recvmsg,libc::SYS_recvmmsg,
        libc::SYS_io_uring_setup,libc::SYS_io_uring_enter,libc::SYS_io_uring_register,
        libc::SYS_clone,libc::SYS_clone3,libc::SYS_unshare,libc::SYS_setns,
        libc::SYS_ptrace,libc::SYS_process_vm_readv,libc::SYS_process_vm_writev,libc::SYS_pidfd_getfd,
    ];
    #[cfg(target_arch="x86_64")]denied.extend([libc::SYS_fork,libc::SYS_vfork]);
    for syscall in denied{filter.push(ins(JEQ,0,1,syscall as u32));filter.push(ins(RET,0,0,DENY));}
    filter.push(ins(RET,0,0,ALLOW));filter
}

/// Apply the exact fixed-Python-only fence to an already constructed
/// private managed compiler command. No arbitrary executable selection or
/// method to start a child, no filesystem isolation claim. Every pre-exec
/// failure aborts the actual spawn (no unfiltered fallback).
pub(super) fn fence_fixed_python(command:&mut Command){
    let filter=python_filter();command.process_group(0);
    // SAFETY: the child uses only direct syscalls/prctl and errno. The
    // immutable BPF vector is fully allocated before fork; the kernel
    // copies it on installation. close_range(CLOEXEC) retains the held
    // executable/scratch fds until exec and closes them on exec.
    unsafe{command.pre_exec(move||{
        if libc::syscall(libc::SYS_close_range,3u32,u32::MAX,4u32)!=0{
            return Err(io::Error::last_os_error());
        }
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS,1,0,0,0)!=0{return Err(io::Error::last_os_error());}
        let program=libc::sock_fprog{len:filter.len() as u16,filter:filter.as_ptr() as *mut _};
        if libc::prctl(libc::PR_SET_SECCOMP,libc::SECCOMP_MODE_FILTER,&program as *const libc::sock_fprog)!=0{
            return Err(io::Error::last_os_error());
        }
        Ok(())
    });}
}

/// One real child with an actual observed terminal/reap state. Never kill
/// an already-reaped PID/group; drop shuts down an unreaped owned child.
struct OwnedChild{child:Child,reaped:bool}
impl OwnedChild{
    fn poll_exit(&mut self)->Result<Option<ExitStatus>>{
        let status=self.child.try_wait()?;
        if status.is_some(){self.reaped=true;}Ok(status)
    }
    fn terminate(&mut self)->Result<()>{
        if self.reaped{return Ok(());}
        // Only terminate the exact current owned process group, then reap
        // the actual child. The fence denies descendants; this is also a
        // bounded cleanup defense, not a general sandbox tree proof.
        match self.child.try_wait(){
            Ok(Some(_))=>{self.reaped=true;return Ok(());}
            Ok(None)=>{},
            // If wait ownership itself is lost, do not signal an
            // unverified PID. The result is not a confirmed termination.
            Err(_)=>bail!("compiler child reap unconfirmed"),
        }
        unsafe{libc::kill(-(self.child.id() as i32),libc::SIGKILL);}
        let _=self.child.kill();
        self.child.wait().map_err(|_|anyhow::anyhow!("compiler child reap unconfirmed"))?;
        self.reaped=true;Ok(())
    }
    fn stop(&mut self,reason:StopReason,observed_bytes:usize)->Result<ChildOutcome>{
        self.terminate()?;Ok(ChildOutcome::Stopped{reason,observed_bytes})
    }
}
impl Drop for OwnedChild{fn drop(&mut self){let _=self.terminate();}}
fn nonblocking(fd:libc::c_int)->Result<()>{
    let flags=unsafe{libc::fcntl(fd,libc::F_GETFL)};
    ensure!(flags>=0&&unsafe{libc::fcntl(fd,libc::F_SETFL,flags|libc::O_NONBLOCK)}==0,"compiler pipe unavailable");
    Ok(())
}
fn transient(err:&io::Error)->bool{matches!(err.kind(),io::ErrorKind::WouldBlock|io::ErrorKind::Interrupted)}

#[derive(Debug,Clone,Copy,Eq,PartialEq)]
pub(super) enum StopReason{Cancelled,Deadline,OutputLimit,Pipe,Process}
#[derive(Debug)]
pub(super) enum ChildOutcome{Completed(Vec<u8>),Stopped{reason:StopReason,observed_bytes:usize}}
/// Actual nonblocking driver I/O, bounded deadline and cleanup. Never
/// interpret source as Python code; callers supply only fixed driver stdin.
/// No reader/writer threads that can remain blocked after child termination.
pub(super) fn read_bounded_python(child:Child,source:&[u8],deadline:Instant,current:&dyn Fn()->bool,limit:usize)->Result<ChildOutcome>{
    let mut owned=OwnedChild{child,reaped:false};
    ensure!(source.len()<=super::SOURCE_MAX&&limit>0&&limit<=super::OUTPUT_MAX,"invalid compiler pipe bound");
    let mut stdin=owned.child.stdin.take();
    let mut stdout=owned.child.stdout.take().ok_or_else(||anyhow::anyhow!("compiler output unavailable"))?;
    let Some(input)=stdin.as_ref()else{bail!("compiler input unavailable")};
    nonblocking(input.as_raw_fd())?;nonblocking(stdout.as_raw_fd())?;
    let mut offset=0usize;let mut out=Vec::new();let mut buffer=[0u8;4096];
    let mut eof=false;let mut terminal:Option<ExitStatus>=None;
    loop{
        let reason=if !current(){Some(StopReason::Cancelled)}else if Instant::now()>=deadline{Some(StopReason::Deadline)}else{None};
        if let Some(reason)=reason{return owned.stop(reason,out.len())}
        if offset==source.len(){stdin.take();}
        if let Some(input)=stdin.as_mut(){
            match input.write(&source[offset..]){
                Ok(0)=>{return owned.stop(StopReason::Pipe,out.len());}
                Ok(n)=>offset+=n,
                Err(e) if transient(&e)=>{},
                Err(_)=>{return owned.stop(StopReason::Pipe,out.len());}
            }
            if offset==source.len(){stdin.take();}
        }
        if !eof{
            // At most one bounded chunk each loop; cancellation/deadline is
            // rechecked even while a child continuously writes.
            match stdout.read(&mut buffer){
                Ok(0)=>eof=true,
                Ok(n)=>{
                    if out.len().saturating_add(n)>limit{return owned.stop(StopReason::OutputLimit,out.len());}
                    out.extend_from_slice(&buffer[..n]);
                },
                Err(e) if transient(&e)=>{},
                Err(_)=>{return owned.stop(StopReason::Pipe,out.len());}
            }
        }
        if terminal.is_none(){
            match owned.poll_exit(){
                Ok(status)=>terminal=status,
                Err(_)=>{return owned.stop(StopReason::Process,out.len());}
            }
        }
        if let Some(status)=terminal{
            if !status.success(){return Ok(ChildOutcome::Stopped{reason:StopReason::Process,observed_bytes:out.len()})}
            if eof{
                return Ok(if offset==source.len(){ChildOutcome::Completed(out)}else{ChildOutcome::Stopped{reason:StopReason::Pipe,observed_bytes:out.len()}})
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

// Controlled static Python probe bodies only, not arbitrary source or Agent
// instructions. They demonstrate an actual fence and cancellation, never
// contact an address, spawn an external program, or execute a PTC artifact.
#[derive(Clone,Copy)]
pub(super) enum PythonProbe{Fence,Wait,ExcessOutput}
impl PythonProbe{
    pub(super) fn script(self)->&'static str{
        match self{
            Self::Fence=>r#"import errno, os, socket, sys
for family in (socket.AF_INET, socket.AF_UNIX):
    try:
        s = socket.socket(family, socket.SOCK_STREAM)
        s.close()
        sys.exit(2)
    except OSError as e:
        if e.errno != errno.EPERM:
            sys.exit(3)
try:
    pid = os.fork()
    if pid == 0:
        os._exit(4)
    os.waitpid(pid, 0)
    sys.exit(5)
except OSError as e:
    if e.errno != errno.EPERM:
        sys.exit(6)
print('FIXED_PYTHON_FENCE_OK')
"#,
            Self::Wait=>"import time\nprint('FIXED_PYTHON_WAIT_READY',flush=True)\ntime.sleep(30)\n",
            Self::ExcessOutput=>"import sys\nsys.stdout.buffer.write(b'x'*65536)\nsys.stdout.flush()\n",
        }
    }
}
