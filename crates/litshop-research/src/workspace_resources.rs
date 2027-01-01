//! Coarse host resource observations, not project discovery or a tool grant.
//! All counters come from OS aggregates; there is no process enumeration,
//! shell invocation, file scan, or path exposure. Use from a bounded worker,
//! retain the sampler between calls, and let the host own cancellation.
use serde::Serialize;
use std::time::{Duration,Instant,SystemTime,UNIX_EPOCH};

pub const LOW_DISK_BYTES:u64=1024*1024*1024;
const SAMPLE_INTERVAL:Duration=Duration::from_millis(250);

#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct DiskSample{
    pub available_bytes:u64,
    pub total_bytes:u64,
    pub low_space:bool,
}
impl DiskSample{
    pub fn checked(available_bytes:u64,total_bytes:u64)->Option<Self>{
        (total_bytes>0&&available_bytes<=total_bytes).then_some(Self{
            available_bytes,total_bytes,low_space:available_bytes<LOW_DISK_BYTES,
        })
    }
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct MemorySample{
    pub total_bytes:u64,pub available_bytes:u64,pub used_bytes:u64,
}
impl MemorySample{
    fn checked(total_bytes:u64,available_bytes:u64)->Option<Self>{
        if total_bytes==0||available_bytes>total_bytes{return None}
        Some(Self{total_bytes,available_bytes,used_bytes:total_bytes-available_bytes})
    }
}
#[derive(Clone,Debug,PartialEq,Serialize)]
pub struct ResourceSnapshot{
    pub sampled_unix_ms:u64,
    pub cpu_percent:Option<f32>,
    pub memory:Option<MemorySample>,
    pub disk:Option<DiskSample>,
}
impl ResourceSnapshot{
    /// Compact observation. CPU/RAM are aggregate system measurements, not
    /// workspace/cgroup limits. Unknown values remain null. The host emits
    /// cleanup advice separately on threshold changes.
    pub fn projection(&self)->serde_json::Value{
        serde_json::json!({
            "sampled_unix_ms":self.sampled_unix_ms,
            "cpu_memory_scope":"host_system",
            "cpu_percent":self.cpu_percent,
            "memory":self.memory,
            "disk":self.disk,

        })
    }
}
#[derive(Clone,Copy,Debug)]
struct CpuTicks{total:u64,idle:u64}
fn utilization(before:CpuTicks,after:CpuTicks)->Option<f32>{
    let total=after.total.checked_sub(before.total)?;
    let idle=after.idle.checked_sub(before.idle)?;
    if total==0||idle>total{return None}
    Some(((total-idle) as f64*100./total as f64) as f32)
}
#[derive(Default)]
pub struct Sampler{
    previous:Option<(Instant,CpuTicks)>,
}
impl Sampler{
    pub fn new()->Self{Self::default()}
    /// Never sleep to fabricate an interval. A first, too-close or failed
    /// sample explicitly reports CPU unavailable. A worker can schedule the
    /// next real observation at its normal cadence.
    pub fn sample(&mut self,disk:Option<DiskSample>,guard:&dyn Fn()->bool)->Option<ResourceSnapshot>{
        if !guard(){self.previous=None;return None}
        let now=Instant::now();
        let cpu_percent=if self.previous.is_some_and(|(t,_)|now.saturating_duration_since(t)<SAMPLE_INTERVAL){
            None
        }else{
            match platform::cpu(){
                Some(ticks)=>{
                    let before=self.previous.replace((now,ticks));
                    before.and_then(|(_,old)|utilization(old,ticks))
                }
                None=>{self.previous=None;None}
            }
        };
        if !guard(){self.previous=None;return None}
        let memory=platform::memory();
        if !guard(){self.previous=None;return None}
        let sampled_unix_ms=u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_millis()).ok()?;
        Some(ResourceSnapshot{sampled_unix_ms,cpu_percent,memory,disk})
    }
}

