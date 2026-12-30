//! Owner-clicked local audio capture. The result is a bounded standard WAV
//! draft, never a transcription, model request, or automatic network upload.
//! A future provider/ASR adapter consumes this draft only after user consent.
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const SAMPLE_RATE: u32 = 16_000;
const MAX_SECONDS: usize = 60;
const MAX_PCM: usize = SAMPLE_RATE as usize * 2 * MAX_SECONDS;
const MIN_PCM: usize = SAMPLE_RATE as usize * 2 / 10;
const TICK: Duration = Duration::from_millis(30);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum VoiceState {
    #[default]
    Idle,
    Starting,
    Recording,
    Finalizing,
}

#[derive(Debug)]
pub(super) struct RecordedAudio {
    pub(super) mime: &'static str,
    pub(super) bytes: Vec<u8>,
    pub(super) duration_ms: u64,
}
impl RecordedAudio {
    fn from_pcm(pcm: Vec<u8>) -> Result<Self, String> {
        if pcm.len() < MIN_PCM || pcm.len() > MAX_PCM || pcm.len() % 2 != 0 {
            return Err("No usable bounded microphone recording.".into());
        }
        let n = pcm.len() as u32;
        let mut bytes = Vec::with_capacity(pcm.len() + 44);
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + n).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
        bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
        bytes.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
        bytes.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes()); // s16le
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&n.to_le_bytes());
        bytes.extend_from_slice(&pcm);
        Ok(Self {
            mime: "audio/wav",
            bytes,
            duration_ms: u64::from(n) * 1000 / u64::from(SAMPLE_RATE * 2),
        })
    }
}
#[derive(Default)]
struct CaptureControl {
    stop: AtomicBool,
    cancel: AtomicBool,
}
impl CaptureControl {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
    fn canceled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
}
enum Event {
    State(VoiceState),
    Done(Result<RecordedAudio, String>),
}

