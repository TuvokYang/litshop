//! Watch only Save As folders that the user explicitly opened as PDF sessions.
//! The monitor observes names/metadata, never imports files itself. The core
//! external session capture validates contents and ownership before any write.
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime},
};
type Fingerprint = Vec<(
    String,
    u64,
    Option<SystemTime>,
    Option<litshop_external::SaveFileIdentity>,
)>;

pub struct Monitor {
    folders: Arc<Mutex<BTreeMap<PathBuf, PathBuf>>>,
    stop: Arc<AtomicBool>,
    rx: mpsc::Receiver<PathBuf>,
}
fn fingerprint(folder: &Path) -> Option<Fingerprint> {
    let md = fs::symlink_metadata(folder).ok()?;
    if !md.is_dir() || md.file_type().is_symlink() {
        return None;
    }
    let mut files = Vec::new();
    for entry in fs::read_dir(folder).ok()? {
        let entry = entry.ok()?;
        let path = entry.path();
        if !path
            .extension()
            .and_then(|x| x.to_str())
            .is_some_and(|x| x.eq_ignore_ascii_case("pdf"))
        {
            continue;
        }
        let meta = fs::symlink_metadata(&path).ok()?;
        if !meta.is_file() || meta.file_type().is_symlink() {
            continue;
        }
        if files.len() >= 1024 {
            return None;
        }
        files.push((
            entry.file_name().to_string_lossy().into_owned(),
            meta.len(),
            meta.modified().ok(),
            litshop_external::save_file_identity(&path).ok().flatten(),
        ));
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Some(files)
}
impl Monitor {
    pub fn start() -> Self {
        let folders = Arc::new(Mutex::new(BTreeMap::<PathBuf, PathBuf>::new()));
        let worker_folders = folders.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let (tx, rx) = mpsc::sync_channel(128);
        std::thread::spawn(move || {
            let mut prior = BTreeMap::<PathBuf, Fingerprint>::new();
            let mut last_capture = BTreeMap::<PathBuf, Instant>::new();
            const FORCE_EVERY: Duration = Duration::from_secs(600);
            while !worker_stop.load(Ordering::Acquire) {
                let registered = worker_folders.lock().map(|m| m.clone()).unwrap_or_default();
                prior.retain(|path, _| registered.contains_key(path));
                last_capture.retain(|path, _| registered.contains_key(path));
                for (session, folder) in registered {
                    let Some(next) = fingerprint(&folder) else {
                        continue;
                    };
                    if next.is_empty() {
                        prior.insert(session, next);
                        continue;
                    }
                    // Metadata equality alone is not content identity. Force a
                    // full authorized capture scan periodically even on a
                    // same-size/same-mtime rewrite. A full scan still happens
                    // only through the Core capture validator.
                    let due = last_capture
                        .get(&session)
                        .is_none_or(|last| last.elapsed() >= FORCE_EVERY);
                    if !due && prior.get(&session) == Some(&next) {
                        continue;
                    }
                    if tx.try_send(session.clone()).is_ok() {
                        last_capture.insert(session.clone(), Instant::now());
                        prior.insert(session, next);
                    }
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        });
        Self { folders, stop, rx }
    }
    pub fn add(&self, session: &litshop_external::Session) {
        if let Ok(mut folders) = self.folders.lock() {
            folders.insert(session.session_dir.clone(), session.save_as_dir.clone());
        }
    }
    pub fn remove(&self, session: &Path) {
        if let Ok(mut folders) = self.folders.lock() {
            folders.remove(session);
        }
    }
    pub fn changed(&self) -> Vec<PathBuf> {
        self.rx.try_iter().collect()
    }
}
impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
