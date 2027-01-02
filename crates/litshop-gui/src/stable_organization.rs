//! Canonical library-level organization. Stable collection IDs survive renames,
//! moves, shared sync, and empty folders. Legacy string paths are kept separate.
use super::*;
use litshop_core::{
    CollectionDefinition, LibraryOrganization, SavedSearchDefinition, SearchQuery,
    collection_membership_key,
};
use std::collections::BTreeMap;
#[path="library_reference_tree.rs"]
mod reference_tree;
/// Shared presentation-only indentation guides for other native navigation trees.
pub(crate) fn tree_guides(depth:usize,width:f32)->Div{reference_tree::guides(depth,width)}
#[derive(Clone, Debug)]
struct TreeRow {
    id: String,
    name: String,
    depth: usize,
    has_children: bool,
    count: u64,
}
fn rows(
    org: &LibraryOrganization,
    counts: &BTreeMap<String, u64>,
    collapsed: &BTreeSet<String>,
) -> Vec<TreeRow> {
    let mut children: BTreeMap<Option<&str>, Vec<&CollectionDefinition>> = BTreeMap::new();
    for c in org.collections.iter().filter(|c| !c.deleted) {
        children.entry(c.parent_id.as_deref()).or_default().push(c)
    }
    for group in children.values_mut() {
        group.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then(a.id.cmp(&b.id))
        })
    }
    let mut stack = children
        .get(&None)
        .into_iter()
        .flatten()
        .rev()
        .map(|&c| (c, 0))
        .collect::<Vec<_>>();
    let mut visited = BTreeSet::new();
    let mut out = vec![];
    while let Some((c, depth)) = stack.pop() {
        if !visited.insert(c.id.clone()) {
            continue;
        }
        let group = children.get(&Some(c.id.as_str()));
        out.push(TreeRow {
            id: c.id.clone(),
            name: c.name.clone(),
            depth,
            has_children: group.is_some_and(|g| !g.is_empty()),
            count: counts.get(&c.id).copied().unwrap_or(0),
        });
        if !collapsed.contains(&c.id) {
            if let Some(group) = group {
                stack.extend(group.iter().rev().map(|&c| (c, depth + 1)))
            }
        }
    }
    out
}
/// Display names are used for target selection; UUIDs remain the authoritative identity.
#[derive(Clone, Debug, PartialEq, Eq)]
enum MoveTarget {
    Root,
    Collection(String),
}
#[derive(Clone)]
struct RemovalPreview {
    revision: u64,
    id: String,
    label: String,
}
fn forbidden_move_targets(org: &LibraryOrganization, selected: &str) -> BTreeSet<String> {
    let mut children: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for collection in org.collections.iter().filter(|c| !c.deleted) {
        if let Some(parent) = collection.parent_id.as_deref() {
            children
                .entry(parent)
                .or_default()
                .push(collection.id.as_str());
        }
    }
    let mut blocked = BTreeSet::new();
    let mut pending = vec![selected];
    while let Some(id) = pending.pop() {
        if blocked.insert(id.to_owned()) {
            pending.extend(children.get(id).into_iter().flatten().copied());
        }
    }
    blocked
}
fn definition_path(org: &LibraryOrganization, id: &str) -> String {
    let by_id = org
        .collections
        .iter()
        .map(|c| (c.id.as_str(), c))
        .collect::<BTreeMap<_, _>>();
    let mut labels = vec![];
    let mut seen = BTreeSet::new();
    let mut current = Some(id);
    while let Some(id) = current {
        if !seen.insert(id) {
            break;
        }
        let Some(c) = by_id.get(id) else {
            break;
        };
        labels.push(c.name.as_str());
        current = c.parent_id.as_deref();
    }
    labels.reverse();
    if labels.is_empty() {
        "未找到分类".into()
    } else {
        labels.join(" / ")
    }
}
#[derive(Clone)]
pub struct MemberPlan {
    stable_id: String,
    organization_revision: u64,
    member: bool,
    items: Vec<(String, u64, String)>,
}
#[derive(Clone)]
struct SavedPlan {
    organization_revision: u64,
    op: u8,
    before: Option<SavedSearchDefinition>,
    name: String,
    query: SearchQuery,
}
fn short_query(q: &SearchQuery) -> String {
    fn brief(values: &[String]) -> String {
        let items = values
            .iter()
            .take(8)
            .map(|v| {
                let s = v.chars().take(120).collect::<String>();
                if s.len() < v.len() {
                    format!("{s}…")
                } else {
                    s
                }
            })
            .collect::<Vec<_>>();
        format!(
            "{items:?}{}",
            if values.len() > 8 {
                crate::i18n::format_text("dynamic.organization.more",&[("count",format!("{}",values.len() - 8))])
            } else {
                String::new()
            }
        )
    }
    let text = q.text.chars().take(180).collect::<String>();
    let tail = if text.len() < q.text.len() {
        "…（预览截断）"
    } else {
        ""
    };
    format!(
        "文本：{text}{tail}；标签 {}；分类 {}；作者 {}；来源 {:?}；最多 {} 条",
        brief(&q.tags),
        brief(&q.collections),
        brief(&q.creators),
        q.kinds,
        q.limit
    )
}
/// Exact owner-selected parent at the context-menu boundary. No active
/// collection/filter or mutable management selection can substitute it.
#[derive(Clone)]
pub(super) struct CollectionAddScope{
    pub(super) root:PathBuf,pub(super) epoch:Arc<()>,pub(super) stamp:u64,
    pub(super) revision:u64,pub(super) parent:Option<String>,pub(super) label:String,
}
fn validate_add_parent(org:&LibraryOrganization,revision:u64,parent:Option<&str>)->Result<()>{
    anyhow::ensure!(org.revision==revision,crate::i18n::text("library.collection.add-stale"));
    anyhow::ensure!(parent.is_none_or(|id|org.collections.iter().any(|c|c.id==id&&!c.deleted)),
        crate::i18n::text("library.collection.add-stale"));
    Ok(())
}
fn commit_scoped_collection(lib:&mut litshop_core::Library,scope:&CollectionAddScope,name:&str)->Result<String>{
    anyhow::ensure!(lib.root()==scope.root.as_path(),crate::i18n::text("library.collection.add-stale"));
    validate_add_parent(&lib.organization()?,scope.revision,scope.parent.as_deref())?;
    lib.create_collection(scope.revision,name,scope.parent.as_deref())
}
pub struct StableOrg {
    pub state: Option<LibraryOrganization>,
    pub selected: Option<String>,
    pub active_collection: Option<String>,
    pub(super) active_unclassified:bool,
    selected_saved: Option<String>,
    pub(super) active_saved: Option<SavedSearchDefinition>,
    saved_sidebar_open: bool,
    saved_plan: Option<SavedPlan>,
    reference_tree: reference_tree::ReferenceTree,
    pub(super) collection_add_scope:Option<CollectionAddScope>,
    name: Entity<InputState>,
    move_target: Option<MoveTarget>,
    parent_picker: bool,
    removal: Option<RemovalPreview>,
    search_name: Entity<InputState>,
    history_revision: Entity<InputState>,
    pub history: Vec<(u64, usize, usize)>,
    pub plan: Option<MemberPlan>,
}
impl StableOrg {
    pub(super) fn rebind_inputs(&mut self,window:&mut Window,cx:&mut Context<Workbench>) {
        use crate::operation_dialog::rebind_input;
        let t=crate::i18n::text;
        rebind_input(&mut self.name,window,cx,t("ui.stable-organization.collection-name"),false);
        if self.collection_add_scope.is_some(){self.name.update(cx,|s,cx|s.set_value("",window,cx));}
        rebind_input(&mut self.search_name,window,cx,t("ui.stable-organization.saved-search-name"),false);
        rebind_input(&mut self.history_revision,window,cx,t("ui.stable-organization.organization-revision-number"),false);
    }