/// Replaceable local device port. Implementations return mono PCM16LE, never
/// receive a destination URL, credential, prompt, model or workspace handle.
trait AudioCapturePort: Send + 'static {
    fn capture(
        self: Box<Self>,
        control: &CaptureControl,
        events: &mpsc::Sender<Event>,
    ) -> Result<Vec<u8>, String>;
}
fn platform_port() -> Result<Box<dyn AudioCapturePort>, String> {
    #[cfg(target_os = "linux")]
    {
        return linux::create();
    }
    #[cfg(windows)]
    {
        return windows::create();
    }
    #[allow(unreachable_code)]
    Err("Microphone capture is not available on this platform. Attach a local WAV recording instead.".into())
}
struct Job {
    signal: Arc<CaptureControl>,
    events: mpsc::Receiver<Event>,
    thread: JoinHandle<()>,
}
#[derive(Default)]
pub(super) struct VoiceCapture {
    state: VoiceState,
    job: Option<Job>,
    retiring: Option<JoinHandle<()>>,
}
impl VoiceCapture {
    pub(super) fn available() -> Result<(), String> {
        platform_port().map(|_| ())
    }
    pub(super) fn state(&self) -> VoiceState {
        self.state
    }
    pub(super) fn start(&mut self) -> Result<(), String> {
        self.spawn(|| platform_port())
    }
    fn spawn(
        &mut self,
        make: impl FnOnce() -> Result<Box<dyn AudioCapturePort>, String> + Send + 'static,
    ) -> Result<(), String> {
        if self.job.is_some() || self.retiring.as_ref().is_some_and(|j| !j.is_finished()) {
            return Err("Microphone capture is still active or closing.".into());
        }
        self.retiring = None;
        let signal = Arc::new(CaptureControl::default());
        let worker = signal.clone();
        let (tx, rx) = mpsc::channel();
        let job = thread::Builder::new()
            .name("litshop-audio-capture".into())
            .spawn(move || {
                let result = make()
                    .and_then(|p| {
                        if worker.canceled() || worker.stopped() {
                            return Err("Recording canceled before capture.".into());
                        }
                        p.capture(&worker, &tx)
                    })
                    .and_then(RecordedAudio::from_pcm);
                if !worker.canceled() {
                    let _ = tx.send(Event::Done(result));
                }
            })
            .map_err(|_| "Could not start microphone worker.".to_string())?;
        self.job = Some(Job {
            signal,
            events: rx,
            thread: job,
        });
        self.state = VoiceState::Starting;
        Ok(())
    }
    pub(super) fn stop(&mut self) {
        if matches!(self.state, VoiceState::Starting | VoiceState::Recording) {
            if let Some(job) = &self.job {
                job.signal.stop.store(true, Ordering::Release);
            }
            self.state = VoiceState::Finalizing;
        }
    }
    pub(super) fn cancel(&mut self) {
        if let Some(job) = self.job.take() {
            job.signal.cancel.store(true, Ordering::Release);
            self.retiring = Some(job.thread);
        }
        self.state = VoiceState::Idle;
    }
    pub(super) fn poll(&mut self) -> Option<Result<RecordedAudio, String>> {
        let job = self.job.as_ref()?;
        loop {
            match job.events.try_recv() {
                Ok(Event::State(state)) => {
                    if self.state != VoiceState::Finalizing {
                        self.state = state;
                    }
                }
                Ok(Event::Done(result)) => {
                    self.retiring = self.job.take().map(|j| j.thread);
                    self.state = VoiceState::Idle;
                    return Some(result);
                }
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.retiring = self.job.take().map(|j| j.thread);
                    self.state = VoiceState::Idle;
                    return Some(Err(
                        "Microphone worker ended before completing capture.".into()
                    ));
                }
            }
        }
    }
}
impl Drop for VoiceCapture {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::{
        fs,
        io::Read,
        os::unix::fs::{FileTypeExt, PermissionsExt},
        path::{Path, PathBuf},
        process::{Child, Command, Stdio},
        sync::Mutex,
        time::Instant,
    };
    struct PulsePort {
        program: PathBuf,
        socket: PathBuf,
    }
    pub(super) fn create() -> Result<Box<dyn AudioCapturePort>, String> {
        // The standard system PulseAudio client works with local PipeWire's
        // Pulse server too. No PATH lookup, no third-party model/FFmpeg, and
        // no remote sound server or environment proxy is used.
        let program = ["/usr/bin/parec", "/bin/parec"]
            .into_iter()
            .find_map(|p| {
                let p = Path::new(p).canonicalize().ok()?;
                let m = p.metadata().ok()?;
                (m.is_file() && m.permissions().mode() & 0o111 != 0).then_some(p)
            })
            .ok_or_else(|| {
                "System PulseAudio capture (parec) is unavailable. Attach a local WAV instead."
                    .to_string()
            })?;
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or_else(|| {
                "Local audio session is unavailable. Attach a local WAV instead.".to_string()
            })?;
        let socket = base.join("pulse/native");
        if !fs::symlink_metadata(&socket).is_ok_and(|m| m.file_type().is_socket()) {
            return Err("Local PulseAudio/PipeWire microphone server is unavailable. Attach a local WAV instead.".into());
        }
        Ok(Box::new(PulsePort { program, socket }))
    }
    struct Guard(Child);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    impl AudioCapturePort for PulsePort {
        fn capture(
            self: Box<Self>,
            control: &CaptureControl,
            events: &mpsc::Sender<Event>,
        ) -> Result<Vec<u8>, String> {
            let mut c = Command::new(&self.program);
            c.env_clear();
            for key in [
                "HOME",
                "XDG_RUNTIME_DIR",
                "XDG_CONFIG_HOME",
                "LANG",
                "LC_ALL",
            ] {
                if let Some(v) = std::env::var_os(key) {
                    c.env(key, v);
                }
            }
            let mut server = std::ffi::OsString::from("unix:");
            server.push(&self.socket);
            c.arg("--server")
                .arg(server)
                .args([
                    "--record", // parec is often a pacat symlink; use explicit capture mode.
                    "--device=@DEFAULT_SOURCE@",
                    "--raw",
                    "--format=s16le",
                    "--rate=16000",
                    "--channels=1",
                    "--latency-msec=80",
                    "--client-name=litshop",
                    "--stream-name=Microphone",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            capture_raw(c, control, events)
        }
    }
    fn capture_raw(
        mut command: Command,
        control: &CaptureControl,
        events: &mpsc::Sender<Event>,
    ) -> Result<Vec<u8>, String> {
        let mut child = Guard(
            command
                .spawn()
                .map_err(|_| "Could not start system microphone capture.".to_string())?,
        );
        let mut stdout = child
            .0
            .stdout
            .take()
            .ok_or("Microphone PCM pipe unavailable.")?;
        let data = Arc::new(Mutex::new(Vec::<u8>::new()));
        let into = data.clone();
        let reader = thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            loop {
                match stdout.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let Ok(mut out) = into.lock() else { break };
                        let allowed = n.min(MAX_PCM.saturating_sub(out.len()));
                        out.extend_from_slice(&buffer[..allowed]);
                        if out.len() >= MAX_PCM {
                            break;
                        }
                    }
                }
            }
        });
        let start = Instant::now();
        let mut recording = false;
        let result = loop {
            if control.canceled() {
                break Err("Recording canceled.".to_string());
            }
            let n = data.lock().map(|d| d.len()).unwrap_or(0);
            if !recording && n >= MIN_PCM {
                recording = true;
                let _ = events.send(Event::State(VoiceState::Recording));
            }
            if control.stopped() || n >= MAX_PCM {
                break Ok(());
            }
            if child.0.try_wait().ok().flatten().is_some() {
                break Err("Microphone device unavailable or recording ended unexpectedly.".into());
            }
            if start.elapsed() > Duration::from_secs(MAX_SECONDS as u64 + 10)
                || (!recording && start.elapsed() > Duration::from_secs(10))
            {
                break Err("No microphone audio received before timeout.".into());
            }
            thread::sleep(TICK);
        };
        // Kill the sole owned capture process before joining the pipe reader.
        // Closing the PCM pipe also causes parec to terminate on parent death.
        drop(child);
        let _ = reader.join();
        result?;
        let mut pcm = Arc::try_unwrap(data)
            .map_err(|_| "Recording buffer still owned.")?
            .into_inner()
            .map_err(|_| "Recording buffer unavailable.")?;
        pcm.truncate(pcm.len() & !1);
        Ok(pcm)
    }
    #[cfg(test)]
    pub(super) fn fixture(
        control: &CaptureControl,
        events: &mpsc::Sender<Event>,
    ) -> Result<Vec<u8>, String> {
        // Synthetic PCM producer for pipe/stop tests, never a microphone.
        let mut c = Command::new("/usr/bin/python3");
        c.args(["-c","import sys,time\nwhile True:\n sys.stdout.buffer.write(b'\\x00\\x01'*1600);sys.stdout.buffer.flush();time.sleep(.1)"]).stdout(Stdio::piped()).stdin(Stdio::null()).stderr(Stdio::null());
        capture_raw(c, control, events)
    }
}

