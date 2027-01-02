//! Explicit local Tesseract OCR worker. No shell, no network, no original file
//! modification. Geometry is normalized to the visible rendered page.
//! Executable selection is a trust decision; this is not an OS sandbox.
use crate::{FileStamp, PdfEngine, Rect, MAX_DIMENSION, MAX_RENDER_PIXELS, PDFIUM_BUILD};
use anyhow::{anyhow, bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

const MAX_TSV: usize = 16 * 1024 * 1024;
const MAX_STDERR: usize = 64 * 1024;
const MAX_WORDS: usize = 200_000;
const MAX_IMAGE_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct OcrConfig {
    pub executable: PathBuf,
    pub tessdata_dir: Option<PathBuf>,
    pub max_threads: u8,
    pub timeout: Duration,
    pub cache_bytes: usize,
}
impl OcrConfig {
    pub fn new(executable: PathBuf) -> Self {
        Self {
            executable,
            tessdata_dir: None,
            max_threads: 2,
            timeout: Duration::from_secs(120),
            cache_bytes: 32 * 1024 * 1024,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OcrOptions {
    /// Language packs installed in Tesseract; no implicit model downloads.
    pub languages: Vec<String>,
    pub dpi: u16,
    /// By default, skip pages already containing meaningful native text.
    pub force: bool,
    pub page_segmentation_mode: u8,
    pub min_native_text_chars: usize,
}
impl Default for OcrOptions {
    fn default() -> Self {
        Self {
            languages: vec!["eng".into()],
            dpi: 300,
            force: false,
            page_segmentation_mode: 3,
            min_native_text_chars: 20,
        }
    }
}
impl OcrOptions {
    fn validate(&self) -> Result<()> {
        ensure!(
            !self.languages.is_empty() && self.languages.len() <= 8,
            "expected 1–8 installed OCR language codes"
        );
        for l in &self.languages {
            ensure!(
                (1..=32).contains(&l.len())
                    && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
                "invalid OCR language code"
            );
        }
        ensure!((72..=600).contains(&self.dpi), "OCR DPI must be 72–600");
        ensure!(
            (3..=13).contains(&self.page_segmentation_mode),
            "OCR PSM must be 3–13"
        );
        ensure!(
            (1..=1024).contains(&self.min_native_text_chars),
            "invalid native text threshold"
        );
        Ok(())
    }
}
#[derive(Debug, Clone, Default)]
pub struct OcrCancellation(Arc<AtomicBool>);
impl OcrCancellation {
    /// Share a caller-owned cooperative cancellation flag across SHA reads and native operations.
    pub fn from_flag(flag:Arc<AtomicBool>)->Self{Self(flag)}
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}
fn check_cancel(cancel: Option<&OcrCancellation>) -> Result<()> {
    ensure!(
        !cancel.is_some_and(OcrCancellation::is_cancelled),
        "OCR cancelled"
    );
    Ok(())
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OcrWord {
    pub text: String,
    pub rect: Rect,
    pub confidence: f32,
    pub block: u32,
    pub paragraph: u32,
    pub line: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OcrLine {
    pub text: String,
    pub rect: Rect,
    pub confidence: Option<f32>,
    pub block: u32,
    pub paragraph: u32,
    pub line: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OcrPage {
    pub page: u32,
    pub text: String,
    pub extractor: String,
    pub languages: Vec<String>,
    pub words: Vec<OcrWord>,
    pub lines: Vec<OcrLine>,
    pub mean_confidence: Option<f32>,
    pub skipped_existing_text: bool,
    pub effective_dpi: f32,
    pub image_width: u32,
    pub image_height: u32,
    pub cached: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct CacheKey {
    stamp: FileStamp,
    page: u32,
    options: OcrOptions,
}
struct Cache {
    entries: VecDeque<(CacheKey, OcrPage, usize)>,
    resident: usize,
    budget: usize,
}
impl Cache {
    fn get(&mut self, key: &CacheKey) -> Option<OcrPage> {
        let i = self.entries.iter().position(|(k, _, _)| k == key)?;
        let entry = self.entries.remove(i)?;
        let mut result = entry.1.clone();
        result.cached = true;
        self.entries.push_back(entry);
        Some(result)
    }
    fn insert(&mut self, key: CacheKey, result: OcrPage) {
        let bytes = std::mem::size_of::<OcrPage>()
            + result.text.len()
            + result.extractor.len()
            + result.languages.iter().map(String::len).sum::<usize>()
            + result
                .words
                .iter()
                .map(|w| std::mem::size_of::<OcrWord>() + w.text.len())
                .sum::<usize>()
            + result
                .lines
                .iter()
                .map(|l| std::mem::size_of::<OcrLine>() + l.text.len())
                .sum::<usize>();
        if bytes > self.budget {
            return;
        }
        self.entries.retain(|(k, _, b)| {
            let drop = k == &key || (k.stamp.path == key.stamp.path && k.stamp != key.stamp);
            if drop {
                self.resident = self.resident.saturating_sub(*b);
            }
            !drop
        });
        while self.resident > self.budget.saturating_sub(bytes) || self.entries.len() >= 128 {
            if let Some((_, _, b)) = self.entries.pop_front() {
                self.resident -= b;
            } else {
                break;
            }
        }
        self.entries.push_back((key, result, bytes));
        self.resident += bytes;
    }
}
pub(crate) struct OcrIndexEvidence {
    pub identity: String,
    pub tessdata_dir: PathBuf,
}
pub struct OcrEngine {
    config: OcrConfig,
    version: String,
    executable_sha256: String,
    cache: Mutex<Cache>,
}
impl OcrEngine {
    /// Open explicitly selected and trusted local Tesseract executable.
    /// Version probe ensures compatible 5.x command-line interface.
    pub fn new(mut config: OcrConfig) -> Result<Self> {
        ensure!(
            config.executable.is_absolute(),
            "Tesseract executable path must be absolute"
        );
        config.executable = config
            .executable
            .canonicalize()
            .context("locate local Tesseract")?;
        ensure!(
            config.executable.is_file(),
            "Tesseract executable must be a regular file"
        );
        let ext = config
            .executable
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        ensure!(
            ext != "bat" && ext != "cmd",
            "Windows batch files are not accepted as OCR executable"
        );
        ensure!(
            (1..=8).contains(&config.max_threads),
            "OCR worker threads must be 1–8"
        );
        ensure!(
            config.timeout >= Duration::from_secs(1) && config.timeout <= Duration::from_secs(900),
            "invalid OCR timeout"
        );
        ensure!(
            config.cache_bytes <= 256 * 1024 * 1024,
            "OCR cache budget too large"
        );
        if let Some(d) = &config.tessdata_dir {
            let path = d.canonicalize().context("locate tessdata directory")?;
            ensure!(path.is_dir(), "tessdata path is not a directory");
            config.tessdata_dir = Some(path);
        }
        let temp = tempfile::tempdir()?;
        let executable_sha256 = crate::sha256_file(&config.executable)?;
        let version_out = run_process(
            &config,
            temp.path(),
            &["--version".into()],
            MAX_STDERR,
            None,
            Duration::from_secs(10),
        )?;
        ensure!(
            crate::sha256_file(&config.executable)? == executable_sha256,
            "Tesseract executable changed during version probe"
        );
        let output = String::from_utf8(version_out)?;
        let line = output
            .lines()
            .next()
            .context("Tesseract did not report version")?;
        ensure!(
            line.starts_with("tesseract 5."),
            "OCR executable must report Tesseract 5.x"
        );
        let version = line
            .split_whitespace()
            .nth(1)
            .context("Tesseract version missing")?
            .to_owned();
        let budget = config.cache_bytes;
        Ok(Self {
            config,
            version,
            executable_sha256,
            cache: Mutex::new(Cache {
                entries: VecDeque::new(),
                resident: 0,
                budget,
            }),
        })
    }
    pub fn version(&self) -> &str {
        &self.version
    }

    /// Durable OCR identity includes the actually selected executable and
    /// installed language data bytes. No machine paths are persisted.
    pub fn index_identity(&self, options: &OcrOptions) -> Result<String> {
        self.index_identity_with_cancel(options, None)
    }
    /// Hash the exact executable and language data with chunk-level
    /// cancellation; never return partial runtime identity evidence.
    pub fn index_identity_with_cancel(
        &self,
        options: &OcrOptions,
        cancel: Option<&OcrCancellation>,
    ) -> Result<String> {
        Ok(self.index_evidence_with_cancel(options, cancel)?.identity)
    }

    pub(crate) fn index_evidence_with_cancel(
        &self,
        options: &OcrOptions,
        cancel: Option<&OcrCancellation>,
    ) -> Result<OcrIndexEvidence> {
        options.validate()?;
        check_cancel(cancel)?;
        ensure!(
            crate::index_read::hash_index_file(&self.config.executable, cancel)?
                == self.executable_sha256,
            "Tesseract executable changed; reopen trusted runtime"
        );
        let dir = if let Some(dir) = &self.config.tessdata_dir {
            dir.clone()
        } else {
            let temp = tempfile::tempdir()?;
            let bytes = run_process(
                &self.config,
                temp.path(),
                &["--list-langs".into()],
                MAX_STDERR,
                cancel,
                Duration::from_secs(15),
            )?;
            let text = String::from_utf8(bytes)?;
            let line=text.lines().find(|line|line.starts_with("List of available languages in \"")).context("cannot verify default Tesseract language directory; explicitly configure tessdata path")?;
            let path = line
                .split('"')
                .nth(1)
                .context("Tesseract default language path missing")?;
            ensure!(
                Path::new(path).is_absolute(),
                "Tesseract default language path not absolute; explicitly configure tessdata"
            );
            Path::new(path)
                .canonicalize()
                .context("locate default Tesseract language directory")?
        };
        ensure!(dir.is_dir(), "Tesseract language directory missing");
        let mut digest = Sha256::new();
        digest.update(b"lit-ocr-runtime-v1\0");
        digest.update(self.version.as_bytes());
        digest.update(b"\0");
        digest.update(self.executable_sha256.as_bytes());
        let mut languages = options.languages.clone();
        // PSM 12 performs orientation/script detection and may implicitly
        // load the osd model even when only another language was selected.
        if options.page_segmentation_mode == 12 && !languages.iter().any(|l| l == "osd") {
            languages.push("osd".into());
        }
        for language in &languages {
            let model = dir
                .join(format!("{language}.traineddata"))
                .canonicalize()
                .with_context(|| {
                    format!("installed Tesseract language data unavailable: {language}")
                })?;
            ensure!(
                model.starts_with(&dir) && model.is_file(),
                "Tesseract language data is not a file inside configured tessdata directory"
            );
            ensure!(
                fs::metadata(&model)?.len() <= 256 * 1024 * 1024,
                "Tesseract language data exceeds durable identity limit"
            );
            let hash = crate::index_read::hash_index_file(&model, cancel)?;
            digest.update(b"\0");
            digest.update(language.as_bytes());
            digest.update(b"\0");
            digest.update(hash.as_bytes());
        }
        check_cancel(cancel)?;
        Ok(OcrIndexEvidence {
            identity: format!("tesseract-{}:sha256:{:x}", self.version, digest.finalize()),
            tessdata_dir: dir,
        })
    }

    pub fn list_languages(&self) -> Result<Vec<String>> {
        let temp = tempfile::tempdir()?;
        let mut args = vec!["--list-langs".into()];
        if let Some(d) = &self.config.tessdata_dir {
            args.extend(["--tessdata-dir".into(), d.as_os_str().to_owned()]);
        }
        let result = run_process(
            &self.config,
            temp.path(),
            &args,
            MAX_STDERR,
            None,
            Duration::from_secs(15),
        )?;
        let output = String::from_utf8(result)?;
        Ok(output
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
            .map(str::to_owned)
            .collect())
    }
    pub fn clear_cache(&self) -> Result<()> {
        let mut cache = self
            .cache
            .lock()
            .map_err(|_| anyhow!("OCR cache lock poisoned"))?;
        cache.entries.clear();
        cache.resident = 0;
        Ok(())
    }

    /// Native text wins unless explicitly forced or no meaningful text layer
    /// exists. The PDF is read-only and the scan PNG is a temporary derivative.
    pub fn ocr_pdf_page(
        &self,
        pdf: &PdfEngine,
        path: &Path,
        page: u32,
        options: OcrOptions,
        cancel: Option<&OcrCancellation>,
    ) -> Result<OcrPage> {
        options.validate()?;
        check_cancel(cancel)?;
        let stamp = FileStamp::read(path)?;
        let key = CacheKey {
            stamp: stamp.clone(),
            page,
            options: options.clone(),
        };
        if let Some(cached) = self
            .cache
            .lock()
            .map_err(|_| anyhow!("OCR cache lock poisoned"))?
            .get(&key)
        {
            return Ok(cached);
        }
        // This check also enforces PDF extraction permissions; force never
        // bypasses denied/unsupported document text access.
        let native = pdf.extract_text(path, page)?;
        check_cancel(cancel)?;
        let meaningful = native.chars().filter(|c| c.is_alphanumeric()).count();
        if !options.force && meaningful >= options.min_native_text_chars {
            let result = OcrPage {
                page,
                text: native,
                extractor: format!("pdfium-{PDFIUM_BUILD}"),
                languages: options.languages.clone(),
                words: vec![],
                lines: vec![],
                mean_confidence: None,
                skipped_existing_text: true,
                effective_dpi: 0.0,
                image_width: 0,
                image_height: 0,
                cached: false,
            };
            ensure!(
                FileStamp::read(path)? == stamp,
                "PDF changed during OCR check"
            );
            self.cache
                .lock()
                .map_err(|_| anyhow!("OCR cache lock poisoned"))?
                .insert(key, result.clone());
            return Ok(result);
        }
        let info = pdf.page_metadata(path, page)?;
        let pw = info.width_points as f64;
        let ph = info.height_points as f64;
        let max_dim = (MAX_DIMENSION - 2) as f64;
        let max_area = (MAX_RENDER_PIXELS - 2 * MAX_DIMENSION as u64) as f64;
        let scale = (options.dpi as f64 / 72.0)
            .min(max_dim / pw.max(ph))
            .min((max_area / (pw * ph)).sqrt());
        ensure!(
            scale.is_finite() && scale * 72.0 >= 70.0,
            "page too large for bounded full-page OCR; select a smaller region"
        );
        let width = (pw * scale).floor().max(1.0) as u32;
        let effective_dpi = (width as f64 * 72.0 / pw) as f32;
        let raster = pdf.render_page_shared(path, page, width, false)?;
        check_cancel(cancel)?;
        let temporary = tempfile::tempdir()?;
        let scan = temporary.path().join("ocr-page.png");
        raster.write_png(&scan)?;
        let mut result = self.run_png(
            &scan,
            raster.width,
            raster.height,
            page,
            effective_dpi,
            &options,
            cancel,
            None,
        )?;
        // Ensure revalidation after the external worker finishes.
        ensure!(
            FileStamp::read(path)? == stamp,
            "PDF changed while OCR was running"
        );
        result.cached = false;
        self.cache
            .lock()
            .map_err(|_| anyhow!("OCR cache lock poisoned"))?
            .insert(key, result.clone());
        Ok(result)
    }

    /// Durable batch adapter uses a fresh raster, never the viewer/OCR
    /// timestamp-based caches, and explicitly pins the verified language path.
    pub(crate) fn ocr_index_page_fresh(
        &self,
        pdf: &PdfEngine,
        path: &Path,
        page: u32,
        options: &OcrOptions,
        tessdata_dir: &Path,
        cancel: Option<&OcrCancellation>,
    ) -> Result<OcrPage> {
        options.validate()?;
        check_cancel(cancel)?;
        // Respect extraction permission even for direct raster OCR.
        let (raster, effective_dpi) = pdf.with_document(path, |doc| {
            ensure!(
                doc.permissions().can_extract_text_and_graphics()?,
                "PDF does not permit extraction"
            );
            let p = crate::get_page(doc, page)?;
            let info = crate::page_info(page, &p)?;
            let pw = info.width_points as f64;
            let ph = info.height_points as f64;
            let max_dim = (MAX_DIMENSION - 2) as f64;
            let max_area = (MAX_RENDER_PIXELS - 2 * MAX_DIMENSION as u64) as f64;
            let scale = (options.dpi as f64 / 72.0)
                .min(max_dim / pw.max(ph))
                .min((max_area / (pw * ph)).sqrt());
            ensure!(
                scale.is_finite() && scale * 72.0 >= 70.0,
                "page too large for bounded full-page OCR"
            );
            let width = (pw * scale).floor().max(1.0) as u32;
            Ok((
                crate::render(&p, width, false)?,
                (width as f64 * 72.0 / pw) as f32,
            ))
        })?;
        check_cancel(cancel)?;
        let temp = tempfile::tempdir()?;
        let image = temp.path().join("ocr-page.png");
        raster.write_png(&image)?;
        self.run_png(
            &image,
            raster.width,
            raster.height,
            page,
            effective_dpi,
            options,
            cancel,
            Some(tessdata_dir),
        )
    }

    /// OCR an explicitly authorized PNG scan. Input is copied into a temporary
    /// directory to avoid supplying external paths or altering the original.
    pub fn ocr_image(
        &self,
        path: &Path,
        options: OcrOptions,
        cancel: Option<&OcrCancellation>,
    ) -> Result<OcrPage> {
        options.validate()?;
        check_cancel(cancel)?;
        let stamp = FileStamp::read(path)?;
        ensure!(stamp.size <= MAX_IMAGE_BYTES, "OCR image input too large");
        let (width, height) = png_dimensions(&stamp.path)?;
        let temp = tempfile::tempdir()?;
        let copy = temp.path().join("ocr-image.png");
        fs::copy(&stamp.path, &copy)?;
        ensure!(
            FileStamp::read(path)? == stamp,
            "scan image changed during copy"
        );
        let result = self.run_png(
            &copy,
            width,
            height,
            1,
            options.dpi as f32,
            &options,
            cancel,
            None,
        )?;
        ensure!(
            FileStamp::read(path)? == stamp,
            "scan image changed during OCR"
        );
        Ok(result)
    }

    fn run_png(
        &self,
        scan: &Path,
        width: u32,
        height: u32,
        page: u32,
        dpi: f32,
        options: &OcrOptions,
        cancel: Option<&OcrCancellation>,
        tessdata_override: Option<&Path>,
    ) -> Result<OcrPage> {
        check_cancel(cancel)?;
        let directory = scan.parent().context("OCR working directory missing")?;
        let mut args = vec![
            scan.as_os_str().to_owned(),
            "stdout".into(),
            "-l".into(),
            options.languages.join("+").into(),
            "--dpi".into(),
            (dpi.round().clamp(70.0, 600.0) as u16).to_string().into(),
            "--psm".into(),
            options.page_segmentation_mode.to_string().into(),
        ];
        if let Some(d) = tessdata_override.or(self.config.tessdata_dir.as_deref()) {
            args.extend(["--tessdata-dir".into(), d.as_os_str().to_owned()]);
        }
        if tessdata_override.is_some() {
            // Explicit option avoids dependency on a mutable named "tsv"
            // config file outside the verified language-data identity.
            args.extend(["-c".into(), "tessedit_create_tsv=1".into()]);
        } else {
            args.push("tsv".into());
        }
        let bytes = run_process(
            &self.config,
            directory,
            &args,
            MAX_TSV,
            cancel,
            self.config.timeout,
        )?;
        check_cancel(cancel)?;
        let (text, words, lines, mean_confidence) = parse_tsv(&bytes, width, height)?;
        Ok(OcrPage {
            page,
            text,
            extractor: format!("tesseract-{}:{}", self.version, options.languages.join("+")),
            languages: options.languages.clone(),
            words,
            lines,
            mean_confidence,
            skipped_existing_text: false,
            effective_dpi: dpi,
            image_width: width,
            image_height: height,
            cached: false,
        })
    }
}
fn png_dimensions(path: &Path) -> Result<(u32, u32)> {
    let mut head = [0u8; 24];
    File::open(path)?.read_exact(&mut head)?;
    ensure!(
        &head[..8] == b"\x89PNG\r\n\x1a\n" && &head[12..16] == b"IHDR",
        "OCR image must be PNG"
    );
    let w = u32::from_be_bytes(head[16..20].try_into()?);
    let h = u32::from_be_bytes(head[20..24].try_into()?);
    ensure!(
        w > 0
            && h > 0
            && w <= MAX_DIMENSION
            && h <= MAX_DIMENSION
            && w as u64 * h as u64 <= MAX_RENDER_PIXELS,
        "OCR image dimensions exceed budget"
    );
    Ok((w, h))
}

type ReadResult = std::result::Result<Vec<u8>, String>;
fn read_limited<R: Read + Send + 'static>(reader: R, limit: usize) -> mpsc::Receiver<ReadResult> {
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = reader
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())
            .and_then(|_| {
                if bytes.len() > limit {
                    Err("OCR process output exceeded limit".into())
                } else {
                    Ok(bytes)
                }
            });
        let _ = tx.send(result);
    });
    rx
}
fn run_process(
    config: &OcrConfig,
    cwd: &Path,
    args: &[std::ffi::OsString],
    limit: usize,
    cancel: Option<&OcrCancellation>,
    timeout: Duration,
) -> Result<Vec<u8>> {
    check_cancel(cancel)?;
    let mut command = Command::new(&config.executable);
    command
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // No ambient API keys or injected tessdata settings. User can authorize
    // an explicit tessdata directory. System variables required by native
    // dynamic loaders are retained; no shell script execution.
    command.env_clear();
    for key in ["PATH", "SystemRoot", "WINDIR"] {
        if let Some(v) = std::env::var_os(key) {
            command.env(key, v);
        }
    }
    command
        .env("OMP_THREAD_LIMIT", config.max_threads.to_string())
        .env("TMPDIR", cwd)
        .env("TEMP", cwd)
        .env("TMP", cwd)
        .env("LANG", "C.UTF-8");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let mut child = command
        .spawn()
        .context("start trusted local Tesseract executable")?;
    let out = read_limited(
        child.stdout.take().context("OCR stdout pipe unavailable")?,
        limit,
    );
    let err = read_limited(
        child.stderr.take().context("OCR stderr pipe unavailable")?,
        MAX_STDERR,
    );
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e.into());
            }
        }
        if cancel.is_some_and(OcrCancellation::is_cancelled) || Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            if cancel.is_some_and(OcrCancellation::is_cancelled) {
                bail!("OCR cancelled");
            }
            bail!("OCR process timed out");
        }
        thread::sleep(Duration::from_millis(20));
    };
    let stdout = out
        .recv_timeout(Duration::from_secs(2))
        .context("OCR stdout did not close")?
        .map_err(anyhow::Error::msg)?;
    let stderr = err
        .recv_timeout(Duration::from_secs(2))
        .context("OCR stderr did not close")?
        .map_err(anyhow::Error::msg)?;
    if !status.success() {
        let message = String::from_utf8_lossy(&stderr)
            .chars()
            .filter(|c| !c.is_control() || *c == '\n')
            .take(2048)
            .collect::<String>();
        bail!("Tesseract exited with {status}; {message}");
    }
    check_cancel(cancel)?;
    Ok(stdout)
}
fn join_words(words: &[OcrWord]) -> String {
    fn cjk(c: char) -> bool {
        matches!(c as u32,0x3400..=0x9fff|0x3040..=0x30ff|0x20000..=0x2fa1f)
    }
    let mut text = String::new();
    for w in words {
        let join = text
            .chars()
            .next_back()
            .zip(w.text.chars().next())
            .is_some_and(|(a, b)| cjk(a) && cjk(b));
        if !text.is_empty() && !join {
            text.push(' ');
        }
        text.push_str(&w.text);
    }
    text
}
fn combine_rect(a: Rect, b: Rect) -> Rect {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}
fn parse_tsv(
    input: &[u8],
    width: u32,
    height: u32,
) -> Result<(String, Vec<OcrWord>, Vec<OcrLine>, Option<f32>)> {
    ensure!(
        input.len() <= MAX_TSV && width > 0 && height > 0,
        "invalid OCR TSV input"
    );
    let input = std::str::from_utf8(input).context("Tesseract output not UTF-8")?;
    let mut rows = input.lines();
    let header = rows.next().context("OCR TSV missing header")?;
    ensure!(header.trim_start_matches('\u{feff}').trim_end_matches('\r')=="level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext","unexpected OCR TSV header");
    let mut words = Vec::new();
    for row in rows {
        let mut fields = row.trim_end_matches('\r').splitn(12, '\t');
        let level = fields
            .next()
            .context("OCR TSV missing level")?
            .parse::<u32>()?;
        let page = fields
            .next()
            .context("OCR TSV missing page")?
            .parse::<u32>()?;
        let block = fields
            .next()
            .context("OCR TSV missing block")?
            .parse::<u32>()?;
        let paragraph = fields
            .next()
            .context("OCR TSV missing paragraph")?
            .parse::<u32>()?;
        let line = fields
            .next()
            .context("OCR TSV missing line")?
            .parse::<u32>()?;
        let _word = fields
            .next()
            .context("OCR TSV missing word number")?
            .parse::<u32>()?;
        let left = fields
            .next()
            .context("OCR TSV missing left")?
            .parse::<u32>()?;
        let top = fields
            .next()
            .context("OCR TSV missing top")?
            .parse::<u32>()?;
        let w = fields
            .next()
            .context("OCR TSV missing width")?
            .parse::<u32>()?;
        let h = fields
            .next()
            .context("OCR TSV missing height")?
            .parse::<u32>()?;
        let confidence = fields
            .next()
            .context("OCR TSV missing confidence")?
            .parse::<f32>()?;
        let text = fields.next().unwrap_or("").trim().replace('\t', " ");
        if level != 5 || text.is_empty() {
            continue;
        }
        ensure!(
            page == 1 && confidence.is_finite() && (-1.0..=100.0).contains(&confidence),
            "invalid OCR word confidence/page"
        );
        if confidence < 0.0 {
            continue;
        }
        ensure!(
            left < width && top < height && w > 0 && h > 0,
            "OCR word geometry outside image"
        );
        let x1 = left
            .checked_add(w)
            .context("OCR geometry overflow")?
            .min(width);
        let y1 = top
            .checked_add(h)
            .context("OCR geometry overflow")?
            .min(height);
        let rect = [
            left as f32 / width as f32,
            top as f32 / height as f32,
            x1 as f32 / width as f32,
            y1 as f32 / height as f32,
        ];
        crate::validate_rect(rect)?;
        ensure!(words.len() < MAX_WORDS, "OCR produced too many words");
        words.push(OcrWord {
            text,
            rect,
            confidence,
            block,
            paragraph,
            line,
        });
    }
    let mut groups = BTreeMap::<(u32, u32, u32), Vec<OcrWord>>::new();
    for word in &words {
        groups
            .entry((word.block, word.paragraph, word.line))
            .or_default()
            .push(word.clone());
    }
    let mut lines = Vec::new();
    for ((block, paragraph, line), words) in groups {
        let rect = words
            .iter()
            .skip(1)
            .fold(words[0].rect, |a, b| combine_rect(a, b.rect));
        let confidence = Some(words.iter().map(|w| w.confidence).sum::<f32>() / words.len() as f32);
        lines.push(OcrLine {
            text: join_words(&words),
            rect,
            confidence,
            block,
            paragraph,
            line,
        });
    }
    let text = lines
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let mean_confidence = if words.is_empty() {
        None
    } else {
        Some(words.iter().map(|w| w.confidence).sum::<f32>() / words.len() as f32)
    };
    Ok((text, words, lines, mean_confidence))
}

