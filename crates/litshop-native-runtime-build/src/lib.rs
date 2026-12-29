//! Host-side Cargo runtime provisioning, selected by TARGET rather than host OS.
//! Downloads exact upstream archives, never executes them. Only allowlisted,
//! hash-verified members are published beside the actual target executables.
//! Build/cache directories are owner-controlled cooperative local filesystems;
//! advisory locks coordinate concurrent Cargo invocations, not hostile users.
use anyhow::{anyhow, bail, ensure, Context, Result};
use flate2::read::GzDecoder;
use fs2::FileExt;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tempfile::{NamedTempFile, TempDir};

const PDF_NOTICES: &str = include_str!("../../../scripts/pdfium-8179-notices.sha256");
const PDF_LINUX_NOTICES: &str = include_str!("../../../scripts/pdfium-8179-linux-notices.sha256");
const PDF_LINUX_SO: &str = "2132a56ef078b6f27ba38849ac7ea13cac80f808e9f054dc5a8450075397a393";
const MPV_MEMBERS: &str = include_str!("../../../scripts/mpv-0.42.0-lgpl-runtime.sha256");
const PDF_DLL: &str = "b9324fe77556753e24443b8ff1d03b39a3aa01ccd6e56e7debb82922438e8965";
const MPV_DLL: &str = "94fb87247732c59915cd59808bc582e843a71c22214b7b6c1e5563aa8149cef4";
const MAX_ARCHIVE: u64 = 128 * 1024 * 1024;
const MAX_MEMBER: u64 = 192 * 1024 * 1024;
const MAX_EXPANDED: u64 = 256 * 1024 * 1024;
const MAX_MEMBERS: usize = 256;
const BUFFER: usize = 64 * 1024;
const LOCK_WAIT: Duration = Duration::from_secs(360);
const SOURCE: &str = "SOURCE.txt";
const MANIFEST: &str = "UPSTREAM-SHA256SUMS.txt";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runtime {
    Pdfium,
    PdfiumLinux,
    Mpv,
}
impl Runtime {
    fn label(self) -> &'static str {
        match self {
            Self::Pdfium => "PDFium 8179",
            Self::PdfiumLinux => "PDFium 8179 Linux",
            Self::Mpv => "libmpv 0.42.0 LGPL",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Pdfium => "pdfium",
            Self::PdfiumLinux => "pdfium",
            Self::Mpv => "mpv",
        }
    }
    fn url(self) -> &'static str {
        match self {
        Self::Pdfium=>"https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F8179/pdfium-win-x64.tgz",
        Self::PdfiumLinux=>"https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F8179/pdfium-linux-x64.tgz",
        Self::Mpv=>"https://github.com/mpv-player/mpv/releases/download/v0.42.0/libmpv-v0.42.0-x86_64-w64-mingw32-lgpl.zip",
    }
    }
    fn archive_name(self) -> &'static str {
        match self {
            Self::Pdfium => "pdfium-win-x64-8179.tgz",
            Self::PdfiumLinux => "pdfium-linux-x64-8179.tgz",
            Self::Mpv => "libmpv-v0.42.0-x86_64-w64-mingw32-lgpl.zip",
        }
    }
    fn archive_sha(self) -> &'static str {
        match self {
            Self::Pdfium => "836a77c9053f624839c66010cddea7b675628a36b8831d2330178bb169d241b6",
            Self::PdfiumLinux => "b4766a6bf2856efbcc6c3cc7d6ae9022bdc6bb36ddc1acdd92d1f1873f773f4b",
            Self::Mpv => "8e5f77430efc53ef175804ba6618527e3af0448a0dcabf04d3cc72659d1a6fce",
        }
    }
    fn dll(self) -> &'static str {
        match self {
            Self::Pdfium => "pdfium.dll",
            Self::PdfiumLinux => "libpdfium.so",
            Self::Mpv => "libmpv-2.dll",
        }
    }
    fn dll_member(self) -> &'static str {
        match self {
            Self::Pdfium => "bin/pdfium.dll",
            Self::PdfiumLinux => "lib/libpdfium.so",
            Self::Mpv => "libmpv-2.dll",
        }
    }
    fn dll_sha(self) -> &'static str {
        match self {
            Self::Pdfium => PDF_DLL,
            Self::PdfiumLinux => PDF_LINUX_SO,
            Self::Mpv => MPV_DLL,
        }
    }
    fn override_var(self) -> &'static str {
        match self {
            Self::Pdfium | Self::PdfiumLinux => "LIT_PDFIUM_PATH",
            Self::Mpv => "LIT_MPV_PATH",
        }
    }
    fn notice_dir(self) -> String {
        format!("{}-notices-{}", self.key(), self.dll_sha())
    }
    fn reference(self) -> String {
        format!("{}-runtime-reference.txt", self.key())
    }
    fn manifest(self) -> &'static str {
        match self {
            Self::Pdfium => PDF_NOTICES,
            Self::PdfiumLinux => PDF_LINUX_NOTICES,
            Self::Mpv => MPV_MEMBERS,
        }
    }
    fn members(self) -> Result<BTreeMap<String, String>> {
        let mut m = parse_manifest(self.manifest())?;
        match self {
            Self::Pdfium | Self::PdfiumLinux => {
                ensure!(m.len() == 21, "Incomplete PDFium notice manifest");
                ensure!(
                    m.insert(self.dll_member().into(), self.dll_sha().into())
                        .is_none(),
                    "Unexpected PDFium member"
                );
            }
            Self::Mpv => {
                ensure!(
                    m.len() == 10
                        && m.get(self.dll_member()).map(String::as_str) == Some(self.dll_sha()),
                    "Incomplete mpv manifest"
                );
            }
        }
        Ok(m)
    }
    fn notices(self, members: &BTreeMap<String, String>) -> BTreeMap<String, String> {
        let mut m = members.clone();
        m.remove(self.dll_member());
        m.insert(SOURCE.into(), digest_bytes(self.provenance().as_bytes()));
        m.insert(MANIFEST.into(), digest_bytes(self.manifest().as_bytes()));
        m
    }
    fn runtime_members(self, members: &BTreeMap<String, String>) -> BTreeMap<String, String> {
        let mut m = BTreeMap::from([(self.dll().into(), self.dll_sha().into())]);
        if self == Self::Mpv {
            for (name, hash) in members {
                if name.ends_with(".jar") {
                    m.insert(name.clone(), hash.clone());
                }
            }
        }
        m
    }
    fn provenance(self) -> String {
        let text = format!("Upstream release URL: {}\nArchive SHA-256: {}\nDLL SHA-256: {}\nPinned local runtime; independently verified required upstream members and complete notice set.\nPinned hashes protect reproducibility, not a publisher signature. Retaining these notices is not a complete corresponding-source or redistribution determination.\n",self.url(),self.archive_sha(),self.dll_sha());
        if self == Self::PdfiumLinux {
            text.replace("DLL SHA-256:", "Library SHA-256:")
        } else {
            text
        }
    }
    fn reference_text(self, runtime: &BTreeMap<String, String>) -> String {
        let mut s=format!("DLL SHA-256: {}\nArchive SHA-256: {}\nVerified upstream notices: {}\n{}\nRuntime members:\n",self.dll_sha(),self.archive_sha(),self.notice_dir(),self.url());
        for (name, hash) in runtime {
            s.push_str(&format!("{hash}  {name}\n"));
        }
        s.push_str("Local usage only; redistribution requires separate license/corresponding-source review.\n");
        if self == Self::PdfiumLinux {
            s.replace("DLL SHA-256:", "Library SHA-256:")
        } else {
            s
        }
    }
}
fn digest_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn is_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
/// ASCII, normalized, relative portable member names. No Windows aliasing,
/// ADS, paths with drive letters, backslashes, trailing dots, or traversal.
fn member_name(raw: &[u8], dir: bool) -> Result<String> {
    let raw = std::str::from_utf8(raw).context("Non-UTF8 archive member")?;
    let raw = raw.strip_prefix("./").unwrap_or(raw);
    let name = if dir {
        raw.strip_suffix('/').unwrap_or(raw)
    } else {
        raw
    };
    ensure!(
        !name.is_empty() && name.len() <= 240 && !name.starts_with('/'),
        "Invalid archive member name"
    );
    for component in name.split('/') {
        ensure!(
            !component.is_empty()
                && component != "."
                && component != ".."
                && !component.ends_with('.')
                && component
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')),
            "Unsafe archive member path"
        );
        let stem = component
            .split('.')
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase();
        ensure!(
            !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                && !(stem.len() == 4
                    && (stem.starts_with("COM") || stem.starts_with("LPT"))
                    && stem.as_bytes()[3].is_ascii_digit()),
            "Reserved Windows archive member name"
        );
    }
    Ok(name.to_owned())
}
fn parse_manifest(s: &str) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    let mut fold = BTreeSet::new();
    for line in s.lines() {
        let (digest, path) = line
            .split_once("  ")
            .context("Invalid pinned member manifest")?;
        ensure!(
            is_digest(digest)
                && member_name(path.as_bytes(), false)? == path
                && fold.insert(path.to_ascii_lowercase()),
            "Invalid or duplicate pinned member"
        );
        out.insert(path.into(), digest.into());
    }
    Ok(out)
}
fn absent(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e.into()),
    }
}
fn regular(path: &Path, is_dir: bool) -> Result<fs::Metadata> {
    let m = fs::symlink_metadata(path).with_context(|| {
        format!(
            "Missing required local {}",
            if is_dir { "directory" } else { "file" }
        )
    })?;
    ensure!(
        !m.file_type().is_symlink() && (if is_dir { m.is_dir() } else { m.is_file() }),
        "Unsafe runtime path (link or wrong type)"
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            m.file_attributes() & 0x400 == 0,
            "Unsafe runtime reparse point"
        );
    }
    Ok(m)
}
fn real_dir(path: &Path) -> Result<()> {
    regular(path, true).map(|_| ())
}
fn sync_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        File::open(path)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
fn transfer(mut reader: impl Read, mut writer: impl Write, limit: u64) -> Result<(u64, String)> {
    let mut sha = Sha256::new();
    let mut total = 0u64;
    let mut buf = [0u8; BUFFER];
    loop {
        let got = reader.read(&mut buf)?;
        if got == 0 {
            break;
        }
        total = total
            .checked_add(got as u64)
            .context("Runtime byte count overflow")?;
        ensure!(total <= limit, "Native runtime size limit exceeded");
        sha.update(&buf[..got]);
        writer.write_all(&buf[..got])?;
    }
    Ok((total, format!("{:x}", sha.finalize())))
}
fn hash_file(path: &Path, limit: u64) -> Result<String> {
    let m = regular(path, false)?;
    ensure!(m.len() <= limit, "Runtime file exceeds size limit");
    let (bytes, digest) = transfer(File::open(path)?, io::sink(), limit)?;
    ensure!(bytes == m.len(), "Runtime file changed while hashing");
    Ok(digest)
}
fn check_file(path: &Path, digest: &str, limit: u64) -> Result<()> {
    ensure!(
        hash_file(path, limit)? == digest,
        "Runtime digest mismatch; existing file preserved"
    );
    Ok(())
}
struct Lease(File);
impl Drop for Lease {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.0);
    }
}
fn lease(root: &Path, name: &str) -> Result<Lease> {
    real_dir(root)?;
    let path = root.join(name);
    if !absent(&path)? {
        regular(&path, false)?;
    }
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)?;
    regular(&path, false)?;
    let start = Instant::now();
    loop {
        match FileExt::try_lock_exclusive(&lock) {
            Ok(()) => return Ok(Lease(lock)),
            Err(e)
                if (e.kind() == io::ErrorKind::WouldBlock
                    || e.raw_os_error() == fs2::lock_contended_error().raw_os_error())
                    && start.elapsed() < LOCK_WAIT =>
            {
                std::thread::sleep(Duration::from_millis(100))
            }
            Err(e) => return Err(e).context("Native runtime cache/output busy or inaccessible"),
        }
    }
}
fn copy_member(
    mut reader: impl Read,
    stage: &Path,
    name: &str,
    expected: &str,
    len: u64,
) -> Result<()> {
    ensure!(len <= MAX_MEMBER, "Archive member exceeds limit");
    let path = stage.join(name);
    fs::create_dir_all(path.parent().context("Member parent missing")?)?;
    let mut out = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)?;
    let (size, digest) = transfer(&mut reader, &mut out, len)?;
    ensure!(
        size == len && digest == expected,
        "Pinned archive member digest mismatch: {name}"
    );
    out.sync_all()?;
    Ok(())
}
/// Bound decompressed TAR bytes, including metadata records and skipped data.
struct ReadBudget<R> {
    inner: R,
    remaining: u64,
}
impl<R: Read> Read for ReadBudget<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.remaining == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "TAR expansion limit",
            ));
        }
        let allowed = buf.len().min(self.remaining as usize);
        let n = self.inner.read(&mut buf[..allowed])?;
        self.remaining -= n as u64;
        Ok(n)
    }
}
fn register_path(seen: &mut BTreeSet<String>, name: &str) -> Result<()> {
    ensure!(
        seen.len() < MAX_MEMBERS && seen.insert(name.to_ascii_lowercase()),
        "Duplicate or excessive archive members"
    );
    Ok(())
}
fn required_dirs(members: &BTreeMap<String, String>) -> BTreeSet<String> {
    let mut dirs = BTreeSet::new();
    for name in members.keys() {
        let mut rest = name.as_str();
        while let Some((parent, _)) = rest.rsplit_once('/') {
            dirs.insert(parent.to_owned());
            rest = parent;
        }
    }
    dirs
}
fn extract_pdf(archive: &Path, stage: &Path, members: &BTreeMap<String, String>) -> Result<()> {
    let decoder = ReadBudget {
        inner: GzDecoder::new(File::open(archive)?),
        remaining: MAX_EXPANDED,
    };
    let mut archive = tar::Archive::new(decoder);
    let mut seen = BTreeSet::new();
    let mut found = BTreeSet::new();
    let mut total = 0u64;
    for entry in archive.entries()? {
        let mut e = entry?;
        let kind = e.header().entry_type();
        ensure!(
            kind.is_file() || kind.is_dir(),
            "Unexpected TAR link or special member"
        );
        let name = member_name(&e.path_bytes(), kind.is_dir())?;
        register_path(&mut seen, &name)?;
        let len = e.size();
        total = total
            .checked_add(len)
            .context("Archive expansion overflow")?;
        ensure!(
            len <= MAX_MEMBER && total <= MAX_EXPANDED,
            "Archive expansion size limit"
        );
        if kind.is_dir() {
            ensure!(len == 0, "TAR directory carries bytes");
            continue;
        }
        if let Some(expected) = members.get(&name) {
            copy_member(&mut e, stage, &name, expected, len)?;
            found.insert(name);
        } else {
            // The upstream PDFium archive also contains headers, a CMake
            // config, and an import library. They are never extracted; unknown
            // notice/root/bin entries fail closed rather than lose a notice.
            ensure!(
                name == "PDFiumConfig.cmake"
                    || name == "lib/pdfium.dll.lib"
                    || name.starts_with("include/"),
                "Unexpected PDFium release member: {name}"
            );
            let n = io::copy(&mut e, &mut io::sink())?;
            ensure!(n == len, "Truncated TAR member");
        }
    }
    ensure!(
        found == members.keys().cloned().collect(),
        "Missing required PDFium DLL or notice member"
    );
    Ok(())
}
fn extract_mpv(archive: &Path, stage: &Path, members: &BTreeMap<String, String>) -> Result<()> {
    let mut archive = zip::ZipArchive::new(File::open(archive)?)?;
    ensure!(archive.len() <= MAX_MEMBERS, "Excessive ZIP members");
    let dirs = required_dirs(members);
    let mut seen = BTreeSet::new();
    let mut found = BTreeSet::new();
    let mut total = 0u64;
    for index in 0..archive.len() {
        let mut e = archive.by_index(index)?;
        let dir = e.is_dir();
        let name = member_name(e.name_raw(), dir)?;
        register_path(&mut seen, &name)?;
        if let Some(mode) = e.unix_mode() {
            let kind = mode & 0o170000;
            ensure!(
                kind == 0 || kind == if dir { 0o040000 } else { 0o100000 },
                "Unexpected ZIP link or special member"
            );
        }
        let len = e.size();
        total = total
            .checked_add(len)
            .context("Archive expansion overflow")?;
        ensure!(
            len <= MAX_MEMBER && total <= MAX_EXPANDED,
            "Archive expansion size limit"
        );
        if dir {
            ensure!(len == 0 && dirs.contains(&name), "Unexpected ZIP directory");
            continue;
        }
        let expected = members
            .get(&name)
            .with_context(|| format!("Unexpected libmpv release member: {name}"))?;
        copy_member(&mut e, stage, &name, expected, len)?;
        found.insert(name);
    }
    ensure!(
        found == members.keys().cloned().collect(),
        "Missing required libmpv archive member"
    );
    Ok(())
}
fn check_tree(root: &Path, members: &BTreeMap<String, String>) -> Result<()> {
    real_dir(root)?;
    let dirs = required_dirs(members);
    let mut visited = BTreeSet::new();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    let mut count = 0usize;
    while let Some((dir, prefix)) = stack.pop() {
        for ent in fs::read_dir(dir)? {
            let ent = ent?;
            count += 1;
            ensure!(count <= MAX_MEMBERS, "Excessive runtime directory entries");
            let name = ent
                .file_name()
                .into_string()
                .map_err(|_| anyhow!("Non-UTF8 runtime filename"))?;
            let name = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            if dirs.contains(&name) {
                real_dir(&ent.path())?;
                stack.push((ent.path(), name));
            } else {
                let expected = members
                    .get(&name)
                    .context("Unexpected runtime directory member; existing tree preserved")?;
                check_file(&ent.path(), expected, MAX_MEMBER)
                    .with_context(|| format!("Verify {name}"))?;
                visited.insert(name);
            }
        }
    }
    ensure!(
        visited == members.keys().cloned().collect(),
        "Incomplete runtime directory; existing tree preserved"
    );
    Ok(())
}
fn existing(path: &Path, digest: &str) -> Result<bool> {
    if absent(path)? {
        Ok(false)
    } else {
        check_file(path, digest, MAX_MEMBER)?;
        Ok(true)
    }
}
fn safe_copy(source: &Path, dest: &Path, sha: &str) -> Result<()> {
    if existing(dest, sha)? {
        return Ok(());
    }
    let parent = dest.parent().context("Runtime output parent missing")?;
    real_dir(parent)?;
    let mut tmp = NamedTempFile::new_in(parent)?;
    let (_, digest) = transfer(File::open(source)?, tmp.as_file_mut(), MAX_MEMBER)?;
    ensure!(digest == sha, "Staged native copy changed");
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(dest)
        .map_err(|e| e.error)
        .context("Runtime output appeared during publish; preserved")?;
    sync_dir(parent)?;
    check_file(dest, sha, MAX_MEMBER)
}
fn safe_write(path: &Path, text: &str) -> Result<()> {
    let sha = digest_bytes(text.as_bytes());
    if existing(path, &sha)? {
        return Ok(());
    }
    let parent = path.parent().context("Runtime reference parent missing")?;
    real_dir(parent)?;
    let mut tmp = NamedTempFile::new_in(parent)?;
    tmp.write_all(text.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path)
        .map_err(|e| e.error)
        .context("Runtime reference appeared during publish; preserved")?;
    sync_dir(parent)?;
    check_file(path, &sha, MAX_MEMBER)
}
fn https_release_host(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && matches!(
            url.host_str(),
            Some(
                "github.com"
                    | "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
            )
        )
}
fn fetch_archive(runtime: Runtime, cache: &Path, offline: bool) -> Result<PathBuf> {
    let dest = cache.join(runtime.archive_name());
    if !absent(&dest)? {
        check_file(&dest,runtime.archive_sha(),MAX_ARCHIVE).context("Pinned runtime cache archive is damaged. Move it aside explicitly and retry; never replaced automatically")?;
        return Ok(dest);
    }
    ensure!(!offline,"Offline runtime cache missing {}. Supply the original pinned archive in LIT_NATIVE_RUNTIME_CACHE or allow network",runtime.archive_name());
    let mut tmp = NamedTempFile::new_in(cache)?;
    let url = reqwest::Url::parse(runtime.url())?;
    ensure!(https_release_host(&url), "Invalid pinned release URL");
    let client = reqwest::blocking::Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(300))
        .redirect(reqwest::redirect::Policy::custom(|a| {
            if a.previous().len() >= 5 || !https_release_host(a.url()) {
                a.error("Unsafe runtime release redirect")
            } else {
                a.follow()
            }
        }))
        .user_agent("Litshop-native-runtime-build/1")
        .build()
        .map_err(|e| e.without_url())?;
    let response = client
        .get(url)
        .send()
        .map_err(|e| e.without_url())
        .context("Download pinned release over HTTPS")?;
    let response = response.error_for_status().map_err(|e| e.without_url())?;
    ensure!(
        https_release_host(response.url())
            && response.content_length().is_none_or(|n| n <= MAX_ARCHIVE),
        "Invalid runtime download response or size"
    );
    // Avoid printing signed redirect URLs returned by a failed response read.
    let (_, digest) = transfer(response, tmp.as_file_mut(), MAX_ARCHIVE).map_err(|_| {
        anyhow!("Pinned runtime download failed while streaming (network, disk or size limit)")
    })?;
    ensure!(
        digest == runtime.archive_sha(),
        "Pinned runtime archive digest mismatch; nothing installed"
    );
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(&dest)
        .map_err(|e| e.error)
        .context("Runtime cache entry appeared; preserved")?;
    sync_dir(cache)?;
    check_file(&dest, runtime.archive_sha(), MAX_ARCHIVE)?;
    Ok(dest)
}
fn stage_notices(
    stage: &Path,
    notices: &Path,
    runtime: Runtime,
    members: &BTreeMap<String, String>,
) -> Result<()> {
    fs::create_dir(notices)?;
    for (name, hash) in members {
        if name == runtime.dll_member() {
            continue;
        }
        let dest = notices.join(name);
        fs::create_dir_all(dest.parent().context("Notice parent missing")?)?;
        safe_copy(&stage.join(name), &dest, hash)?;
    }
    safe_write(&notices.join(SOURCE), &runtime.provenance())?;
    safe_write(&notices.join(MANIFEST), runtime.manifest())?;
    // Every individual file was fsynced; sync all ancestor directories before
    // the complete tree is atomically renamed to its digest-bound destination.
    let expected = runtime.notices(members);
    for dir in required_dirs(&expected).iter().rev() {
        sync_dir(&notices.join(dir))?;
    }
    sync_dir(notices)?;
    check_tree(notices, &expected)
}
/// Ensure pinned runtime beside the target executable. Existing exact members
/// are reused; changed or unrelated artifacts are refused, not overwritten.
/// Publish the notice tree, auxiliary runtime members and DLL atomically per
/// path after full validation. Final reference is published last. A crash can
/// leave only complete verified members; a retry validates and completes them.
pub fn provision(runtime: Runtime, profile: &Path, cache: &Path, offline: bool) -> Result<()> {
    real_dir(profile)?;
    let _output = lease(profile, ".litshop-native-output.lock")?;
    let members = runtime.members()?;
    let expected = runtime.runtime_members(&members);
    let notices = runtime.notices(&members);
    let notice_dir = profile.join(runtime.notice_dir());
    let reference = profile.join(runtime.reference());
    let reference_text = runtime.reference_text(&expected);
    let mut complete = true;
    for (name, sha) in &expected {
        complete &= existing(&profile.join(name), sha).with_context(|| {
            format!(
                "{} output {name}; use a fresh target directory or inspect existing runtime",
                runtime.label()
            )
        })?;
    }
    let have_notices = !absent(&notice_dir)?;
    if have_notices {
        check_tree(&notice_dir, &notices).context(
            "Existing notice tree is not the exact pinned set; use fresh output or review manually",
        )?;
    } else {
        complete = false;
    }
    let have_reference = existing(&reference, &digest_bytes(reference_text.as_bytes()))
        .context("Existing runtime reference differs; use fresh output or review manually")?;
    if complete {
        if !have_reference {
            safe_write(&reference, &reference_text)?;
        }
        return Ok(());
    }
    // Cache is not needed when all verified runtime members are already present.
    fs::create_dir_all(cache)?;
    real_dir(cache)?;
    let _cache = lease(cache, ".litshop-native-cache.lock")?;
    let archive = fetch_archive(runtime, cache, offline)?;
    let stage = TempDir::new_in(profile)?;
    let extracted = stage.path().join("members");
    fs::create_dir(&extracted)?;
    match runtime {
        Runtime::Pdfium | Runtime::PdfiumLinux => extract_pdf(&archive, &extracted, &members)?,
        Runtime::Mpv => extract_mpv(&archive, &extracted, &members)?,
    }
    check_tree(&extracted, &members)?;
    check_file(&archive, runtime.archive_sha(), MAX_ARCHIVE)
        .context("Runtime archive changed during extraction")?;
    let staged_notices = stage.path().join("notices");
    stage_notices(&extracted, &staged_notices, runtime, &members)?;
    // Nothing above has modified pre-existing output files. Cooperative
    // concurrent builders share the output lease, and publication is no-clobber.
    if !have_notices {
        ensure!(
            absent(&notice_dir)?,
            "Runtime notice output appeared; preserved"
        );
        fs::rename(&staged_notices, &notice_dir)?;
        sync_dir(profile)?;
    }
    check_tree(&notice_dir, &notices)?;
    for (name, sha) in &expected {
        if name != runtime.dll() {
            safe_copy(&extracted.join(name), &profile.join(name), sha)?;
        }
    }
    safe_copy(
        &extracted.join(runtime.dll_member()),
        &profile.join(runtime.dll()),
        runtime.dll_sha(),
    )?;
    for (name, sha) in &expected {
        check_file(&profile.join(name), sha, MAX_MEMBER)?;
    }
    safe_write(&reference, &reference_text)?;
    Ok(())
}
fn flag(name: &str) -> Result<bool> {
    match env::var(name) {
        Err(env::VarError::NotPresent) => Ok(false),
        Ok(s) if s == "0" => Ok(false),
        Ok(s) if s == "1" => Ok(true),
        _ => bail!("{name} must be 0 or 1"),
    }
}
fn profile_dir(out: &Path, package: &str) -> Result<PathBuf> {
    // Cargo has two real OUT_DIR layouts: the older package-fingerprint and
    // the current (1.101) package/fingerprint representation. Verify both,
    // and walk the actual profile ancestor instead of guessing target/debug.
    ensure!(
        out.is_absolute() && out.file_name().and_then(|n| n.to_str()) == Some("out"),
        "Unexpected Cargo OUT_DIR"
    );
    let build_entry = out.parent().context("Cargo build directory missing")?;
    let name = build_entry
        .file_name()
        .and_then(|n| n.to_str())
        .context("Invalid Cargo build directory")?;
    let fingerprint = |s: &str| s.len() >= 8 && s.bytes().all(|b| b.is_ascii_hexdigit());
    let build = if fingerprint(name) {
        let package_dir = build_entry
            .parent()
            .context("Cargo package build directory missing")?;
        ensure!(
            package_dir.file_name().and_then(|n| n.to_str()) == Some(package),
            "Cargo OUT_DIR package mismatch"
        );
        package_dir
            .parent()
            .context("Cargo build ancestor missing")?
    } else {
        ensure!(
            name.strip_prefix(package)
                .and_then(|n| n.strip_prefix('-'))
                .is_some_and(fingerprint),
            "Cargo OUT_DIR is not expected package build directory"
        );
        build_entry
            .parent()
            .context("Cargo build ancestor missing")?
    };
    ensure!(
        build.file_name().and_then(|n| n.to_str()) == Some("build"),
        "Unexpected Cargo build ancestor"
    );
    let profile = build.parent().context("Cargo target profile missing")?;
    real_dir(profile)?;
    Ok(profile.canonicalize()?)
}
fn validate_windows_dll(path: &Path, arch: &str) -> Result<()> {
    // An explicit override is still unverified native code, but do not
    // accept a Linux .so, ordinary EXE or wrong-architecture PE as a Windows
    // runtime when the caller cross-builds with a pre-existing environment.
    let (machine, magic) = match arch {
        "x86_64" => (0x8664u16, 0x20bu16),
        "x86" => (0x014c, 0x10b),
        "aarch64" => (0xaa64, 0x20b),
        _ => bail!("Unsupported explicit Windows runtime target architecture"),
    };
    let mut f = File::open(path)?;
    let mut mz = [0u8; 64];
    f.read_exact(&mut mz)?;
    ensure!(
        &mz[..2] == b"MZ",
        "Local native runtime override is not a Windows PE DLL"
    );
    let offset = u32::from_le_bytes(mz[60..64].try_into()?) as u64;
    ensure!(
        (64..=1024 * 1024).contains(&offset),
        "Invalid PE header offset for local runtime override"
    );
    f.seek(SeekFrom::Start(offset))?;
    let mut pe = [0u8; 26];
    f.read_exact(&mut pe)?;
    ensure!(
        &pe[..4] == b"PE\0\0"
            && u16::from_le_bytes(pe[4..6].try_into()?) == machine
            && u16::from_le_bytes(pe[22..24].try_into()?) & 0x2000 != 0
            && u16::from_le_bytes(pe[24..26].try_into()?) == magic,
        "Local runtime override is not a DLL of the target Windows architecture"
    );
    Ok(())
}
fn local_override(runtime: Runtime, path: PathBuf, arch: &str) -> Result<PathBuf> {
    ensure!(
        path.is_absolute(),
        "{} must be an absolute trusted runtime DLL/directory path",
        runtime.override_var()
    );
    let m = fs::symlink_metadata(&path)?;
    let selected = if m.is_dir() {
        real_dir(&path)?;
        let pinned = path.join(runtime.dll());
        if runtime == Runtime::Mpv && absent(&pinned)? {
            path.join("mpv-2.dll")
        } else {
            pinned
        }
    } else {
        path
    };
    regular(&selected, false)?;
    if runtime == Runtime::PdfiumLinux {
        validate_linux_so(&selected, arch)?;
    } else {
        validate_windows_dll(&selected, arch)?;
    }
    Ok(selected)
}
fn validate_linux_so(path: &Path, arch: &str) -> Result<()> {
    // An explicit override is still owner-trusted unverified native code.
    // ELF magic/class, endianness, type, machine and version are structural
    // checks, not proof of loader compatibility.
    let (class, machine) = match arch {
        "x86_64" => (2, 62u16),
        "x86" => (1, 3),
        "aarch64" => (2, 183),
        _ => bail!("Unsupported explicit Linux runtime target architecture"),
    };
    let mut head = [0u8; 24];
    File::open(path)?.read_exact(&mut head)?;
    ensure!(
        &head[..4] == b"\x7fELF"
            && head[4] == class
            && head[5] == 1
            && head[6] == 1
            && u16::from_le_bytes(head[16..18].try_into()?) == 3
            && u16::from_le_bytes(head[18..20].try_into()?) == machine
            && u32::from_le_bytes(head[20..24].try_into()?) == 1,
        "Local runtime override is not a shared ELF object of the target Linux architecture"
    );
    Ok(())
}
/// Called by the PDF and media crates' build.rs, covering both final binaries.
/// Windows runtimes and Linux GNU PDFium are selected by Cargo TARGET.
pub fn cargo_provision(runtime: Runtime) -> Result<()> {
    // Ensure builds do not rerun because arbitrary source/library files change.
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CARGO_CFG_TARGET_OS");
    println!("cargo:rerun-if-env-changed=CARGO_CFG_TARGET_ARCH");
    println!("cargo:rerun-if-env-changed=CARGO_CFG_TARGET_ENV");
    let runtime = match (env::var("CARGO_CFG_TARGET_OS").as_deref(), runtime) {
        (Ok("windows"), Runtime::Pdfium | Runtime::Mpv) => runtime,
        (Ok("linux"), Runtime::Pdfium) => Runtime::PdfiumLinux,
        _ => return Ok(()),
    };
    for key in [
        "LIT_NATIVE_RUNTIME_CACHE",
        "LIT_NATIVE_RUNTIME_OFFLINE",
        "LIT_NATIVE_RUNTIME_SKIP",
        runtime.override_var(),
    ] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    let package = env::var("CARGO_PKG_NAME")?;
    let profile = profile_dir(
        Path::new(&env::var_os("OUT_DIR").context("Missing Cargo OUT_DIR")?),
        &package,
    )?;
    // Cargo may independently configure its intermediate build directory. If
    // an explicit absolute target-dir disagrees with the verified OUT_DIR
    // ancestor, refuse to stage DLLs in an unrelated intermediate directory.
    if let Some(target) = env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        let target = target
            .canonicalize()
            .context("Configured Cargo target directory unavailable")?;
        ensure!(profile.starts_with(&target),"Separate Cargo build-dir is not supported for runtime provisioning; use normal Cargo target-dir layout");
    }

    if flag("LIT_NATIVE_RUNTIME_SKIP")? {
        println!("cargo:warning={} provisioning explicitly skipped for developer checks only; runtime may be missing", runtime.label());
        return Ok(());
    }
    let arch = env::var("CARGO_CFG_TARGET_ARCH")?;
    if let Some(path) = env::var_os(runtime.override_var()) {
        let selected = local_override(runtime, path.into(), &arch)?;
        println!("cargo:rerun-if-changed={}", selected.display());
        println!("cargo:warning={} explicit local runtime override; no pinned copy/notice set installed or overwritten. Keep {} set when launching. Not a verified redistributable runtime.", runtime.label(),runtime.override_var());
        return Ok(());
    }
    ensure!(arch == "x86_64",
        "Pinned native runtime is x64 only; select a compatible local {} or explicit developer skip",runtime.override_var());
    if runtime == Runtime::PdfiumLinux {
        ensure!(env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu"),
            "Pinned Linux PDFium requires a GNU libc target; select a compatible local {} or explicit developer skip",runtime.override_var());
    }
    let cache = match env::var_os("LIT_NATIVE_RUNTIME_CACHE") {
        Some(p) => {
            let p = PathBuf::from(p);
            ensure!(p.is_absolute(), "LIT_NATIVE_RUNTIME_CACHE must be absolute");
            p
        }
        None => profile
            .parent()
            .context("Cargo target parent missing")?
            .join(".litshop-native-cache"),
    };
    let offline = flag("LIT_NATIVE_RUNTIME_OFFLINE")?
        || matches!(env::var("CARGO_NET_OFFLINE").as_deref(), Ok("true" | "1"));
    provision(runtime, &profile, &cache, offline).with_context(|| {
        format!(
            "{} (pinned runtime; check HTTPS access or verified offline cache)",
            runtime.label()
        )
    })?;
    // Cargo detects deleted/changed DLLs, notices and receipts on the next
    // build without forcing every ordinary no-change build to recompile.
    let members = runtime.members()?;
    for name in runtime.runtime_members(&members).keys() {
        println!("cargo:rerun-if-changed={}", profile.join(name).display());
    }
    for name in runtime.notices(&members).keys() {
        println!(
            "cargo:rerun-if-changed={}",
            profile.join(runtime.notice_dir()).join(name).display()
        );
    }
    println!(
        "cargo:rerun-if-changed={}",
        profile.join(runtime.reference()).display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{write::GzEncoder, Compression};
    use zip::{write::SimpleFileOptions, ZipWriter};

    #[test]
    fn target_profile_layouts_and_unsafe_paths() {
        let dir = tempfile::tempdir().unwrap();
        for layout in [
            "custom-target/x86_64-pc-windows-gnu/release/build/litshop-pdf/0123456789abcdef/out",
            "custom-target/debug/build/litshop-pdf-0123456789abcdef/out",
        ] {
            let out = dir.path().join(layout);
            fs::create_dir_all(&out).unwrap();
            let expected = if layout.contains("release") {
                dir.path()
                    .join("custom-target/x86_64-pc-windows-gnu/release")
            } else {
                dir.path().join("custom-target/debug")
            };
            assert_eq!(
                profile_dir(&out, "litshop-pdf").unwrap(),
                expected.canonicalize().unwrap()
            );
            assert!(profile_dir(&out, "litshop-media").is_err());
        }
        for raw in [
            "../escape",
            "/absolute",
            "a\\b",
            "C:/drive",
            "a/../b",
            "CON.txt",
            "a./b",
            "//a",
            "a//b",
            "x:ads",
        ] {
            assert!(member_name(raw.as_bytes(), false).is_err(), "{raw}");
        }
        assert_eq!(
            member_name(b"./include/mpv/client.h", false).unwrap(),
            "include/mpv/client.h"
        );
        assert!(https_release_host(
            &reqwest::Url::parse("https://release-assets.githubusercontent.com/file?q=x").unwrap()
        ));
        for url in [
            "http://github.com/a",
            "https://github.com.evil.test/a",
            "https://a:secret@github.com/x",
            "https://github.com:8080/a",
        ] {
            assert!(!https_release_host(&reqwest::Url::parse(url).unwrap()));
        }
    }
    #[test]
    fn offline_cache_missing_corrupt_and_existing_custom_no_clobber() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("profile");
        let cache = dir.path().join("cache");
        fs::create_dir(&profile).unwrap();
        let error = provision(Runtime::Pdfium, &profile, &cache, true).unwrap_err();
        assert!(format!("{error:#}").contains("Offline runtime cache missing"));
        assert!(!profile.join("pdfium.dll").exists());
        let archive = cache.join(Runtime::Pdfium.archive_name());
        fs::write(&archive, b"not an archive").unwrap();
        let error = provision(Runtime::Pdfium, &profile, &cache, true).unwrap_err();
        assert!(format!("{error:#}").contains("cache archive is damaged"));
        assert_eq!(fs::read(&archive).unwrap(), b"not an archive");
        assert!(!profile.join("pdfium.dll").exists());
        // Never replace a custom/unrelated user DLL, even with a clean cache.
        fs::write(profile.join("pdfium.dll"), b"owner custom").unwrap();
        assert!(provision(Runtime::Pdfium, &profile, &cache, true).is_err());
        assert_eq!(
            fs::read(profile.join("pdfium.dll")).unwrap(),
            b"owner custom"
        );
        assert!(!profile.join(Runtime::Pdfium.notice_dir()).exists());
        assert!(local_override(Runtime::Pdfium, profile.clone(), "x86_64").is_err());
        let mut pe = vec![0u8; 128];
        pe[..2].copy_from_slice(b"MZ");
        pe[60..64].copy_from_slice(&64u32.to_le_bytes());
        pe[64..68].copy_from_slice(b"PE\0\0");
        pe[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
        pe[86..88].copy_from_slice(&0x2000u16.to_le_bytes());
        pe[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
        fs::write(profile.join("pdfium.dll"), pe).unwrap();
        assert_eq!(
            local_override(Runtime::Pdfium, profile.clone(), "x86_64").unwrap(),
            profile.join("pdfium.dll")
        );
        assert!(local_override(Runtime::Pdfium, profile.clone(), "aarch64").is_err());
    }
    fn zip_fixture(path: &Path, entries: &[(&str, &[u8])], link: bool) {
        let mut zip = ZipWriter::new(File::create(path).unwrap());
        for (name, bytes) in entries {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(bytes).unwrap();
        }
        if link {
            zip.add_symlink("a.dll", "../escape", SimpleFileOptions::default())
                .unwrap();
        }
        zip.finish().unwrap();
    }
    #[test]
    fn zip_exact_members_traversal_link_duplicate_missing_and_digest() {
        let dir = tempfile::tempdir().unwrap();
        let expected = BTreeMap::from([("a.dll".into(), digest_bytes(b"pinned"))]);
        for (i, (entries, link)) in [
            (vec![("a.dll", b"pinned".as_slice())], false),
            (vec![("../escape", b"pinned".as_slice())], false),
            (vec![], true),
            (
                vec![
                    ("a.dll", b"pinned".as_slice()),
                    ("A.DLL", b"pinned".as_slice()),
                ],
                false,
            ),
            (vec![], false),
            (vec![("a.dll", b"forged".as_slice())], false),
            (
                vec![
                    ("a.dll", b"pinned".as_slice()),
                    ("extra.txt", b"more".as_slice()),
                ],
                false,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let archive = dir.path().join(format!("{i}.zip"));
            let stage = dir.path().join(format!("stage{i}"));
            fs::create_dir(&stage).unwrap();
            zip_fixture(&archive, &entries, link);
            let result = extract_mpv(&archive, &stage, &expected);
            assert_eq!(result.is_ok(), i == 0, "case {i}: {result:?}");
            assert!(!dir.path().join("escape").exists());
            if i == 0 {
                check_tree(&stage, &expected).unwrap();
            }
        }
    }
    fn tar_fixture(path: &Path, kind: tar::EntryType, name: &str, body: &[u8]) {
        let enc = GzEncoder::new(File::create(path).unwrap(), Compression::default());
        let mut builder = tar::Builder::new(enc);
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(kind);
        header.set_mode(0o644);
        header.set_size(body.len() as u64);
        // Write a raw fixture name so the test can construct a path that a
        // correct tar builder would itself refuse to create.
        header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
        if kind.is_symlink() {
            header.set_link_name("../escape").unwrap();
        }
        header.set_cksum();
        builder.append(&header, body).unwrap();
        builder.into_inner().unwrap().finish().unwrap();
    }
    #[test]
    fn tar_valid_and_traversal_link_or_missing_members() {
        let dir = tempfile::tempdir().unwrap();
        let expected = BTreeMap::from([("bin/pdfium.dll".into(), digest_bytes(b"pinned"))]);
        for (i, (kind, name, body)) in [
            (
                tar::EntryType::Regular,
                "bin/pdfium.dll",
                b"pinned".as_slice(),
            ),
            (tar::EntryType::Regular, "../escape", b"pinned".as_slice()),
            (tar::EntryType::Symlink, "bin/pdfium.dll", b"".as_slice()),
            (
                tar::EntryType::Regular,
                "include/header.h",
                b"not a DLL".as_slice(),
            ),
            (
                tar::EntryType::Regular,
                "bin/pdfium.dll",
                b"forged".as_slice(),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let archive = dir.path().join(format!("{i}.tgz"));
            let stage = dir.path().join(format!("stage{i}"));
            fs::create_dir(&stage).unwrap();
            tar_fixture(&archive, kind, name, body);
            let result = extract_pdf(&archive, &stage, &expected);
            assert_eq!(result.is_ok(), i == 0, "case {i}: {result:?}");
            assert!(!dir.path().join("escape").exists());
            if i == 0 {
                check_tree(&stage, &expected).unwrap();
            }
        }
    }
    #[cfg(unix)]
    #[test]
    fn reject_linked_cache_and_output() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("profile");
        let cache = dir.path().join("cache");
        fs::create_dir(&profile).unwrap();
        fs::create_dir(&cache).unwrap();
        fs::write(dir.path().join("unrelated"), b"preserve").unwrap();
        symlink(dir.path().join("unrelated"), profile.join("pdfium.dll")).unwrap();
        assert!(provision(Runtime::Pdfium, &profile, &cache, true).is_err());
        assert_eq!(fs::read(dir.path().join("unrelated")).unwrap(), b"preserve");
        fs::remove_file(profile.join("pdfium.dll")).unwrap();
        symlink(
            dir.path().join("unrelated"),
            cache.join(Runtime::Pdfium.archive_name()),
        )
        .unwrap();
        assert!(provision(Runtime::Pdfium, &profile, &cache, true).is_err());
        assert_eq!(fs::read(dir.path().join("unrelated")).unwrap(), b"preserve");
    }
    #[test]
    fn linux_pdfium_structural_override_and_offline_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("profile");
        let cache = dir.path().join("cache");
        fs::create_dir(&profile).unwrap();
        let runtime = Runtime::PdfiumLinux;
        assert_eq!(runtime.members().unwrap().len(), 22);
        assert!(!profile.join("libpdfium.so").exists());
        assert!(format!(
            "{:#}",
            provision(runtime, &profile, &cache, true).unwrap_err()
        )
        .contains("Offline runtime cache missing"));
        fs::write(cache.join(runtime.archive_name()), b"wrong archive").unwrap();
        assert!(provision(runtime, &profile, &cache, true).is_err());
        assert!(!profile.join("libpdfium.so").exists());
        let mut elf = [0u8; 64];
        elf[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        elf[16..18].copy_from_slice(&3u16.to_le_bytes());
        elf[18..20].copy_from_slice(&62u16.to_le_bytes());
        elf[20..24].copy_from_slice(&1u32.to_le_bytes());
        let so = profile.join("libpdfium.so");
        fs::write(&so, elf).unwrap();
        assert_eq!(
            local_override(runtime, profile.clone(), "x86_64").unwrap(),
            so
        );
        assert!(local_override(runtime, profile.clone(), "aarch64").is_err());
        assert!(local_override(Runtime::Pdfium, so.clone(), "x86_64").is_err());
        assert!(provision(runtime, &profile, &cache, true).is_err());
        assert_eq!(fs::read(&so).unwrap(), elf);
        assert!(!profile.join(runtime.notice_dir()).exists());
    }

    /// Offline acceptance with the exact custodian-provided official archive.
    /// No network requests or execution of the downloaded library.
    #[test]
    #[ignore = "requires the verified official Linux x64 archive"]
    fn official_pinned_linux_pdfium_provision_and_offline_reuse() {
        let archive = PathBuf::from(
            env::var_os("LIT_TEST_LINUX_PDFIUM_ARCHIVE")
                .expect("set LIT_TEST_LINUX_PDFIUM_ARCHIVE"),
        );
        let runtime = Runtime::PdfiumLinux;
        check_file(&archive, runtime.archive_sha(), MAX_ARCHIVE).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        let profile = dir.path().join("profile");
        fs::create_dir(&cache).unwrap();
        fs::create_dir(&profile).unwrap();
        fs::copy(archive, cache.join(runtime.archive_name())).unwrap();
        provision(runtime, &profile, &cache, true).unwrap();
        check_file(&profile.join("libpdfium.so"), runtime.dll_sha(), MAX_MEMBER).unwrap();
        validate_linux_so(&profile.join("libpdfium.so"), "x86_64").unwrap();
        let members = runtime.members().unwrap();
        check_tree(
            &profile.join(runtime.notice_dir()),
            &runtime.notices(&members),
        )
        .unwrap();
        assert!(profile.join(runtime.reference()).is_file());
        // Reuse exact installed members even when there is no archive/cache.
        fs::remove_dir_all(&cache).unwrap();
        provision(runtime, &profile, &cache, true).unwrap();
        assert!(!cache.exists());
        // Changed output cannot be silently overwritten or repaired.
        fs::write(profile.join("libpdfium.so"), b"changed").unwrap();
        assert!(provision(runtime, &profile, &cache, true).is_err());
        assert_eq!(fs::read(profile.join("libpdfium.so")).unwrap(), b"changed");
    }

    /// Opt-in actual upstream network/verified-cache acceptance, never executes
    /// downloaded code. External evidence path must already be explicitly set.
    #[test]
    #[ignore = "downloads pinned Windows runtime assets; run explicitly"]
    fn official_pinned_runtime_provision_and_offline_reuse() {
        let root = PathBuf::from(
            env::var_os("LITSHOP_RUNTIME_TEST_ROOT").expect("select external proof directory"),
        );
        assert!(root.is_absolute());
        fs::create_dir_all(&root).unwrap();
        let cache = root.join("cache");
        let profile = root.join("profile");
        let second = root.join("offline-profile");
        fs::create_dir_all(&profile).unwrap();
        fs::create_dir_all(&second).unwrap();
        for runtime in [Runtime::Pdfium, Runtime::Mpv] {
            provision(runtime, &profile, &cache, false).unwrap();
            check_file(
                &cache.join(runtime.archive_name()),
                runtime.archive_sha(),
                MAX_ARCHIVE,
            )
            .unwrap();
            let members = runtime.members().unwrap();
            check_tree(
                &profile.join(runtime.notice_dir()),
                &runtime.notices(&members),
            )
            .unwrap();
            for (name, sha) in runtime.runtime_members(&members) {
                check_file(&profile.join(name), &sha, MAX_MEMBER).unwrap();
            }
            provision(runtime, &profile, &cache, true).unwrap();
            provision(runtime, &second, &cache, true).unwrap();
            check_file(&second.join(runtime.dll()), runtime.dll_sha(), MAX_MEMBER).unwrap();
            println!("{} verified archive {}, DLL {}, and all notices; independent offline cache reuse passed",runtime.label(),runtime.archive_sha(),runtime.dll_sha());
        }
    }
}