#[cfg(windows)]
mod windows {
    // Windows Multimedia Wave Input is built into Windows (winmm.dll). No
    // ffmpeg, downloaded DLL, extra console or provider executable.
    use super::*;
    use std::{cell::UnsafeCell, ffi::c_void, ptr, time::Instant};
    type Handle = *mut c_void;
    const WHDR_DONE: u32 = 1;
    const WAVE_MAPPER: u32 = u32::MAX;
    const BUFFER: usize = 3200; // 100 ms
    #[repr(C)]
    struct WaveFormat {
        tag: u16,
        channels: u16,
        rate: u32,
        bytes_per_sec: u32,
        align: u16,
        bits: u16,
        extra: u16,
    }
    #[repr(C)]
    struct Header {
        data: *mut u8,
        length: u32,
        recorded: u32,
        user: usize,
        flags: u32,
        loops: u32,
        next: *mut Header,
        reserved: usize,
    }
    #[link(name = "winmm")]
    unsafe extern "system" {
        fn waveInGetNumDevs() -> u32;
        fn waveInOpen(
            out: *mut Handle,
            device: u32,
            fmt: *const WaveFormat,
            callback: usize,
            instance: usize,
            flags: u32,
        ) -> u32;
        fn waveInPrepareHeader(h: Handle, buffer: *mut Header, size: u32) -> u32;
        fn waveInUnprepareHeader(h: Handle, buffer: *mut Header, size: u32) -> u32;
        fn waveInAddBuffer(h: Handle, buffer: *mut Header, size: u32) -> u32;
        fn waveInStart(h: Handle) -> u32;
        fn waveInReset(h: Handle) -> u32;
        fn waveInClose(h: Handle) -> u32;
    }
    struct WinPort;
    pub(super) fn create() -> Result<Box<dyn AudioCapturePort>, String> {
        if unsafe { waveInGetNumDevs() } == 0 {
            return Err("No Windows microphone input device. Attach a local WAV instead.".into());
        }
        Ok(Box::new(WinPort))
    }
    struct Slot {
        // Driver owns the fixed buffer until WHDR_DONE. UnsafeCell permits
        // external mutation while no Rust slice/reference accesses it.
        samples: Box<UnsafeCell<[u8; BUFFER]>>,
        hdr: Box<UnsafeCell<Header>>,
        prepared: bool,
    }
    impl Slot {
        fn new() -> Self {
            let samples = Box::new(UnsafeCell::new([0u8; BUFFER]));
            let hdr = Box::new(UnsafeCell::new(Header {
                data: samples.get().cast(),
                length: BUFFER as u32,
                recorded: 0,
                user: 0,
                flags: 0,
                loops: 0,
                next: ptr::null_mut(),
                reserved: 0,
            }));
            Self {
                samples,
                hdr,
                prepared: false,
            }
        }
        fn done(&self) -> bool {
            let flag = unsafe { ptr::read_volatile(ptr::addr_of!((*self.hdr.get()).flags)) };
            flag & WHDR_DONE != 0
        }
        fn copy(&self, pcm: &mut Vec<u8>) {
            if !self.done() {
                return;
            }
            // WHDR_DONE is observed before accessing the completed packet.
            std::sync::atomic::fence(Ordering::Acquire);
            let n =
                unsafe { ptr::read_volatile(ptr::addr_of!((*self.hdr.get()).recorded)) } as usize;
            let n = n.min(BUFFER).min(MAX_PCM.saturating_sub(pcm.len())) & !1;
            unsafe {
                pcm.extend_from_slice(&(&*self.samples.get())[..n]);
            }
        }
    }
    const HDR_SIZE: u32 = std::mem::size_of::<Header>() as u32;
    struct Device {
        handle: Handle,
        slots: Vec<Slot>,
        reset: bool,
    }
    fn checked(code: u32, operation: &str) -> Result<(), String> {
        if code == 0 {
            Ok(())
        } else {
            Err(format!(
                "Windows microphone {operation} failed ({code}). Check microphone permissions or attach a local WAV."
            ))
        }
    }
    impl Device {
        fn open() -> Result<Self, String> {
            let fmt = WaveFormat {
                tag: 1,
                channels: 1,
                rate: SAMPLE_RATE,
                bytes_per_sec: SAMPLE_RATE * 2,
                align: 2,
                bits: 16,
                extra: 0,
            };
            let mut raw = ptr::null_mut();
            checked(
                unsafe { waveInOpen(&mut raw, WAVE_MAPPER, &fmt, 0, 0, 0) },
                "open",
            )?;
            let mut dev = Self {
                handle: raw,
                slots: (0..4).map(|_| Slot::new()).collect(),
                reset: false,
            };
            for slot in &mut dev.slots {
                checked(
                    unsafe { waveInPrepareHeader(raw, slot.hdr.get(), HDR_SIZE) },
                    "prepare",
                )?;
                slot.prepared = true;
                checked(
                    unsafe { waveInAddBuffer(raw, slot.hdr.get(), HDR_SIZE) },
                    "queue",
                )?;
            }
            checked(unsafe { waveInStart(raw) }, "start")?;
            Ok(dev)
        }
        fn stop(&mut self) -> Result<(), String> {
            if !self.reset {
                checked(unsafe { waveInReset(self.handle) }, "reset")?;
                self.reset = true;
            }
            Ok(())
        }
    }
    impl Drop for Device {
        fn drop(&mut self) {
            // Reset must return all pending buffers before their allocations
            // can be freed. If the driver refuses, deliberately retain those
            // buffers instead of risking use-after-free in an audio callback.
            if !self.reset && self.stop().is_err() {
                std::mem::forget(std::mem::take(&mut self.slots));
                return;
            }
            for slot in &self.slots {
                if slot.prepared
                    && unsafe { waveInUnprepareHeader(self.handle, slot.hdr.get(), HDR_SIZE) } != 0
                {
                    std::mem::forget(std::mem::take(&mut self.slots));
                    return;
                }
            }
            let _ = unsafe { waveInClose(self.handle) };
        }
    }
    impl AudioCapturePort for WinPort {
        fn capture(
            self: Box<Self>,
            control: &CaptureControl,
            events: &mpsc::Sender<Event>,
        ) -> Result<Vec<u8>, String> {
            let mut device = Device::open()?;
            let start = Instant::now();
            let mut pcm = Vec::new();
            let mut recording = false;
            let mut index = 0;
            loop {
                if control.canceled() {
                    return Err("Recording canceled.".into());
                }
                if control.stopped() || pcm.len() >= MAX_PCM {
                    device.stop()?;
                    // Reset has returned partial final packets in queue order.
                    for n in 0..device.slots.len() {
                        device.slots[(index + n) % device.slots.len()].copy(&mut pcm);
                    }
                    return Ok(pcm);
                }
                let slot = &device.slots[index];
                if slot.done() {
                    slot.copy(&mut pcm);
                    if !recording && pcm.len() >= MIN_PCM {
                        recording = true;
                        let _ = events.send(Event::State(VoiceState::Recording));
                    }
                    if pcm.len() < MAX_PCM {
                        checked(
                            unsafe { waveInAddBuffer(device.handle, slot.hdr.get(), HDR_SIZE) },
                            "queue",
                        )?;
                        index = (index + 1) % device.slots.len();
                    }
                } else {
                    thread::sleep(TICK);
                }
                if start.elapsed() > Duration::from_secs(MAX_SECONDS as u64 + 10)
                    || (!recording && start.elapsed() > Duration::from_secs(10))
                {
                    return Err("No microphone audio received before timeout.".into());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    struct Fixture;
    impl AudioCapturePort for Fixture {
        fn capture(
            self: Box<Self>,
            s: &CaptureControl,
            tx: &mpsc::Sender<Event>,
        ) -> Result<Vec<u8>, String> {
            let _ = tx.send(Event::State(VoiceState::Recording));
            while !s.stopped() {
                if s.canceled() {
                    return Err("cancel".into());
                }
                thread::sleep(TICK);
            }
            Ok(vec![1; MIN_PCM * 3])
        }
    }
    #[test]
    fn canonical_bounded_wav() {
        let audio = RecordedAudio::from_pcm(vec![0; MAX_PCM]).unwrap();
        assert_eq!(audio.mime, "audio/wav");
        assert_eq!(audio.duration_ms, 60_000);
        assert_eq!(&audio.bytes[..4], b"RIFF");
        assert_eq!(&audio.bytes[8..16], b"WAVEfmt ");
        assert_eq!(&audio.bytes[36..40], b"data");
        assert_eq!(audio.bytes.len(), MAX_PCM + 44);
        assert!(audio.bytes.len() <= 2 * 1024 * 1024);
        assert!(RecordedAudio::from_pcm(vec![0; MAX_PCM + 2]).is_err());
        assert!(RecordedAudio::from_pcm(vec![0; MIN_PCM - 2]).is_err());
    }
    fn wait(c: &mut VoiceCapture, expected: VoiceState) {
        let end = Instant::now() + Duration::from_secs(5);
        while c.state() != expected {
            assert!(Instant::now() < end);
            assert!(c.poll().is_none());
            thread::sleep(TICK);
        }
    }
    #[test]
    fn owner_stop_and_cancel_are_distinct() {
        let mut v = VoiceCapture::default();
        v.spawn(|| Ok(Box::new(Fixture))).unwrap();
        wait(&mut v, VoiceState::Recording);
        v.stop();
        assert_eq!(v.state(), VoiceState::Finalizing);
        let until = Instant::now() + Duration::from_secs(5);
        let audio = loop {
            if let Some(out) = v.poll() {
                break out.unwrap();
            }
            assert!(Instant::now() < until);
            thread::sleep(TICK);
        };
        assert_eq!(audio.duration_ms, 300);
        assert_eq!(v.state(), VoiceState::Idle);
        while v.retiring.as_ref().is_some_and(|j| !j.is_finished()) {
            thread::sleep(TICK);
        }
        v.spawn(|| Ok(Box::new(Fixture))).unwrap();
        wait(&mut v, VoiceState::Recording);
        v.cancel();
        assert_eq!(v.state(), VoiceState::Idle);
        assert!(v.poll().is_none());
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_real_pipe_stop_returns_pcm_without_asr() {
        let signals = CaptureControl::default();
        let (tx, rx) = mpsc::channel();
        thread::scope(|scope| {
            let job = scope.spawn(|| linux::fixture(&signals, &tx));
            assert!(matches!(
                rx.recv_timeout(Duration::from_secs(5)).unwrap(),
                Event::State(VoiceState::Recording)
            ));
            signals.stop.store(true, Ordering::Release);
            let audio = RecordedAudio::from_pcm(job.join().unwrap().unwrap()).unwrap();
            assert!(audio.duration_ms >= 100);
            assert_eq!(audio.mime, "audio/wav");
        });
    }
}
