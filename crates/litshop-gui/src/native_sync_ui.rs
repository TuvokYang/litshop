//! Native UI transport helpers. The protocol authenticates every remote file;
//! Core/native adapter alone installs authoritative local data. A directory
//! listing is never treated as deletion authority.
use super::*;
use litshop_sync::{
    DirectoryManifest, InventoryFile, SyncLibrary, UnitTransportDescriptor, UnitTransportKind,
};

pub fn native_id(id: &str) -> Result<()> {
    anyhow::ensure!(
        id.len() == 36
            && id
                .bytes()
                .enumerate()
                .all(|(i, b)| if [8, 13, 18, 23].contains(&i) {
                    b == b'-'
                } else {
                    b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
                })
            && id != litshop_sync::ORGANIZATION_CONTROL_UNIT_ID,
        "无效或保留文献 UUID"
    );
    Ok(())
}
pub fn wire_inventory(m: &DirectoryManifest) -> Vec<InventoryFile> {
    m.files
        .iter()
        .map(|f| InventoryFile {
            relative_path: f.relative_path.clone(),
            size: f.size,
            sha256: f.sha256.clone(),
        })
        .collect()
}
pub fn physical_inventory(
    lib: &Library,
    id: &str,
) -> Result<(Vec<InventoryFile>, Option<UnitTransportDescriptor>)> {
    native_id(id)?;
    let packed = lib.is_unit_packed(id)?;
    let info = if packed {
        lib.unit_pack_inventory(id, false)?
    } else {
        lib.unit_inventory(id, false)?
    };
    let item = lib.load(id)?;
    anyhow::ensure!(
        info.id == item.id && info.revision == item.revision,
        "本地原生清单与当前历史不一致"
    );
    let descriptor = packed.then_some(UnitTransportDescriptor {
        kind: UnitTransportKind::PackedV2,
        tombstone: item.deleted,
    });
    Ok((
        info.files
            .into_iter()
            .map(|f| InventoryFile {
                relative_path: f.relative_path,
                size: f.size,
                sha256: f.sha256,
            })
            .collect(),
        descriptor,
    ))
}
pub fn safe_inbox(lib: &Library) -> Result<PathBuf> {
    let path = lib.root().join("staging").join("webdav");
    std::fs::create_dir_all(&path)?;
    let canonical = path.canonicalize()?;
    let root = lib.root().canonicalize()?;
    anyhow::ensure!(
        canonical.starts_with(&root) && !canonical.starts_with(root.join("units")),
        "暂存目录不可位于活动文献或文献库之外"
    );
    Ok(canonical)
}
pub fn is_packed(m: &DirectoryManifest) -> Result<bool> {
    match m.transport.as_ref() {
        Some(d) => {
            anyhow::ensure!(
                d.kind == UnitTransportKind::PackedV2,
                "远端对象不是普通文献单元"
            );
            Ok(true)
        }
        None => Ok(false),
    }
}
fn already_exact(
    adapter: &litshop_sync_native::NativeSyncLibrary<'_>,
    id: &str,
    local: &litshop_sync::LocalUnitState,
    remote: &DirectoryManifest,
) -> Result<bool> {
    Ok(
        litshop_sync::inventory_tree_sha256(&local.inventory)? == remote.tree_sha256
            && adapter.unit_transport_descriptor(id)? == remote.transport,
    )
}
fn tombstone(m: &DirectoryManifest, stage: &Path, inv: &[InventoryFile]) -> Result<bool> {
    match m.transport.as_ref() {
        Some(d) => {
            anyhow::ensure!(d.kind == UnitTransportKind::PackedV2, "不是普通文献");
            Ok(d.tombstone)
        }
        None => litshop_sync_native::legacy_stage_tombstone(stage, inv),
    }
}
/// Direct recovery is for an independently authenticated unit. Current local
/// history is only changed on an exact parent/prefix proof, never on a missing
/// or divergent baseline. The coordinator is the preferred normal sync path.
pub fn recover_direct(
    client: &litshop_sync::DavClient,
    lib: &mut Library,
    key: &dyn litshop_sync::WireKey,
    remote: &DirectoryManifest,
    control: &jobs::Control,
) -> Result<String> {
    let id = &remote.unit_id;
    native_id(id)?;
    let packed = is_packed(remote)?;
    let inv = wire_inventory(remote);
    let inbox = safe_inbox(lib)?;
    let mut adapter = litshop_sync_native::NativeSyncLibrary::new(lib)?;
    let local = adapter.local_unit(id)?;
    if let Some(local) = local.as_ref() {
        if already_exact(&adapter, id, local, remote)? {
            return Ok(crate::i18n::format_text("dynamic.sync.exact-current",&[("id",format!("{id}"))]));
        }
        let current = litshop_sync::inventory_tree_sha256(&local.inventory)?;
        if packed && adapter.unit_transport_descriptor(id)?.is_some() {
            if remote.transport.as_ref().is_some_and(|d| d.tombstone) && !local.tombstone {
                return Err(anyhow!(
                    "远端含删除标记；不会自动删除活动本地文献，请审阅全库同步"
                ));
            }
            if let Some(prior) = remote.parent_plan_id.as_deref() {
                let old = client.read_remote_unit_revision_manifest(id, prior, key)?;
                if old.tree_sha256 == current
                    && old.transport == adapter.unit_transport_descriptor(id)?
                {
                    let dst = inbox.join(format!("{id}-{}-packed-sparse", remote.plan_id));
                    control.report("已验证本地与远端父计划一致；仅下载 V2 元数据追加及新增资源");
                    let (actual, offsets) = client.download_packed_unit_delta(
                        id,
                        prior,
                        &dst,
                        key,
                        &local.inventory,
                    )?;
                    anyhow::ensure!(&actual == remote, "远端计划已变化，候选保留，请重新审阅");
                    adapter
                        .apply_packed_sparse(
                            id,
                            &dst,
                            &local.inventory,
                            &inv,
                            &offsets,
                            remote.transport.as_ref().unwrap().tombstone,
                        )
                        .with_context(|| crate::i18n::format_text("dynamic.sync.v2-candidate",&[("path",crate::path_display::visible_path(&dst))]))?;
                    return Ok(crate::i18n::format_text("dynamic.sync.incremental-recovery",&[("id",format!("{id}"))]));
                }
            }
        } else if !packed && adapter.unit_transport_descriptor(id)?.is_none() {
            let dst = inbox.join(format!("{id}-{}-legacy-sparse", remote.plan_id));
            let actual = client.download_unit_changes(id, &dst, key, &local.inventory)?;
            anyhow::ensure!(&actual == remote, "远端计划已变化，候选保留");
            let deleted = tombstone(remote, &dst, &inv)?;
            anyhow::ensure!(
                !deleted || local.tombstone,
                "远端删除标记须明确审阅；不会删除本地活动文献"
            );
            adapter
                .apply_sparse(id, &dst, &inv, deleted)
                .with_context(|| crate::i18n::format_text("dynamic.sync.divergent-candidate",&[("path",crate::path_display::visible_path(&dst))]))?;
            return Ok(crate::i18n::format_text("dynamic.sync.v1-recovery",&[("id",format!("{id}"))]));
        }
        // Keep both branches. A complete authenticated candidate is useful for
        // semantic conflict review, but never installed by a blind pull.
        let dst = inbox.join(format!("{id}-{}-review-full", remote.plan_id));
        let actual = client.download_unit_revision(id, &remote.plan_id, &dst, key)?;
        anyhow::ensure!(&actual == remote, "远端确切版本不匹配；候选保留");
        return Err(anyhow!(
            "本地不匹配远端确切父计划或存储布局不同；完整远端候选保留于 {}。请审阅分歧合并或使用全库协调器",
            crate::path_display::visible_path(&dst)
        ));
    }
    let dst = inbox.join(format!("{id}-{}-full", remote.plan_id));
    let actual = client.download_unit_revision(id, &remote.plan_id, &dst, key)?;
    anyhow::ensure!(&actual == remote, "远端确切版本不匹配；候选保留");
    let deleted = tombstone(remote, &dst, &inv)?;
    adapter.recover_full(id, &dst, &inv, deleted)?;
    Ok(crate::i18n::format_text("dynamic.sync.item-recovered",&[("id",format!("{id}"))]))
}

