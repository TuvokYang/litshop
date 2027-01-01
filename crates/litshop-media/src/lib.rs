//! Internal media playback using the maintained native libmpv client/render API.
//! No mpv subprocess, no shell command, no URL input. This does not sandbox
//! native codecs: use trusted media or a future OS-isolated decoder worker.
use anyhow::{bail, ensure, Context, Result};
use libloading::Library;
use serde::{Deserialize, Serialize};
use std::{
    ffi::{c_char, c_int, c_ulong, c_void, CStr, CString},
    fs::File,
    io::Read,
    marker::PhantomData,
    path::{Path, PathBuf},
    ptr::{self, NonNull},
    rc::Rc,
    time::{Duration, Instant},
};

#[cfg(any(windows, test))]
mod windows_media_path;

// Numeric ABI constants verified against mpv 0.40.0 (client API 2.5):
// https://github.com/mpv-player/mpv/blob/v0.40.0/include/mpv/client.h
// https://github.com/mpv-player/mpv/blob/v0.40.0/include/mpv/render.h
const FORMAT_STRING: c_int = 1;
const FORMAT_FLAG: c_int = 3;
const FORMAT_INT64: c_int = 4;
const FORMAT_DOUBLE: c_int = 5;
const EVENT_NONE: c_int = 0;
const EVENT_SHUTDOWN: c_int = 1;
const EVENT_END_FILE: c_int = 7;
const EVENT_FILE_LOADED: c_int = 8;
const EVENT_PLAYBACK_RESTART: c_int = 21;
const EVENT_QUEUE_OVERFLOW: c_int = 24;
const END_REASON_EOF: c_int = 0;
const END_REASON_ERROR: c_int = 4;
const ERROR_PROPERTY_NOT_FOUND: c_int = -8;
const ERROR_PROPERTY_UNAVAILABLE: c_int = -10;
const RENDER_INVALID: c_int = 0;
const RENDER_API_TYPE: c_int = 1;
const RENDER_BLOCK_TARGET_TIME: c_int = 12;
const RENDER_SW_SIZE: c_int = 17;
const RENDER_SW_FORMAT: c_int = 18;
const RENDER_SW_STRIDE: c_int = 19;
const RENDER_SW_POINTER: c_int = 20;
const RENDER_UPDATE_FRAME: u64 = 1;

const MAX_DIMENSION: u32 = 3840;
const MAX_PIXELS: u64 = 8_294_400;
const MAX_SUBTITLE_BYTES: usize = 64 * 1024;

