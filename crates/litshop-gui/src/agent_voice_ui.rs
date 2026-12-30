//! Explicit local-only dictation adapter. No recorder, probe or model ever
//! starts on render. Text is returned to the composer owner, never submitted.
use std::{
    ffi::OsString,
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const MAX_RECORD_SECONDS: u64 = 120;
const MAX_AUDIO_BYTES: u64 = 32_000 * MAX_RECORD_SECONDS + 65_536;
const MAX_TEXT_BYTES: u64 = 256 * 1024;
const WAIT: Duration = Duration::from_millis(40);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum VoiceState {
    #[default]
    Idle,
    Starting,
    Recording,
    Transcribing,
}

/// A replaceable backend contract. External adapters execute only explicit,
/// owner-configured absolute executables. There is no shell, PATH lookup,
/// URL model, download, online speech API, or filesystem access by an Agent.
trait VoiceBackend {
    fn recorder(&self, dir: &Path) -> Command;
    fn transcriber(&self, dir: &Path) -> Command;
}
const CONFIG_KEYS: [&str; 4] = [
    "LITSHOP_VOICE_FFMPEG",
    "LITSHOP_VOICE_WHISPER",
    "LITSHOP_VOICE_MODEL",
    "LITSHOP_VOICE_MIC",
];
#[derive(Clone, Default)]
pub(super) struct VoicePaths(pub(super) [String; 4]);
impl VoicePaths {
    fn path() -> Result<PathBuf, String> {
        #[cfg(windows)]
        let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        #[cfg(not(windows))]
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .map(|p| p.join(".config"))
            });
        let base = base
            .filter(|p| p.is_absolute())
            .ok_or_else(|| "Local voice configuration directory unavailable.".to_string())?;
        Ok(base.join("litshop").join("voice-input.json"))
    }
    pub(super) fn load() -> Result<Self, String> {
        let mut fallback = Self::default();
        for (i, key) in CONFIG_KEYS.iter().enumerate() {
            fallback.0[i] = std::env::var(key).unwrap_or_default();
        }
        let path = Self::path()?;
        match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(fallback),
            Ok(meta) if meta.is_file() && meta.len() <= 16_384 => {
                let input = std::fs::read(&path)
                    .map_err(|_| "Unable to read local voice settings.".to_string())?;
                serde_json::from_slice::<[String; 4]>(&input)
                    .map(Self)
                    .map_err(|_| "Invalid local voice settings.".into())
            }
            _ => Err("Invalid local voice settings file.".into()),
        }
    }
    pub(super) fn persist(&self) -> Result<(), String> {
        LocalVoice::from_paths(self)?;
        let path = Self::path()?;
        let parent = path
            .parent()
            .ok_or_else(|| "Invalid voice settings path.".to_string())?;
        std::fs::create_dir_all(parent)
            .map_err(|_| "Cannot create voice settings directory.".to_string())?;
        let bytes = serde_json::to_vec(&self.0)
            .map_err(|_| "Cannot serialize voice settings.".to_string())?;
        if bytes.len() > 16_384 {
            return Err("Voice settings too large.".into());
        }
        let mut out = tempfile::NamedTempFile::new_in(parent)
            .map_err(|_| "Cannot create voice settings file.".to_string())?;
        out.write_all(&bytes)
            .and_then(|_| out.as_file().sync_all())
            .map_err(|_| "Cannot save voice settings.".to_string())?;
        out.persist(path)
            .map_err(|_| "Cannot replace voice settings.".to_string())?;
        Ok(())
    }
}
struct LocalVoice {
    ffmpeg: PathBuf,
    whisper: PathBuf,
    model: PathBuf,
    device: OsString,
}
impl LocalVoice {
    fn checked_file(key: &str, raw: &str) -> Result<PathBuf, String> {
        if raw.is_empty() {
            return Err(format!("Set {key} to an installed local file."));
        }
        let path = PathBuf::from(raw);
        if !path.is_absolute() {
            return Err(format!("{key} must be an absolute local path."));
        }
        #[cfg(windows)]
        {
            use std::path::{Component, Prefix};
            if !matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)))
            {
                return Err(format!(
                    "{key} must be on a local drive; UNC paths are not accepted."
                ));
            }
        }
        let path = path
            .canonicalize()
            .map_err(|_| format!("Cannot find {key}."))?;
        #[cfg(windows)]
        {
            use std::path::{Component, Prefix};
            if !matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)))
            {
                return Err(format!("{key} resolves to a non-local path."));
            }
        }
        #[cfg(unix)]
        if key != "LITSHOP_VOICE_MODEL" {
            use std::os::unix::fs::PermissionsExt;
            if path
                .metadata()
                .map(|m| m.permissions().mode() & 0o111 == 0)
                .unwrap_or(true)
            {
                return Err(format!("{key} is not executable."));
            }
        }
        #[cfg(windows)]
        if key != "LITSHOP_VOICE_MODEL"
            && !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        {
            return Err(format!("{key} must identify a native .exe, not a script."));
        }
        let info = path.metadata().map_err(|_| format!("Cannot read {key}."))?;
        if !info.is_file() || info.len() == 0 {
            return Err(format!("Invalid local file: {key}."));
        }
        Ok(path)
    }
    fn from_owner_config() -> Result<Self, String> {
        Self::from_paths(&VoicePaths::load()?)
    }
    fn from_paths(paths: &VoicePaths) -> Result<Self, String> {
        let ffmpeg = Self::checked_file(CONFIG_KEYS[0], &paths.0[0])?;
        let whisper = Self::checked_file(CONFIG_KEYS[1], &paths.0[1])?;
        let model = Self::checked_file(CONFIG_KEYS[2], &paths.0[2])?;
        #[cfg(windows)]
        let device = {
            let name = &paths.0[3];
            if name.trim().is_empty() || name.len() > 1024 || name.contains(['\r', '\n', '\0', ':'])
            {
                return Err("Invalid DirectShow microphone name.".into());
            }
            OsString::from(format!("audio={name}"))
        };
        #[cfg(target_os = "macos")]
        let device = {
            let value = &paths.0[3];
            let n = value
                .parse::<u32>()
                .map_err(|_| "Invalid AVFoundation audio input index.".to_string())?;
            OsString::from(format!(":{n}"))
        };
        #[cfg(target_os = "linux")]
        let device = OsString::from("default");
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        return Err("Offline microphone capture is not available on this platform.".into());
        Ok(Self {
            ffmpeg,
            whisper,
            model,
            device,
        })
    }
    fn format() -> &'static str {
        #[cfg(windows)]
        {
            return "dshow";
        }
        #[cfg(target_os = "macos")]
        {
            return "avfoundation";
        }
        #[cfg(target_os = "linux")]
        {
            return "pulse";
        }
        #[allow(unreachable_code)]
        ""
    }
}
impl VoiceBackend for LocalVoice {
    fn recorder(&self, dir: &Path) -> Command {
        let mut c = local_command(&self.ffmpeg, dir);
        c.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-protocol_whitelist",
            "file,pipe",
            "-f",
            Self::format(),
            "-i",
        ])
        .arg(&self.device)
        .args([
            "-vn",
            "-ac",
            "1",
            "-ar",
            "16000",
            "-c:a",
            "pcm_s16le",
            "-t",
            &MAX_RECORD_SECONDS.to_string(),
            "-fs",
            &MAX_AUDIO_BYTES.to_string(),
            "-flush_packets",
            "1",
            "-f",
            "wav",
        ])
        .arg(dir.join("speech.wav"))
        .stdin(Stdio::piped());
        c
    }
    fn transcriber(&self, dir: &Path) -> Command {
        let mut c = local_command(&self.whisper, dir);
        c.arg("-m")
            .arg(&self.model)
            .arg("-f")
            .arg(dir.join("speech.wav"))
            .args(["-l", "auto", "-nt", "-otxt", "-of"])
            .arg(dir.join("transcript"));
        c
    }
}
fn local_command(program: &Path, dir: &Path) -> Command {
    let mut c = Command::new(program);
    c.current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Do not disclose provider API keys, proxy credentials, loader overrides,
    // research environment, or arbitrary app environment references.
    c.env_clear();
    for key in [
        "SYSTEMROOT",
        "WINDIR",
        "USERPROFILE",
        "HOME",
        "LOCALAPPDATA",
        "APPDATA",
        "XDG_RUNTIME_DIR",
        "XDG_CONFIG_HOME",
        "LANG",
        "LC_ALL",
        "DISPLAY",
        "DBUS_SESSION_BUS_ADDRESS",
    ] {
        if let Some(value) = std::env::var_os(key) {
            c.env(key, value);
        }
    }
    c.env("TMP", dir).env("TEMP", dir).env("TMPDIR", dir);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}
