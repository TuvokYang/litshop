//! Operation-local physical witness for an owned private import stage.
//! This is not a cryptographic proof of filesystem immutability. The worker
//! independently verifies every logical payload/history SHA; the owner must
//! recheck this exact witness immediately before durable publication, and
//! independently full-verify the renamed destination before exposing a clean
//! projection. Unknown systems never reuse a worker inventory.
use super::*;

const MAX_ENTRIES: usize = 8192;
const MAX_PATH_BYTES: usize = 2 * 1024 * 1024;
const MAX_DEPTH: usize = 48;

#[derive(Debug, PartialEq, Eq)]
struct Identity {
    directory: bool,
    device: u64,
    inode: u64,
    links: u64,
    size: u64,
    mode: u32,
    uid: u32,
    gid: u32,
    modified: (i64, i64),
    changed: (i64, i64),
    mount: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct TreeWitness {
    stage: Identity,
    parent: Identity,
    entries: BTreeMap<String, Identity>,
}

#[cfg(target_os = "linux")]
fn identity(path: &Path) -> Result<Option<Identity>> {
    use std::os::{fd::AsRawFd, unix::fs::{MetadataExt, OpenOptionsExt}};
    // O_PATH never opens a raced FIFO/device for I/O. Inspect the exact opened
    // inode and current non-following pathname, not a cached directory entry.
    let fd = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    let opened = fd.metadata()?;
    let current = fs::symlink_metadata(path)?;
    let mount_id = |fd: &File| -> Option<u64> {
        let mut stat = std::mem::MaybeUninit::<libc::statx>::zeroed();
        // SAFETY: statx receives a valid empty C string and writable struct,
        // tied to this owned O_PATH fd. No file bytes are altered.
        let rc = unsafe {
            libc::statx(fd.as_raw_fd(), c"".as_ptr(),
                libc::AT_EMPTY_PATH | libc::AT_SYMLINK_NOFOLLOW,
                libc::STATX_MNT_ID, stat.as_mut_ptr())
        };
        if rc != 0 { return None; }
        // SAFETY: successful statx initialized the structure.
        let stat = unsafe { stat.assume_init() };
        (stat.stx_mask & libc::STATX_MNT_ID != 0).then_some(stat.stx_mnt_id)
    };
    let Some(mount) = mount_id(&fd) else { return Ok(None); };
    let from_metadata = |m: &fs::Metadata| -> Result<Identity> {
        ensure!(!m.file_type().is_symlink() && (m.is_dir() || m.is_file()),
            "unexpected file type in private import witness");
        ensure!(m.is_dir() || m.nlink() == 1, "linked file in private import witness");
        Ok(Identity {
            directory:m.is_dir(), device:m.dev(), inode:m.ino(), links:m.nlink(),
            size:m.len(), mode:m.mode(), uid:m.uid(), gid:m.gid(),
            modified:(m.mtime(),m.mtime_nsec()), changed:(m.ctime(),m.ctime_nsec()), mount,
        })
    };
    let opened = from_metadata(&opened)?;
    ensure!(opened == from_metadata(&current)?, "private import pathname changed during witness");
    // A same-inode bind mount could change the pathname mount while preserving
    // ordinary stat fields. A fresh O_PATH handle must agree on mount ID too.
    let probe = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    ensure!(mount_id(&probe) == Some(mount)
        && from_metadata(&probe.metadata()?)? == opened,
        "private import pathname/mount changed during witness");
    Ok(Some(opened))
}

impl TreeWitness {
    #[cfg(not(target_os = "linux"))]
    pub(super) fn capture(_stage: &Path, _id: &str) -> Result<Option<Self>> {
        Ok(None)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn capture(stage: &Path, id: &str) -> Result<Option<Self>> {
        if !sparse::supports_import_stage_witness(stage, id) { return Ok(None); }
        let unit = stage.join("units").join(id);
        let parent = stage.join("units");
        let Some(stage_identity) = identity(stage)? else { return Ok(None); };
        let Some(parent_identity) = identity(&parent)? else { return Ok(None); };
        // TempDir's permissions isolate ordinary other users; this is not a
        // claim that a privileged or same-user adversary cannot change bytes.
        // SAFETY: geteuid has no arguments/effects.
        if !stage_identity.directory || stage_identity.uid != unsafe { libc::geteuid() }
            || stage_identity.mode & 0o077 != 0 {
            // Unknown permissions/ownership cannot establish a witness. The
            // first preparation uses the full writer-side hash instead; a
            // previously issued proof must reestablish its strict closure.
            return Ok(None);
        }
        ensure!(parent_identity.directory && parent_identity.device == stage_identity.device
            && parent_identity.mount == stage_identity.mount, "private import parent mount changed");
        let mut out=Self{stage:stage_identity,parent:parent_identity,entries:BTreeMap::new()};
        let mut bytes=0usize;
        if !out.walk(&unit,"",0,&mut bytes)? { return Ok(None); }
        ensure!(identity(stage)?.as_ref() == Some(&out.stage)
            && identity(&parent)?.as_ref() == Some(&out.parent),
            "private import root changed during witness");
        Ok(Some(out))
    }

    #[cfg(target_os = "linux")]
    fn walk(&mut self, path: &Path, relative: &str, depth: usize, bytes: &mut usize) -> Result<bool> {
        if depth > MAX_DEPTH || self.entries.len() >= MAX_ENTRIES { return Ok(false); }
        *bytes=bytes.saturating_add(relative.len());
        if *bytes > MAX_PATH_BYTES { return Ok(false); }
        let Some(entry) = identity(path)? else { return Ok(false); };
        ensure!(entry.device == self.stage.device && entry.mount == self.stage.mount,
            "nested mount in private import witness");
        let is_dir=entry.directory;
        ensure!(self.entries.insert(relative.to_owned(), entry).is_none(),
            "duplicate private import witness path");
        if is_dir {
            for next in fs::read_dir(path)? {
                let next=next?;
                let name=next.file_name();
                let name=name.to_str().context("non-UTF8 private import witness path")?;
                let child=if relative.is_empty(){name.to_owned()}else{format!("{relative}/{name}")};
                validate_relative(&child)?;
                if !self.walk(&next.path(), &child,depth+1,bytes)? { return Ok(false); }
            }
            ensure!(identity(path)?.as_ref() == self.entries.get(relative),
                "private import directory changed during witness");
        }
        Ok(true)
    }

    /// Keep each transferable worker proof small even if a unit has an
    /// exceptionally large packed history. The ordinary writer-side full
    /// verifier remains available without retaining this extra snapshot.
    pub(super) fn within_worker_budget(&self) -> bool {
        ["unit.meta","unit.head"].iter().all(|path|
            self.entries.get(*path).is_some_and(|entry| !entry.directory && entry.size <= 32 * 1024 * 1024))
    }

    /// Exact physical closure of the fully verified logical inventory. The
    /// native pack's checked committed sizes include both pack containers;
    /// no unreferenced paths or appended physical tails may ride the proof.
    pub(super) fn require_inventory(&self, physical: &BTreeMap<String, StoredFile>) -> Result<()> {
        // The native constructor creates these root directories, but the
        // pack writer removes empty ones when logical records become packed
        // (e.g. notes/ after a note). Only these exact known empty roots are
        // optional. Every actual directory and its presence remains covered
        // by the complete immutable transfer witness.
        let mut directories=BTreeSet::from([String::new()]);
        for path in ["attachments","notes","annotations","changes"] {
            if self.entries.get(path).is_some_and(|entry|entry.directory) {
                directories.insert(path.to_owned());
            }
        }
        for rel in physical.keys() {
            validate_relative(rel)?;
            let mut prefix=String::new();
            let mut components=rel.split('/').peekable();
            while let Some(component)=components.next() {
                if components.peek().is_none(){break;}
                if !prefix.is_empty(){prefix.push('/');}
                prefix.push_str(component);
                directories.insert(prefix.clone());
            }
        }
        ensure!(self.entries.len() == directories.len().checked_add(physical.len())
            .context("private import physical inventory overflow")?,
            "unexpected private import file/directory inventory");
        for (path,entry) in &self.entries {
            if entry.directory {
                ensure!(directories.contains(path), "unexpected directory in private import witness");
            } else {
                let expected=physical.get(path).context("unexpected file in private import witness")?;
                ensure!(entry.size == expected.size, "private import committed physical length differs");
            }
        }
        ensure!(directories.iter().all(|path|self.entries.get(path).is_some_and(|v|v.directory))
            && physical.keys().all(|path|self.entries.get(path).is_some_and(|v|!v.directory)),
            "private import physical closure differs");
        Ok(())
    }
}