#[cfg(target_os="linux")]
mod platform{
    use super::*;
    use std::io::Read;
    fn fixed(path:&str,cap:u64)->Option<String>{
        let mut bytes=vec![];
        std::fs::File::open(path).ok()?.take(cap+1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64>cap{return None}
        String::from_utf8(bytes).ok()
    }
    pub(super) fn cpu()->Option<CpuTicks>{
        // /proc/stat is system-wide and can have many per-core lines; only
        // consume its bounded first aggregate line (user..steal). Guest
        // counters are already included in user/nice and must not be added.
        let file=std::fs::File::open("/proc/stat").ok()?;
        use std::io::BufRead;
        let mut first=String::new();
        std::io::BufReader::new(file.take(4096)).read_line(&mut first).ok()?;
        if !first.ends_with('\n'){return None}
        parse_cpu(&first)
    }
    pub(super) fn parse_cpu(first:&str)->Option<CpuTicks>{
        let mut iter=first.split_ascii_whitespace();
        if iter.next()? !="cpu"{return None}
        let fields=iter.take(8).map(str::parse::<u64>).collect::<Result<Vec<_>,_>>().ok()?;
        if fields.len()!=8{return None}
        let total=fields.iter().try_fold(0u64,|s,&v|s.checked_add(v))?;
        let idle=fields[3].checked_add(fields[4])?;
        (total>0).then_some(CpuTicks{total,idle})
    }
    pub(super) fn memory()->Option<MemorySample>{
        parse_memory(&fixed("/proc/meminfo",64*1024)?)
    }
    pub(super) fn parse_memory(text:&str)->Option<MemorySample>{
        let(mut total,mut avail)=(None,None);
        for line in text.lines(){
            let Some((name,value))=line.split_once(':')else{continue};
            let slot=match name{"MemTotal"=>&mut total,"MemAvailable"=>&mut avail,_=>continue};
            if slot.is_some(){return None}
            let mut parts=value.split_ascii_whitespace();
            let n=parts.next()?.parse::<u64>().ok()?.checked_mul(1024)?;
            if parts.next()!=Some("kB")||parts.next().is_some(){return None}
            *slot=Some(n);
        }
        MemorySample::checked(total?,avail?)
    }
}
#[cfg(windows)]
mod platform{
    use super::*;
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::{Threading::GetSystemTimes,SystemInformation::{GlobalMemoryStatusEx,MEMORYSTATUSEX}},
    };
    fn tick(x:FILETIME)->u64{(u64::from(x.dwHighDateTime)<<32)|u64::from(x.dwLowDateTime)}
    pub(super) fn cpu()->Option<CpuTicks>{
        let(mut idle,mut kernel,mut user):(FILETIME,FILETIME,FILETIME)=unsafe{std::mem::zeroed()};
        if unsafe{GetSystemTimes(&mut idle,&mut kernel,&mut user)}==0{return None}
        // Kernel time includes idle; do not count idle twice.
        let total=tick(kernel).checked_add(tick(user))?;
        let idle=tick(idle);
        (total>0&&idle<=total).then_some(CpuTicks{total,idle})
    }
    pub(super) fn memory()->Option<MemorySample>{
        let mut state:MEMORYSTATUSEX=unsafe{std::mem::zeroed()};
        state.dwLength=std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if unsafe{GlobalMemoryStatusEx(&mut state)}==0{return None}
        MemorySample::checked(state.ullTotalPhys,state.ullAvailPhys)
    }
}
#[cfg(target_os="macos")]
mod platform{
    use super::*;
    // mach_host_self returns a send right. Explicitly release it after
    // each bounded statistics query rather than accumulating port rights.
    extern "C"{fn mach_port_deallocate(task:libc::mach_port_t,name:libc::mach_port_t)->libc::kern_return_t;}
    struct Host(libc::mach_port_t);
    impl Host{
        fn new()->Option<Self>{let port=unsafe{libc::mach_host_self()};(port!=0).then_some(Self(port))}
    }
    impl Drop for Host{fn drop(&mut self){unsafe{mach_port_deallocate(libc::mach_task_self(),self.0);}}}
    pub(super) fn cpu()->Option<CpuTicks>{
        let host=Host::new()?;
        let mut ticks:libc::host_cpu_load_info=unsafe{std::mem::zeroed()};
        let mut count=libc::HOST_CPU_LOAD_INFO_COUNT;
        if unsafe{libc::host_statistics(host.0,libc::HOST_CPU_LOAD_INFO,(&mut ticks as *mut libc::host_cpu_load_info).cast(),&mut count)}!=libc::KERN_SUCCESS||count<libc::HOST_CPU_LOAD_INFO_COUNT{return None}
        let total=ticks.cpu_ticks.iter().try_fold(0u64,|s,&n|s.checked_add(u64::from(n)))?;
        let idle=u64::from(ticks.cpu_ticks[libc::CPU_STATE_IDLE as usize]);
        (total>0&&idle<=total).then_some(CpuTicks{total,idle})
    }
    pub(super) fn memory()->Option<MemorySample>{
        let host=Host::new()?;
        let mut total=0u64;let mut n=std::mem::size_of::<u64>();
        if unsafe{libc::sysctlbyname(b"hw.memsize\0".as_ptr().cast(),(&mut total as *mut u64).cast(),&mut n,std::ptr::null_mut(),0)}!=0||n!=std::mem::size_of::<u64>(){return None}
        let page=u64::try_from(unsafe{libc::sysconf(libc::_SC_PAGESIZE)}).ok().filter(|n|*n>0)?;
        let mut stats:libc::vm_statistics64=unsafe{std::mem::zeroed()};
        let mut count=libc::HOST_VM_INFO64_COUNT;
        if unsafe{libc::host_statistics64(host.0,libc::HOST_VM_INFO64,(&mut stats as *mut libc::vm_statistics64).cast(),&mut count)}!=libc::KERN_SUCCESS||count<libc::HOST_VM_INFO64_COUNT{return None}
        // macOS has no MemAvailable counter. Free and inactive pages give a
        // conservative reclaimable-memory estimate. Free includes speculative
        // pages; don't count them again. Do not subtract cache twice.
        let available=u64::from(stats.free_count).checked_add(u64::from(stats.inactive_count))?.checked_mul(page)?;
        MemorySample::checked(total,available)
    }
}
#[cfg(not(any(target_os="linux",target_os="macos",windows)))]
mod platform{
    use super::*;
    pub(super) fn cpu()->Option<CpuTicks>{None}
    pub(super) fn memory()->Option<MemorySample>{None}
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn thresholds_and_invalid_counters(){
        assert!(DiskSample::checked(LOW_DISK_BYTES-1,LOW_DISK_BYTES).unwrap().low_space);
        assert!(!DiskSample::checked(LOW_DISK_BYTES,LOW_DISK_BYTES).unwrap().low_space);
        assert!(DiskSample::checked(0,100).unwrap().low_space);
        assert!(DiskSample::checked(11,10).is_none());assert!(DiskSample::checked(0,0).is_none());
        assert_eq!(utilization(CpuTicks{total:100,idle:20},CpuTicks{total:200,idle:45}),Some(75.));
        assert_eq!(utilization(CpuTicks{total:100,idle:20},CpuTicks{total:100,idle:20}),None);
        assert_eq!(utilization(CpuTicks{total:100,idle:20},CpuTicks{total:90,idle:19}),None);
        assert!(MemorySample::checked(20,30).is_none());
    }
    #[cfg(target_os="linux")]
    #[test]
    fn actual_linux_resources_and_two_time_samples(){
        let mut sampler=Sampler::new();
        let first=sampler.sample(None,&||true).expect("sample");
        assert!(first.cpu_percent.is_none());
        let m=first.memory.expect("actual RAM");assert!(m.total_bytes>0);assert_eq!(m.total_bytes,m.available_bytes+m.used_bytes);
        std::thread::sleep(SAMPLE_INTERVAL+Duration::from_millis(50));
        let second=sampler.sample(DiskSample::checked(999,2048),&||true).unwrap();
        assert!((0.0..=100.).contains(&second.cpu_percent.expect("real CPU interval")));
        let json=second.projection();assert_eq!(json["disk"]["low_space"],true);assert_eq!(json["cpu_memory_scope"],"host_system");assert!(json.to_string().len()<2048);
        assert!(sampler.sample(None,&||false).is_none());
        assert!(sampler.sample(None,&||true).unwrap().cpu_percent.is_none());
        let info=platform::parse_memory("MemTotal: 100 kB\nMemAvailable: 25 kB\n").unwrap();
        assert_eq!(info.used_bytes,75*1024);
        assert!(platform::parse_memory("MemTotal: 100 kB\n").is_none());
    }
}