/// Historical catalog recovery restores missing entries (including explicit
/// tombstones) and accepts identical installed trees. Divergent existing
/// units are preserved; the coordinator supplies reviewed semantic adoption.
pub fn restore_catalog_entry(
    client: &litshop_sync::DavClient,
    lib: &mut Library,
    key: &dyn litshop_sync::WireKey,
    verified: &litshop_sync::VerifiedLibraryCatalog,
    entry: &litshop_sync::CatalogEntry,
    inbox: &Path,
) -> Result<String> {
    native_id(&entry.unit_id)?;
    let id = &entry.unit_id;
    let expected = client.read_catalog_unit_manifest(verified, id, key, true)?;
    anyhow::ensure!(
        expected.plan_id == entry.plan_id,
        "目录引用与认证计划不一致"
    );
    let inv = wire_inventory(&expected);
    is_packed(&expected)?;
    let mut adapter = litshop_sync_native::NativeSyncLibrary::new(lib)?;
    if let Some(local) = adapter.local_unit(id)? {
        if already_exact(&adapter, id, &local, &expected)? {
            return Ok(id.clone());
        }
        // Prefer a full staged candidate for historical packed or cross-layout
        // versions; not a moving HEAD and not automatic deletion.
        let dst = inbox.join(format!("{id}-{}-catalog-review", entry.plan_id));
        let actual = client.download_catalog_unit(verified, id, &dst, key, true)?;
        anyhow::ensure!(actual == expected, "认证目录版本不一致");
        return Err(anyhow!(
            "已有本地文献不同；未覆盖。完整认证目录候选保留于 {}；请使用冲突审阅",
            crate::path_display::visible_path(&dst)
        ));
    }
    let dst = inbox.join(format!("{id}-{}-catalog-full", entry.plan_id));
    let actual = client.download_catalog_unit(verified, id, &dst, key, true)?;
    anyhow::ensure!(actual == expected, "认证目录版本不一致");
    let deleted = tombstone(&expected, &dst, &inv)?;
    anyhow::ensure!(deleted == entry.tombstone, "目录删除标记与文献历史不同");
    adapter.recover_full(id, &dst, &inv, deleted)?;
    Ok(id.clone())
}