    pub fn new(window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        Self {
            state: None,
            selected: None,
            active_collection: None,
            active_unclassified:false,
            selected_saved: None,
            active_saved: None,
            saved_sidebar_open: true,
            saved_plan: None,
            reference_tree: reference_tree::ReferenceTree::default(),
            collection_add_scope:None,
            name: cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.stable-organization.collection-name"))),
            move_target: None,
            parent_picker: false,
            removal: None,
            search_name: cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.stable-organization.saved-search-name"))),
            history_revision: cx
                .new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.stable-organization.organization-revision-number"))),
            history: vec![],
            plan: None,
        }
    }
    pub fn select_after_commit(&mut self, id: String) {
        self.selected = Some(id);
        self.move_target = None;
        self.parent_picker = false;
        self.removal = None;
        self.plan = None;
    }
    pub fn set_selected_saved(&mut self, id: String) {
        self.selected_saved = Some(id);
        self.saved_plan = None;
    }
    pub(super) fn clear_saved_edit(&mut self, deleted: bool) {
        self.saved_plan = None;
        if deleted {
            self.selected_saved = None;
        }
    }
    fn revision(&self) -> Result<u64> {
        Ok(self.state.as_ref().context("文献库组织未加载")?.revision)
    }
}
impl Workbench {
    fn check_scoped_collection_add(&self,scope:&CollectionAddScope)->Result<()>{
        anyhow::ensure!(Arc::ptr_eq(&scope.epoch,&self.library_open_epoch)&&self.lib()?.root()==scope.root.as_path(),
            crate::i18n::text("library.collection.add-stale"));
        let snapshot=self.stable_org.state.as_ref().context(crate::i18n::text("library.collection.add-stale"))?;
        validate_add_parent(snapshot,scope.revision,scope.parent.as_deref())?;
        validate_add_parent(&self.lib()?.organization()?,scope.revision,scope.parent.as_deref())
    }
    pub(crate) fn open_scoped_collection_add(&mut self,scope:CollectionAddScope,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.desktop.operation.is_none()&&self.batch_preview.is_none(),crate::i18n::text("operation.close-first"));
        anyhow::ensure!(self.reference_add_scope_current(&scope),crate::i18n::text("library.collection.add-stale"));
        self.check_scoped_collection_add(&scope)?;
        self.stable_org.collection_add_scope=Some(scope);
        let result=self.open_operation(crate::operation_dialog::OperationKind::Organization,window,cx);
        if result.is_err(){self.stable_org.collection_add_scope=None;}
        result
    }
    fn submit_scoped_collection_add(&mut self,cx:&mut Context<Self>)->Result<()>{
        let scope=self.stable_org.collection_add_scope.clone().context(crate::i18n::text("library.collection.add-stale"))?;
        self.check_scoped_collection_add(&scope)?;
        let name=self.stable_org.name.read(cx).value().trim().to_owned();
        anyhow::ensure!(!name.is_empty(),crate::i18n::text("ui.stable-organization.collection-name"));
        self.start_job(crate::i18n::text("library.collection.add"),false,move|lib,_|{
            let id=commit_scoped_collection(lib,&scope,&name)?;
            Ok(jobs::Outcome{stable_selected:Some(id),message:crate::i18n::format_text("dynamic.organization.committed",&[("message",crate::i18n::text("library.collection.add").to_owned())]),..Default::default()})
        },cx)?;
        // Accepted actual writer job; the result/refresh remains authoritative.
        self.organization.management=false;cx.notify();Ok(())
    }
    pub(super) fn render_scoped_collection_add(&self,cx:&mut Context<Self>)->Div{
        let Some(scope)=self.stable_org.collection_add_scope.as_ref()else{return div();};
        div().flex_1().min_h_0().min_w_0().flex().flex_col().gap_2().p_3()
            .child(div().text_sm().min_w_0().truncate().child(crate::i18n::format_text("library.collection.parent",&[("parent",display_untrusted(&scope.label,180))])))
            .child(Input::new(&self.stable_org.name))
            .child(div().flex_1())
            .child(div().flex().items_center().justify_end().gap_2()
                .child(crate::design_system::dialog_button("collection-add-cancel",crate::i18n::action("library.collection.cancel"))
                    .on_click(cx.listener(|this,_,_,cx|{this.organization.management=false;cx.notify();})))
                .child(crate::design_system::dialog_button("collection-add-confirm",crate::i18n::action("library.collection.add"))
                    .on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.submit_scoped_collection_add(cx){this.report(Err(e),"");}cx.notify();}))))
    }
    pub fn collection_display(&self, value: &str, metadata: &litshop_core::Metadata) -> String {
        let Some(id) = litshop_core::collection_id_from_membership(value) else {
            return value.to_owned();
        };
        if let Some(org) = self.stable_org.state.as_ref() {
            let map = org
                .collections
                .iter()
                .map(|c| (c.id.as_str(), c))
                .collect::<BTreeMap<_, _>>();
            let mut labels = vec![];
            let mut current = Some(id);
            let mut visited = BTreeSet::new();
            while let Some(id) = current {
                if !visited.insert(id) {
                    break;
                }
                let Some(c) = map.get(id) else {
                    labels.clear();
                    break;
                };
                labels.push(if c.deleted {
                    crate::i18n::format_text("dynamic.organization.removed",&[("name",format!("{}",c.name))])
                } else {
                    c.name.clone()
                });
                current = c.parent_id.as_deref();
            }
            if !labels.is_empty() {
                labels.reverse();
                return labels.join("/");
            }
        }
        litshop_core::collection_path_hint(metadata, id)
            .map(|s| crate::i18n::format_text("dynamic.organization.unrestored",&[("name",format!("{s}"))]))
            .unwrap_or_else(|| crate::i18n::format_text("dynamic.organization.unrestored-id",&[("id",format!("{id}"))]))
    }
    /// Initial projection comes from the sole background writer. New epoch
    /// clears any old tree pages; do not re-open the library or load pages.
    pub(super) fn install_initial_organization(&mut self,data:LibraryOrganization,count:u64){
        let _=self.stable_org.reference_tree.rebind(&self.library_open_epoch,&data,count);
        self.stable_org.state=Some(data);
    }
    pub fn refresh_stable_org(&mut self) -> Result<()> {
        let data = self.lib()?.organization()?;
        if self
            .stable_org
            .active_saved
            .as_ref()
            .is_some_and(|snapshot| {
                !data
                    .saved_searches
                    .iter()
                    .any(|s| s == snapshot && !s.deleted)
            })
        {
            self.stable_org.active_saved = None;
            self.search_generation = self.search_generation.wrapping_add(1);
            self.search_pending = false;
            self.search_hits = None;
            self.typed_query_baseline=None;
            self.tag_facets.clear();
        }
        if self.stable_org.selected_saved.as_ref().is_some_and(|id| {
            !data
                .saved_searches
                .iter()
                .any(|s| &s.id == id && !s.deleted)
        }) {
            self.stable_org.selected_saved = None;
            self.stable_org.saved_plan = None;
        }
        let count=self.lib()?.desktop_unclassified_count()?;
        let refresh=self.stable_org.reference_tree.rebind(&self.library_open_epoch,&data,count);
        self.stable_org.state = Some(data);
        // A real page failure never turns an unloaded collection into an
        // empty one. The expanded node keeps its meaningful load row.
        for id in refresh{let _=self.load_reference_page(id.as_deref(),false);}
        Ok(())
    }
    fn select_managed_collection(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = self
            .stable_org
            .state
            .as_ref()
            .and_then(|org| org.collections.iter().find(|c| c.id == id))
            .map(|c| c.name.clone())
            .unwrap_or_default();
        self.stable_org.select_after_commit(id);
        self.stable_org
            .name
            .update(cx, |s, cx| s.set_value(name, window, cx));
    }
    fn select_stable_collection(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let key = collection_membership_key(&id)?;
        if self.library_results.is_some(){
            anyhow::ensure!(self.guard_switch(cx),"Finish current library operation");
            self.library_results=None;
        }
        self.select_managed_collection(id.clone(), window, cx);
        self.stable_org.active_collection = Some(id);
        self.stable_org.active_unclassified=false;
        self.stable_org.active_saved = None;
        self.tag_facets.clear();
        self.typed_query_baseline = Some(SearchQuery {
            collections: vec![key.clone()],
            limit: 500,
            ..Default::default()
        });
        self.filter_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.query_tags
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.query_creators
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.query_collections
            .update(cx, |s, cx| s.set_value(key, window, cx));
        self.query_limit
            .update(cx, |s, cx| s.set_value("500", window, cx));
        self.search_generation = self.search_generation.wrapping_add(1);
        self.search_pending = false;
        self.search_hits = None;
        self.search_kinds.clear();
        self.search_literal_phrase = false;
        self.refresh_rows()?;
        let scope=self.typed_query_baseline.clone().unwrap_or_default();
        self.prune_inspector_by_facets(&scope,cx);
        Ok(())
    }
    fn edit_stable_collection(&mut self, op: u8, cx: &mut Context<Self>) -> Result<()> {
        let rev = self.stable_org.revision()?;
        let selected = self.stable_org.selected.clone();
        let name = self.stable_org.name.read(cx).value().trim().to_owned();
        let parent = if op == 3 {
            match self
                .stable_org
                .move_target
                .as_ref()
                .context("请在分类树中明确选择目标父分类（或顶层）")?
            {
                MoveTarget::Root => None,
                MoveTarget::Collection(id) => Some(id.clone()),
            }
        } else {
            None
        };
        let message = match op {
            0 | 1 => "新建稳定分类",
            2 => "重命名稳定分类",
            3 => "移动稳定分类",
            4 => "移除分类定义（保留全部成员）",
            5 => "恢复分类定义",
            _ => "变更分类",
        };
        if op == 4 {
            let id = selected.context("未选择分类")?;
            let org = self.stable_org.state.as_ref().context("文献库组织未加载")?;
            let label = definition_path(org, &id);
            self.stable_org.removal = Some(RemovalPreview {
                revision: rev,
                id,
                label,
            });
            cx.notify();
            return Ok(());
        }
        self.start_job(
            message,
            false,
            move |lib, _| {
                let id = match op {
                    0 => Some(lib.create_collection(rev, &name, None)?),
                    1 => Some(lib.create_collection(
                        rev,
                        &name,
                        Some(selected.as_deref().context("请选择父分类")?),
                    )?),
                    2 => {
                        lib.rename_collection(
                            rev,
                            selected.as_deref().context("未选择分类")?,
                            &name,
                        )?;
                        selected
                    }
                    3 => {
                        lib.move_collection(
                            rev,
                            selected.as_deref().context("未选择分类")?,
                            parent.as_deref(),
                        )?;
                        selected
                    }
                    5 => {
                        lib.restore_collection(rev, selected.as_deref().context("未选择分类")?)?;
                        selected
                    }
                    _ => return Err(anyhow!("未知分类变更")),
                };
                Ok(jobs::Outcome {
                    stable_selected: id,
                    message: crate::i18n::format_text("dynamic.organization.committed",&[("message",format!("{message}"))]),
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn confirm_collection_removal(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let preview = self
            .stable_org
            .removal
            .clone()
            .context("尚未审阅移除分类定义")?;
        self.start_job(
            "移除已审阅分类定义（保留文献）",
            false,
            move |lib, _| {
                lib.delete_collection(preview.revision, &preview.id)?;
                Ok(jobs::Outcome {
                    stable_selected: Some(preview.id),
                    message: "已移除分类定义；全部文献、成员及历史保留，可恢复。".into(),
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn preview_stable_members(&mut self, member: bool, cx: &mut Context<Self>) -> Result<()> {
        let collection = self.stable_org.selected.clone().context("请选择稳定分类")?;
        let rev = self.stable_org.revision()?;
        let ids = if self.batch_selected.is_empty() {
            vec![self.selected_id()?]
        } else {
            self.batch_selected.iter().cloned().collect()
        };
        self.start_job(
            "预览稳定分类成员变更",
            false,
            move |lib, _| {
                let org = lib.organization()?;
                anyhow::ensure!(
                    org.revision == rev
                        && org
                            .collections
                            .iter()
                            .any(|c| c.id == collection && !c.deleted),
                    "组织版本已变化或分类已移除"
                );
                let key = collection_membership_key(&collection)?;
                let mut items = vec![];
                for id in ids {
                    let unit = lib.load(&id)?;
                    anyhow::ensure!(
                        !unit.deleted,
                        "批量选择包含已删除文献，请清除旧勾选后重新审阅"
                    );
                    if unit.metadata.collections.contains(&key) != member {
                        items.push((id, unit.revision, unit.title))
                    }
                }
                Ok(jobs::Outcome {
                    stable_member_plan: Some(MemberPlan {
                        stable_id: collection,
                        organization_revision: rev,
                        member,
                        items,
                    }),
                    message: "成员变更预览已生成，尚未写入文献".into(),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn apply_stable_members(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let plan = self.stable_org.plan.clone().context("没有待确认成员变更")?;
        // The exact plan, unit revisions and count are shown in the native
        // review card. Its explicit confirmation is the commit decision.
        self.start_job(
            "提交稳定分类成员修订",
            true,
            move |lib, control| {
                anyhow::ensure!(
                    lib.organization()?.revision == plan.organization_revision,
                    "分类定义修订已变化；请重新预览"
                );
                let mut completed = 0;
                let mut errors = vec![];
                let total = plan.items.len();
                for (i, (id, revision, title)) in plan.items.into_iter().enumerate() {
                    if control.cancelled() {
                        break;
                    }
                    control.report(crate::i18n::format_text("dynamic.organization.progress",&[("current",format!("{}",i + 1)),("total",format!("{}",total))]));
                    match lib.set_collection_membership(&id, revision, &plan.stable_id, plan.member)
                    {
                        Ok(()) => completed += 1,
                        Err(e) => errors.push(format!("{title}: {e:#}")),
                    }
                }
                Ok(jobs::Outcome {
                    clear_stable_member_plan: true,
                    message: format!(
                        "成员变更成功 {completed}，失败 {}，未处理 {}；{}",
                        errors.len(),
                        total - completed - errors.len(),
                        errors.join("；")
                    ),
                    ..Default::default()
                })
            },
            cx,
        )
    }
    pub(super) fn run_stable_saved_search(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let saved = self
            .stable_org
            .state
            .as_ref()
            .and_then(|org| org.saved_searches.iter().find(|s| s.id == id && !s.deleted))
            .cloned()
            .context("保存搜索定义不存在；重新加载组织")?;
        self.stable_org.set_selected_saved(saved.id.clone());
        self.stable_org
            .search_name
            .update(cx, |s, cx| s.set_value(saved.name.clone(), window, cx));
        self.set_query_inputs(&saved.query, window, cx);
        self.organization.management = false;
        self.run_exact_query(saved.query.clone(), false, Some(saved), cx)
    }
    pub(super) fn rerun_active_saved(&mut self, cx: &mut Context<Self>) -> Result<()> {
        if let Some(saved) = self.stable_org.active_saved.clone() {
            self.run_exact_query(saved.query.clone(), false, Some(saved), cx)?;
        }
        Ok(())
    }
    fn edit_saved_search(&mut self, op: u8, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(self.job.is_none(), "后台任务正在执行");
        anyhow::ensure!(
            op == 2 || !self.search_literal_phrase,
            "连续字面短语是临时模式；保存前请使用普通查询"
        );
        let org = self.stable_org.state.as_ref().context("组织定义未加载")?;
        let before = match op {
            0 => None,
            1 | 2 => Some(
                org.saved_searches
                    .iter()
                    .find(|s| self.stable_org.selected_saved.as_ref() == Some(&s.id) && !s.deleted)
                    .cloned()
                    .context("请选择当前活动保存搜索")?,
            ),
            _ => anyhow::bail!("未知操作"),
        };
        let name = if op == 2 {
            before.as_ref().unwrap().name.clone()
        } else {
            self.stable_org
                .search_name
                .read(cx)
                .value()
                .trim()
                .to_owned()
        };
        anyhow::ensure!(!name.is_empty(), "请输入保存搜索名称");
        let query = if op == 2 {
            before.as_ref().unwrap().query.clone()
        } else if let Some(saved) = self
            .stable_org
            .active_saved
            .as_ref()
            .filter(|s| self.query_inputs_match(&s.query, cx))
        {
            saved.query.clone()
        } else {
            self.current_search_query(cx)?
        };
        self.stable_org.saved_plan = Some(SavedPlan {
            organization_revision: org.revision,
            op,
            before,
            name,
            query,
        });
        cx.notify();
        Ok(())
    }
    fn confirm_saved_search_edit(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let plan = self
            .stable_org
            .saved_plan
            .clone()
            .context("请先审阅保存搜索定义")?;
        if plan.op != 2 {
            let name = self
                .stable_org
                .search_name
                .read(cx)
                .value()
                .trim()
                .to_owned();
            let query = if let Some(saved) = self
                .stable_org
                .active_saved
                .as_ref()
                .filter(|s| self.query_inputs_match(&s.query, cx))
            {
                saved.query.clone()
            } else {
                self.current_search_query(cx)?
            };
            anyhow::ensure!(
                !self.search_literal_phrase
                    && name == plan.name
                    && serde_json::to_vec(&query)? == serde_json::to_vec(&plan.query)?,
                "审阅后查询草稿已变化，请重新审阅"
            );
        }
        if let Some(before) = plan.before.as_ref() {
            anyhow::ensure!(
                self.stable_org.selected_saved.as_ref() == Some(&before.id),
                "所选保存搜索已变化"
            );
        }
        self.start_job(
            "提交已审阅的库级保存搜索定义",
            false,
            move |lib, _| {
                let org = lib.organization()?;
                anyhow::ensure!(
                    org.revision == plan.organization_revision,
                    "组织修订已变化，请重新审阅"
                );
                if let Some(before) = plan.before.as_ref() {
                    anyhow::ensure!(
                        org.saved_searches.iter().any(|s| s == before && !s.deleted),
                        "保存搜索身份已变化"
                    );
                }
                let id = match plan.op {
                    0 => Some(lib.create_saved_search(
                        plan.organization_revision,
                        &plan.name,
                        plan.query,
                    )?),
                    1 => {
                        let id = plan.before.context("无待更新定义")?.id;
                        lib.update_saved_search(
                            plan.organization_revision,
                            &id,
                            &plan.name,
                            plan.query,
                        )?;
                        Some(id)
                    }
                    2 => {
                        lib.delete_saved_search(
                            plan.organization_revision,
                            &plan.before.context("无待删除定义")?.id,
                        )?;
                        None
                    }
                    _ => anyhow::bail!("未知保存搜索操作"),
                };
                Ok(jobs::Outcome {
                    stable_saved_selected: id,
                    clear_stable_saved_edit: true,
                    clear_deleted_saved: plan.op == 2,
                    message: "库级保存搜索定义已提交为新组织修订；未删除或修改文献。".into(),
                    ..Default::default()
                })
            },
            cx,
        )
    }
    pub(super) fn render_saved_search_sidebar(&self, cx: &mut Context<Self>) -> Div {
        let n = self.stable_org.state.as_ref().map_or(0, |o| {
            o.saved_searches.iter().filter(|s| !s.deleted).count()
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                crate::design_system::action(
                    "saved-sidebar-toggle", "bookmark",
                    crate::i18n::detail("saved-sidebar-toggle",format!("{n}")), true
                )
                .justify_start().on_click(cx.listener(|this, _, _, cx| {
                    this.stable_org.saved_sidebar_open = !this.stable_org.saved_sidebar_open;
                    cx.notify();
                })),
            )
            .children(self.stable_org.active_saved.as_ref().map(|saved| {
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(muted(display_untrusted(&saved.name,120)).w_full().max_h(px(36.)).overflow_hidden().text_color(rgb(crate::design_system::ACCENT)))
                    .child(
                        button("rerun-active-saved", crate::i18n::action("rerun-active-saved")).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Err(e) = this.rerun_active_saved(cx) {
                                    this.report(Err(e), "");
                                }
                                cx.notify();
                            },
                        )),
                    )
            }))
            .children((self.stable_org.saved_sidebar_open&&n>0).then(|| {
                uniform_list(
                    "stable-saved-sidebar-list",
                    n,
                    cx.processor(
                        move |this: &mut Workbench, range: std::ops::Range<usize>, _, cx| {
                            let defs = this
                                .stable_org
                                .state
                                .as_ref()
                                .into_iter()
                                .flat_map(|o| o.saved_searches.iter())
                                .filter(|s| !s.deleted)
                                .skip(range.start)
                                .take(range.len())
                                .map(|s| (s.id.clone(), s.name.clone()))
                                .collect::<Vec<_>>();
                            defs.into_iter()
                                .enumerate()
                                .map(|(offset, (id, name))| {
                                    let active = this
                                        .stable_org
                                        .active_saved
                                        .as_ref()
                                        .is_some_and(|s| s.id == id);
                                    div().h(px(34.)).child(
                                        crate::design_system::action(
                                            ("stable-saved-sidebar", range.start + offset),"bookmark",
                                            crate::i18n::data(format!("{}{}", if active { "• " } else { "" }, name)),true
                                        ).justify_start()
                                        .on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                if let Err(e) =
                                                    this.run_stable_saved_search(&id, window, cx)
                                                {
                                                    this.report(Err(e), "");
                                                } else {
                                                    this.stable_org.saved_sidebar_open = false;
                                                }
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                })
                                .collect::<Vec<_>>()
                        },
                    ),
                )
                .h(px((n.clamp(1, 3) * 34) as f32))
            }))
    }
    fn show_org_history(&mut self, cx: &mut Context<Self>) -> Result<()> {
        self.start_job(
            "读取组织定义历史",
            false,
            |lib, _| {
                let list = lib
                    .organization_history()?
                    .into_iter()
                    .map(|r| (r.revision, r.collections.len(), r.saved_searches.len()))
                    .collect();
                Ok(jobs::Outcome {
                    org_history: Some(list),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn restore_org_history(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let expected = self.stable_org.revision()?;
        let rev = self
            .stable_org
            .history_revision
            .read(cx)
            .value()
            .trim()
            .parse::<u64>()
            .context("请输入组织历史修订")?;
        if MessageDialog::new().set_title(crate::i18n::text("dialog.stable-organization.restore-the-selected-organization-revision")).set_description(crate::i18n::text("dialog.stable-organization.restore-collection-and-saved-search-definitions-as-a-new-revision")).set_buttons(MessageButtons::YesNo).show()!=MessageDialogResult::Yes{return Ok(())}
        self.start_job(
            "恢复组织定义历史为新修订",
            false,
            move |lib, _| {
                lib.restore_organization_revision(expected, rev)?;
                Ok(jobs::Outcome::message(
                    "组织历史已恢复为新修订；成员和文献文件未修改",
                ))
            },
            cx,
        )
    }
    pub fn stable_collection_tree(&self,width:f32,cx:&mut Context<Self>)->Div {
        reference_tree::render(self,width,cx)
    }
    pub fn stable_org_management(&self, cx: &mut Context<Self>) -> Div {
        let Some(org) = self.stable_org.state.as_ref() else {
            return card().child(muted(crate::i18n::text("ui.stable-organization.organization-not-loaded")));
        };
        let selected = self
            .stable_org
            .selected
            .as_ref()
            .and_then(|id| org.collections.iter().find(|c| &c.id == id));
        let all = rows(org, &BTreeMap::new(), &BTreeSet::new());
        let manage_rows = all.clone();
        let blocked = selected
            .map(|c| forbidden_move_targets(org, &c.id))
            .unwrap_or_default();
        let target_rows = all
            .into_iter()
            .filter(|r| !blocked.contains(&r.id))
            .collect::<Vec<_>>();
        let picked = self
            .stable_org
            .move_target
            .as_ref()
            .map(|target| match target {
                MoveTarget::Root => "顶层分类".into(),
                MoveTarget::Collection(id) => definition_path(org, id),
            })
            .unwrap_or_else(|| "尚未选择目标".into());
        let selected_live = selected.is_some_and(|c| !c.deleted);
        card()
            .child(heading(crate::i18n::text("ui.stable-organization.stable-library-collections-and-saved-searches")))
            .child(muted(format!(
                "组织修订 {} · 选择：{}",
                org.revision,
                selected
                    .map(|c| format!(
                        "{}{}",
                        definition_path(org, &c.id),
                        if c.deleted { "（已移除）" } else { "" }
                    ))
                    .unwrap_or_else(|| "未选择".into())
            )))
            .child(muted(
                crate::i18n::text("ui.stable-organization.stable-uuids-stay-unchanged-selection-in-the-management-tree-does-not-ch"),
            ))
            .child(
                uniform_list(
                    "stable-management-tree",
                    manage_rows.len(),
                    cx.processor(
                        move |this: &mut Workbench, range: std::ops::Range<usize>, _, cx| {
                            range
                                .filter_map(|i| manage_rows.get(i).map(|row| (i, row)))
                                .map(|(i, row)| {
                                    let id = row.id.clone();
                                    let active = this.stable_org.selected.as_ref() == Some(&id);
                                    div()
                                        .h(px(33.))
                                        .flex()
                                        .items_center()
                                        .pl(px((row.depth.min(14) * 14) as f32))
                                        .child(
                                            button(
                                                ("stable-manage-select", i),
                                                crate::i18n::data(format!(
                                                    "{}{}",
                                                    if active { "● " } else { "" },
                                                    row.name
                                                )),
                                            )
                                            .on_click(
                                                cx.listener(move |this, _, window, cx| {
                                                    this.select_managed_collection(
                                                        id.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                    cx.notify();
                                                }),
                                            ),
                                        )
                                })
                                .collect::<Vec<_>>()
                        },
                    ),
                )
                .h(px(132.)),
            )
            .child(Input::new(&self.stable_org.name))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        button(("stable-org-op", 0usize), crate::i18n::action("stable-org-op")).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Err(e) = this.edit_stable_collection(0, cx) {
                                    this.report(Err(e), "");
                                }
                                cx.notify();
                            },
                        )),
                    )
                    .children(
                        selected_live
                            .then(|| {
                                [(crate::i18n::action("stable-org-add-child"), 1u8), (crate::i18n::action("stable-org-rename"), 2), (crate::i18n::action("stable-org-remove"), 4)]
                                    .into_iter()
                                    .map(|(label, i)| {
                                        button(("stable-org-op", i as usize), label).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                if let Err(e) = this.edit_stable_collection(i, cx) {
                                                    this.report(Err(e), "");
                                                }
                                                cx.notify();
                                            }),
                                        )
                                    })
                                    .collect::<Vec<_>>()
                            })
                            .into_iter()
                            .flatten(),
                    )
                    .children(selected.is_some_and(|c| c.deleted).then(|| {
                        button(("stable-org-op", 5usize), crate::i18n::action("stable-org-op-restore")).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Err(e) = this.edit_stable_collection(5, cx) {
                                    this.report(Err(e), "");
                                }
                                cx.notify();
                            },
                        ))
                    })),
            )
            .children(selected_live.then(|| {
                card()
                    .child(muted(crate::i18n::format_text("dynamic.organization.destination",&[("destination",format!("{picked}"))])))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .child(
                                button(
                                    "stable-pick-parent",
                                    if self.stable_org.parent_picker {
                                        crate::i18n::action("stable-pick-parent-close")
                                    } else {
                                        crate::i18n::action("stable-pick-parent")
                                    },
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.stable_org.parent_picker =
                                            !this.stable_org.parent_picker;
                                        cx.notify();
                                    },
                                )),
                            )
                            .children(self.stable_org.move_target.is_some().then(|| {
                                button("stable-confirm-move", crate::i18n::action("stable-confirm-move")).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        if let Err(e) = this.edit_stable_collection(3, cx) {
                                            this.report(Err(e), "");
                                        }
                                        cx.notify();
                                    }),
                                )
                            })),
                    )
                    .children(self.stable_org.parent_picker.then(|| {
                        div()
                            .child(muted(crate::i18n::text("ui.stable-organization.a-collection-cannot-move-into-itself-or-a-descendant")))
                            .child(
                                button("stable-target-root", crate::i18n::action("stable-target-root")).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.stable_org.move_target = Some(MoveTarget::Root);
                                        this.stable_org.parent_picker = false;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                uniform_list(
                                    "stable-target-tree",
                                    target_rows.len(),
                                    cx.processor(
                                        move |_this: &mut Workbench,
                                              range: std::ops::Range<usize>,
                                              _,
                                              cx| {
                                            range
                                                .filter_map(|i| {
                                                    target_rows.get(i).map(|row| (i, row))
                                                })
                                                .map(|(i, row)| {
                                                    let id = row.id.clone();
                                                    div()
                                                        .h(px(33.))
                                                        .pl(px((row.depth.min(14) * 14) as f32))
                                                        .child(
                                                            button(
                                                                ("stable-target-select", i),
                                                                crate::i18n::data(row.name.clone()),
                                                            )
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.stable_org.move_target =
                                                                        Some(
                                                                            MoveTarget::Collection(
                                                                                id.clone(),
                                                                            ),
                                                                        );
                                                                    this.stable_org.parent_picker =
                                                                        false;
                                                                    cx.notify();
                                                                },
                                                            )),
                                                        )
                                                })
                                                .collect::<Vec<_>>()
                                        },
                                    ),
                                )
                                .h(px(150.)),
                            )
                    }))
            }))
            .children(self.stable_org.removal.as_ref().map(|preview| {
                card()
                    .child(heading(crate::i18n::text("ui.stable-organization.review-collection-definition-removal")))
                    .child(muted(format!(
                        "{} · 组织修订 {}。文献、成员、历史不删除；如有子分类需先移动或移除。",
                        preview.label, preview.revision
                    )))
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(button("stable-confirm-removal", crate::i18n::action("stable-confirm-removal")).on_click(
                                cx.listener(|this, _, _, cx| {
                                    if let Err(e) = this.confirm_collection_removal(cx) {
                                        this.report(Err(e), "");
                                    }
                                    cx.notify();
                                }),
                            ))
                            .child(button("stable-cancel-removal", crate::i18n::action("stable-cancel-removal")).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.stable_org.removal = None;
                                    cx.notify();
                                }),
                            )),
                    )
            }))
            .children(
                org.collections
                    .iter()
                    .filter(|c| c.deleted)
                    .take(100)
                    .enumerate()
                    .map(|(i, c)| {
                        let id = c.id.clone();
                        button(("stable-deleted", i), crate::i18n::data(format!("{}: {}",crate::i18n::text("text-removed-selection"),c.name))).on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.select_managed_collection(id.clone(), window, cx);
                                cx.notify();
                            }),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(
                        button("stable-add-members", crate::i18n::action("stable-add-members")).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Err(e) = this.preview_stable_members(true, cx) {
                                    this.report(Err(e), "");
                                }
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        button("stable-remove-members", crate::i18n::action("stable-remove-members")).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Err(e) = this.preview_stable_members(false, cx) {
                                    this.report(Err(e), "");
                                }
                                cx.notify();
                            },
                        )),
                    ),
            )
            .children(self.stable_org.plan.as_ref().map(|p| {
                card()
                    .child(muted(format!(
                        "{} {} 项文献成员关系（预览）",
                        if p.member { "加入" } else { "移除" },
                        p.items.len()
                    )))
                    .child(
                        uniform_list(
                            "stable-member-preview-items",
                            p.items.len(),
                            cx.processor(
                                |this: &mut Workbench, range: std::ops::Range<usize>, _, _| {
                                    range
                                        .filter_map(|i| this.stable_org.plan.as_ref()?.items.get(i))
                                        .map(|(_, r, t)| {
                                            div().h(px(28.)).child(muted(crate::i18n::format_text("dynamic.organization.revision-title",&[("title",format!("{t}")),("revision",format!("{r}"))])))
                                        })
                                        .collect::<Vec<_>>()
                                },
                            ),
                        )
                        .h(px(100.)),
                    )
                    .child(muted(
                        crate::i18n::text("ui.stable-organization.confirm-to-commit-each-new-revision-completed-changes-remain-on-cancella"),
                    ))
                    .child(
                        button("stable-confirm-members", crate::i18n::action("stable-confirm-members")).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Err(e) = this.apply_stable_members(cx) {
                                    this.report(Err(e), "");
                                }
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        button("stable-cancel-members", crate::i18n::action("stable-cancel-members")).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.stable_org.plan = None;
                                cx.notify();
                            },
                        )),
                    )
            }))
            .child(
                card()
                    .child(heading(crate::i18n::text("ui.stable-organization.library-saved-searches")))
                    .child(Input::new(&self.stable_org.search_name))
                    .child(
                        div().flex().flex_wrap().gap_1().children(
                            [crate::i18n::action("stable-saved-create"), crate::i18n::action("stable-saved-update"), crate::i18n::action("stable-saved-remove")]
                                .into_iter()
                                .enumerate()
                                .map(|(i, label)| {
                                    button(("stable-saved-op", i), label).on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            if let Err(e) = this.edit_saved_search(i as u8, cx) {
                                                this.report(Err(e), "");
                                            }
                                            cx.notify();
                                        },
                                    ))
                                }),
                        ),
                    )
                    .children(self.stable_org.saved_plan.as_ref().map(|plan| {
                        card()
                            .bg(rgb(0xFFF6D9))
                            .child(heading(crate::i18n::text("ui.stable-organization.review-saved-search-definition")))
                            .child(muted(format!(
                                "组织修订 {} · {}",
                                plan.organization_revision,
                                match plan.op {
                                    0 => "创建",
                                    1 => "更新",
                                    _ => "移除",
                                }
                            )))
                            .children(plan.before.as_ref().map(|before| {
                                muted(format!(
                                    "原定义：{} · {}",
                                    before.name,
                                    short_query(&before.query)
                                ))
                            }))
                            .children((plan.op != 2).then(|| {
                                muted(format!(
                                    "新定义：{} · {}",
                                    plan.name,
                                    short_query(&plan.query)
                                ))
                            }))
                            .child(muted(
                                crate::i18n::text("ui.stable-organization.update-only-the-library-query-definition-literature-is-not-deleted-origi"),
                            ))
                            .child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .child(button("saved-confirm-plan", crate::i18n::action("saved-confirm-plan")).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            if let Err(e) = this.confirm_saved_search_edit(cx) {
                                                this.report(Err(e), "");
                                            }
                                            cx.notify();
                                        }),
                                    ))
                                    .child(button("saved-cancel-plan", crate::i18n::action("saved-cancel-plan")).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.stable_org.saved_plan = None;
                                            cx.notify();
                                        }),
                                    )),
                            )
                    }))
                    .child(
                        uniform_list(
                            "stable-saved-management-list",
                            org.saved_searches.iter().filter(|s| !s.deleted).count(),
                            cx.processor(
                                |this: &mut Workbench, range: std::ops::Range<usize>, _, cx| {
                                    let defs = this
                                        .stable_org
                                        .state
                                        .as_ref()
                                        .into_iter()
                                        .flat_map(|o| o.saved_searches.iter())
                                        .filter(|s| !s.deleted)
                                        .skip(range.start)
                                        .take(range.len())
                                        .map(|s| (s.id.clone(), s.name.clone()))
                                        .collect::<Vec<_>>();
                                    defs.into_iter()
                                        .enumerate()
                                        .map(|(offset, (id, name))| {
                                            let selected = this.stable_org.selected_saved.as_ref()
                                                == Some(&id);
                                            div().h(px(34.)).child(
                                                button(
                                                    ("stable-saved-select", range.start + offset),
                                                    crate::i18n::data(format!(
                                                        "{}{}",
                                                        if selected { "• " } else { "" },
                                                        name
                                                    )),
                                                )
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        if let Err(e) = this
                                                            .run_stable_saved_search(
                                                                &id, window, cx,
                                                            )
                                                        {
                                                            this.report(Err(e), "");
                                                        }
                                                        cx.notify();
                                                    },
                                                )),
                                            )
                                        })
                                        .collect::<Vec<_>>()
                                },
                            ),
                        )
                        .h(px((org
                            .saved_searches
                            .iter()
                            .filter(|s| !s.deleted)
                            .count()
                            .clamp(1, 5)
                            * 34) as f32)),
                    ),
            )
            .child(
                card()
                    .child(heading(crate::i18n::text("ui.stable-organization.organization-definition-history")))
                    .child(
                        button("stable-history", crate::i18n::action("stable-history")).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Err(e) = this.show_org_history(cx) {
                                    this.report(Err(e), "");
                                }
                                cx.notify();
                            },
                        )),
                    )
                    .children(
                        self.stable_org
                            .history
                            .iter()
                            .rev()
                            .take(20)
                            .map(|(r, c, s)| muted(crate::i18n::format_text("dynamic.organization.revision-count",&[("revision",format!("{r}")),("collections",format!("{c}")),("searches",format!("{s}"))]))),
                    )
                    .child(Input::new(&self.stable_org.history_revision))
                    .child(
                        button("stable-history-restore", crate::i18n::action("stable-history-restore")).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Err(e) = this.restore_org_history(cx) {
                                    this.report(Err(e), "");
                                }
                                cx.notify();
                            },
                        )),
                    ),
            )
    }
}

