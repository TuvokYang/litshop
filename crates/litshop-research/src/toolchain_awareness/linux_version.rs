//! Fixed, no-shell metadata query for a pinned trusted system ELF only.
//! Linux seccomp denies network syscalls (including io_uring bypass); no
//! inherited descriptors, cleared environment, timeout and output cap.
//! This is NOT a general-purpose sandbox or authority for Agent execution.
use super::{ToolchainKind,Version,validate_system};
use std::{fs::{File,OpenOptions},io::{Read,ErrorKind},os::{fd::AsRawFd,unix::{fs::{OpenOptionsExt,MetadataExt},process::CommandExt}},
    path::Path,process::{Child,Command,Stdio},time::{Duration,Instant}};

const TIMEOUT:Duration=Duration::from_millis(1500);
const OUTPUT_CAP:usize=4096;
fn semver(s:&str)->Option<String>{
    let raw=s.strip_prefix('v').unwrap_or(s).trim_end_matches([')',',',';']);
    if raw.len()>64||raw.is_empty(){return None}
    let mut parts=raw.split('.');
    let first=parts.next()?;let second=parts.next()?;
    if first.is_empty()||second.is_empty()||!first.bytes().all(|b|b.is_ascii_digit())||!second.bytes().all(|b|b.is_ascii_digit()){return None}
    if !raw.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'.'|b'+'|b'-'|b'_')){return None}
    Some(raw.to_owned())
}
fn parse(kind:ToolchainKind,bytes:&[u8])->Option<String>{
    let line=std::str::from_utf8(bytes).ok()?.lines().next()?.trim();
    match kind{
        ToolchainKind::Node=>line.starts_with('v').then(||semver(line)).flatten(),
        ToolchainKind::GnuCpp=>{
            if !line.to_ascii_lowercase().contains("g++"){return None}
            line.split_ascii_whitespace().rev().find_map(semver)
        }
        ToolchainKind::ClangCpp=>{
            if !line.to_ascii_lowercase().contains("clang version "){return None}
            line.split("version ").nth(1)?.split_ascii_whitespace().next().and_then(semver)
        }
        ToolchainKind::MsvcCpp=>None,
    }
}

#[cfg(any(target_arch="x86_64",target_arch="aarch64"))]
fn network_filter()->Vec<libc::sock_filter>{
    // Stable Linux seccomp_data layout: nr offset 0, arch offset 4. Reject
    // cross-ABI/x32 calls rather than accidentally allowing socketcall.
    #[cfg(target_arch="x86_64")]const ARCH:u32=0xc000003e;
    #[cfg(target_arch="aarch64")]const ARCH:u32=0xc00000b7;
    const LD:u16=0x20;const JEQ:u16=0x15;const JSET:u16=0x45;const RET:u16=0x06;
    const KILL:u32=0x80000000;const ALLOW:u32=0x7fff0000;const DENY:u32=0x00050000|libc::EPERM as u32;
    let ins=|code,jt,jf,k|libc::sock_filter{code,jt,jf,k};
    let mut f=vec![ins(LD,0,0,4),ins(JEQ,1,0,ARCH),ins(RET,0,0,KILL),
        ins(LD,0,0,0),ins(JSET,0,1,0x40000000),ins(RET,0,0,KILL)];
    for syscall in [libc::SYS_socket,libc::SYS_socketpair,libc::SYS_connect,libc::SYS_accept,
        libc::SYS_accept4,libc::SYS_bind,libc::SYS_listen,libc::SYS_sendto,libc::SYS_sendmsg,
        libc::SYS_sendmmsg,libc::SYS_recvfrom,libc::SYS_recvmsg,libc::SYS_recvmmsg,
        libc::SYS_io_uring_setup]{
        f.push(ins(JEQ,0,1,syscall as u32));f.push(ins(RET,0,0,DENY));
    }
    f.push(ins(RET,0,0,ALLOW));f
}

fn terminate(child:&mut Child){
    unsafe{libc::kill(-(child.id() as i32),libc::SIGKILL);}
    let _=child.kill();let _=child.wait();
}
fn unchanged(a:&std::fs::Metadata,b:&std::fs::Metadata)->bool{
    a.dev()==b.dev()&&a.ino()==b.ino()&&a.len()==b.len()&&a.mtime()==b.mtime()
        &&a.mtime_nsec()==b.mtime_nsec()&&a.ctime()==b.ctime()&&a.ctime_nsec()==b.ctime_nsec()
}
fn pinned(path:&Path)->Option<(File,std::fs::Metadata)>{
    if validate_system(path).as_deref()!=Some(path){return None}
    let before=std::fs::symlink_metadata(path).ok()?;
    let mut file=OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW|libc::O_CLOEXEC|libc::O_NONBLOCK).open(path).ok()?;
    if !unchanged(&before,&file.metadata().ok()?){return None}
    let mut magic=[0;4];file.read_exact(&mut magic).ok()?;
    // Never execute shell scripts, shim wrappers, .cmd files or arbitrary
    // non-native executables as part of environment observation.
    (magic==*b"\x7fELF").then_some((file,before))
}