type Handle = *mut c_void;
type RenderHandle = *mut c_void;
#[repr(C)]
struct MpvEvent {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}
#[repr(C)]
struct EndFilePrefix {
    reason: c_int,
    error: c_int,
}
#[repr(C)]
struct RenderParam {
    kind: c_int,
    data: *mut c_void,
}
impl RenderParam {
    fn new<T>(kind: c_int, value: *mut T) -> Self {
        Self {
            kind,
            data: value.cast(),
        }
    }
    fn end() -> Self {
        Self {
            kind: RENDER_INVALID,
            data: ptr::null_mut(),
        }
    }
}
struct Api {
    _library: Library,
    source: Option<PathBuf>,
    version: u32,
    create: unsafe extern "C" fn() -> Handle,
    initialize: unsafe extern "C" fn(Handle) -> c_int,
    destroy: unsafe extern "C" fn(Handle),
    terminate_destroy: unsafe extern "C" fn(Handle),
    set_option: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    command: unsafe extern "C" fn(Handle, *const *const c_char) -> c_int,
    set_property: unsafe extern "C" fn(Handle, *const c_char, c_int, *mut c_void) -> c_int,
    get_property: unsafe extern "C" fn(Handle, *const c_char, c_int, *mut c_void) -> c_int,
    wait_event: unsafe extern "C" fn(Handle, f64) -> *mut MpvEvent,
    error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    free: unsafe extern "C" fn(*mut c_void),
    render_create: unsafe extern "C" fn(*mut RenderHandle, Handle, *mut RenderParam) -> c_int,
    render_update: unsafe extern "C" fn(RenderHandle) -> u64,
    render: unsafe extern "C" fn(RenderHandle, *mut RenderParam) -> c_int,
    render_free: unsafe extern "C" fn(RenderHandle),
}
fn cstr(s: &str) -> Result<CString> {
    CString::new(s).context("media argument contains NUL")
}
fn runtime_names() -> &'static [&'static str] {
    #[cfg(windows)]
    {
        &["libmpv-2.dll", "mpv-2.dll"]
    }
    #[cfg(target_os = "macos")]
    {
        &["libmpv.2.dylib", "libmpv.dylib"]
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        &["libmpv.so.2", "libmpv.so"]
    }
}
fn runtime_path(path: &Path) -> Result<PathBuf> {
    if path.is_dir() {
        for name in runtime_names() {
            let p = path.join(name);
            if p.is_file() {
                return Ok(p.canonicalize()?);
            }
        }
        bail!("no compatible libmpv library found in specified directory");
    }
    let p = path.canonicalize()?;
    ensure!(p.is_file(), "libmpv runtime path is not a regular file");
    Ok(p)
}
impl Api {
    fn load(explicit: Option<&Path>) -> Result<Self> {
        let source = explicit
            .map(Path::to_path_buf)
            .or_else(|| std::env::var_os("LIT_MPV_PATH").map(PathBuf::from))
            .map(|p| runtime_path(&p))
            .transpose()?;
        let source = source.or_else(|| {
            let exe = std::env::current_exe().ok()?;
            runtime_names()
                .iter()
                .map(|name| exe.parent().unwrap_or(Path::new(".")).join(name))
                .find(|p| p.is_file())
                .and_then(|p| p.canonicalize().ok())
        });
        // Caller-selected runtime is trusted native executable code. Only load
        // explicit absolute, executable-adjacent, or standard OS paths.
        let library = if let Some(ref path) = source {
            #[cfg(windows)]
            let lib = unsafe {
                use libloading::os::windows::{
                    Library as WinLibrary, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
                    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
                };
                WinLibrary::load_with_flags(
                    path,
                    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
                )
                .map(Library::from)
            };
            #[cfg(not(windows))]
            let lib = unsafe { Library::new(path) };
            lib.with_context(|| {
                format!(
                    "Load libmpv at {} (verify runtime dependencies)",
                    path.display()
                )
            })?
        } else {
            #[cfg(windows)]
            bail!("libmpv-2.dll not found next to the executable; set LIT_MPV_PATH");
            #[cfg(not(windows))]
            {
                let mut loaded = None;
                for name in runtime_names() {
                    if let Ok(lib) = unsafe { Library::new(name) } {
                        loaded = Some(lib);
                        break;
                    }
                }
                loaded.context("libmpv native runtime not found; set LIT_MPV_PATH")?
            }
        };
        // Safety: documented extern C signatures from pinned public 2.x ABI.
        macro_rules! sym {
            ($name:literal) => {
                unsafe { library.get(concat!($name, "\0").as_bytes()) }
                    .map(|symbol| *symbol)
                    .with_context(|| format!("libmpv symbol missing: {}", $name))?
            };
        }
        let version_fn: unsafe extern "C" fn() -> c_ulong = sym!("mpv_client_api_version");
        let version = unsafe { version_fn() } as u32;
        ensure!(
            version >> 16 == 2,
            "unsupported libmpv client ABI {}; required 2.x",
            version >> 16
        );
        let api = Self {
            source,
            version,
            create: sym!("mpv_create"),
            initialize: sym!("mpv_initialize"),
            destroy: sym!("mpv_destroy"),
            terminate_destroy: sym!("mpv_terminate_destroy"),
            set_option: sym!("mpv_set_option_string"),
            command: sym!("mpv_command"),
            set_property: sym!("mpv_set_property"),
            get_property: sym!("mpv_get_property"),
            wait_event: sym!("mpv_wait_event"),
            error_string: sym!("mpv_error_string"),
            free: sym!("mpv_free"),
            render_create: sym!("mpv_render_context_create"),
            render_update: sym!("mpv_render_context_update"),
            render: sym!("mpv_render_context_render"),
            render_free: sym!("mpv_render_context_free"),
            _library: library,
        };
        Ok(api)
    }
    fn error(&self, code: c_int) -> String {
        let message = unsafe { (self.error_string)(code) };
        if message.is_null() {
            return format!("libmpv error {code}");
        }
        format!(
            "libmpv {code}: {}",
            unsafe { CStr::from_ptr(message) }.to_string_lossy()
        )
    }
    fn check(&self, code: c_int, action: &str) -> Result<()> {
        if code < 0 {
            bail!("{action}: {}", self.error(code));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MediaKind {
    Mp4,
    Matroska,
    Mp3,
    Wav,
    Flac,
    Ogg,
    Aac,
    Avi,
    Aiff,
    Mpeg,
    MpegTs,
}
impl MediaKind {
    fn demuxer(self) -> &'static str {
        match self {
            Self::Mp4 => "mov",
            Self::Matroska => "matroska",
            Self::Mp3 => "mp3",
            Self::Wav => "wav",
            Self::Flac => "flac",
            Self::Ogg => "ogg",
            Self::Aac => "aac",
            Self::Avi => "avi",
            Self::Aiff => "aiff",
            Self::Mpeg => "mpeg",
            Self::MpegTs => "mpegts",
        }
    }
}
fn media_file(path: &Path) -> Result<(PathBuf, MediaKind)> {
    let path = path
        .canonicalize()
        .context("open authorized local media attachment")?;
    let meta = std::fs::metadata(&path)?;
    ensure!(
        meta.is_file() && meta.len() >= 12,
        "media input must be an existing regular local file"
    );
    let ext = path
        .extension()
        .and_then(|x| x.to_str())
        .context("media attachment has no supported extension")?
        .to_ascii_lowercase();
    let mut bytes = Vec::new();
    File::open(&path)?.take(1024).read_to_end(&mut bytes)?;
    let b = &bytes[..];
    let kind=match ext.as_str(){
        "mp4"|"mov"|"m4v"|"m4a" if matches!(b.get(4..8),Some(b"ftyp"|b"moov"|b"mdat"|b"wide"))=>MediaKind::Mp4,
        "mkv"|"webm" if b.starts_with(&[0x1a,0x45,0xdf,0xa3])=>MediaKind::Matroska,
        "mp3" if b.starts_with(b"ID3")||(b[0]==0xff&&b[1]&0xe0==0xe0)=>MediaKind::Mp3,
        "wav" if matches!(b.get(..4),Some(b"RIFF"|b"RF64"))&&b.get(8..12)==Some(b"WAVE")=>MediaKind::Wav,
        "flac" if b.starts_with(b"fLaC")=>MediaKind::Flac,
        "ogg"|"ogv"|"oga"|"opus" if b.starts_with(b"OggS")=>MediaKind::Ogg,
        "aac" if b[0]==0xff&&b[1]&0xf6==0xf0=>MediaKind::Aac,
        "avi" if b.starts_with(b"RIFF")&&b.get(8..12)==Some(b"AVI ")=>MediaKind::Avi,
        "aiff"|"aif" if b.starts_with(b"FORM")&&matches!(b.get(8..12),Some(b"AIFF"|b"AIFC"))=>MediaKind::Aiff,
        "mpg"|"mpeg" if b.starts_with(&[0,0,1,0xba])=>MediaKind::Mpeg,
        "ts" if b.len()>376&&b[0]==0x47&&b[188]==0x47&&b[376]==0x47=>MediaKind::MpegTs,
        _=>bail!("media container is unsupported or file signature does not match extension; URLs, playlists and arbitrary protocols are not opened"),
    };
    Ok((path, kind))
}
fn local_path_utf8(path: &Path) -> Result<String> {
    let text = path.to_str().context("libmpv paths must be valid UTF-8")?;
    #[cfg(windows)]
    {
        // media_file() has already validated the authorized canonical input.
        // Do not strip a verbatim prefix when ordinary Win32 parsing could
        // change the named object. No UNC/device relaxation or fallback.
        let projected = windows_media_path::ordinary_drive_path(text)
            .map_err(anyhow::Error::msg)?;
        let rebound = Path::new(projected)
            .canonicalize()
            .context("Recheck ordinary Windows media path against the authorized canonical attachment")?;
        ensure!(
            rebound.as_os_str() == path.as_os_str() && rebound.is_file(),
            "Ordinary Windows media path does not resolve to the authorized canonical attachment"
        );
        // libmpv receives only the independently verified ordinary spelling.
        // This is a path identity check, not a guarantee against a concurrent
        // filesystem writer or a native decoder sandbox.
        return Ok(projected.to_owned());
    }
    #[cfg(not(windows))]
    Ok(text.to_owned())
}

#[derive(Debug, Clone)]
pub struct MediaOptions {
    pub audio_enabled: bool,
    pub start_paused: bool,
    pub load_timeout: Duration,
}
impl Default for MediaOptions {
    fn default() -> Self {
        Self {
            audio_enabled: true,
            start_paused: true,
            load_timeout: Duration::from_secs(15),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaStatus {
    pub duration_seconds: Option<f64>,
    pub position_seconds: Option<f64>,
    pub paused: bool,
    pub volume: f64,
    pub ended: bool,
    pub has_video: bool,
    pub has_audio: bool,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub subtitle: Option<String>,
    pub last_error: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MediaTrack {
    pub id: i64,
    pub kind: String,
    pub language: Option<String>,
    pub title: Option<String>,
    pub selected: bool,
    pub external: bool,
}
#[derive(Debug, Clone)]
pub struct MediaFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Approximate player timeline position; not a decoded frame presentation timestamp.
    pub position_ms: Option<u64>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MediaTimeAnchor {
    pub timestamp_ms: u64,
    pub duration_ms: Option<u64>,
    pub subtitle: Option<String>,
}
fn ms(seconds: f64) -> Option<u64> {
    if seconds.is_finite() && seconds >= 0.0 && seconds <= u64::MAX as f64 / 1000.0 {
        Some((seconds * 1000.0).round() as u64)
    } else {
        None
    }
}
#[repr(C, align(64))]
#[derive(Clone)]
struct AlignedBlock([u8; 64]);

/// Owns one native playback core and SW render context. Keep on a single
/// owner thread. The type is deliberately non-Send/non-Sync.
pub struct MediaPlayer {
    api: Api,
    handle: NonNull<c_void>,
    render_ctx: Option<NonNull<c_void>>,
    initialized: bool,
    loaded: bool,
    ended: bool,
    shutdown: bool,
    last_error: Option<String>,
    source: PathBuf,
    buffer: Vec<AlignedBlock>,
    _owner: PhantomData<Rc<()>>,
}
impl MediaPlayer {
    pub fn open(media: &Path, runtime: Option<&Path>, options: MediaOptions) -> Result<Self> {
        ensure!(
            options.load_timeout > Duration::ZERO
                && options.load_timeout <= Duration::from_secs(60),
            "invalid media load timeout"
        );
        let (path, kind) = media_file(media)?;
        let file = local_path_utf8(&path)?;
        let api = Api::load(runtime)?;
        let handle =
            NonNull::new(unsafe { (api.create)() }).context("libmpv could not allocate player")?;
        let mut p = Self {
            api,
            handle,
            render_ctx: None,
            initialized: false,
            loaded: false,
            ended: false,
            shutdown: false,
            last_error: None,
            source: path,
            buffer: Vec::new(),
            _owner: PhantomData,
        };
        // Mandatory local-only policy options; failure is explicit, never
        // silently continue with automatic scripts, references or file loads.
        for (name, value) in [
            ("config", "no"),
            ("load-scripts", "no"),
            ("access-references", "no"),
            ("autoload-files", "no"),
            ("sub-auto", "no"),
            ("audio-file-auto", "no"),
            ("cover-art-auto", "no"),
            ("ytdl", "no"),
            ("load-unsafe-playlists", "no"),
            ("terminal", "no"),
            ("input-default-bindings", "no"),
            ("osc", "no"),
            ("vo", "libmpv"),
            ("hwdec", "no"),
            ("demuxer", "lavf"),
            ("demuxer-lavf-format", kind.demuxer()),
            ("demuxer-lavf-o", "protocol_whitelist=file"),
            ("idle", "yes"),
            ("keep-open", "yes"),
            ("pause", "yes"),
            ("audio-display", "no"),
            ("save-position-on-quit", "no"),
            ("resume-playback", "no"),
            ("cache", "no"),
            ("demuxer-max-bytes", "64MiB"),
            ("demuxer-max-back-bytes", "16MiB"),
            ("vd-lavc-threads", "2"),
        ] {
            p.option(name, value)?;
        }
        if !options.audio_enabled {
            p.option("ao", "null")?;
        }
        p.api.check(
            unsafe { (p.api.initialize)(p.handle.as_ptr()) },
            "initialize libmpv",
        )?;
        p.initialized = true;
        let mut context: RenderHandle = ptr::null_mut();
        let mut sw = b"sw\0".to_vec();
        let mut params = [
            RenderParam::new(RENDER_API_TYPE, sw.as_mut_ptr()),
            RenderParam::end(),
        ];
        p.api.check(
            unsafe { (p.api.render_create)(&mut context, p.handle.as_ptr(), params.as_mut_ptr()) },
            "create native libmpv SW render context",
        )?;
        p.render_ctx = Some(NonNull::new(context).context("libmpv render context missing")?);
        p.command(&["loadfile", &file, "replace"])?;
        let deadline = Instant::now() + options.load_timeout;
        while !p.loaded {
            if Instant::now() >= deadline {
                bail!("media did not load within timeout");
            }
            p.process_event(0.05)?;
            if let Some(e) = &p.last_error {
                bail!("media could not load: {e}");
            }
            ensure!(
                !p.shutdown && !p.ended,
                "media ended or stopped before loading"
            );
        }
        if !options.start_paused {
            p.play()?;
        }
        Ok(p)
    }
    pub fn runtime_api_version(&self) -> (u16, u16) {
        ((self.api.version >> 16) as u16, self.api.version as u16)
    }
    pub fn runtime_path(&self) -> Option<&Path> {
        self.api.source.as_deref()
    }
    pub fn source(&self) -> &Path {
        &self.source
    }
    fn option(&mut self, name: &str, value: &str) -> Result<()> {
        let n = cstr(name)?;
        let v = cstr(value)?;
        self.api.check(
            unsafe { (self.api.set_option)(self.handle.as_ptr(), n.as_ptr(), v.as_ptr()) },
            &format!("configure {name}"),
        )
    }
    fn command(&mut self, arguments: &[&str]) -> Result<()> {
        ensure!(!self.shutdown, "media engine shut down");
        let strings = arguments
            .iter()
            .map(|s| cstr(s))
            .collect::<Result<Vec<_>>>()?;
        let mut pointers = strings.iter().map(|s| s.as_ptr()).collect::<Vec<_>>();
        pointers.push(ptr::null());
        // The documented arg array is NUL-terminated and each string remains
        // valid throughout this synchronous call. No shell or interpolation.
        self.api.check(
            unsafe { (self.api.command)(self.handle.as_ptr(), pointers.as_ptr()) },
            arguments[0],
        )
    }
    fn process_event(&mut self, timeout: f64) -> Result<bool> {
        // Native pointer is only valid until next mpv_wait_event. Copy fields
        // and read end-file prefix within this call, never store the pointer.
        let raw = unsafe { (self.api.wait_event)(self.handle.as_ptr(), timeout) };
        let raw = NonNull::new(raw).context("libmpv returned NULL event")?;
        let event = unsafe { raw.as_ref() };
        match event.event_id {
            EVENT_NONE => return Ok(false),
            EVENT_FILE_LOADED => {
                self.loaded = true;
                self.ended = false;
            }
            EVENT_PLAYBACK_RESTART => {
                self.ended = false;
            }
            EVENT_SHUTDOWN => {
                self.shutdown = true;
                self.ended = true;
            }
            EVENT_END_FILE => {
                self.ended = true;
                if event.error < 0 {
                    self.last_error = Some(self.api.error(event.error));
                }
                if !event.data.is_null() {
                    let end = unsafe { &*event.data.cast::<EndFilePrefix>() };
                    if end.reason == END_REASON_ERROR {
                        self.last_error = Some(self.api.error(end.error));
                    } else if !self.loaded && end.reason != END_REASON_EOF {
                        self.last_error =
                            Some(format!("unexpected end-file reason {}", end.reason));
                    }
                }
            }
            EVENT_QUEUE_OVERFLOW => {
                self.last_error = Some("libmpv event queue overflow".into());
            }
            _ => {}
        }
        Ok(true)
    }
    fn drain(&mut self) -> Result<()> {
        for _ in 0..4096 {
            if !self.process_event(0.0)? {
                return Ok(());
            }
        }
        bail!("libmpv event queue limit exceeded")
    }
    fn get<T: Default>(&self, name: &str, format: c_int) -> Result<Option<T>> {
        ensure!(!self.shutdown, "media engine shut down");
        let name_c = cstr(name)?;
        let mut value = T::default();
        let code = unsafe {
            (self.api.get_property)(
                self.handle.as_ptr(),
                name_c.as_ptr(),
                format,
                (&mut value as *mut T).cast(),
            )
        };
        if code == ERROR_PROPERTY_NOT_FOUND || code == ERROR_PROPERTY_UNAVAILABLE {
            return Ok(None);
        }
        self.api.check(code, name)?;
        Ok(Some(value))
    }
    fn get_double(&self, name: &str) -> Result<Option<f64>> {
        Ok(self
            .get::<f64>(name, FORMAT_DOUBLE)?
            .filter(|v| v.is_finite()))
    }
    fn get_flag(&self, name: &str) -> Result<Option<bool>> {
        Ok(self.get::<c_int>(name, FORMAT_FLAG)?.map(|n| n != 0))
    }
    fn get_dimension(&self, name: &str) -> Result<Option<u32>> {
        Ok(self
            .get::<i64>(name, FORMAT_INT64)?
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0))
    }
    fn get_string(&self, name: &str) -> Result<Option<String>> {
        ensure!(!self.shutdown, "media engine shut down");
        let c = cstr(name)?;
        let mut value: *mut c_char = ptr::null_mut();
        let code = unsafe {
            (self.api.get_property)(
                self.handle.as_ptr(),
                c.as_ptr(),
                FORMAT_STRING,
                (&mut value as *mut *mut c_char).cast(),
            )
        };
        if code == ERROR_PROPERTY_NOT_FOUND || code == ERROR_PROPERTY_UNAVAILABLE {
            return Ok(None);
        }
        self.api.check(code, name)?;
        if value.is_null() {
            return Ok(None);
        }
        let bytes = unsafe { CStr::from_ptr(value) }.to_bytes();
        let copied =
            String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_SUBTITLE_BYTES)]).into_owned();
        unsafe {
            (self.api.free)(value.cast());
        }
        if copied.is_empty() {
            Ok(None)
        } else {
            Ok(Some(copied))
        }
    }
    fn set_flag(&mut self, name: &str, value: bool) -> Result<()> {
        ensure!(!self.shutdown, "media engine shut down");
        let n = cstr(name)?;
        let mut value: c_int = if value { 1 } else { 0 };
        self.api.check(
            unsafe {
                (self.api.set_property)(
                    self.handle.as_ptr(),
                    n.as_ptr(),
                    FORMAT_FLAG,
                    (&mut value as *mut c_int).cast(),
                )
            },
            name,
        )
    }
    pub fn play(&mut self) -> Result<()> {
        if self.ended {
            self.seek(0.0)?;
        }
        self.set_flag("pause", false)
    }
    pub fn pause(&mut self) -> Result<()> {
        self.set_flag("pause", true)
    }
    pub fn seek(&mut self, seconds: f64) -> Result<()> {
        ensure!(
            seconds.is_finite() && seconds >= 0.0,
            "invalid media seek time"
        );
        if let Some(duration) = self.get_double("duration")? {
            ensure!(seconds <= duration + 0.001, "seek beyond media duration");
        }
        self.command(&["seek", &format!("{seconds:.6}"), "absolute+exact"])?;
        self.ended = false;
        Ok(())
    }
    pub fn set_volume(&mut self, percent: f64) -> Result<()> {
        ensure!(
            percent.is_finite() && (0.0..=100.0).contains(&percent),
            "volume must be 0–100"
        );
        let name = cstr("volume")?;
        let mut value = percent;
        self.api.check(
            unsafe {
                (self.api.set_property)(
                    self.handle.as_ptr(),
                    name.as_ptr(),
                    FORMAT_DOUBLE,
                    (&mut value as *mut f64).cast(),
                )
            },
            "volume",
        )
    }
    pub fn poll(&mut self) -> Result<MediaStatus> {
        self.drain()?;
        ensure!(!self.shutdown, "media playback engine shut down");
        let width = self.get_dimension("width")?;
        let height = self.get_dimension("height")?;
        let eof = self.get_flag("eof-reached")?.unwrap_or(false);
        Ok(MediaStatus {
            duration_seconds: self.get_double("duration")?.filter(|n| *n >= 0.0),
            position_seconds: self.get_double("time-pos")?.filter(|n| *n >= 0.0),
            paused: self.get_flag("pause")?.unwrap_or(true),
            volume: self.get_double("volume")?.unwrap_or(100.0),
            ended: self.ended || eof,
            has_video: width.is_some() && height.is_some(),
            has_audio: self.get_dimension("audio-params/samplerate")?.is_some(),
            width,
            height,
            subtitle: self.get_string("sub-text")?,
            last_error: self.last_error.clone(),
        })
    }
    /// Enumerate only media tracks in the already-open authorized file.
    pub fn tracks(&mut self) -> Result<Vec<MediaTrack>> {
        self.drain()?;
        let count = self
            .get::<i64>("track-list/count", FORMAT_INT64)?
            .unwrap_or(0);
        ensure!((0..=1024).contains(&count), "unexpected media track count");
        let mut tracks = Vec::new();
        for i in 0..count {
            let name = |key: &str| format!("track-list/{i}/{key}");
            let id = self
                .get::<i64>(&name("id"), FORMAT_INT64)?
                .context("media track missing id")?;
            let kind = self
                .get_string(&name("type"))?
                .context("media track missing type")?;
            tracks.push(MediaTrack {
                id,
                kind,
                language: self.get_string(&name("lang"))?,
                title: self.get_string(&name("title"))?,
                selected: self.get_flag(&name("selected"))?.unwrap_or(false),
                external: self.get_flag(&name("external"))?.unwrap_or(false),
            });
        }
        Ok(tracks)
    }
    pub fn set_subtitles_visible(&mut self, visible: bool) -> Result<()> {
        self.set_flag("sub-visibility", visible)
    }
    pub fn select_subtitle(&mut self, id: Option<i64>) -> Result<()> {
        self.select_embedded_track("sub", "sid", id)
    }
    pub fn select_audio(&mut self, id: Option<i64>) -> Result<()> {
        self.select_embedded_track("audio", "aid", id)
    }
    fn select_embedded_track(&mut self, kind: &str, property: &str, id: Option<i64>) -> Result<()> {
        if let Some(id) = id {
            ensure!(
                self.tracks()?
                    .iter()
                    .any(|t| t.id == id && t.kind == kind && !t.external),
                "requested embedded media track is unavailable"
            );
            self.command(&["set", property, &id.to_string()])
        } else {
            self.command(&["set", property, "no"])
        }
    }
    pub fn time_anchor(&mut self) -> Result<MediaTimeAnchor> {
        let s = self.poll()?;
        Ok(MediaTimeAnchor {
            timestamp_ms: s
                .position_seconds
                .and_then(ms)
                .context("current media time unavailable")?,
            duration_ms: s.duration_seconds.and_then(ms),
            subtitle: s.subtitle,
        })
    }
    /// Optional indicator for a newly available decoder frame. Dimensions or
    /// overlay changes may still justify rendering when this returns false.
    pub fn frame_pending(&mut self) -> Result<bool> {
        ensure!(!self.shutdown, "media engine shut down");
        let ctx = self
            .render_ctx
            .context("native media rendering context missing")?;
        Ok(unsafe { (self.api.render_update)(ctx.as_ptr()) } & RENDER_UPDATE_FRAME != 0)
    }
    /// Decode/scale the current video into a bounded RGBA surface. The SW
    /// renderer runs in the caller's thread; keep this operation off a latency
    /// sensitive UI thread when high resolution is requested.
    pub fn render_frame(&mut self, width: u32, height: u32) -> Result<MediaFrame> {
        ensure!(!self.shutdown, "media engine shut down");
        ensure!(
            width > 0
                && height > 0
                && width <= MAX_DIMENSION
                && height <= MAX_DIMENSION
                && width as u64 * height as u64 <= MAX_PIXELS,
            "video raster dimensions exceed 4K pixel budget"
        );
        ensure!(
            self.get_dimension("width")?.is_some() && self.get_dimension("height")?.is_some(),
            "no video track ready"
        );
        let ctx = self
            .render_ctx
            .context("native media rendering context missing")?;
        // RGB0 requires 4-byte alignment. Use 64-byte pointer and row alignment
        // exactly as documented for the software renderer, including writable
        // padding after the final row. Alpha byte is unspecified; set it 255.
        let row = width as usize * 4;
        let expected_stride = (row + 63) & !63usize;
        let mut stride = expected_stride;
        let size = stride
            .checked_mul(height as usize)
            .context("media raster size overflow")?;
        let blocks = size / 64;
        self.buffer.resize(blocks, AlignedBlock([0; 64]));
        let pixel_ptr = self.buffer.as_mut_ptr().cast::<u8>();
        ensure!(
            pixel_ptr as usize % 64 == 0 && stride % 64 == 0,
            "internal video buffer alignment failure"
        );
        let mut dimensions = [width as c_int, height as c_int];
        let mut pixel_format = b"rgb0\0".to_vec();
        let mut block_for_time: c_int = 0;
        let mut params = [
            RenderParam::new(RENDER_SW_SIZE, dimensions.as_mut_ptr()),
            RenderParam::new(RENDER_SW_FORMAT, pixel_format.as_mut_ptr()),
            RenderParam::new(RENDER_SW_STRIDE, &mut stride),
            RenderParam::new(RENDER_SW_POINTER, pixel_ptr),
            RenderParam::new(RENDER_BLOCK_TARGET_TIME, &mut block_for_time),
            RenderParam::end(),
        ];
        self.api.check(
            unsafe { (self.api.render)(ctx.as_ptr(), params.as_mut_ptr()) },
            "render video frame",
        )?;
        // Safe: buffer owns exactly size initialized bytes in contiguous
        // 64-byte blocks, and libmpv's synchronous call has returned.
        ensure!(
            stride == expected_stride,
            "unexpected native video row stride"
        );
        let surface = unsafe { std::slice::from_raw_parts(pixel_ptr, size) };
        let mut rgba = Vec::with_capacity(row * height as usize);
        for y in 0..height as usize {
            rgba.extend_from_slice(&surface[y * stride..y * stride + row]);
        }
        for alpha in rgba.iter_mut().skip(3).step_by(4) {
            *alpha = 255;
        }
        let position_ms = self.get_double("time-pos")?.and_then(ms);
        Ok(MediaFrame {
            width,
            height,
            rgba,
            position_ms,
        })
    }
}
impl Drop for MediaPlayer {
    fn drop(&mut self) {
        // Render context MUST be destroyed before its mpv core.
        if let Some(render) = self.render_ctx.take() {
            unsafe { (self.api.render_free)(render.as_ptr()) };
        }
        unsafe {
            if self.initialized {
                (self.api.terminate_destroy)(self.handle.as_ptr());
            } else {
                (self.api.destroy)(self.handle.as_ptr());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_playlist_disguised_as_video() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("fake.mp4");
        std::fs::write(&p, b"#EXTM3U\nhttps://example.invalid/audio.mp3\n").unwrap();
        assert!(media_file(&p).is_err());
    }
    #[cfg(windows)]
    #[test]
    fn projected_media_path_roundtrips_authorized_canonical_unicode_attachment() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("文献 媒体");
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("影片 clip.mp4");
        std::fs::write(&path, b"\x00\x00\x00\x18ftypmp42blah").unwrap();
        let (canonical, _) = media_file(&path).unwrap();
        let projected = local_path_utf8(&canonical).unwrap();
        assert!(!projected.starts_with(r"\\?\"));
        assert_eq!(Path::new(&projected).canonicalize().unwrap().as_os_str(), canonical.as_os_str());
        // No actual device or oddly named path is opened for these refusals.
        assert!(local_path_utf8(Path::new(r"\\?\C:\directory.\clip.mp4")).is_err());
        assert!(local_path_utf8(Path::new(r"\\?\UNC\server\share\clip.mp4")).is_err());
    }
    #[test]
    fn valid_container_magic_and_time_bounds() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("clip.mp4");
        std::fs::write(&p, b"\x00\x00\x00\x18ftypmp42blah").unwrap();
        assert_eq!(media_file(&p).unwrap().1, MediaKind::Mp4);
        assert_eq!(ms(1.234), Some(1234));
        assert!(ms(f64::NAN).is_none());
    }
}