#[cfg(test)]
mod scoped_collection_add_tests{
    use super::*;
    #[test]
    #[ignore="actual library fixture on canonical isolated ext4 temporary root"]
    fn actual_context_collection_add_binds_exact_parent_root_and_revision()->Result<()>{
        let tmp=tempfile::tempdir()?;let mut lib=litshop_core::Library::open(tmp.path().join("library"))?;
        let make=|lib:&litshop_core::Library,parent:Option<String>|->Result<CollectionAddScope>{
            Ok(CollectionAddScope{root:lib.root().to_owned(),epoch:Arc::new(()),stamp:1,revision:lib.organization()?.revision,parent,label:"fixture".into()})
        };
        let root=make(&lib,None)?;
        let a=commit_scoped_collection(&mut lib,&root,"A")?;
        assert!(commit_scoped_collection(&mut lib,&root,"stale duplicate").is_err());
        let b_scope=make(&lib,None)?;let b=commit_scoped_collection(&mut lib,&b_scope,"B")?;
        let a_scope=make(&lib,Some(a.clone()))?;
        let child=commit_scoped_collection(&mut lib,&a_scope,"Child")?;
        let org=lib.organization()?;
        assert_eq!(org.collections.iter().find(|c|c.id==child).unwrap().parent_id.as_deref(),Some(a.as_str()));
        assert!(org.collections.iter().find(|c|c.id==b).unwrap().parent_id.is_none());
        let before=org.revision;
        let mut wrong=make(&lib,Some(a))?;wrong.root=tmp.path().join("other");
        assert!(commit_scoped_collection(&mut lib,&wrong,"Foreign").is_err());
        let current=lib.organization()?.revision;lib.delete_collection(current,&b)?;
        let deleted=make(&lib,Some(b))?;
        assert!(commit_scoped_collection(&mut lib,&deleted,"Deleted parent").is_err());
        assert_eq!(lib.organization()?.revision,before+1);
        assert_eq!(lib.organization()?.collections.len(),3);
        Ok(())
    }
}
