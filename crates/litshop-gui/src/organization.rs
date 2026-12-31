//! Native collection tree and device-local saved searches. Actual collection
//! membership is stored in each immutable unit revision; only empty placeholders
//! and query definitions live in this private device configuration.
use super::*;
use litshop_core::{FacetKind, MetadataPatch, SearchQuery};
use std::collections::BTreeMap;
const MAX_CONFIG: usize = 2 * 1024 * 1024;
#[derive(Clone)]
struct TreeRow {
    path: String,
    label: String,
    depth: usize,
    count: usize,
    children: bool,
}
fn collection_rows(
    actual: &[litshop_core::FacetValue],
    empty: &BTreeSet<String>,
    collapsed: &BTreeSet<String>,
) -> Vec<TreeRow> {
    let mut all: BTreeMap<String, (usize, bool)> = BTreeMap::new();
    for (path, count) in actual
        .iter()
        .map(|v| (v.value.as_str(), v.count as usize))
        .chain(empty.iter().map(|p| (p.as_str(), 0)))
    {
        if litshop_core::collection_id_from_membership(path).is_some() {
            continue;
        }
        let pieces: Vec<_> = path.split('/').collect();
        for n in 1..=pieces.len() {
            let key = pieces[..n].join("/");
            let e = all.entry(key).or_insert((0, false));
            if n == pieces.len() {
                e.0 = e.0.max(count);
            } else {
                e.1 = true;
            }
        }
    }
    all.into_iter()
        .filter_map(|(path, (count, children))| {
            let parts: Vec<_> = path.split('/').collect();
            let depth = parts.len().saturating_sub(1);
            if (1..parts.len()).any(|n| collapsed.contains(&parts[..n].join("/"))) {
                return None;
            }
            Some(TreeRow {
                label: parts.last().copied().unwrap_or("").to_owned(),
                path,
                depth,
                count,
                children,
            })
        })
        .collect()
}
fn valid_collection(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 1024
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|s| !s.trim().is_empty() && s == s.trim() && s != "." && s != "..")
}
pub struct Organization {
    pub show: bool,
    pub management: bool,
    selected: Option<String>,
    collapsed: BTreeSet<String>,
    empty: BTreeSet<String>,
    queries: BTreeMap<String, SearchQuery>,
    folder: Entity<InputState>,
    saved_name: Entity<InputState>,
    relation: Entity<InputState>,
    error: Option<String>,
}
impl Organization {
    pub(super) fn rebind_inputs(&mut self,window:&mut Window,cx:&mut Context<Workbench>) {
        use crate::operation_dialog::rebind_input;
        let t=crate::i18n::text;
        rebind_input(&mut self.folder,window,cx,t("ui.organization.collection-path-e-g-research-methods"),false);
        rebind_input(&mut self.saved_name,window,cx,t("ui.organization.name-for-the-saved-search"),false);
        rebind_input(&mut self.relation,window,cx,t("ui.organization.related-literature-uuid"),false);
    }

