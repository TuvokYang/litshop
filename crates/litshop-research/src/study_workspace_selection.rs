//! Private, device-local workspace binding. The `workspace` entry is either the
//! legacy owned directory or a regular, owner-only descriptor; never a symlink.
//! It is not part of StudySnapshot, task inputs, result archives or WebDAV manifests.
use super::*;
use litshop_plugins::agent_profiles::AgentProfile;

const MAX_BINDING_BYTES: u64 = 64 * 1024;

pub(super) fn initial_bindings(roles: &[(StudyAgentRole, AgentProfile)]) -> Result<Vec<StudyAgentBinding>> {
    ensure!(roles.len() <= StudyAgentRole::SELECTABLE.len(), "too many initial role selections");
    let mut bindings = Vec::with_capacity(roles.len());
    for (role, p) in roles {
        p.validate()?;
        ensure!(role.allows_profile(p), "profile is ineligible for the selected role");
        ensure!(!bindings.iter().any(|b: &StudyAgentBinding| b.role == *role), "duplicate initial role selection");
        // The name is an owner-facing alias; retain the complete profile name as
        // a separate hint. Prefix the role so a single profile can fill all five.
        let role_label = match role {
            StudyAgentRole::Coordinator => "协调", StudyAgentRole::Executor => "执行",
            StudyAgentRole::Verifier => "验证", StudyAgentRole::Writer => "写作",
            StudyAgentRole::Reviewer => "审查", StudyAgentRole::Researcher => "研究器", StudyAgentRole::Custom => bail!("unsupported initial role"),
        };
        let mut name = format!("{role_label} · {}", p.name.trim());
        if name.len() > 128 { let mut n = 128; while !name.is_char_boundary(n) { n -= 1; } name.truncate(n); }
        let binding = StudyAgentBinding {
            id: Uuid::new_v4().to_string(), revision: 1, role: *role, name: name.trim_end().into(),
            profile_id: p.id.clone(), profile_name_hint: p.name.clone(), retired: false,
            purpose: String::new(), preferred: true,
        };
        binding.validate()?;
        bindings.push(binding);
    }
    Ok(bindings)
}

