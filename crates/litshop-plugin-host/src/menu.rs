//! Declarative MenuManager subset. Only a native explicit review can execute a
//! menu action. Each registration/action uses a disposable worker process.
use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

const MENU_VERSION: u32 = 2;
const MAX_CATALOG: usize = 64 * 1024;
const MAX_REVIEW: usize = 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MenuEntry {
    pub id: String,
    pub target: String,
    pub label: String,
    /// Ancestor submenu labels (at most one in this initial adapter).
    pub groups: Vec<String>,
    /// Visibility hook runs only during explicitly reviewed invocation.
    pub visibility_hook: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<String>,
}
/// Native-bound read-only scalar result. IDs and revisions come from the
/// trusted selection projection, never from an executable plugin callback.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct UiValueRow {
    pub unit_id: String,
    pub revision: u64,
    pub value: Value,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct UiBatchResult {
    pub kind: String,
    pub entry_id: String,
    pub rows: Vec<UiValueRow>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MenuCatalog {
    pub version: u32,
    pub plugin_id: String,
    pub plugin_version: String,
    pub installed_authority_sha256: String,
    pub entries: Vec<MenuEntry>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MenuReviewUnit {
    pub id: String,
    pub revision: u64,
    pub title: String,
    pub manifest_sha256: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MenuReview {
    pub version: u32,
    pub library_root: PathBuf,
    pub library_identity: (u64, u64),
    pub plugin_id: String,
    pub plugin_version: String,
    pub installed_authority_sha256: String,
    pub catalog_sha256: String,
    pub entry: MenuEntry,
    pub units: Vec<MenuReviewUnit>,
    pub permissions: BTreeSet<String>,
    pub expires_unix: u64,
    pub nonce: String,
    pub review_sha256: String,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PendingReview {
    review_sha256: String,
    expires_unix: u64,
}
pub(super) enum WorkerPlan {
    Discover,
    Invoke {
        expected: MenuCatalog,
        entry_id: String,
    },
}
fn hash<T: Serialize>(domain: &[u8], v: &T) -> Result<String> {
    let mut h = Sha256::new();
    h.update(domain);
    h.update(serde_json::to_vec(v)?);
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}
fn sha(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}
fn label(s: &str) -> bool {
    !s.trim().is_empty()
        && s.len() <= 256
        && !s.chars().any(|c| {
            c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'<'|'>')
        })
}
fn target(s: &str) -> bool {
    matches!(
        s,
        "main/library/item" | "main/menubar/tools" | "main/library/column" | "itemPane/info/row"
    )
}
impl MenuEntry {
    pub fn is_value_provider(&self) -> bool {
        matches!(
            self.target.as_str(),
            "main/library/column" | "itemPane/info/row"
        )
    }
    fn valid_descriptor(&self) -> bool {
        if !self.is_value_provider() {
            return self.data_key.is_none() && self.position.is_none();
        }
        let Some(key) = &self.data_key else {
            return false;
        };
        self.groups.is_empty()
            && !self.visibility_hook
            && valid_component(key, 96)
            && match self.target.as_str() {
                "main/library/column" => {
                    self.id == format!("column.{key}") && self.position.is_none()
                }
                "itemPane/info/row" => {
                    self.id == format!("info.{key}")
                        && self.position.as_deref() == Some("afterCreators")
                }
                _ => false,
            }
    }
}
pub(super) fn bind_result(plan: &WorkerPlan, result: Value, context: &Value) -> Result<Value> {
    let WorkerPlan::Invoke { expected, entry_id } = plan else {
        bail!("unexpected provider result");
    };
    let entry = expected
        .entries
        .iter()
        .find(|e| &e.id == entry_id)
        .context("reviewed UI entry absent")?;
    if !entry.is_value_provider() {
        ensure!(
            result.is_null()
                || result.is_boolean()
                || result.is_number()
                || result.as_str().is_some_and(|v| v.len() <= 4096),
            "invalid native menu scalar result"
        );
        return Ok(result);
    }
    let selected = context["selection"]
        .as_array()
        .context("native selection missing")?;
    let values = result
        .as_array()
        .context("provider must return scalar array")?;
    ensure!(
        !selected.is_empty()
            && selected.len() <= 100
            && values.len() == selected.len()
            && serde_json::to_vec(values)?.len() <= 64 * 1024,
        "invalid provider batch size"
    );
    let mut rows = Vec::new();
    let mut ids = BTreeSet::new();
    for (item, value) in selected.iter().zip(values) {
        let id = item["nativeID"]
            .as_str()
            .context("missing native item identity")?;
        let revision = item["revision"]
            .as_u64()
            .context("missing native item revision")?;
        ensure!(
            valid_component(id, 128) && revision > 0 && ids.insert(id),
            "invalid or duplicate native provider selection"
        );
        ensure!(
            value.is_null()
                || value.is_boolean()
                || value.is_number()
                || value.as_str().is_some_and(|v| v.len() <= 512
                    && !v.chars().any(|c| c.is_control()
                        || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))),
            "provider value is not bounded plain scalar"
        );
        rows.push(UiValueRow {
            unit_id: id.to_owned(),
            revision,
            value: value.clone(),
        });
    }
    Ok(serde_json::to_value(UiBatchResult {
        kind: if entry.target == "main/library/column" {
            "column"
        } else {
            "info_row"
        }
        .into(),
        entry_id: entry_id.clone(),
        rows,
    })?)
}
impl MenuCatalog {
    fn validate(&self, plugin: &InstalledPlugin) -> Result<()> {
        ensure!(
            self.version == MENU_VERSION
                && self.plugin_id == plugin.manifest.id
                && self.plugin_version == plugin.manifest.version
                && self.installed_authority_sha256 == plugin.authority_sha256(),
            "stale menu catalog authority"
        );
        ensure!(
            self.entries.len() <= 64 && serde_json::to_vec(self)?.len() <= MAX_CATALOG,
            "menu catalog budget exceeded"
        );
        let mut ids = BTreeSet::new();
        for e in &self.entries {
            ensure!(
                valid_component(&e.id, 128)
                    && ids.insert(&e.id)
                    && target(&e.target)
                    && label(&e.label)
                    && e.groups.len() <= 1
                    && e.groups.iter().all(|s| label(s))
                    && e.valid_descriptor(),
                "invalid, duplicate or unsupported menu entry"
            );
        }
        Ok(())
    }
    pub(super) fn from_worker(p: &InstalledPlugin, v: &Value) -> Result<Self> {
        let entries: Vec<MenuEntry> = serde_json::from_value(
            v.get("menuEntries")
                .context("missing native menu registry")?
                .clone(),
        )?;
        let c = Self {
            version: MENU_VERSION,
            plugin_id: p.manifest.id.clone(),
            plugin_version: p.manifest.version.clone(),
            installed_authority_sha256: p.authority_sha256(),
            entries,
        };
        c.validate(p)?;
        Ok(c)
    }
    pub fn sha256(&self) -> Result<String> {
        hash(b"lit-menu-catalog-v1\0", self)
    }
}
fn root_identity(path: &Path) -> Result<(u64, u64)> {
    let m = fs::symlink_metadata(path)?;
    ensure!(
        m.is_dir() && !m.file_type().is_symlink(),
        "invalid native library directory"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok((m.dev(), m.ino()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows_sys::Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{
                GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
                FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
                FILE_FLAG_OPEN_REPARSE_POINT,
            },
        };
        let f = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        ensure!(
            unsafe { GetFileInformationByHandle(f.as_raw_handle() as HANDLE, &mut info) } != 0
                && info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "invalid library directory identity"
        );
        Ok((
            info.dwVolumeSerialNumber as u64,
            ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64,
        ))
    }
    #[cfg(not(any(unix, windows)))]
    bail!("library directory identity unavailable");
}
fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}
fn review_digest(r: &MenuReview) -> Result<String> {
    let mut r = r.clone();
    r.review_sha256.clear();
    hash(b"lit-menu-review-v1\0", &r)
}
fn review_unit(m: UnitManifest) -> Result<MenuReviewUnit> {
    ensure!(
        !m.deleted && m.title.len() <= 4096,
        "deleted or oversized reviewed unit"
    );
    Ok(MenuReviewUnit {
        id: m.id.clone(),
        revision: m.revision,
        title: m.title.clone(),
        manifest_sha256: hash(b"lit-menu-unit-v1\0", &m)?,
    })
}
fn store(path: &Path, v: &impl Serialize, max: usize) -> Result<()> {
    let data = serde_json::to_vec(v)?;
    ensure!(data.len() <= max, "device menu data exceeds budget");
    let mut f =
        tempfile::NamedTempFile::new_in(path.parent().context("menu authority parent missing")?)?;
    f.write_all(&data)?;
    f.as_file().sync_all()?;
    f.persist(path).map_err(|e| e.error)?;
    Ok(())
}
fn load<T: serde::de::DeserializeOwned>(path: &Path, max: usize) -> Result<T> {
    let m = fs::symlink_metadata(path)?;
    ensure!(
        m.is_file() && !m.file_type().is_symlink(),
        "unsafe menu authority file"
    );
    Ok(serde_json::from_slice(&read_bounded(path, max as u64)?)?)
}
fn checked_options(
    p: &InstalledPlugin,
    options: &RunOptions,
    action: bool,
    allow_trusted_fixture: bool,
) -> Result<()> {
    ensure!(
        allow_trusted_fixture || options.policy == RuntimePolicy::SandboxRequired,
        "native menu requires strict OS isolation"
    );
    let expected = if action {
        BTreeSet::from([UI_REGISTER.to_owned(), READ.to_owned()])
    } else {
        BTreeSet::from([UI_REGISTER.to_owned()])
    };
    ensure!(
        options.permissions == expected && expected.is_subset(&p.manifest.requested_permissions),
        "menu permission set is unavailable or wider than reviewed read-only capability"
    );
    Ok(())
}
struct BoundMenuBridge<'a> {
    root: PathBuf,
    identity: (u64, u64),
    inner: LibraryBridge<'a>,
}
impl BoundMenuBridge<'_> {
    fn verify(&self) -> Result<()> {
        ensure!(
            root_identity(&self.root)? == self.identity,
            "menu library identity changed"
        );
        Ok(())
    }
}
impl Bridge for BoundMenuBridge<'_> {
    fn begin_run(&mut self) {
        self.inner.begin_run();
    }
    fn finish_run(&mut self, success: bool) -> Vec<PluginOutput> {
        let valid = success && self.verify().is_ok();
        self.inner.finish_run(valid)
    }
    fn invoke(&mut self, method: &str, params: Value) -> Result<Value> {
        self.verify()?;
        let v = self.inner.invoke(method, params)?;
        self.verify()?;
        Ok(v)
    }
    fn bootstrap_context(&mut self, permissions: &BTreeSet<String>) -> Result<Value> {
        self.verify()?;
        let v = self.inner.bootstrap_context(permissions)?;
        self.verify()?;
        Ok(v)
    }
}
impl PluginRegistry {
    fn menu_path(&self, plugin: &InstalledPlugin) -> Result<PathBuf> {
        Ok(self
            .version_dir(&plugin.manifest.id, &plugin.manifest.version)?
            .join("menu-catalog-v1.json"))
    }
    fn menu_registry_boundary(&self, lib: &Library) -> Result<()> {
        ensure!(
            self.root == lib.root().join("device/plugins")
                && self.root == fs::canonicalize(lib.root().join("device/plugins"))?,
            "menu authority must reside in this native library's device-local plugin registry"
        );
        root_identity(&lib.root().join("device"))?;
        root_identity(&self.root)?;
        Ok(())
    }
    /// The caller must explicitly authorize discovery of this exact package.
    /// This never opens the library or grants any read/write/output capability.
    /// Successful clean shutdown is required before publishing descriptors.
    pub fn discover_menu_reviewed(
        &self,
        lib: &Library,
        id: &str,
        version: &str,
        expected_authority: &str,
        options: &RunOptions,
    ) -> Result<MenuCatalog> {
        self.menu_registry_boundary(lib)?;
        let root_witness = root_identity(lib.root())?;
        let p = self.get(id, version)?;
        ensure!(
            sha(expected_authority) && p.authority_sha256() == expected_authority,
            "installed menu authority changed"
        );
        checked_options(&p, options, false, false)?;
        let mut bridge = BoundMenuBridge {
            root: lib.root().to_owned(),
            identity: root_witness,
            inner: LibraryBridge::readonly_scoped(lib.root(), vec![])?,
        };
        let report = run_worker_plan(
            &p,
            &mut bridge,
            options,
            LifecycleInvocation::Startup,
            None,
            Some(preferences::PreferenceTxn::open(&self.root, id)?),
            Some(&WorkerPlan::Discover),
        )?;
        let c: MenuCatalog = serde_json::from_value(report.startup_result)?;
        c.validate(&p)?;
        ensure!(
            report.shutdown_complete && report.sandboxed,
            "menu discovery did not complete in strict isolation"
        );
        // Check exact authority still present after child shutdown.
        ensure!(
            root_identity(lib.root())? == root_witness
                && self.get(id, version)?.authority_sha256() == expected_authority,
            "installed menu authority changed during discovery"
        );
        store(&self.menu_path(&p)?, &c, MAX_CATALOG)?;
        Ok(c)
    }
    pub fn menu_catalog(&self, lib: &Library, id: &str, version: &str) -> Result<MenuCatalog> {
        self.menu_registry_boundary(lib)?;
        let p = self.get(id, version)?;
        let c: MenuCatalog = load(&self.menu_path(&p)?, MAX_CATALOG)?;
        c.validate(&p)?;
        Ok(c)
    }
    /// Prepare one short-lived native review; a new review supersedes the
    /// previous pending review for this package. No worker runs here.
    pub fn prepare_menu_action(
        &self,
        lib: &Library,
        id: &str,
        version: &str,
        entry_id: &str,
        ids: Vec<String>,
    ) -> Result<MenuReview> {
        self.menu_registry_boundary(lib)?;
        let c = self.menu_catalog(lib, id, version)?;
        let p = self.get(id, version)?;
        let entry = c
            .entries
            .iter()
            .find(|e| e.id == entry_id)
            .context("menu command absent")?
            .clone();
        ensure!(ids.len()<=100&&(!ids.is_empty()||entry.target=="main/menubar/tools"),"menu selection must contain at most 100 explicit native items (item commands require selection)");
        let mut seen = BTreeSet::new();
        let mut units = Vec::new();
        for id in ids {
            ensure!(
                valid_component(&id, 128) && seen.insert(id.clone()),
                "invalid or duplicate selected unit"
            );
            let m = lib.load(&id)?;
            ensure!(m.id == id, "selected unit identity mismatch");
            units.push(review_unit(m)?);
        }
        let mut opts = RunOptions::default();
        opts.permissions.insert(UI_REGISTER.into());
        checked_options(&p, &opts, true, false)?;
        let mut r = MenuReview {
            version: MENU_VERSION,
            library_root: lib.root().to_path_buf(),
            library_identity: root_identity(lib.root())?,
            plugin_id: id.into(),
            plugin_version: version.into(),
            installed_authority_sha256: p.authority_sha256(),
            catalog_sha256: c.sha256()?,
            entry,
            units,
            permissions: opts.permissions,
            expires_unix: now()?.checked_add(180).context("review expiry overflow")?,
            nonce: hash(
                b"lit-menu-review-nonce-v1\0",
                &(
                    tempfile::NamedTempFile::new_in(&self.root)?
                        .path()
                        .to_string_lossy(),
                    SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos(),
                ),
            )?,
            review_sha256: String::new(),
        };
        r.review_sha256 = review_digest(&r)?;
        ensure!(
            serde_json::to_vec(&r)?.len() <= MAX_REVIEW,
            "menu review exceeds input budget"
        );
        store(
            &self
                .version_dir(id, version)?
                .join("pending-menu-review-v1.json"),
            &PendingReview {
                review_sha256: r.review_sha256.clone(),
                expires_unix: r.expires_unix,
            },
            1024,
        )?;
        Ok(r)
    }
    /// Consume the local pending review before attempting fresh strict
    /// execution. Native Library's exclusive writer lock spans review
    /// validation and execution. No trusted fallback or elevated capability.
    pub fn run_menu_reviewed(
        &self,
        lib: &Library,
        r: MenuReview,
        approved_sha256: &str,
        node: PathBuf,
    ) -> Result<RunReport> {
        self.menu_registry_boundary(lib)?;
        ensure!(
            r.version == MENU_VERSION
                && r.library_root == lib.root()
                && r.library_identity == root_identity(lib.root())?
                && r.expires_unix > now()?
                && r.review_sha256 == approved_sha256
                && review_digest(&r)? == approved_sha256,
            "menu review expired or changed"
        );
        let p = self.get(&r.plugin_id, &r.plugin_version)?;
        let c = self.menu_catalog(lib, &r.plugin_id, &r.plugin_version)?;
        ensure!(
            p.authority_sha256() == r.installed_authority_sha256
                && c.sha256()? == r.catalog_sha256
                && c.entries.contains(&r.entry),
            "menu catalog or installed authority changed"
        );
        let path = self
            .version_dir(&r.plugin_id, &r.plugin_version)?
            .join("pending-menu-review-v1.json");
        let pending: PendingReview = load(&path, 1024)?;
        ensure!(
            pending.review_sha256 == r.review_sha256 && pending.expires_unix == r.expires_unix,
            "menu review superseded or already consumed"
        );
        // Consume in-place, durably, before launch. Even a crash after
        // truncation leaves an invalid (thus denied) pending record; never
        // depend on directory-entry deletion durability. Persist only the
        // digest/expiry, not selected titles or private item metadata.
        let mut f = OpenOptions::new().write(true).truncate(true).open(&path)?;
        f.write_all(b"consumed-v1\n")?;
        f.sync_all()?;
        drop(f);
        let mut opts = RunOptions::default();
        opts.node = node;
        opts.permissions = r.permissions.clone();
        checked_options(&p, &opts, true, false)?;
        ensure!(
            r.units.len() <= 100 && (!r.units.is_empty() || r.entry.target == "main/menubar/tools"),
            "invalid reviewed menu selection"
        );
        let mut ids = Vec::new();
        for u in &r.units {
            let m = lib.load(&u.id)?;
            ensure!(review_unit(m)? == *u, "reviewed menu selection changed");
            ids.push(u.id.clone());
        }
        let mut bridge = BoundMenuBridge {
            root: lib.root().to_owned(),
            identity: r.library_identity,
            inner: LibraryBridge::readonly_scoped(lib.root(), ids.clone())?
                .with_selection(ids, None)?,
        };
        let report = run_worker_plan(
            &p,
            &mut bridge,
            &opts,
            LifecycleInvocation::Startup,
            None,
            Some(preferences::PreferenceTxn::open(&self.root, &r.plugin_id)?),
            Some(&WorkerPlan::Invoke {
                expected: c,
                entry_id: r.entry.id.clone(),
            }),
        )?;
        ensure!(
            root_identity(lib.root())? == r.library_identity
                && self
                    .get(&r.plugin_id, &r.plugin_version)?
                    .authority_sha256()
                    == r.installed_authority_sha256,
            "menu authority changed during execution"
        );
        for u in &r.units {
            ensure!(
                review_unit(lib.load(&u.id)?)? == *u,
                "reviewed menu selection changed during execution"
            );
        }
        if r.entry.is_value_provider() {
            let batch: UiBatchResult = serde_json::from_value(report.startup_result.clone())?;
            ensure!(
                batch.rows.len() == r.units.len()
                    && batch
                        .rows
                        .iter()
                        .zip(&r.units)
                        .all(|(row, u)| row.unit_id == u.id && row.revision == u.revision),
                "provider result scope changed"
            );
        }
        Ok(report)
    }
}

#[cfg(test)]
pub(super) fn fixture_store_catalog(
    registry: &PluginRegistry,
    p: &InstalledPlugin,
    c: &MenuCatalog,
) -> Result<()> {
    c.validate(p)?;
    store(&registry.menu_path(p)?, c, MAX_CATALOG)
}