pub fn preview_catalog_unit(
    client: &litshop_sync::DavClient,
    verified: &litshop_sync::VerifiedLibraryCatalog,
    id: &str,
    key: &dyn litshop_sync::WireKey,
) -> Result<UnitManifest> {
    native_id(id)?;
    let manifest = client.read_catalog_unit_manifest(verified, id, key, true)?;
    const MAX: usize = 16 * 1024 * 1024;
    let unit = if is_packed(&manifest)? {
        // Read only the packed metadata pair, never the original media.
        let temp = tempfile::tempdir()?;
        for name in [litshop_core::UNIT_META_FILE, litshop_core::UNIT_HEAD_FILE] {
            let bytes = client
                .read_catalog_unit_file(verified, id, name, MAX, key, true)
                .with_context(|| {
                    crate::i18n::format_text("dynamic.sync.preview-limit",&[("name",format!("{name}"))])
                })?;
            std::fs::write(temp.path().join(name), bytes)?;
        }
        let item = litshop_core::inspect_unit_pack_head(temp.path())?;
        anyhow::ensure!(
            manifest
                .transport
                .as_ref()
                .is_some_and(|d| d.tombstone == item.deleted),
            "文献删除标记与认证传输不同"
        );
        item
    } else {
        let latest = manifest
            .files
            .iter()
            .filter(|f| {
                f.relative_path.starts_with("revisions/")
                    && f.relative_path.ends_with("/manifest.json")
            })
            .max_by_key(|f| f.relative_path.as_str())
            .context("V1 文献没有历史清单")?;
        serde_json::from_slice(&client.read_catalog_unit_file(
            verified,
            id,
            &latest.relative_path,
            MAX,
            key,
            true,
        )?)?
    };
    anyhow::ensure!(unit.id == id, "目录身份与文献不同");
    Ok(unit)
}

