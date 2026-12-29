//! Nonblocking lifetime ownership of a native library writer.
use fs2::FileExt;
use std::{fs::File, io};

/// Own the acquired kernel lock, not merely an open file descriptor.
///
/// A concurrent POSIX fork/exec can temporarily retain a CLOEXEC descriptor
/// after this process closes its copy. flock is attached to the shared open
/// file description, so relying on close alone may transiently retain the
/// prior writer's lock. Release explicitly at owner teardown. Never retry,
/// steal, or release a lock on an unsuccessful acquisition.
pub(super) struct WriterLock(File);

impl WriterLock {
    pub(super) fn try_acquire(file: File) -> io::Result<Self> {
        FileExt::try_lock_exclusive(&file)?;
        Ok(Self(file))
    }
}

impl Drop for WriterLock {
    fn drop(&mut self) {
        // The file is still a fallback release on close. Drop cannot return
        // errors, and must not panic if the OS already closed this handle.
        let _ = FileExt::unlock(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Library;
    use anyhow::{anyhow, ensure, Result};
    use std::{fs::OpenOptions, path::Path, process::Command};

    fn open_lock_file(root: &Path) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join(".writer.lock"))
    }

    fn writer_denied(root: &Path) -> Result<()> {
        let e = match Library::open(root) {
            Ok(_) => return Err(anyhow!("second library writer unexpectedly acquired")),
            Err(e) => e,
        };
        ensure!(
            format!("{e:#}").contains("Library is already in use by another writer"),
            "unexpected failure instead of lock denial: {e:#}"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn explicit_release_after_connection_drop_with_inherited_descriptor() -> Result<()> {
        let td = tempfile::tempdir()?;
        let root = td.path();
        let mut lib = Library::open(root)?;
        let id = lib.create("writer lifetime")?;
        lib.add_note(&id, "committed before release")?;
        let expected = lib.load(&id)?;

        // A dup reproduces the shared open-file description inherited by a
        // forked child, without relying on scheduling or spawning unsafely.
        let inherited = lib._writer_lock.0.try_clone()?;
        writer_denied(root)?;
        drop(lib);
        let reopened = Library::open(root)?;
        ensure!(
            reopened.load(&id)? == expected,
            "committed authority differs"
        );
        reopened.verify_unit(&id)?;
        reopened.verify_index()?;

        // Releasing the old guard never allows concurrent writers while the
        // new guard is held, and closing the old duplicate cannot unlock it.
        writer_denied(root)?;
        drop(inherited);
        writer_denied(root)?;
        drop(reopened);
        let reopened_again = Library::open(root)?;
        ensure!(reopened_again.load(&id)? == expected);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn acquired_guard_releases_when_initialization_returns_error() -> Result<()> {
        let td = tempfile::tempdir()?;
        let root = td.path();

        // Control observation: dropping an ordinary locked File is not a
        // sufficient release while the description has a duplicate.
        let raw = open_lock_file(root)?;
        FileExt::try_lock_exclusive(&raw)?;
        let old_duplicate = raw.try_clone()?;
        drop(raw);
        ensure!(
            WriterLock::try_acquire(open_lock_file(root)?).is_err(),
            "fixture does not reproduce retained open-file-description lock"
        );
        drop(old_duplicate);

        fn fail_after_acquire(root: &Path, inherited: &mut Option<File>) -> Result<()> {
            let guard = WriterLock::try_acquire(open_lock_file(root)?)?;
            *inherited = Some(guard.0.try_clone()?);
            anyhow::bail!("synthetic initialization failure after lock")
        }
        let mut inherited = None;
        let failure = fail_after_acquire(root, &mut inherited).unwrap_err();
        ensure!(failure
            .to_string()
            .contains("synthetic initialization failure"));
        let reacquired = WriterLock::try_acquire(open_lock_file(root)?)?;
        ensure!(WriterLock::try_acquire(open_lock_file(root)?).is_err());
        drop(inherited);
        drop(reacquired);
        let _final = WriterLock::try_acquire(open_lock_file(root)?)?;
        Ok(())
    }

    #[test]
    fn independent_process_lock_probe() -> Result<()> {
        // Called explicitly by the process-level test below; inert during
        // ordinary suite execution. The exact fixture is unique per parent.
        let Some(root) = std::env::var_os("LIT_TEST_WRITER_GUARD_ROOT") else {
            return Ok(());
        };
        let root = Path::new(&root);
        match std::env::var("LIT_TEST_WRITER_GUARD_EXPECT")?.as_str() {
            "busy" => writer_denied(root)?,
            "free" => {
                let lib = Library::open(root)?;
                let items = lib.list()?;
                ensure!(items.len() == 1 && items[0].title == "process lock fixture");
                lib.verify_unit(&items[0].id)?;
                lib.verify_index()?;
            }
            _ => anyhow::bail!("unexpected writer guard child mode"),
        }
        Ok(())
    }

    #[test]
    fn separate_process_rejects_live_writer_then_reopens_exact_authority() -> Result<()> {
        let td = tempfile::tempdir()?;
        let root = td.path();
        let mut lib = Library::open(root)?;
        let id = lib.create("process lock fixture")?;
        let probe = |mode: &str| -> Result<()> {
            let output = Command::new(std::env::current_exe()?)
                .args([
                    "--exact",
                    "writer_lock::tests::independent_process_lock_probe",
                    "--nocapture",
                ])
                .env("LIT_TEST_WRITER_GUARD_ROOT", root)
                .env("LIT_TEST_WRITER_GUARD_EXPECT", mode)
                .output()?;
            ensure!(
                output.status.success(),
                "writer guard child {mode} failed: {} {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            // Refuse a false success from a wrong test filter (0 tests).
            ensure!(
                String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "writer guard child did not execute exact test"
            );
            Ok(())
        };

        probe("busy")?;
        lib.add_note(&id, "original writer retained authority")?;
        let expected = lib.load(&id)?;
        drop(lib);
        probe("free")?;
        let lib = Library::open(root)?;
        ensure!(lib.load(&id)? == expected);
        Ok(())
    }

    #[test]
    fn private_import_stage_owns_the_same_exclusive_guard() -> Result<()> {
        let td = tempfile::tempdir()?;
        let lib = Library::open(td.path())?;
        let stage = lib.begin_import_unit("private lock fixture")?;
        let unit = stage.unit_path()?;
        let root = unit.parent().unwrap().parent().unwrap();
        let probe = open_lock_file(root)?;
        ensure!(
            FileExt::try_lock_exclusive(&probe).is_err(),
            "private import stage is not protected by the same kernel lock"
        );
        drop(probe);
        let root = root.to_path_buf();
        drop(stage);
        ensure!(
            !root.exists(),
            "private stage not disposed after lock release"
        );
        Ok(())
    }
}