#[cfg(any(target_arch="x86_64",target_arch="aarch64"))]
fn query(path:&Path,kind:ToolchainKind)->Option<String>{
    let (file,before)=pinned(path)?;
    // Executing via the held fd prevents the canonical path from being
    // substituted between verification and exec. All other inherited FDs
    // are marked close-on-exec in the child; the query uses only stdio.
    let mut command=Command::new(format!("/proc/self/fd/{}",file.as_raw_fd()));
    command.arg0(kind.label()).arg("--version").env_clear().env("LC_ALL","C")
        .current_dir("/").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).process_group(0);
    let filter=network_filter();
    unsafe{command.pre_exec(move||{
        // No inherited network descriptors. If the current kernel cannot
        // enforce this fence, fail closed without running the executable.
        if libc::syscall(libc::SYS_close_range,3u32,u32::MAX,4u32)!=0{
            return Err(std::io::Error::last_os_error())
        }
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS,1,0,0,0)!=0{return Err(std::io::Error::last_os_error())}
        let p=libc::sock_fprog{len:filter.len() as u16,filter:filter.as_ptr() as *mut _};
        if libc::prctl(libc::PR_SET_SECCOMP,libc::SECCOMP_MODE_FILTER,&p as *const libc::sock_fprog)!=0{
            return Err(std::io::Error::last_os_error())
        }
        Ok(())
    });}
    let start=Instant::now();
    let mut child=command.spawn().ok()?;
    let Some(mut stdout)=child.stdout.take()else{terminate(&mut child);return None};
    let flags=unsafe{libc::fcntl(stdout.as_raw_fd(),libc::F_GETFL)};
    if flags<0||unsafe{libc::fcntl(stdout.as_raw_fd(),libc::F_SETFL,flags|libc::O_NONBLOCK)}<0{
        terminate(&mut child);return None
    }
    let mut data=Vec::new();let mut tmp=[0u8;512];
    loop{
        if start.elapsed()>=TIMEOUT{terminate(&mut child);return None}
        match stdout.read(&mut tmp){
            Ok(n) if n>0=>{
                if data.len()+n>OUTPUT_CAP{terminate(&mut child);return None}
                data.extend_from_slice(&tmp[..n]);continue
            }
            Ok(_)=>{},
            Err(e) if matches!(e.kind(),ErrorKind::WouldBlock|ErrorKind::Interrupted)=>{},
            Err(_)=>{terminate(&mut child);return None}
        }
        match child.try_wait(){
            Ok(Some(status))=>{
                if !status.success(){return None}
                // A final output write may race the earlier nonblocking read
                // and exit notification. Drain only the bounded pipe data.
                loop{
                    match stdout.read(&mut tmp){
                        Ok(n) if n>0=>{
                            if data.len()+n>OUTPUT_CAP{return None}
                            data.extend_from_slice(&tmp[..n]);
                        }
                        Ok(_)=>break,
                        Err(e) if e.kind()==ErrorKind::Interrupted=>continue,
                        Err(e) if e.kind()==ErrorKind::WouldBlock=>break,
                        Err(_)=>return None,
                    }
                }
                break
            }
            Ok(None)=>std::thread::sleep(Duration::from_millis(5)),
            Err(_)=>{terminate(&mut child);return None}
        }
    }
    if validate_system(path).as_deref()!=Some(path)
        ||!unchanged(&before,&file.metadata().ok()?)
        ||!unchanged(&before,&std::fs::symlink_metadata(path).ok()?){return None}
    parse(kind,&data)
}

pub(super) fn probe(path:&Path,kind:ToolchainKind)->Option<Version>{
    #[cfg(any(target_arch="x86_64",target_arch="aarch64"))]
    {query(path,kind).map(|value|Version{value,source:"system_version_probe"})}
    #[cfg(not(any(target_arch="x86_64",target_arch="aarch64")))]
    {let _=(path,kind);None}
}

#[cfg(test)]
mod tests{
    use super::*;
    #[cfg(any(target_arch="x86_64",target_arch="aarch64"))]
    #[test]fn native_probe_network_filter_denies_actual_socket_syscalls(){
        // Child runs no external command and never attempts a network address.
        // Only async-signal-safe libc calls after fork.
        let filter=network_filter();
        let child=unsafe{libc::fork()};
        assert!(child>=0);
        if child==0{
            unsafe{
                if libc::prctl(libc::PR_SET_NO_NEW_PRIVS,1,0,0,0)!=0{libc::_exit(90)}
                let p=libc::sock_fprog{len:filter.len() as u16,filter:filter.as_ptr() as *mut _};
                if libc::prctl(libc::PR_SET_SECCOMP,libc::SECCOMP_MODE_FILTER,&p as *const libc::sock_fprog)!=0{libc::_exit(91)}
                if libc::socket(libc::AF_INET,libc::SOCK_STREAM,0)!=-1||*libc::__errno_location()!=libc::EPERM{libc::_exit(92)}
                if libc::socket(libc::AF_UNIX,libc::SOCK_STREAM,0)!=-1||*libc::__errno_location()!=libc::EPERM{libc::_exit(93)}
                if libc::syscall(libc::SYS_io_uring_setup,1usize,std::ptr::null::<u8>())!=-1||*libc::__errno_location()!=libc::EPERM{libc::_exit(94)}
                libc::_exit(0)
            }
        }
        let mut status=0;
        assert_eq!(unsafe{libc::waitpid(child,&mut status,0)},child);
        assert!(libc::WIFEXITED(status));
        assert_eq!(libc::WEXITSTATUS(status),0);
    }
    #[test]fn version_parsing_does_not_expose_stdout_or_paths(){
        assert_eq!(parse(ToolchainKind::Node,b"v22.12.0\n").as_deref(),Some("22.12.0"));
        assert_eq!(parse(ToolchainKind::GnuCpp,b"g++ (Debian 14.2.0-19) 14.2.0\nsecret /home/test").as_deref(),Some("14.2.0"));
        assert_eq!(parse(ToolchainKind::ClangCpp,b"clang version 18.1.1\nInstalledDir: /home/me").as_deref(),Some("18.1.1"));
        assert!(parse(ToolchainKind::Node,b"v22.12.0 /home/secret").is_none());
    }
}