#[cfg(test)]
mod tests {
    use super::*;
    const HEADER:&str="level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n";
    #[test]
    fn tsv_words_and_lines_geometry() {
        let input=format!("{HEADER}5\t1\t1\t1\t1\t1\t10\t20\t20\t10\t94.5\tHello\n5\t1\t1\t1\t1\t2\t35\t20\t20\t10\t90\tworld\n5\t1\t2\t1\t1\t1\t10\t40\t10\t10\t80\t中\n5\t1\t2\t1\t1\t2\t20\t40\t10\t10\t82\t文\n");
        let (text, words, lines, confidence) = parse_tsv(input.as_bytes(), 100, 100).unwrap();
        assert_eq!(text, "Hello world\n中文");
        assert_eq!(words[0].rect, [0.1, 0.2, 0.3, 0.3]);
        assert_eq!(lines.len(), 2);
        assert!(confidence.unwrap() > 85.0);
    }
    #[test]
    fn rejects_bad_tsv_and_language_injection() {
        let input = format!("{HEADER}5\t1\t1\t1\t1\t1\t1000\t20\t20\t10\t94.5\tHello\n");
        assert!(parse_tsv(input.as_bytes(), 100, 100).is_err());
        let options = OcrOptions {
            languages: vec!["eng --config".into()],
            ..Default::default()
        };
        assert!(options.validate().is_err());
        let cancel = OcrCancellation::default();
        cancel.cancel();
        assert!(check_cancel(Some(&cancel)).is_err());
    }
}