/// Verify a user-reviewed merged push before displaying it as approved.
/// This is intentionally read-only with respect to remote and authoritative
/// local content, and fetches only authenticated V2 metadata, never media.
pub fn verify_reviewed_merge(
    client: &litshop_sync::DavClient,
    lib: &mut Library,
    key: &dyn litshop_sync::WireKey,
    preview: &litshop_sync::LibrarySyncPreview,
    approval: &litshop_sync::MergedPushApproval,
    control: &jobs::Control,
) -> Result<()> {
    native_id(&approval.unit_id)?;
    anyhow::ensure!(
        preview.pending_transaction_id.is_none(),
        "活动事务须先恢复或解除"
    );
    let expected = preview
        .units
        .iter()
        .find(|u| u.unit_id == approval.unit_id && u.action == litshop_sync::SyncAction::Conflict)
        .context("预览内没有此冲突")?;
    let remote = expected.remote.as_ref().context("认证远端版本缺失")?;
    let local = expected.local.as_ref().context("本地文献缺失")?;
    anyhow::ensure!(
        remote.plan_id == approval.remote_plan_id
            && local.tree_sha256 == approval.local_tree_sha256,
        "批准版本和预览不一致"
    );
    let verified = client
        .open_library_catalog(None, key)?
        .context("认证远端目录缺失")?;
    anyhow::ensure!(
        preview.remote_catalog_id.as_deref() == Some(verified.catalog().catalog_id.as_str()),
        "远端目录已变化，请重新预览"
    );
    anyhow::ensure!(
        verified
            .catalog()
            .entries
            .iter()
            .find(|entry| entry.unit_id == approval.unit_id)
            == Some(remote),
        "远端冲突引用已变化"
    );
    let manifest = client.read_catalog_unit_manifest(&verified, &approval.unit_id, key, true)?;
    let inbox = safe_inbox(lib)?;
    let adapter = litshop_sync_native::NativeSyncLibrary::new(lib)?;
    let actual = adapter
        .local_unit(&approval.unit_id)?
        .context("本地已提交文献不存在")?;
    anyhow::ensure!(
        litshop_sync::inventory_tree_sha256(&actual.inventory)? == local.tree_sha256
            && actual.tombstone == local.tombstone,
        "本地树已变化，请重新预览"
    );
    control.report("正在核验本地合并归档是否包含确切远端分支；无远端写入");
    if is_packed(&manifest)? {
        let dir = tempfile::tempdir_in(inbox)?;
        let stage = dir.path().join("pack");
        let loaded = client.download_catalog_unit_pack_metadata(
            &verified,
            &approval.unit_id,
            &stage,
            key,
            true,
        )?;
        anyhow::ensure!(loaded == manifest, "认证远端版本已变化");
        adapter.verify_merged_packed_push(&approval.unit_id, &manifest, &stage, approval)?;
    } else {
        adapter.verify_merged_push(&approval.unit_id, &manifest, approval)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_non_uuid_and_reserved_native_identity() {
        assert!(native_id("104427fe-8f0d-4c5c-ad29-807e0080949d").is_ok());
        assert!(native_id("../units").is_err());
        assert!(native_id(litshop_sync::ORGANIZATION_CONTROL_UNIT_ID).is_err());
        assert!(native_id("104427FE-8f0d-4c5c-ad29-807e0080949d").is_err());
    }
}
