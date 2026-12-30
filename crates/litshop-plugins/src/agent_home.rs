//! Opt-in, application-owned per-profile authentication state. This is not an
//! OS sandbox and does not copy credentials from the user's real HOME.
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::fs;
use crate::agent_profiles::AgentProfile;

fn plain_directory(path: &Path) -> Result<()> {
    let m = fs::symlink_metadata(path).context("Inspect private Agent state directory")?;
    ensure!(m.is_dir() && !m.file_type().is_symlink(), "Agent state directory is not an ordinary directory");
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(m.file_attributes() & 0x400 == 0, "Agent state directory is a reparse point");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        ensure!(m.uid() == unsafe { libc::geteuid() } && m.permissions().mode() & 0o077 == 0,
            "Agent state directory is not private to the local account");
    }
    Ok(())
}

fn create_private(path: &Path) -> Result<()> {
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    match builder.create(path) {
        Ok(()) => {},
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {},
        Err(e) => return Err(e).context("Create private Agent state directory"),
    }
    plain_directory(path)
}

fn home_key(profile: &AgentProfile, launch_fingerprint: &str) -> Result<String> {
    profile.validate()?;
    ensure!(!launch_fingerprint.is_empty() && launch_fingerprint.len() <= 8192, "Missing reviewed Agent launch identity");
    let mut h = Sha256::new();
    h.update(b"litshop-agent-home-v1\0");
    h.update(serde_json::to_vec(&(profile.id.as_str(), &profile.program, &profile.launch_args()?, launch_fingerprint))?);
    Ok(format!("{:x}", h.finalize()))
}

/// Must be called only after the explicit launch review has been approved and
/// revalidated. The state is bound to profile ID, program/arguments and the
/// reviewed executable/adapter identity, never a user-supplied HOME path.
pub(crate) fn prepare_agent_home(profile: &AgentProfile, launch_fingerprint: &str, device_base: &Path) -> Result<PathBuf> {
    ensure!(profile.persistent_auth_home, "Persistent Agent state was not enabled");
    ensure!(device_base.is_absolute() && device_base.is_dir(), "Device configuration directory unavailable");
    let m = fs::symlink_metadata(device_base)?;
    ensure!(!m.file_type().is_symlink(), "Device configuration directory is a link");
    #[cfg(windows)] {
        use std::os::windows::fs::MetadataExt;
        ensure!(m.file_attributes() & 0x400 == 0, "Device configuration directory is a reparse point");
    }
    let base = device_base.join("agent-auth");
    create_private(&base)?;
    let home = base.join(home_key(profile, launch_fingerprint)?);
    create_private(&home)?;
    for name in ["config", "cache", "data"] { create_private(&home.join(name))?; }
    ensure!(home.canonicalize()?.starts_with(base.canonicalize()?), "Agent state directory escaped its parent");
    Ok(home)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn isolate_profiles_and_identity_without_copying_home() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut p = AgentProfile::new("Test".into(), tmp.path().join("agent.exe"))?;
        assert!(prepare_agent_home(&p, "reviewed", tmp.path()).is_err());
        p.persistent_auth_home = true;
        let a = prepare_agent_home(&p, "reviewed", tmp.path())?;
        fs::write(a.join("fixture"), b"synthetic")?;
        assert_eq!(prepare_agent_home(&p, "reviewed", tmp.path())?, a);
        assert_ne!(prepare_agent_home(&p, "changed adapter", tmp.path())?, a);
        let mut q = p.clone(); q.id = "different-profile".into();
        assert_ne!(prepare_agent_home(&q, "reviewed", tmp.path())?, a);
        q = p.clone(); q.args.push("--new-option".into());
        assert_ne!(prepare_agent_home(&q, "reviewed", tmp.path())?, a);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn reject_symlink_and_shared_directory() -> Result<()> {
        use std::os::unix::{fs::symlink, fs::PermissionsExt};
        let tmp = tempfile::tempdir()?;
        let mut p = AgentProfile::new("Test".into(), tmp.path().join("agent"))?;
        p.persistent_auth_home = true;
        let base = tmp.path().join("agent-auth");
        let elsewhere = tmp.path().join("unrelated");
        fs::create_dir(&elsewhere)?;
        symlink(&elsewhere, &base)?;
        assert!(prepare_agent_home(&p, "reviewed", tmp.path()).is_err());
        fs::remove_file(&base)?;
        fs::create_dir(&base)?;
        fs::set_permissions(&base, fs::Permissions::from_mode(0o755))?;
        assert!(prepare_agent_home(&p, "reviewed", tmp.path()).is_err());
        Ok(())
    }
}