/// Manual text corrections retain machine provenance and are never ordinary
/// re-extraction outputs. Core can preserve these page records on re-OCR.
pub const OCR_CORRECTED_EXTRACTOR: &str = "lit-ocr-corrected-v1:";
pub fn is_corrected_extractor(extractor: &str) -> bool {
    extractor.starts_with(OCR_CORRECTED_EXTRACTOR)
}
fn correction_digest(text: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(text.as_bytes()))
}
fn valid_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OcrCorrection {
    pub attachment_id: String,
    pub attachment_version: u64,
    pub source_sha256: String,
    pub page: u32,
    pub machine_text_digest: String,
    pub corrected_text: String,
    pub revision: u64,
}
impl OcrCorrection {
    pub fn new(
        attachment_id: String,
        attachment_version: u64,
        source_sha256: String,
        page: u32,
        machine_text: &str,
        corrected_text: String,
    ) -> Result<Self> {
        let c = Self {
            attachment_id,
            attachment_version,
            source_sha256,
            page,
            machine_text_digest: correction_digest(machine_text),
            corrected_text,
            revision: 1,
        };
        c.validate()?;
        Ok(c)
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.attachment_id.len() <= 256
                && !self.attachment_id.is_empty()
                && self
                    .attachment_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
            "invalid attachment identifier"
        );
        ensure!(
            self.attachment_version > 0 && self.page > 0 && self.revision > 0,
            "invalid correction version/page"
        );
        ensure!(
            valid_digest(&self.source_sha256) && valid_digest(&self.machine_text_digest),
            "invalid correction digest"
        );
        ensure!(
            self.corrected_text.len() <= crate::MAX_PAGE_TEXT,
            "corrected page text exceeds budget"
        );
        Ok(())
    }
    pub fn replace(&self, expected_revision: u64, corrected_text: String) -> Result<Self> {
        self.validate()?;
        ensure!(
            expected_revision == self.revision,
            "OCR correction revision conflict"
        );
        let mut next = self.clone();
        next.revision = next
            .revision
            .checked_add(1)
            .context("correction revision overflow")?;
        next.corrected_text = corrected_text;
        next.validate()?;
        Ok(next)
    }
    /// Original SHA, machine text digest and optimistic revision fit in a
    /// compact PageText extractor marker; corrected text is PageText.text.
    pub fn extractor(&self) -> Result<String> {
        self.validate()?;
        Ok(format!(
            "{}{}:{}:{}",
            OCR_CORRECTED_EXTRACTOR, self.source_sha256, self.machine_text_digest, self.revision
        ))
    }
    pub fn from_page_text(
        attachment_id: String,
        attachment_version: u64,
        page: u32,
        corrected_text: String,
        extractor: &str,
    ) -> Result<Self> {
        let encoded = extractor
            .strip_prefix(OCR_CORRECTED_EXTRACTOR)
            .context("not a corrected OCR page")?;
        let mut parts = encoded.split(':');
        let source_sha256 = parts.next().context("missing OCR source digest")?.into();
        let machine_text_digest = parts
            .next()
            .context("missing OCR machine text digest")?
            .into();
        let revision = parts
            .next()
            .context("missing correction revision")?
            .parse()?;
        ensure!(parts.next().is_none(), "invalid correction marker");
        let correction = Self {
            attachment_id,
            attachment_version,
            source_sha256,
            page,
            machine_text_digest,
            corrected_text,
            revision,
        };
        correction.validate()?;
        Ok(correction)
    }
    /// Refuse accidentally applying a correction against another version.
    pub fn verify_source(
        &self,
        attachment_id: &str,
        attachment_version: u64,
        source_sha256: &str,
        page: u32,
    ) -> Result<()> {
        self.validate()?;
        ensure!(
            self.attachment_id == attachment_id
                && self.attachment_version == attachment_version
                && self.source_sha256 == source_sha256
                && self.page == page,
            "OCR correction source mismatch"
        );
        Ok(())
    }
}
#[cfg(test)]
mod correction_tests {
    use super::*;
    #[test]
    fn correction_provenance_and_revision() {
        let c = OcrCorrection::new(
            "attachment".into(),
            1,
            "ab".repeat(32),
            2,
            "machine",
            "manual".into(),
        )
        .unwrap();
        let marker = c.extractor().unwrap();
        assert!(is_corrected_extractor(&marker));
        assert_eq!(
            OcrCorrection::from_page_text("attachment".into(), 1, 2, "manual".into(), &marker)
                .unwrap(),
            c
        );
        assert!(c.replace(0, "lost update".into()).is_err());
        assert!(c
            .verify_source("attachment", 1, &"ff".repeat(32), 2)
            .is_err());
        let next = c.replace(1, "reviewed".into()).unwrap();
        assert_eq!(next.revision, 2);
        assert_eq!(next.machine_text_digest, c.machine_text_digest);
        assert!(OcrCorrection::from_page_text(
            "a".into(),
            1,
            1,
            "x".into(),
            "lit-ocr-corrected-v1:invalid"
        )
        .is_err());
    }
}