    pub fn new(root: &Path, window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let folder = cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.organization.collection-path-e-g-research-methods")));
        let saved_name = cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.organization.name-for-the-saved-search")));
        let relation = cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.organization.related-literature-uuid")));
        let mut this = Self {
            show: false,
            management: false,
            selected: None,
            collapsed: BTreeSet::new(),
            empty: BTreeSet::new(),
            queries: BTreeMap::new(),
            folder,
            saved_name,
            relation,
            error: None,
        };
        if let Err(e) = this.load(root) {
            this.error = Some(crate::i18n::format_text("dynamic.organization.read-failed",&[("error",format!("{e:#}"))]))
        }
        this
    }
    fn file(root: &Path) -> PathBuf {
        root.join("device/organization.json")
    }
    fn load(&mut self, root: &Path) -> Result<()> {
        let path = Self::file(root);
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        anyhow::ensure!(
            meta.is_file() && !meta.file_type().is_symlink() && meta.len() <= MAX_CONFIG as u64,
            "非法组织配置"
        );
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
        anyhow::ensure!(v["version"].as_u64() == Some(1), "未知组织配置格式");
        self.empty = serde_json::from_value(v["empty_collections"].clone())?;
        self.queries = serde_json::from_value(v["queries"].clone())?;
        anyhow::ensure!(
            self.empty.iter().all(|p| valid_collection(p)),
            "存在非法分类路径"
        );
        Ok(())
    }
    fn save(&self, root: &Path) -> Result<()> {
        anyhow::ensure!(self.error.is_none(), "已有组织配置无效，拒绝自动覆盖");
        let path = Self::file(root);
        let dir = path.parent().unwrap();
        std::fs::create_dir_all(dir)?;
        anyhow::ensure!(
            !std::fs::symlink_metadata(dir)?.file_type().is_symlink(),
            "配置目录不应为符号链接"
        );
        let bytes = serde_json::to_vec_pretty(
            &serde_json::json!({"version":1,"empty_collections":self.empty,"queries":self.queries}),
        )?;
        anyhow::ensure!(bytes.len() <= MAX_CONFIG, "组织配置过大");
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        use std::io::Write;
        file.write_all(&bytes)?;
        file.as_file_mut().sync_all()?;
        file.persist(path)?;
        Ok(())
    }
}
fn native_links(item: &UnitManifest) -> BTreeSet<String> {
    item.metadata
        .extra
        .get("lit_related_units")
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default()
}
fn imported_links(item: &UnitManifest) -> BTreeSet<String> {
    let Some(data) = item
        .metadata
        .extra
        .get("zotero_metadata")
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
    else {
        return BTreeSet::new();
    };
    let mut ids = BTreeSet::new();
    for rel in data["relations"].as_array().into_iter().flatten().chain(
        data["note_reference_links"]
            .as_array()
            .into_iter()
            .flatten(),
    ) {
        if let Some(id) = rel["native_target"]["unit_id"].as_str() {
            if id != item.id {
                ids.insert(id.to_owned());
            }
        }
    }
    ids
}
impl Workbench {
    pub(super) fn set_query_inputs(
        &mut self,
        query: &SearchQuery,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_literal_phrase = false;
        self.typed_query_baseline = Some(query.clone());
        self.filter_input
            .update(cx, |s, cx| s.set_value(query.text.clone(), window, cx));
        self.query_tags
            .update(cx, |s, cx| s.set_value(query.tags.join("; "), window, cx));
        self.query_collections.update(cx, |s, cx| {
            s.set_value(query.collections.join("; "), window, cx)
        });
        self.query_creators.update(cx, |s, cx| {
            s.set_value(query.creators.join("; "), window, cx)
        });
        self.query_limit
            .update(cx, |s, cx| s.set_value(query.limit.to_string(), window, cx));
        self.search_kinds = query.kinds.clone();
    }
    pub(super) fn apply_query(
        &mut self,
        query: SearchQuery,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.set_query_inputs(&query, window, cx);
        self.run_exact_query(query, false, None, cx)
    }
    fn choose_collection(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.organization.selected = Some(path.clone());
        // Exact collection membership, not implicit subtree union. Child paths
        // are expandable and explicitly selectable.
        self.apply_query(
            SearchQuery {
                collections: vec![path],
                limit: 500,
                ..Default::default()
            },
            window,
            cx,
        )
    }
    fn create_collection(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let path = self.organization.folder.read(cx).value().trim().to_owned();
        anyhow::ensure!(valid_collection(&path), "请输入合法的 / 分隔分类路径");
        anyhow::ensure!(
            self.organization.empty.len() < 10000,
            "本机空分类数量已达上限"
        );
        let old = self.organization.empty.clone();
        self.organization.empty.insert(path.clone());
        if let Err(e) = self.organization.save(&self.root) {
            self.organization.empty = old;
            return Err(e);
        }
        self.organization.selected = Some(path);
        Ok(())
    }
    fn remove_empty_collection(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let path = self.organization.selected.clone().context("请选择分类")?;
        anyhow::ensure!(
            self.organization.empty.contains(&path),
            "此分类不是本机空分类占位"
        );
        let old = self.organization.empty.clone();
        self.organization.empty.remove(&path);
        if let Err(e) = self.organization.save(&self.root) {
            self.organization.empty = old;
            return Err(e);
        }
        cx.notify();
        Ok(())
    }
    fn rename_collection_preview(&mut self, remove: bool, cx: &mut Context<Self>) -> Result<()> {
        let old = self.organization.selected.clone().context("请选择分类")?;
        let target = if remove {
            None
        } else {
            let value = self.organization.folder.read(cx).value().trim().to_owned();
            anyhow::ensure!(
                valid_collection(&value) && value != old,
                "请输入新的分类路径"
            );
            Some(value)
        };
        self.start_job(
            "预览分类子树版本化变更",
            false,
            move |lib, _| {
                let changes =
                    lib.preview_facet_rename(FacetKind::Collection, &old, target.as_deref(), true)?;
                Ok(jobs::Outcome {
                    message: crate::i18n::format_text("dynamic.organization.review-items",&[("count",format!("{}",changes.len()))]),
                    batch_preview: Some(changes),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn assign_collection_preview(&mut self, remove: bool, cx: &mut Context<Self>) -> Result<()> {
        let path = self.organization.selected.clone().context("请选择分类")?;
        let ids = if self.batch_selected.is_empty() {
            vec![self.selected_id()?]
        } else {
            self.batch_selected.iter().cloned().collect()
        };
        let patch = if remove {
            MetadataPatch {
                remove_collections: vec![path],
                ..Default::default()
            }
        } else {
            MetadataPatch {
                add_collections: vec![path],
                ..Default::default()
            }
        };
        self.start_job(
            "预览所选文献的分类成员变更",
            false,
            move |lib, _| {
                let changes = lib.preview_metadata_batch(&ids, &patch)?;
                Ok(jobs::Outcome {
                    message: crate::i18n::format_text("dynamic.organization.review-membership",&[("count",format!("{}",changes.len()))]),
                    batch_preview: Some(changes),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn save_query(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let name = self
            .organization
            .saved_name
            .read(cx)
            .value()
            .trim()
            .to_owned();
        anyhow::ensure!(
            !name.is_empty() && name.len() <= 256 && !name.chars().any(char::is_control),
            "请输入搜索名称"
        );
        anyhow::ensure!(
            self.organization.queries.len() < 1000 || self.organization.queries.contains_key(&name),
            "已保存搜索数量超过限制"
        );
        if self.organization.queries.contains_key(&name)
            && MessageDialog::new()
                .set_title(crate::i18n::text("dialog.organization.replace-this-saved-search"))
                .set_buttons(MessageButtons::YesNo)
                .show()
                != MessageDialogResult::Yes
        {
            return Ok(());
        }
        anyhow::ensure!(
            !self.search_literal_phrase,
            "连续字面短语为临时模式；保存普通查询前先切换"
        );
        let q = SearchQuery {
            text: self.filter_input.read(cx).value().to_string(),
            tags: workbench_ui::split_list(&self.query_tags.read(cx).value()),
            collections: workbench_ui::split_list(&self.query_collections.read(cx).value()),
            creators: workbench_ui::split_list(&self.query_creators.read(cx).value()),
            kinds: self.search_kinds.clone(),
            limit: 500,
        };
        let old = self.organization.queries.clone();
        self.organization.queries.insert(name, q);
        if let Err(e) = self.organization.save(&self.root) {
            self.organization.queries = old;
            return Err(e);
        }
        Ok(())
    }
    fn remove_query(&mut self, name: String) -> Result<()> {
        if MessageDialog::new()
            .set_title(crate::i18n::text("dialog.organization.remove-this-local-saved-search"))
            .set_description(&name)
            .set_buttons(MessageButtons::YesNo)
            .show()
            != MessageDialogResult::Yes
        {
            return Ok(());
        }
        let old = self.organization.queries.clone();
        self.organization.queries.remove(&name);
        if let Err(e) = self.organization.save(&self.root) {
            self.organization.queries = old;
            return Err(e);
        }
        Ok(())
    }
    fn change_relation(
        &mut self,
        target: Option<String>,
        remove: bool,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let item = self.item.as_ref().context("请选择文献")?;
        let id = item.id.clone();
        let rev = item.revision;
        let mut targets = if let Some(target) = target {
            vec![target]
        } else if !self.batch_selected.is_empty() {
            self.batch_selected
                .iter()
                .filter(|x| *x != &id)
                .cloned()
                .collect()
        } else {
            vec![
                self.organization
                    .relation
                    .read(cx)
                    .value()
                    .trim()
                    .to_owned(),
            ]
        };
        targets.retain(|x| x != &id && !x.is_empty());
        anyhow::ensure!(!targets.is_empty(), "输入相关文献 UUID 或勾选其他文献");
        self.start_job(
            "保存独立文献引用关系",
            false,
            move |lib, _| {
                let current = lib.load(&id)?;
                anyhow::ensure!(current.revision == rev, "文献修订已变化");
                let mut links = native_links(&current);
                for target in targets {
                    if remove {
                        links.remove(&target);
                    } else {
                        lib.load(&target)?;
                        links.insert(target);
                    }
                }
                let mut extra = current.metadata.extra;
                extra.insert("lit_related_units".into(), serde_json::to_string(&links)?);
                lib.apply_metadata_patch(
                    &id,
                    &MetadataPatch {
                        extra: Some(extra),
                        ..Default::default()
                    },
                )?;
                Ok(jobs::Outcome::message("引用关系已保存于独立文献修订"))
            },
            cx,
        )
    }
    pub fn related_card(&self, item: &UnitManifest, cx: &mut Context<Self>) -> Div {
        let native = native_links(item);
        let legacy = imported_links(item);
        let links = native.union(&legacy).cloned().collect::<Vec<_>>();
        card().child(heading(crate::i18n::text("ui.organization.related-literature-and-imported-references")))
             .child(muted(crate::i18n::text("ui.organization.store-independent-outgoing-references-in-this-item-s-metadata-successful")))
             .child(Input::new(&self.organization.relation))
             .child(button("add-related",crate::i18n::action("add-related")).on_click(cx.listener(|this,_,_,cx|{let res=this.change_relation(None,false,cx);if let Err(e)=res{this.report(Err(e),"");}cx.notify();})))
             .children(links.into_iter().enumerate().map(|(i,id)|{
                let open=id.clone();let remove=id.clone();let native=native.contains(&id);
                div().flex().flex_wrap().gap_1().child(button(("related-open",i),crate::i18n::data(format!("{} {id}",crate::i18n::text("text-open-item")))).on_click(cx.listener(move|this,_,_,cx|{if this.guard_switch(cx){let res=this.select(open.clone());if let Err(e)=res{this.report(Err(e),"");}}cx.notify();})))
                .children(native.then(||button(("related-remove",i),crate::i18n::action("related-remove")).on_click(cx.listener(move|this,_,_,cx|{let res=this.change_relation(Some(remove.clone()),true,cx);if let Err(e)=res{this.report(Err(e),"");}cx.notify();}))))
             }))
    }
    pub fn organization_panel(&self, cx: &mut Context<Self>) -> Div {
        let o = &self.organization;
        let rows = collection_rows(&self.facets_collections, &o.empty, &o.collapsed);
        let row_count = rows.len();
        div()
            .flex_shrink_0()
            .px_3().pt_2()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .gap_1()
                    .items_center()
                    .child(
                        crate::design_system::dialog_button(
                            "collections-toggle",
                            if o.show {
                                crate::i18n::action("collections-toggle-folders")
                            } else {
                                crate::i18n::action("collections-toggle")
                            },
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.organization.show = !this.organization.show;
                            cx.notify();
                        })),
                    )
            )
            .children(o.error.as_ref().map(|e| muted(e.clone())))
            .children(o.show.then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        uniform_list(
                            "collection-tree",
                            row_count,
                            cx.processor(
                                move |this: &mut Workbench,
                                      range: std::ops::Range<usize>,
                                      _,
                                      cx| {
                                    range
                                        .filter_map(|i| {
                                            rows.get(i).cloned().map(|row| {
                                                let path = row.path.clone();
                                                let collapse = row.path.clone();
                                                let active = this.organization.selected.as_ref()
                                                    == Some(&row.path);
                                                let closed =
                                                    this.organization.collapsed.contains(&row.path);
                                                div()
                                                    .h(px(33.))
                                                    .flex()
                                                    .items_center()
                                                    .pl(px((row.depth.min(9) * 11) as f32))
                                                    .children(row.children.then(|| {
                                                        button(
                                                            ("tree-expand", i),
                                                            if closed { crate::i18n::action("tree-expand-expand") } else { crate::i18n::action("tree-expand") },
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                if !this
                                                                    .organization
                                                                    .collapsed
                                                                    .remove(&collapse)
                                                                {
                                                                    this.organization
                                                                        .collapsed
                                                                        .insert(collapse.clone());
                                                                }
                                                                cx.notify();
                                                            },
                                                        ))
                                                    }))
                                                    .child(
                                                        button(
                                                            ("collection-row", i),
                                                            crate::i18n::data(format!(
                                                                "{}{} ({})",
                                                                if active { "• " } else { "" },
                                                                row.label,
                                                                row.count
                                                            )),
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                if let Err(e) = this
                                                                    .choose_collection(
                                                                        path.clone(),
                                                                        window,
                                                                        cx,
                                                                    )
                                                                {
                                                                    this.report(Err(e), "");
                                                                }
                                                                cx.notify();
                                                            },
                                                        )),
                                                    )
                                            })
                                        })
                                        .collect::<Vec<_>>()
                                },
                            ),
                        )
                        .h(px((row_count.min(5).max(1) * 33) as f32)),
                    )
                    .child(muted(crate::i18n::text("ui.organization.select-a-collection-to-view-its-path-expand-to-see-children")))
            }))
    }
    pub fn render_organization_management(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let o = &self.organization;
        let body=div().id("organization-management").flex_1().min_h_0().min_w_0().overflow_y_scroll().p_3().flex().flex_col().gap_3()
          .child(self.stable_org_management(cx))
          .child(card().child(heading(crate::i18n::text("ui.organization.manage-collection-tree")))
            .child(muted(crate::i18n::format_text("dynamic.organization.current",&[("collection",format!("{}",o.selected.as_deref().unwrap_or(crate::i18n::text("dynamic-label.not-selected"))))])))
            .child(muted(crate::i18n::text("ui.organization.empty-collection-placeholders-stay-local-membership-and-paths-are-stored")))
            .child(Input::new(&o.folder))
            .child(div().flex().flex_wrap().gap_1()
                .child(crate::design_system::dialog_button("create-empty-folder",crate::i18n::action("create-empty-folder")).on_click(cx.listener(|this,_,_,cx|{let res=this.create_collection(cx);this.report(res,crate::i18n::text("status.local-collection-placeholder-saved"));cx.notify();})))
                .child(crate::design_system::dialog_button("drop-empty-folder",crate::i18n::action("drop-empty-folder")).on_click(cx.listener(|this,_,_,cx|{let res=this.remove_empty_collection(cx);this.report(res,crate::i18n::text("status.local-placeholder-removed"));cx.notify();})))
                .child(crate::design_system::dialog_button("preview-rename-folder",crate::i18n::action("preview-rename-folder")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.rename_collection_preview(false,cx){this.report(Err(e),"");}cx.notify();})))
                .child(crate::design_system::dialog_button("preview-remove-folder",crate::i18n::action("preview-remove-folder")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.rename_collection_preview(true,cx){this.report(Err(e),"");}cx.notify();})))
                .child(crate::design_system::dialog_button("preview-add-member",crate::i18n::action("preview-add-member")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.assign_collection_preview(false,cx){this.report(Err(e),"");}cx.notify();})))
                .child(crate::design_system::dialog_button("preview-remove-member",crate::i18n::action("preview-remove-member")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.assign_collection_preview(true,cx){this.report(Err(e),"");}cx.notify();})))))
          .child(card().child(heading(crate::i18n::text("ui.organization.saved-searches")))
            .child(muted(crate::i18n::text("ui.organization.save-current-search-criteria-not-copies-of-results-local-configuration-r")))
            .child(Input::new(&o.saved_name))
            .child(crate::design_system::dialog_button("save-search-query",crate::i18n::action("save-search-query")).on_click(cx.listener(|this,_,_,cx|{let res=this.save_query(cx);this.report(res,crate::i18n::text("status.search-criteria-saved"));cx.notify();})))
            .children(o.queries.iter().enumerate().map(|(i,(name,query))|{
                let q=query.clone();let key=name.clone();
                div().flex().gap_2().child(crate::design_system::dialog_button(("saved-run",i),crate::i18n::data(name.clone())).on_click(cx.listener(move|this,_,window,cx|{if let Err(e)=this.apply_query(q.clone(),window,cx){this.report(Err(e),"");}else{this.organization.management=false;}cx.notify();})))
                .child(crate::design_system::dialog_button(("saved-remove",i),crate::i18n::action("saved-remove")).on_click(cx.listener(move|this,_,_,cx|{let res=this.remove_query(key.clone());this.report(res,crate::i18n::text("status.saved-query-removed"));cx.notify();})))
            })));
        div().flex_1().min_h_0().min_w_0().flex().flex_col().child(body)
            .child(div().w_full().flex_shrink_0().flex().items_center().justify_end().px_3().py_2()
                .border_t_1().border_color(rgb(BORDER))
                .child(crate::design_system::dialog_button("close-org",crate::i18n::action("package.dialog.close"))
                    .on_click(cx.listener(|this,_,_,cx|{this.organization.management=false;cx.notify();}))))
            .into_any_element()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tree_keeps_parent_and_exact_count() {
        let a = vec![litshop_core::FacetValue {
            value: "研究/方法".into(),
            count: 3,
        }];
        let empty = BTreeSet::new();
        let rows = collection_rows(&a, &empty, &BTreeSet::new());
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].path, "研究");
        assert!(rows[0].children);
        assert_eq!(rows[1].count, 3);
        assert_eq!(
            collection_rows(&a, &empty, &BTreeSet::from(["研究".into()])).len(),
            1
        )
    }
}