/// Check the existing directory or its immediate parent before creating a
/// project base. A rejected choice must not create files inside that choice.
pub(super) fn preflight(path: &Path, base: &Path, library: &Path) -> Result<()> {
    check_absolute(base)?;
    validate_disjoint(path, library)?;
    ensure!(path.file_name().is_some() && path.to_str().is_some(), "unsupported workspace path");
    ensure!(!path.starts_with(base) && !base.starts_with(path), "workspace overlaps study controls");
    match fs::symlink_metadata(path) {
        Ok(_) => validate_disjoint(base, path)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            canonical_directory(path.parent().context("workspace needs an existing parent")?)?;
        }
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

pub(super) fn boundaries(path: &Path, base: &Path, library: &Path) -> Result<()> {
    ensure!(path.file_name().is_some(), "a filesystem root cannot be a study workspace");
    validate_disjoint(path, library)?;
    validate_disjoint(path, base)?;
    // Projects can also be created under a different explicit base. Refuse a
    // directory nested inside one of their UUID-named control trees.
    for ancestor in path.ancestors().filter(|p| p.file_name().and_then(|n| n.to_str())
        .is_some_and(|n| check_uuid(n).is_ok())) {
        match fs::symlink_metadata(ancestor.join(LOCK_FILE)) {
            Ok(_) => bail!("workspace overlaps another study control directory"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

pub(super) struct Selected {
    path: PathBuf,
    id: Identity,
}

pub(super) fn select(path: &Path, base: &Path, library: &Path) -> Result<Selected> {
    boundaries(path, base, library)?;
    if let Err(e) = fs::symlink_metadata(path) {
        if e.kind() != std::io::ErrorKind::NotFound { return Err(e.into()) }
        let parent = path.parent().context("missing workspace parent")?;
        // The owner may choose one fresh leaf. Never recursively create an
        // arbitrarily typed path, write into existing contents, or clear them.
        canonical_directory(parent)?;
        private_dir(path)?;
        sync_directory(parent)?;
    }
    let path = canonical_directory(path)?;
    boundaries(&path, base, library)?;
    Ok(Selected { id: path_identity(&path, true)?, path })
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HostBinding {
    schema: u32, project_id: String, root_id: Identity, lock_id: Identity,
    workspace_id: Identity, path: PathBuf,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored { sha256: String, binding: HostBinding }
fn digest_binding(data: &HostBinding) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(data)?)))
}
impl Selected {
    pub(super) fn record(&self, root: &Path, lock_id: Identity) -> Result<()> {
        let binding = HostBinding {
            schema: 1, project_id: root.file_name().and_then(|s| s.to_str()).context("invalid project root")?.into(),
            root_id: path_identity(root, true)?, lock_id, workspace_id: self.id, path: self.path.clone(),
        };
        let bytes = serde_json::to_vec(&Stored { sha256: digest_binding(&binding)?, binding })?;
        ensure!(bytes.len() as u64 <= MAX_BINDING_BYTES, "study workspace binding too large");
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; options.mode(0o600); }
        let target = root.join(WORKSPACE_DIR);
        let mut file = options.open(&target)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        ensure!(file_identity(&file, false)? == path_identity(&target, false)?, "workspace binding replaced");
        Ok(())
    }
}

pub(super) fn resolve(root: &Path, library: &Path, lock_id: Identity) -> Result<(PathBuf, Identity, Option<Identity>)> {
    let target = root.join(WORKSPACE_DIR);
    let meta = fs::symlink_metadata(&target)?;
    no_link(&meta)?;
    if meta.is_dir() {
        let id = path_identity(&target, true)?;
        return Ok((target, id, None));
    }
    let (file, slot_id) = open_checked_file(&target, false)?;
    ensure!(file.metadata()?.len() <= MAX_BINDING_BYTES, "workspace binding too large");
    let mut bytes = Vec::new();
    file.take(MAX_BINDING_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_BINDING_BYTES, "workspace binding too large");
    let stored: Stored = serde_json::from_slice(&bytes).context("invalid local workspace binding")?;
    let b = stored.binding;
    ensure!(b.schema == 1 && stored.sha256 == digest_binding(&b)?
        && root.file_name().and_then(|s| s.to_str()) == Some(b.project_id.as_str())
        && b.root_id == path_identity(root, true)? && b.lock_id == lock_id, "workspace binding does not belong to this project");
    boundaries(&b.path, root.parent().context("missing study base")?, library)?;
    let path = canonical_directory(&b.path)?;
    ensure!(path == b.path && path_identity(&path, true)? == b.workspace_id
        && path_identity(&target, false)? == slot_id, "selected workspace has moved or changed identity");
    Ok((path, b.workspace_id, Some(slot_id)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_initial_selections_one_atomic_generation_no_grants_or_private_paths_in_snapshot() -> Result<()> {
        let temp = tempfile::tempdir_in(std::env::current_dir()?)?;
        let dir = temp.path().canonicalize()?;
        let library = dir.join("library");
        let base = dir.join("studies");
        let workspace = dir.join("existing-owner-work");
        private_dir(&library)?;
        private_dir(&workspace)?;
        fs::write(workspace.join("existing.txt"), b"existing source")?;
        let p = AgentProfile::new("My model".into(), dir.join("private-agent-program"))?;
        let roles: Vec<_> = StudyAgentRole::SELECTABLE.iter().map(|r| (*r,p.clone())).collect();
        let project = StudyProject::create_configured(&base, &library, "研究", "", Some(&workspace), &roles)?;
        assert_eq!(project.workspace(), workspace);
        let snapshot = project.snapshot()?;
        assert_eq!(snapshot.generation, 1);
        assert_eq!(snapshot.agent_bindings.len(), StudyAgentRole::SELECTABLE.len());
        assert!(snapshot.agent_bindings.iter().all(|b| b.preferred && b.revision == 1 && b.profile_id == p.id));
        let raw = fs::read_to_string(project.root().join(STATE_FILE))?;
        assert!(!raw.contains("existing-owner-work") && !raw.contains("private-agent-program"));
        assert_eq!(list_project_paths(&base, &library)?, vec![project.root()]);
        let reopened = StudyProject::open(project.root(), &library)?;
        assert_eq!(reopened.workspace(), workspace);
        assert_eq!(reopened.snapshot()?, snapshot);
        assert_eq!(fs::read_dir(&workspace)?.count(), 1);
        assert_eq!(fs::read(workspace.join("existing.txt"))?, b"existing source");
        #[cfg(target_os = "linux")]
        {
            use crate::study_workspace::{RelativePath, WorkspaceRights, WriteExpectation};
            assert!(reopened.review_workspace()?.approve(false, WorkspaceRights::ALL).is_err());
            assert_eq!(fs::read_dir(&workspace)?.count(), 1);
            let lease = reopened.review_workspace()?.approve(true, WorkspaceRights::ALL)?;
            assert_eq!(lease.read(&RelativePath::new("existing.txt")?, 0, 64)?.bytes, b"existing source");
            let write = lease.review_write(&RelativePath::new("new.txt")?, WriteExpectation::Missing, b"new work".to_vec())?;
            lease.apply_write(write, true)?;
            assert_eq!(fs::read(workspace.join("new.txt"))?, b"new work");
        }
        Ok(())
    }
    #[test]
    fn selected_leaf_creation_and_identity_replacement_preserve_original_metadata() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let parent = temp.path().canonicalize()?;
        let library = parent.join("library");
        let workspace = parent.join("new-workspace");
        private_dir(&library)?;
        let p = StudyProject::create_with_workspace(&parent.join("studies"),&library,"研究","",Some(&workspace))?;
        assert_eq!(fs::read_dir(&workspace)?.count(), 0);
        let snapshot = p.snapshot()?;
        fs::rename(&workspace, parent.join("moved-workspace"))?;
        private_dir(&workspace)?;
        assert!(p.revalidate().is_err());
        assert!(StudyProject::open(p.root(), &library).is_err());
        assert_eq!(StudyProject::recover_snapshot(p.root())?, snapshot);
        Ok(())
    }
    #[test]
    fn invalid_settings_never_publish_or_touch_workspace() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let parent = temp.path().canonicalize()?;
        let library = parent.join("library");
        let base = parent.join("studies");
        private_dir(&library)?; private_dir(&base)?;
        let custom = parent.join("new-workspace");
        let mut p = AgentProfile::new("Model".into(), parent.join("model"))?;
        let duplicate = [(StudyAgentRole::Writer,p.clone()),(StudyAgentRole::Writer,p.clone())];
        assert!(StudyProject::create_configured(&base,&library,"Study","",Some(&custom),&duplicate).is_err());
        p.roles.writer = false;
        assert!(StudyProject::create_configured(&base,&library,"Study","",Some(&custom),&[(StudyAgentRole::Writer,p)]).is_err());
        assert!(!custom.exists());
        let owner_dir = parent.join("owner-existing");
        private_dir(&owner_dir)?;
        let prospective_base = owner_dir.join("would-have-been-created");
        assert!(StudyProject::create_with_workspace(&prospective_base, &library, "Study", "", Some(&owner_dir)).is_err());
        assert_eq!(fs::read_dir(owner_dir)?.count(), 0);
        for rejected in [&base, &base.join("control"), &library, &library.join("unsafe"), &parent,
            &parent.join("missing/child"), Path::new("relative")] {
            assert!(StudyProject::create_with_workspace(&base,&library,"Study","",Some(rejected)).is_err(), "{rejected:?}");
        }
        #[cfg(unix)] {
            let alias = parent.join("alias"); std::os::unix::fs::symlink(&library,&alias)?;
            assert!(StudyProject::create_with_workspace(&base,&library,"Study","",Some(&alias.join("new"))).is_err());
            assert!(!library.join("new").exists());
        }
        let other = StudyProject::create(&parent.join("other-studies"), &library, "Other", "")?;
        for path in [other.root(), other.workspace(), &other.root().join("uncreated")] {
            assert!(StudyProject::create_with_workspace(&base,&library,"Study","",Some(path)).is_err());
        }
        assert!(list_project_paths(&base, &library)?.is_empty());
        Ok(())
    }
    #[test]
    fn copied_descriptor_cannot_bind_another_project_even_to_same_selected_folder() -> Result<()> {
        let temp = tempfile::tempdir()?; let parent = temp.path().canonicalize()?;
        let library = parent.join("library"); let base = parent.join("studies");
        private_dir(&library)?;
        let p = StudyProject::create_with_workspace(&base,&library,"One","",Some(&parent.join("one")))?;
        let q = StudyProject::create_with_workspace(&base,&library,"Two","",Some(&parent.join("two")))?;
        fs::copy(p.root().join(WORKSPACE_DIR),q.root().join(WORKSPACE_DIR))?;
        assert!(StudyProject::open(q.root(),&library).is_err());
        assert!(StudyProject::open(p.root(),&library).is_ok());
        Ok(())
    }
}