// Child is reaped on every worker exit, including cancellation and panic. No
// process handle is waited on from the UI event loop.
struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
#[derive(Default)]
struct Signals {
    stop: AtomicBool,
    cancel: AtomicBool,
}
enum Event {
    State(VoiceState),
    Done(Result<String, String>),
}
struct Job {
    signal: Arc<Signals>,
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
    /// Does not start a recorder or probe a device: only reads owner local config.
    pub(super) fn configured() -> bool {
        VoicePaths::load().is_ok_and(|p| {
            p.0[..3].iter().all(|v| !v.is_empty())
                && (!cfg!(any(windows, target_os = "macos")) || !p.0[3].is_empty())
        })
    }
    /// Metadata-only availability; callers should only use this on demand.
    pub(super) fn available() -> Result<(), String> {
        LocalVoice::from_owner_config().map(|_| ())
    }
    pub(super) fn state(&self) -> VoiceState {
        self.state
    }
    pub(super) fn start(&mut self) -> Result<(), String> {
        if self.job.is_some() || self.retiring.as_ref().is_some_and(|j| !j.is_finished()) {
            return Err("Voice capture is still active or closing.".into());
        }
        self.retiring = None;
        let signal = Arc::new(Signals::default());
        let worker = signal.clone();
        let (tx, rx) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("litshop-voice".into())
            .spawn(move || {
                let result =
                    LocalVoice::from_owner_config().and_then(|backend| run(backend, &worker, &tx));
                if !worker.cancel.load(Ordering::Acquire) {
                    let _ = tx.send(Event::Done(result));
                }
            })
            .map_err(|_| "Could not start local voice worker.".to_string())?;
        self.job = Some(Job {
            signal,
            events: rx,
            thread,
        });
        self.state = VoiceState::Starting;
        Ok(())
    }
    pub(super) fn stop(&mut self) {
        if matches!(self.state, VoiceState::Starting | VoiceState::Recording) {
            if let Some(j) = &self.job {
                j.signal.stop.store(true, Ordering::Release);
            }
            self.state = VoiceState::Transcribing;
        }
    }
    pub(super) fn cancel(&mut self) {
        if let Some(j) = self.job.take() {
            j.signal.cancel.store(true, Ordering::Release);
            self.retiring = Some(j.thread);
        }
        self.state = VoiceState::Idle;
    }
    pub(super) fn poll(&mut self) -> Option<Result<String, String>> {
        let job = self.job.as_ref()?;
        loop {
            match job.events.try_recv() {
                Ok(Event::State(s)) => {
                    if self.state != VoiceState::Transcribing {
                        self.state = s;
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
                    return Some(Err("Voice worker ended before completing dictation.".into()));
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
fn bounded_text(path: &Path) -> Result<String, String> {
    let mut f = File::open(path)
        .map_err(|_| "Local transcription produced no result.".to_string())?
        .take(MAX_TEXT_BYTES + 1);
    let mut raw = String::new();
    f.read_to_string(&mut raw)
        .map_err(|_| "Invalid local transcription.".to_string())?;
    if raw.len() as u64 > MAX_TEXT_BYTES {
        return Err("Transcription exceeds the local text limit.".into());
    }
    let text = raw.trim().to_owned();
    if text.is_empty() {
        return Err("No speech recognized.".into());
    }
    Ok(text)
}
fn run(backend: LocalVoice, s: &Signals, tx: &mpsc::Sender<Event>) -> Result<String, String> {
    if s.cancel.load(Ordering::Acquire) || s.stop.load(Ordering::Acquire) {
        return Err("Recording canceled before audio was captured.".into());
    }
    let mut builder = tempfile::Builder::new();
    builder.prefix("litshop-dictation-");
    #[cfg(windows)]
    let result = {
        // Do not inherit a user-overridden machine-wide TEMP directory.
        // Windows LocalAppData uses the current user's inherited ACL.
        let root = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or_else(|| "LocalAppData unavailable for private voice capture.".to_string())?;
        builder.tempdir_in(root)
    };
    #[cfg(not(windows))]
    let result = builder.tempdir();
    let temp = result.map_err(|_| "Could not create private recording directory.".to_string())?;
    run_prepared(&backend, temp.path(), s, tx)
}
fn run_prepared(
    backend: &impl VoiceBackend,
    dir: &Path,
    s: &Signals,
    tx: &mpsc::Sender<Event>,
) -> Result<String, String> {
    let wav = dir.join("speech.wav");
    let mut rec = ChildGuard(
        backend
            .recorder(dir)
            .spawn()
            .map_err(|_| "Could not start local FFmpeg microphone capture.".to_string())?,
    );
    let start = Instant::now();
    let mut saw_audio = false;
    let mut stopping = None;
    loop {
        if s.cancel.load(Ordering::Acquire) {
            return Err("Recording canceled.".into());
        }
        if !saw_audio && wav.metadata().is_ok_and(|m| m.len() > 128) {
            saw_audio = true;
            let _ = tx.send(Event::State(VoiceState::Recording));
        }
        if let Some(status) = rec
            .0
            .try_wait()
            .map_err(|_| "Recording process unavailable.".to_string())?
        {
            if !status.success() {
                return Err(
                    "Microphone capture failed. Check device and OS microphone permissions.".into(),
                );
            }
            break;
        }
        if s.stop.load(Ordering::Acquire) && stopping.is_none() {
            if let Some(mut input) = rec.0.stdin.take() {
                let _ = input.write_all(b"q\n");
            }
            stopping = Some(Instant::now());
        }
        if stopping.is_some_and(|t| t.elapsed() > Duration::from_secs(5)) {
            return Err("Microphone did not stop cleanly.".into());
        }
        if start.elapsed() > Duration::from_secs(MAX_RECORD_SECONDS + 10)
            || (!saw_audio && stopping.is_none() && start.elapsed() > Duration::from_secs(10))
        {
            return Err("No microphone audio received before timeout.".into());
        }
        thread::sleep(WAIT);
    }
    drop(rec);
    let length = wav
        .metadata()
        .map_err(|_| "No microphone audio was captured.".to_string())?
        .len();
    if !(128..=MAX_AUDIO_BYTES).contains(&length) {
        return Err("No usable bounded audio recording.".into());
    }
    if s.cancel.load(Ordering::Acquire) {
        return Err("Recording canceled.".into());
    }
    let _ = tx.send(Event::State(VoiceState::Transcribing));
    let mut child = ChildGuard(
        backend
            .transcriber(dir)
            .spawn()
            .map_err(|_| "Could not start local whisper.cpp.".to_string())?,
    );
    let begin = Instant::now();
    loop {
        if s.cancel.load(Ordering::Acquire) {
            return Err("Transcription canceled.".into());
        }
        if let Some(status) = child
            .0
            .try_wait()
            .map_err(|_| "Local transcription process unavailable.".to_string())?
        {
            if !status.success() {
                return Err(
                    "Local transcription failed. Check the installed whisper-cli and model.".into(),
                );
            }
            return bounded_text(&dir.join("transcript.txt"));
        }
        if begin.elapsed() > Duration::from_secs(300) {
            return Err("Local transcription timed out.".into());
        }
        thread::sleep(WAIT);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::fs;
    // This deterministic fixture is only a process/recording integration
    // test. Its text is synthetic, not a claim of speech recognition.
    struct Fixture {
        ffmpeg: PathBuf,
        slow: bool,
    }
    impl VoiceBackend for Fixture {
        fn recorder(&self, dir: &Path) -> Command {
            let mut c = local_command(&self.ffmpeg, dir);
            c.args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-re",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=16000",
                "-ac",
                "1",
                "-t",
                "4",
                "-flush_packets",
                "1",
            ])
            .arg(dir.join("speech.wav"))
            .stdin(Stdio::piped());
            c
        }
        fn transcriber(&self, dir: &Path) -> Command {
            let mut c = local_command(Path::new("/bin/sh"), dir);
            if self.slow {
                c.args(["-c", "exec /bin/sleep 30"]);
            } else {
                c.args(["-c", "printf 'fixture transcript' > transcript.txt"]);
            }
            c
        }
    }
    #[test]
    fn bounded_transcription_result() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("t");
        fs::write(&p, " 文字  ").unwrap();
        assert_eq!(bounded_text(&p).unwrap(), "文字");
        fs::write(&p, " ".repeat(MAX_TEXT_BYTES as usize + 1)).unwrap();
        assert!(bounded_text(&p).is_err());
        fs::write(&p, " ").unwrap();
        assert!(bounded_text(&p).is_err());
    }
    #[test]
    fn cancel_revokes_stale_terminal_receipt() {
        let (tx, rx) = mpsc::channel();
        let signals = Arc::new(Signals::default());
        let mut capture = VoiceCapture {
            state: VoiceState::Recording,
            job: Some(Job {
                signal: signals.clone(),
                events: rx,
                thread: thread::spawn(|| {}),
            }),
            retiring: None,
        };
        tx.send(Event::Done(Ok("stale".into()))).unwrap();
        capture.cancel();
        assert!(signals.cancel.load(Ordering::Acquire));
        assert!(capture.poll().is_none());
        assert_eq!(capture.state(), VoiceState::Idle);
    }
    #[test]
    fn actual_ffmpeg_capture_stop_and_synthetic_local_result() {
        let Some(ffmpeg) = std::env::var_os("LITSHOP_TEST_VOICE_FFMPEG") else {
            return;
        }; // explicit test fixture binary
        let temp = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let s = Signals::default();
        let backend = Fixture {
            ffmpeg: ffmpeg.into(),
            slow: false,
        };
        thread::scope(|scope| {
            let job = scope.spawn(|| run_prepared(&backend, temp.path(), &s, &tx));
            assert!(matches!(
                rx.recv_timeout(Duration::from_secs(8)).unwrap(),
                Event::State(VoiceState::Recording)
            ));
            s.stop.store(true, Ordering::Release);
            assert!(matches!(
                rx.recv_timeout(Duration::from_secs(8)).unwrap(),
                Event::State(VoiceState::Transcribing)
            ));
            assert_eq!(job.join().unwrap().unwrap(), "fixture transcript");
        });
    }
    #[test]
    fn actual_ffmpeg_transcription_cancel_kills_local_child() {
        let Some(ffmpeg) = std::env::var_os("LITSHOP_TEST_VOICE_FFMPEG") else {
            return;
        };
        let temp = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let s = Signals::default();
        let backend = Fixture {
            ffmpeg: ffmpeg.into(),
            slow: true,
        };
        thread::scope(|scope| {
            let job = scope.spawn(|| run_prepared(&backend, temp.path(), &s, &tx));
            assert!(matches!(
                rx.recv_timeout(Duration::from_secs(8)).unwrap(),
                Event::State(VoiceState::Recording)
            ));
            s.stop.store(true, Ordering::Release);
            assert!(matches!(
                rx.recv_timeout(Duration::from_secs(8)).unwrap(),
                Event::State(VoiceState::Transcribing)
            ));
            thread::sleep(Duration::from_millis(100));
            let now = Instant::now();
            s.cancel.store(true, Ordering::Release);
            assert!(job.join().unwrap().is_err());
            assert!(now.elapsed() < Duration::from_secs(2));
        });
    }
}
