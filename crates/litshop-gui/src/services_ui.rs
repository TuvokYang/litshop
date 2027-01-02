use super::*;
use crate::native_sync_ui as native;
use gpui::{AnyElement, ClipboardItem};
use litshop_capture::{FeedEntry, Record};
use litshop_citations::{CitationCluster, CitationItemRequest, CitationRequest};
use litshop_sync::{DavClient, PlaintextKey, SyncOptions, WireEncoding};
use sha2::{Digest, Sha256};

/// Compact preferences group, distinct from reviewed action panels.
pub(super) fn pref_group(title: &'static str) -> Div {
    div().flex().flex_col().gap_2().pb_3().border_b_1().border_color(rgb(BORDER))
        .child(div().text_sm().text_color(rgb(INK)).child(title))
}
pub(super) fn pref_button(id:impl Into<ElementId>,text:crate::i18n::ActionText)->Stateful<Div>{
    button(id,text).h(px(crate::design_system::CONTROL_HEIGHT)).min_w(px(56.)).flex_shrink_0().flex().items_center().justify_center().px_3().py_0().text_color(rgb(INK)).rounded_sm()
}
fn reader_default_role(tab:crate::desktop_ui::ServiceTab)->litshop_plugins::agent_profiles::AgentRoleKind{
    use litshop_plugins::agent_profiles::AgentRoleKind;
    if tab==crate::desktop_ui::ServiceTab::Translation{AgentRoleKind::Translator}else{AgentRoleKind::Assistant}
}
fn reader_model_label(profile:&litshop_plugins::agent_profiles::AgentProfile)->String{
    let (_,model)=litshop_plugins::agent_settings_projection::saved_model_choice(profile);
    let name=display_untrusted(&profile.name,160);
    match model.filter(|m|litshop_plugins::agent_settings_projection::public_model_label(m)){
        Some(model)=>format!("{name} · {model}"),None=>name,
    }
}
impl Workbench{
    fn render_reader_model_setting(&self,tab:crate::desktop_ui::ServiceTab,cx:&mut Context<Self>)->Div{
        use litshop_plugins::agent_profiles::{AgentRegistry,default_registry_path};
        use gpui_component::{button::Button,menu::{DropdownMenu,PopupMenuItem},Sizable};
        let role=reader_default_role(tab);
        let t=crate::i18n::text;
        let mut group=pref_group(t("reader.settings.default-model"));
        let Ok(registry)=default_registry_path().and_then(|path|AgentRegistry::load(&path))else{return group.child(muted(t("reader.assistant.unavailable")))};
        let choices=registry.profiles.iter().filter(|p|p.reader_role_eligible(role)).map(|p|(p.id.clone(),p.revision,reader_model_label(p))).collect::<Vec<_>>();
        let default=registry.reader_default(role).map(reader_model_label).unwrap_or_else(||t("reader.settings.unconfigured").to_owned());
        let weak=cx.weak_entity();let clear=weak.clone();
        group=group.child(Button::new("reader-default-model").small().label(default).dropdown_menu(move|mut menu,_,_|{
            let clear=clear.clone();
            menu=menu.item(PopupMenuItem::new(t("reader.settings.unconfigured")).on_click(move|_,_,cx|{let _=clear.update(cx,|this,cx|this.change_reader_default(role,None,cx));}));
            for (id,revision,label) in &choices{
                let id=id.clone();let rev=*revision;let weak=weak.clone();
                menu=menu.item(PopupMenuItem::new(label.clone()).on_click(move|_,_,cx|{let _=weak.update(cx,|this,cx|this.change_reader_default(role,Some((id.clone(),rev)),cx));}));
            }
            menu
        }));
        if registry.profiles.iter().all(|p|!p.reader_role_eligible(role)){
            group=group.child(muted(t("reader.settings.no-models")));
        }
        group
    }
    fn change_reader_default(&mut self,role:litshop_plugins::agent_profiles::AgentRoleKind,choice:Option<(String,u64)>,cx:&mut Context<Self>){
        use litshop_plugins::agent_profiles::{AgentRegistry,default_registry_path};
        let result=(||->Result<()>{
            let path=default_registry_path()?;let mut registry=AgentRegistry::load(&path)?;
            if let Some((id,rev))=choice.as_ref(){
                anyhow::ensure!(registry.profiles.iter().any(|p|&p.id==id&&p.revision==*rev),"Model configuration changed");
            }
            registry.set_reader_default(role,choice.as_ref().map(|(id,_)|id.as_str()))?;
            registry.save(&path)
        })();
        self.report(result,crate::i18n::text("reader.settings.saved"));cx.notify();
    }
}
pub(super) fn adaptive_chunk_summary(report:&litshop_sync::DirectoryChunkAdaptation)->Option<String>{
    let ceiling=report.learned_chunk_ceiling?;
    let mib=ceiling as f64/(1024.*1024.);
    let mib=if mib.fract()==0.{format!("{mib:.0}")}else{format!("{mib:.2}")};
    Some(if report.observed_http_413==0&&report.retained_journal_ceiling{
        crate::i18n::format_text("dynamic.sync.adaptive-chunk-retained",&[("mib",mib)])
    }else{
        crate::i18n::format_text("dynamic.sync.adaptive-chunk",&[("mib",mib),("count",report.observed_http_413.to_string())])
    })
}
#[derive(Clone, Debug)]
pub struct RemotePlan {
    pub unit_id: String,
    pub details: String,
    binding: [u8; 32],
    manifest: Option<litshop_sync::DirectoryManifest>,
}
#[derive(Clone)]
pub(super) struct SyncConfig {
    pub(super) server: String,
    user: String,
    password: String,
    pub(super) key: WireEncoding,
    chunk_size: usize,
    pub(super) unit_id: String,
}
impl SyncConfig {
    pub(super) fn client(&self) -> Result<DavClient> {
        let user=(!self.user.is_empty()).then_some(self.user.as_str());
        let password=(!self.password.is_empty()).then_some(self.password.as_str());
        match self.key {
            WireEncoding::Encrypted(_)=>DavClient::new(&self.server,user,password),
            WireEncoding::Plaintext(token)=>DavClient::for_plaintext(&self.server,user,password,token),
        }
    }
    pub(super) fn history_remote_locator(&self) -> Option<litshop_sync_native::recovery_history::RemoteLocator> {
        use litshop_sync_native::recovery_history::remote_locator_digest;
        match self.key {WireEncoding::Encrypted(_)=>remote_locator_digest(&self.server,true,None),WireEncoding::Plaintext(token)=>remote_locator_digest(&self.server,false,Some(&token.library_id()))}.ok()
    }
    pub(super) fn binding(&self) -> [u8; 32] {
        let mut digest = Sha256::new();
        digest.update(b"lit-gui-dav-reviewed-config-v1");
        for value in [
            self.server.as_bytes(),
            self.user.as_bytes(),
            self.password.as_bytes(),
        ] {
            digest.update((value.len() as u64).to_be_bytes());
            digest.update(value);
        }
        match self.key {WireEncoding::Encrypted(key)=>{digest.update([0]);digest.update(key);},WireEncoding::Plaintext(key)=>{digest.update([1]);digest.update(key.library_id().as_bytes());}}
        digest.update((self.chunk_size as u64).to_be_bytes());
        digest.finalize().into()
    }
}
#[derive(Clone)]
pub struct CatalogView {
    catalog_id: Option<String>,
    entries: Vec<litshop_sync::CatalogEntry>,
    binding: [u8; 32],
}
#[derive(Clone,Copy,Debug)]
pub(crate) struct PlainConnection {
    endpoint: [u8;32],
    token: PlaintextKey,
    verified_credentials: Option<[u8;32]>,
}
fn credentials_binding(server:&str,user:&str,password:&str)->[u8;32]{
    let mut h=Sha256::new();h.update(b"lit-gui-dav-session-binding-v1");
    for v in [server,user,password]{h.update((v.len() as u64).to_be_bytes());h.update(v.as_bytes());}h.finalize().into()
}
fn endpoint_binding(server:&str,user:&str)->[u8;32]{
    let mut h=Sha256::new();
    h.update(b"lit-gui-plaintext-endpoint-v1");
    for v in [server,user]{h.update((v.len() as u64).to_be_bytes());h.update(v.as_bytes());}
    h.finalize().into()
}
pub struct Services {
    pub open: bool,
    mcp_prompts_open: bool,
    pub(super) mcp_audit_output: Option<String>,
    recovery_index_details: bool,
    pub sync_review_open: bool,
    pub(super) sync_dialog:crate::sync_dialog_ui::SyncDialogState,
    pub last_local_merge: Option<String>,
    pub output: String,
    pub output_open: bool,
    pub remote_plan: Option<RemotePlan>,
    pub catalog: Option<CatalogView>,
    pub sync_preview: Option<litshop_sync::LibrarySyncPreview>,
    pub sync_binding: Option<[u8; 32]>,
    pub pending_abandon: Option<String>,
    pub(super) independent_discovery: Option<crate::sync_recovery_ui::IndependentDiscoveryView>,
    pub(super) gate_repair_review: Option<crate::sync_recovery_ui::GateRepairReview>,
    pub(super) maintenance_review: Option<crate::maintenance_ui::MaintenanceReview>,
    pub(super) independent_recovery: Option<crate::sync_recovery_ui::IndependentRecoveryView>,
    pub(super) recovery_history: crate::recovery_history_ui::HistoryState,
    pub(super) fulltext_recovery: Option<crate::sync_recovery_ui::FullTextRecovery>,
    pub merged_approvals: std::collections::BTreeMap<String, litshop_sync::MergedPushApproval>,
    pub sync_status: Option<litshop_sync::DeviceSyncStatus>,
    pub metadata_choice: Option<litshop_sync::MetadataConflictChoice>,
    pub organization_review: Option<litshop_core::OrganizationMergePreview>,
    pub organization_approval: Option<litshop_sync::MetadataMergeApproval>,
    pub organization_review_offset: usize,
    pub record_preview: Option<Record>,
    pub feed_preview: Vec<FeedEntry>,
    sync_url: Entity<InputState>,
    sync_user: Entity<InputState>,
    sync_password: Entity<InputState>,
    sync_key: Entity<InputState>,
    encrypted_compat: bool,
    plain_connection: Option<PlainConnection>,
    plain_create_review: Option<[u8;32]>,
    sync_advanced: bool,
    recovery_advanced: bool,
    sync_chunk: Entity<InputState>,
    scrub_days: Entity<InputState>,
    sync_unit: Entity<InputState>,
    citation_style: Entity<InputState>,
    citation_locale: Entity<InputState>,
    citation_locator: Entity<InputState>,
    identifier: Entity<InputState>,
    feed_url: Entity<InputState>,

}
impl Services {
    pub(super) fn rebind_inputs(&mut self,window:&mut Window,cx:&mut Context<Workbench>) {
        use crate::operation_dialog::rebind_input;
        let t=crate::i18n::text;
        rebind_input(&mut self.sync_url,window,cx,"https://example.org/dav/lit/",false);
        rebind_input(&mut self.sync_user,window,cx,t("ui.services-ui.webdav-username"),false);
        rebind_input(&mut self.sync_password,window,cx,t("ui.services-ui.webdav-password-this-session-only"),true);
        rebind_input(&mut self.sync_key,window,cx,t("ui.services-ui.64-character-hexadecimal-encryption-key"),true);
        rebind_input(&mut self.sync_chunk,window,cx,"",false);
        rebind_input(&mut self.scrub_days,window,cx,"",false);
        rebind_input(&mut self.sync_unit,window,cx,t("ui.services-ui.item-uuid-empty-current-selection"),false);
        rebind_input(&mut self.citation_style,window,cx,"",false);
        rebind_input(&mut self.citation_locale,window,cx,"",false);
        rebind_input(&mut self.citation_locator,window,cx,t("ui.services-ui.page-locator-optional"),false);
    }
    pub(super) fn rebind_capture_inputs(&mut self,window:&mut Window,cx:&mut Context<Workbench>){
        use crate::operation_dialog::rebind_input;
        let t=crate::i18n::text;
        rebind_input(&mut self.identifier,window,cx,t("ui.services-ui.doi-isbn-pmid-arxiv-known-identifier-links-supported"),false);
        rebind_input(&mut self.feed_url,window,cx,t("ui.services-ui.rss-or-atom-url"),false);
    }
    pub fn new(window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let scrub_days = cx.new(|cx| InputState::new(window, cx).default_value("30"));
        let sync_url =
            cx.new(|cx| InputState::new(window, cx).placeholder("https://example.org/dav/lit/"));
        let sync_user = cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.services-ui.webdav-username")));
        let sync_password = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(crate::i18n::text("ui.services-ui.webdav-password-this-session-only"))
        });
        let sync_key = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(crate::i18n::text("ui.services-ui.64-character-hexadecimal-encryption-key"))
        });
        let sync_chunk = cx.new(|cx| InputState::new(window, cx).default_value("64"));
        let sync_unit =
            cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.services-ui.item-uuid-empty-current-selection")));
        let citation_style = cx.new(|cx| InputState::new(window, cx).default_value("apa"));
        let citation_locale = cx.new(|cx| InputState::new(window, cx).default_value("zh-CN"));
        let citation_locator =
            cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.services-ui.page-locator-optional")));
        let identifier = cx.new(|cx| {
            InputState::new(window, cx).placeholder(crate::i18n::text("ui.services-ui.doi-isbn-pmid-arxiv-known-identifier-links-supported"))
        });
        let feed_url = cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.services-ui.rss-or-atom-url")));
        Self {
            mcp_prompts_open:false,
            mcp_audit_output:None,
            recovery_index_details:false,
            open: false,
            sync_review_open: false,
            sync_dialog:Default::default(),
            last_local_merge: None,
            output: String::new(),
            output_open:false,
            remote_plan: None,
            catalog: None,
            sync_preview: None,
            sync_binding: None,
            pending_abandon: None,
            independent_discovery: None,
            gate_repair_review: None,
            maintenance_review: None,
            independent_recovery: None,
            recovery_history: Default::default(),
            fulltext_recovery: None,
            merged_approvals: Default::default(),
            sync_status: None,
            metadata_choice: None,
            organization_review: None,
            organization_approval: None,
            organization_review_offset: 0,
            record_preview: None,
            feed_preview: vec![],
            sync_url,
            sync_user,
            sync_password,
            sync_key,
            encrypted_compat: false,
            plain_connection: None,
            plain_create_review: None,
            sync_advanced: false,
            recovery_advanced: false,
            sync_chunk,
            scrub_days,
            sync_unit,
            citation_style,
            citation_locale,
            citation_locator,
            identifier,
            feed_url,

        }
    }
    /// Snapshot only the known non-secret remote locator. The historical
    /// display never needs to load a key/password or connect to a remote.
    pub(super) fn recovery_history_locator(&self, cx:&App)->Option<litshop_sync_native::recovery_history::RemoteLocator>{
        use litshop_sync_native::recovery_history::remote_locator_digest;
        let server=self.sync_url.read(cx).value().trim().to_owned();
        if server.is_empty(){return None;}
        if self.encrypted_compat {remote_locator_digest(&server,true,None).ok()} else {
            let user=self.sync_user.read(cx).value().to_string();
            let connection=self.plain_connection.filter(|c|c.endpoint==endpoint_binding(&server,&user))?;
            remote_locator_digest(&server,false,Some(&connection.token.library_id())).ok()
        }
    }
    pub(super) fn config(&self, selected: Option<&str>, cx: &App) -> Result<SyncConfig> {
        let value = |state: &Entity<InputState>| state.read(cx).value().to_string();
        let server = value(&self.sync_url).trim().to_owned();
        let user = value(&self.sync_user);
        let password = value(&self.sync_password);
        let key=if self.encrypted_compat {
            WireEncoding::Encrypted(litshop_sync::hex_key(value(&self.sync_key).trim())?)
        } else {
            let c=self.plain_connection.context("请先连接普通远端库")?;
            anyhow::ensure!(c.endpoint==endpoint_binding(&server,&user),"远端地址已变化；请重新连接");
            WireEncoding::Plaintext(c.token)
        };
        let unit_id = value(&self.sync_unit);
        let unit_id = if unit_id.trim().is_empty() {
            selected
                .context("请选择文献或填入远程文献 UUID")?
                .to_owned()
        } else {
            unit_id.trim().to_owned()
        };
        let chunk = value(&self.sync_chunk)
            .trim()
            .parse::<usize>()
            .context("分片尺寸必须是 MiB 整数")?;
        if !(8..=256).contains(&chunk) {
            return Err(anyhow!(
                "分片尺寸必须在 8–256 MiB 之间；Cloudflare 建议 64 MiB"
            ));
        }
        if server.is_empty() {
            return Err(anyhow!("请输入 WebDAV 地址"));
        }
        Ok(SyncConfig {
            server,
            user,
            password,
            key,
            chunk_size: chunk * 1024 * 1024,
            unit_id,
        })
    }
}
fn sync_action_label(action: litshop_sync::SyncAction) -> &'static str {
    use litshop_sync::SyncAction::*;
    match action {
        Unchanged => crate::i18n::text("sync-action-unchanged"),
        Converged => crate::i18n::text("sync-action-converged"),
        Push => crate::i18n::text("sync-action-push"),
        Pull => crate::i18n::text("sync-action-pull"),
        RecoverMissingLocal => crate::i18n::text("sync-action-recover"),
        Conflict => crate::i18n::text("sync-action-conflict"),
    }
}

impl Workbench {
    pub(crate) fn apply_plain_connection(&mut self,c:PlainConnection) {
        self.services.plain_connection=Some(c);
    }
    fn mcp_prompt_catalog_card(&self,cx:&mut Context<Self>)->Div {
        let catalog=litshop_mcp::research_prompt_catalog();
        let empty=Vec::new();let prompts=catalog.get("prompts").and_then(serde_json::Value::as_array).unwrap_or(&empty);
        let open=self.services.mcp_prompts_open;
        use crate::design_system as ds;
        div().flex().flex_col().gap_1().pb_2().border_b_1().border_color(rgb(BORDER))
            .child(div().flex().items_center().gap_2().child(ds::action("mcp-prompts-toggle",if open{"chevron-down"}else{"chevron-right"},crate::i18n::action("mcp-prompts-toggle"),true).on_click(cx.listener(|this,_,_,cx|{this.services.mcp_prompts_open=!this.services.mcp_prompts_open;cx.notify();}))).child(muted(prompts.len().to_string())))
            .children(open.then(||div().flex().flex_col().gap_1().children(prompts.iter().enumerate().map(|(i,p)|{
                let title=p.get("title").and_then(|v|v.as_str()).unwrap_or_default();
                let label=title.split_once(" / ").map(|(en,zh)|if crate::i18n::locale()==crate::i18n::Locale::ZhCn{zh}else{en}).unwrap_or(title).to_owned();
                let name=p.get("name").and_then(|v|v.as_str()).unwrap_or_default().to_owned();
                let tip=p.get("description").and_then(|v|v.as_str()).unwrap_or_default().to_owned();
                let args=p.get("arguments").and_then(serde_json::Value::as_array).into_iter().flatten().filter_map(|a|{let n=a.get("name")?.as_str()?;Some(format!("{}{}",n,if a.get("required").and_then(|v|v.as_bool()).unwrap_or(false){"*"}else{""}))}).collect::<Vec<_>>().join(" · ");
                div().id(("mcp-prompt",i)).px_2().py_1().border_b_1().border_color(rgb(BORDER)).flex().flex_col().gap_1().child(div().text_sm().child(label)).child(muted(name)).child(muted(args)).tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
            }))))
    }
    fn invalidate_sync_mode(&mut self) {
        self.services.remote_plan=None;
        self.services.catalog=None;
        self.services.sync_preview=None;
        self.services.sync_binding=None;
        self.services.sync_review_open=false;
        self.services.sync_dialog=Default::default();
        self.services.independent_discovery=None;
        self.services.independent_recovery=None;
        self.services.gate_repair_review=None;
        self.services.maintenance_review=None;
        self.services.merged_approvals.clear();
        self.services.organization_review=None;
        self.services.organization_approval=None;
        self.services.metadata_choice=None;
        self.services.pending_abandon=None;
        self.services.sync_status=None;
        self.services.plain_create_review=None;
    }
    fn switch_dav_mode(&mut self,encrypted:bool,window:&mut Window,cx:&mut Context<Self>){
        if self.job.is_some(){return;}
        self.services.encrypted_compat=encrypted;
        self.services.plain_connection=None;
        self.services.sync_key.update(cx,|s,cx|s.set_value("",window,cx));
        self.invalidate_sync_mode();
    }
    fn connect_plaintext(&mut self,create:bool,cx:&mut Context<Self>)->Result<()> {
        anyhow::ensure!(!self.services.encrypted_compat,"当前是加密旧库");
        anyhow::ensure!(self.job.is_none(),"等待当前任务");
        let server=self.services.sync_url.read(cx).value().trim().to_owned();
        let user=self.services.sync_user.read(cx).value().to_string();
        let pw=self.services.sync_password.read(cx).value().to_string();
        let _=DavClient::new(&server,None,None)?;
        let credential_binding=credentials_binding(&server,&user,&pw);
        if create {anyhow::ensure!(self.services.plain_create_review==Some(credential_binding),"连接配置已变更；重新审阅创建");}

        self.services.plain_connection=None;
        self.invalidate_sync_mode();
        let endpoint=endpoint_binding(&server,&user);
        self.start_job(if create{"创建远端库"}else{"连接远端库"},false,move|_,_|{
            let u=(!user.is_empty()).then_some(user.as_str());
            let p=(!pw.is_empty()).then_some(pw.as_str());
            let (_,token)=if create{DavClient::create_plaintext(&server,u,p)?}else{DavClient::open_plaintext(&server,u,p)?};
            Ok(jobs::Outcome{message:if create{"远端库已创建"}else{"已连接"}.into(),plaintext_connection:Some(PlainConnection{endpoint,token,verified_credentials:Some(credential_binding)}),skip_refresh:true,..Default::default()})
        },cx)
    }

    fn save_sync_profile(&mut self, cx: &mut Context<Self>) -> Result<()> {
        use std::io::Write;
        let url = self.services.sync_url.read(cx).value().trim().to_owned();
        let user = self.services.sync_user.read(cx).value().to_string();
        let chunk = self
            .services
            .sync_chunk
            .read(cx)
            .value()
            .trim()
            .parse::<usize>()?;
        anyhow::ensure!((8..=256).contains(&chunk), "分片必须是 8–256 MiB");
        let _ = DavClient::new(&url, None, None)?; // refuses embedded URL credentials/query
        let dir = self.root.join("device");
        std::fs::create_dir_all(&dir)?;
        anyhow::ensure!(
            !std::fs::symlink_metadata(&dir)?.file_type().is_symlink(),
            "本机配置目录不得为符号链接"
        );
        let mut file = tempfile::NamedTempFile::new_in(&dir)?;
        serde_json::to_writer_pretty(
            file.as_file_mut(),
            &serde_json::json!({"version":2,"server":url,"username":user,"chunk_mib":chunk,
                "mode":if self.services.encrypted_compat{"encrypted"}else{"plaintext"},
                "library_id":if self.services.encrypted_compat{None}else{self.services.plain_connection.filter(|c|c.endpoint==endpoint_binding(&url,&user)).map(|c|c.token.library_id())}
            }),
        )?;
        file.flush()?;
        file.as_file().sync_all()?;
        file.persist(dir.join("webdav-profile.json"))?;
        Ok(())
    }
    fn load_sync_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let path = self.root.join("device/webdav-profile.json");
        let meta = std::fs::symlink_metadata(&path)?;
        anyhow::ensure!(
            meta.is_file() && !meta.file_type().is_symlink() && meta.len() < 65536,
            "本机配置无效"
        );
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
        let version=v["version"].as_u64().context("未知配置版本")?;
        let encrypted=match version{1=>true,2=>match v["mode"].as_str(){Some("encrypted")=>true,Some("plaintext")=>false,_=>return Err(anyhow!("未知存储模式"))},_=>return Err(anyhow!("未知配置版本"))};
        let url = v["server"].as_str().context("缺少服务器")?.to_owned();
        let user = v["username"].as_str().context("缺少用户名")?.to_owned();
        let chunk = v["chunk_mib"]
            .as_u64()
            .filter(|c| (8..=256).contains(c))
            .context("无效分片")?;
        let _ = DavClient::new(&url, None, None)?;
        let plain_connection=if !encrypted {v["library_id"].as_str().map(|id|PlaintextKey::from_library_id(id).map(|token|PlainConnection{endpoint:endpoint_binding(&url,&user),token,verified_credentials:None})).transpose()?}else{None};
        self.services.encrypted_compat=encrypted;
        self.services.plain_connection=plain_connection;
        self.invalidate_sync_mode();
        self.services
            .sync_url
            .update(cx, |s, cx| s.set_value(url, window, cx));
        self.services
            .sync_user
            .update(cx, |s, cx| s.set_value(user, window, cx));
        self.services
            .sync_chunk
            .update(cx, |s, cx| s.set_value(chunk.to_string(), window, cx));
        // Do not inadvertently reuse old secrets for a newly loaded endpoint.
        self.services
            .sync_password
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.services
            .sync_key
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.services.remote_plan = None;
        self.services.catalog = None;
        self.services.sync_preview = None;
        self.services.sync_binding = None;
        self.services.last_local_merge = None;
        self.services.pending_abandon = None;
        self.services.independent_discovery = None;
        self.services.independent_recovery = None;
        self.services.merged_approvals.clear();
        self.services.sync_status = None;
        Ok(())
    }
    pub(super) fn coordinated_preview(&mut self, cx: &mut Context<Self>) -> Result<()> {
        use litshop_sync::SyncLibrary;
        let cfg = self.services.config(Some("catalog"), cx)?;
        self.start_job(
            crate::i18n::text("sync.dialog.previewing"),
            true,
            move |lib, control| {
                control.check()?;
                let adapter = litshop_sync_native::NativeSyncLibrary::new(lib)?;
                control.report(crate::i18n::text("sync.dialog.previewing"));
                let local = adapter.list_units()?;
                control.check()?;
                let client = cfg.client()?;
                let metadata = adapter.read_library_metadata()?;
                let preview = client.preview_library_sync_with_metadata(
                    &adapter.state_dir(),
                    adapter.identity(),
                    &cfg.key,
                    &local,
                    metadata.as_ref(),
                )?;
                control.check()?;
                let status =
                    client.read_sync_status(&adapter.state_dir(), adapter.identity(), &cfg.key)?;
                control.check()?;
                Ok(jobs::Outcome {
                    sync_preview: Some(preview),
                    sync_binding: Some(cfg.binding()),
                    sync_status: Some(status),
                    message: crate::i18n::text("sync.dialog.review-ready").into(),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )?;
        self.discard_sync_preview_authority();
        self.begin_sync_modal_job(crate::sync_dialog_ui::SyncRun::Preview,None);
        self.request_sync_dialog(cx);
        Ok(())
    }
    fn reviewed_coordinator_config(&self, cx: &App) -> Result<SyncConfig> {
        let cfg = self.services.config(Some("catalog"), cx)?;
        anyhow::ensure!(
            self.services.sync_binding == Some(cfg.binding()),
            "WebDAV 配置或密钥已变化；请重新认证全库预览"
        );
        Ok(cfg)
    }
    fn coordinated_execute(&mut self, resume: bool, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(self.guard_switch(cx), "先保存或取消当前草稿");
        let cfg = self.reviewed_coordinator_config(cx)?;
        let preview = self
            .services
            .sync_preview
            .clone()
            .context("先执行全库同步预览")?;
        let metadata_choice = self.services.metadata_choice;
        let metadata_merge = self.services.organization_approval.clone();
        let approvals = self
            .services
            .merged_approvals
            .values()
            .cloned()
            .collect::<Vec<_>>();
        if resume {
            anyhow::ensure!(preview.pending_transaction_id.is_some(), "没有可续传的事务");
        } else {
            anyhow::ensure!(
                preview.pending_transaction_id.is_none(),
                "已有中断事务，先恢复或明确放弃"
            );
            anyhow::ensure!(
                preview
                    .metadata
                    .as_ref()
                    .is_none_or(|m| m.action != litshop_sync::SyncAction::Conflict
                        || metadata_choice.is_some()
                        || metadata_merge.is_some()),
                "库级组织定义有分歧，请先审阅逐定义合并或明确选择整份本地/远端"
            );
            anyhow::ensure!(
                preview
                    .units
                    .iter()
                    .filter(|u| u.action == litshop_sync::SyncAction::Conflict)
                    .all(|u| approvals.iter().any(|a| a.unit_id == u.unit_id)),
                "存在未合并或未明确批准的冲突"
            );
        }
        // The native preview lists exact reviewed actions and the button is
        // the explicit commit/resume. Core verifies stale proofs before writes.
        let observation=std::sync::Arc::new(std::sync::Mutex::new(None));
        let worker_observation=observation.clone();
        self.start_job(
            crate::i18n::text("sync.dialog.syncing"),
            true,
            move |lib, control| {
                let mut adapter = litshop_sync_native::NativeSyncLibrary::new(lib)?;
                let state = adapter.state_dir();
                let client = cfg.client()?;
                let options = litshop_sync::SyncOptions {
                    key: cfg.key,
                    chunk_size: cfg.chunk_size,
                };
                let cancel = control.flag();
                let progress = |p: &litshop_sync::SyncProgress| {
                    *worker_observation.lock().unwrap_or_else(|poison|poison.into_inner())=Some(p.clone());
                    control.report(crate::sync_dialog_ui::progress_message(p))
                };
                let callbacks = litshop_sync::SyncControl {
                    cancel: Some(cancel.as_ref()),
                    progress: Some(&progress),
                };
                let result = if resume {
                    client.resume_library_sync(&state, &options, &mut adapter, Some(&callbacks))?
                } else {
                    if let Some(merge) = metadata_merge.as_ref() {
                        client.execute_library_sync_with_metadata_merge(
                            &state,
                            &options,
                            &mut adapter,
                            &preview,
                            &approvals,
                            merge,
                            Some(&callbacks),
                        )?
                    } else {
                        client.execute_library_sync_with_metadata_choice(
                            &state,
                            &options,
                            &mut adapter,
                            &preview,
                            &approvals,
                            metadata_choice,
                            Some(&callbacks),
                        )?
                    }
                };
                // The committed outcome is authoritative even if a secondary
                // status read fails. Do not discard successful sync evidence.
                let status=client.read_sync_status(&state, adapter.identity(), &cfg.key).ok();
                Ok(jobs::Outcome {
                    clear_sync_preview: true,
                    sync_status_unavailable:status.is_none(),
                    sync_status: status,
                    sync_result:Some(result.clone()),
                    message:crate::sync_dialog_ui::result_message(&result),
                    service_output: Some(serde_json::to_string_pretty(&result)?),
                    ..Default::default()
                })
            },
            cx,
        )?;
        self.begin_sync_modal_job(crate::sync_dialog_ui::SyncRun::Execute,Some(observation));
        Ok(())
    }
    fn coordinated_stage_conflict(&mut self, id: String, cx: &mut Context<Self>) -> Result<()> {
        let cfg = self.reviewed_coordinator_config(cx)?;
        let preview = self
            .services
            .sync_preview
            .clone()
            .context("先生成全库同步预览")?;
        self.start_job(
            crate::i18n::text("sync.dialog.reviewing"),
            false,
            move |lib, _| {
                let entry = preview
                    .units
                    .iter()
                    .find(|u| u.unit_id == id)
                    .and_then(|u| u.remote.as_ref())
                    .context("冲突没有远端文献")?;
                native::native_id(&id)?;
                let stage = native::safe_inbox(lib)?
                    .join(format!("{id}-{}-coordinator-merge", entry.plan_id));
                let manifest = cfg
                    .client()?
                    .stage_sync_conflict(&preview, &id, &stage, &cfg.key)?;
                let merge = lib.preview_unit_merge(&id, &stage)?;
                Ok(jobs::Outcome {
                    conflict: Some(Workbench::conflict_review_from_stage(
                        merge,
                        stage,
                        manifest.plan_id,
                    )),
                    message: crate::i18n::text("sync.dialog.conflict-staged").into(),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )?;
        self.begin_sync_modal_job(crate::sync_dialog_ui::SyncRun::Review,None);
        Ok(())
    }
    fn coordinated_approve_merge(&mut self, id: String, cx: &mut Context<Self>) -> Result<()> {
        let cfg = self.reviewed_coordinator_config(cx)?;
        let preview = self
            .services
            .sync_preview
            .clone()
            .context("重新预览已本地合并的文献")?;
        anyhow::ensure!(
            preview.pending_transaction_id.is_none(),
            "先恢复或解除中断事务"
        );
        let unit = preview
            .units
            .iter()
            .find(|u| u.unit_id == id && u.action == litshop_sync::SyncAction::Conflict)
            .context("没有对应冲突")?;
        let local = unit.local.as_ref().context("本地文献不存在")?;
        let remote = unit.remote.as_ref().context("没有远端分支")?;
        if self.services.merged_approvals.remove(&id).is_some() {
            self.report(Ok(()), crate::i18n::text("status.push-approval-revoked-remote-unchanged"));
            cx.notify();
            return Ok(());
        }
        let approval = litshop_sync::MergedPushApproval {
            unit_id: id,
            remote_plan_id: remote.plan_id.clone(),
            local_tree_sha256: local.tree_sha256.clone(),
        };
        // Approval is not a commit. Verify native proof now rather than
        // allowing a raw divergent branch to appear approved in the UI.
        self.start_job(
            crate::i18n::text("sync.dialog.reviewing"),
            false,
            move |lib, control| {
                let client = cfg.client()?;
                native::verify_reviewed_merge(
                    &client, lib, &cfg.key, &preview, &approval, &control,
                )?;
                Ok(jobs::Outcome {
                    merged_approval: Some((preview.preview_id, approval)),
                    message:crate::i18n::text("sync.dialog.merge-approved").into(),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )?;
        self.begin_sync_modal_job(crate::sync_dialog_ui::SyncRun::Review,None);
        Ok(())
    }
    fn coordinated_abandon(&mut self, confirmed: bool, cx: &mut Context<Self>) -> Result<()> {
        let cfg = self.reviewed_coordinator_config(cx)?;
        let tx = self
            .services
            .sync_preview
            .as_ref()
            .and_then(|p| p.pending_transaction_id.clone())
            .context("没有待恢复事务")?;
        if !confirmed {
            self.services.pending_abandon = Some(tx);
            cx.notify();
            return Ok(());
        }
        anyhow::ensure!(
            self.services.pending_abandon.as_ref() == Some(&tx),
            "事务已变化；重新审阅解除操作"
        );
        self.services.pending_abandon = None;
        self.start_job(
            crate::i18n::text("sync.dialog.releasing"),
            false,
            move |lib, _| {
                let adapter = litshop_sync_native::NativeSyncLibrary::new(lib)?;
                let client = cfg.client()?;
                let state = adapter.state_dir();
                client.abandon_library_sync(&state, adapter.identity(), &cfg.key, &tx)?;
                let status = client.read_sync_status(&state, adapter.identity(), &cfg.key)?;
                Ok(jobs::Outcome {
                    clear_sync_preview: true,
                    sync_status: Some(status),
                    message: crate::i18n::text("sync.dialog.released").into(),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )?;
        self.begin_sync_modal_job(crate::sync_dialog_ui::SyncRun::Release,None);
        Ok(())
    }
    fn refresh_sync_status(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let cfg = self.services.config(Some("catalog"), cx)?;
        self.start_job(
            "读取本机加密的同步状态与巡检计划（不访问媒体）",
            false,
            move |lib, _| {
                let adapter = litshop_sync_native::NativeSyncLibrary::new(lib)?;
                let status = cfg.client()?.read_sync_status(
                    &adapter.state_dir(),
                    adapter.identity(),
                    &cfg.key,
                )?;
                Ok(jobs::Outcome {
                    sync_status: Some(status),
                    skip_refresh: true,
                    message: "本机同步状态已读取".into(),
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn configure_sync_scrub(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let cfg = self.services.config(Some("catalog"), cx)?;
        let days = self
            .services
            .scrub_days
            .read(cx)
            .value()
            .trim()
            .parse::<u32>()
            .context("请输入巡检间隔天数")?;
        anyhow::ensure!((1..=3650).contains(&days), "范围 1–3650 天");
        self.start_job(
            "保存本机加密巡检周期（不自动联机）",
            false,
            move |lib, _| {
                let adapter = litshop_sync_native::NativeSyncLibrary::new(lib)?;
                let client = cfg.client()?;
                let state = adapter.state_dir();
                client.configure_sync_scrub_interval(&state, adapter.identity(), &cfg.key, days)?;
                let status = client.read_sync_status(&state, adapter.identity(), &cfg.key)?;
                Ok(jobs::Outcome {
                    sync_status: Some(status),
                    skip_refresh: true,
                    message: crate::i18n::format_text("dynamic.sync.interval",&[("days",format!("{days}"))]),
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn scrub_coordinated_library(&mut self, force: bool, cx: &mut Context<Self>) -> Result<()> {
        let cfg = self.services.config(Some("catalog"), cx)?;
        let title = if force {
            "立即执行全库逐字节完整巡检？"
        } else {
            "检查是否到期，若到期执行全库巡检？"
        };
        if MessageDialog::new().set_title(title).set_description(crate::i18n::text("dialog.services-ui.the-integrity-check-uses-this-session-s-webdav-connection-and-key")).set_buttons(MessageButtons::YesNo).show()!=MessageDialogResult::Yes{return Ok(())}
        self.start_job(
            "认证目录全库深度完整性巡检（耗时依数据规模）",
            false,
            move |lib, _| {
                let adapter = litshop_sync_native::NativeSyncLibrary::new(lib)?;
                let state = adapter.state_dir();
                let client = cfg.client()?;
                let report =
                    client.scrub_library_if_due(&state, adapter.identity(), &cfg.key, force)?;
                let status = client.read_sync_status(&state, adapter.identity(), &cfg.key)?;
                let (message, output) = match report {
                    None => ("尚未到期；未下载媒体分片".into(), None),
                    Some(r) => {
                        let message = if r.healthy && r.catalog_still_current == Some(true) {
                            "全库当前认证目录完整性通过"
                        } else if r.healthy {
                            "已检查的目录完整；当前目录未确认，不更新成功周期"
                        } else {
                            "发现全库数据异常；未自动修复，不更新成功周期"
                        };
                        (message.into(), Some(serde_json::to_string_pretty(&r)?))
                    }
                };
                Ok(jobs::Outcome {
                    sync_status: Some(status),
                    skip_refresh: true,
                    message,
                    service_output: output,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn render_scrub_schedule(&self, cx: &mut Context<Self>) -> Div {
        pref_group(crate::i18n::text("text.integrity-checks"))
          
          .children(self.services.sync_status.as_ref().map(|s|{
              let p=&s.scrub_schedule;
              let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d|d.as_secs()).unwrap_or(0);
              let ago=p.last_success_unix.map(|t|crate::i18n::format_text("dynamic.common.days-ago",&[("days",format!("{}",now.saturating_sub(t)/86400))])).unwrap_or_else(||crate::i18n::text("dynamic-label.no-success").into());
              muted(crate::i18n::format_text("dynamic.sync.inspection-summary",&[("days",format!("{}",p.interval_seconds/86400)),("state",format!("{}",crate::i18n::text(if p.due_at(now){"dynamic-label.due"}else{"dynamic-label.not-due"}))),("last_success",format!("{}",ago)),("attempt",format!("{:?}",p.last_attempt_unix)),("catalog",format!("{:?}",p.last_checked_catalog_id))]))
          }))
          .child(div().flex().flex_wrap().gap_1().items_center()
             .child(button("refresh-scrub-status",crate::i18n::action("refresh-scrub-status")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.refresh_sync_status(cx){this.report(Err(e),"");}cx.notify();})))
             .child(div().w(px(110.)).child(Input::new(&self.services.scrub_days)))
             .child(button("save-scrub-period",crate::i18n::action("save-scrub-period")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.configure_sync_scrub(cx){this.report(Err(e),"");}cx.notify();})))
             .child(button("scrub-if-due",crate::i18n::action("scrub-if-due")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.scrub_coordinated_library(false,cx){this.report(Err(e),"");}cx.notify();})))
             .child(button("force-library-scrub",crate::i18n::action("force-library-scrub")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.scrub_coordinated_library(true,cx){this.report(Err(e),"");}cx.notify();}))))
    }
    fn review_organization_merge(
        &mut self,
        choice: Option<(String, litshop_core::OrganizationMergeChoice)>,
        reset: bool,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let preview = self
            .services
            .sync_preview
            .clone()
            .context("先生成全库同步预览")?;
        anyhow::ensure!(preview.pending_transaction_id.is_none(), "先处理持久事务");
        let mut choices = if reset {
            Default::default()
        } else {
            self.services
                .organization_review
                .as_ref()
                .map(|p| p.choices.clone())
                .unwrap_or_default()
        };
        if let Some((id, choice)) = choice {
            choices.insert(id, choice);
        }
        self.services.organization_approval = None;
        self.start_job(
            crate::i18n::text("sync.dialog.reviewing"),
            false,
            move |_, _| {
                let reviewed = litshop_sync_native::preview_organization_merge(&preview, &choices)?;
                Ok(jobs::Outcome {
                    organization_review: Some(reviewed),
                    message: crate::i18n::text("sync.dialog.organization-reviewed").into(),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )?;
        self.begin_sync_modal_job(crate::sync_dialog_ui::SyncRun::Review,None);
        Ok(())
    }
    fn approve_organization_candidate(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let preview = self
            .services
            .sync_preview
            .clone()
            .context("同步预览已变化")?;
        let review = self
            .services
            .organization_review
            .clone()
            .context("先审阅组织合并")?;
        let candidate = review
            .candidate
            .as_ref()
            .context("尚未处理所有组织冲突或结构无效")?;
        if MessageDialog::new().set_title(crate::i18n::text("dialog.services-ui.approve-the-exact-organization-merge-candidate")).set_description(crate::i18n::format_text("dynamic.sync.organization-review",&[("plan",format!("{}",review.plan_id)),("collections",format!("{}",candidate.collections.len())),("searches",format!("{}",candidate.saved_searches.len()))])).set_buttons(MessageButtons::YesNo).show()!=MessageDialogResult::Yes{return Ok(())}
        self.start_job(
            crate::i18n::text("sync.dialog.reviewing"),
            false,
            move |_, _| {
                let approval = litshop_sync_native::approve_organization_merge(
                    &preview,
                    &review,
                    &review.choices,
                )?;
                Ok(jobs::Outcome {
                    organization_approval: Some(approval),
                    message: crate::i18n::text("sync.dialog.organization-approved").into(),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )?;
        self.begin_sync_modal_job(crate::sync_dialog_ui::SyncRun::Review,None);
        Ok(())
    }
    fn render_organization_merge_review(&self, cx: &mut Context<Self>) -> Div {
        let review = self.services.organization_review.as_ref();
        let approved = self.services.organization_approval.is_some();
        let mut card=card().child(heading(crate::i18n::text("ui.services-ui.definition-by-definition-three-way-merge-collections-and-saved-searches"))).child(muted(crate::i18n::text("ui.services-ui.generate-a-candidate-then-choose-base-local-or-remote-definitions-or-fie")));
        card = card.child(
            div()
                .flex()
                .gap_1()
                .child(
                    button("organization-merge-review", crate::i18n::action("organization-merge-review")).on_click(
                        cx.listener(|this, _, _, cx| {
                            if let Err(e) = this.review_organization_merge(None, true, cx) {
                                this.report(Err(e), "");
                            }
                            cx.notify();
                        }),
                    ),
                )
                .children(review.map(|_| {
                    button("organization-merge-clear", crate::i18n::action("organization-merge-clear")).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.services.organization_review = None;
                            this.services.organization_approval = None;
                            this.services.organization_review_offset = 0;
                            cx.notify();
                        },
                    ))
                })),
        );
        if let Some(r) = review {
            let count = r.conflicts.len();
            let start = self
                .services
                .organization_review_offset
                .min(count.saturating_sub(1));
            let end = (start + 12).min(count);
            card = card
                .child(muted(crate::i18n::format_text("sync.dialog.organization-plan",&[("plan",r.plan_id.to_string()),("unresolved",r.unresolved().len().to_string()),("total",count.to_string()),("start",(if end==0{0}else{start+1}).to_string()),("end",end.to_string())])))
                .children(r.validation_error.as_ref().map(|e| {
                    div()
                        .p_2()
                        .bg(rgb(0xFFF0D9))
                        .child(crate::i18n::format_text("dynamic.sync.structure-error",&[("error",format!("{e}"))]))
                }))
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .children((start > 0).then(|| {
                            button("org-merge-prev", crate::i18n::action("org-merge-prev")).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.services.organization_review_offset =
                                        start.saturating_sub(12);
                                    cx.notify();
                                },
                            ))
                        }))
                        .children((end < count).then(|| {
                            button("org-merge-next", crate::i18n::action("org-merge-next")).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.services.organization_review_offset = end;
                                    cx.notify();
                                },
                            ))
                        })),
                )
                .children(r.conflicts[start..end].iter().enumerate().map(|(i, c)| {
                    let index = start + i;
                    let choice = c.selected;
                    let mut row = super::card()
                        .child(heading(format!("{} · {:?}", c.path, c.kind)))
                        .child(muted(c.message.clone()));
                    if let Some(superseded) = c.superseded_by.as_ref() {
                        row = row.child(muted(crate::i18n::format_text("dynamic.sync.superseded",&[("choice",format!("{superseded}"))])));
                    }
                    for (side, label, v) in [
                        (0, crate::i18n::text("sync.dialog.base"), &c.base),
                        (1, crate::i18n::text("sync.dialog.local"), &c.local),
                        (2, crate::i18n::text("sync.dialog.remote"), &c.remote),
                    ] {
                        let shown = v
                            .as_ref()
                            .map(|v| serde_json::to_string_pretty(v).unwrap_or_default())
                            .unwrap_or_else(|| crate::i18n::text("sync.dialog.no-definition").into());
                        let display = if shown.chars().count() > 3000 {
                            format!(
                                "{}\n…{}",
                                shown.chars().take(3000).collect::<String>(),crate::i18n::text("sync.dialog.copy-complete")
                            )
                        } else {
                            shown
                        };
                        let id = c.id.clone();
                        row = row.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(muted(label))
                                .child(div().text_sm().child(display))
                                .child(
                                    button(
                                        ("copy-definition-conflict", index * 3 + side),
                                        crate::i18n::action("copy-definition-conflict"),
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            let val = this
                                                .services
                                                .organization_review
                                                .as_ref()
                                                .and_then(|r| {
                                                    r.conflicts.iter().find(|c| c.id == id)
                                                })
                                                .and_then(|c| match side {
                                                    0 => c.base.as_ref(),
                                                    1 => c.local.as_ref(),
                                                    _ => c.remote.as_ref(),
                                                });
                                            let text = val
                                                .and_then(|v| serde_json::to_string_pretty(v).ok())
                                                .unwrap_or_else(|| "null".into());
                                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                                text,
                                            ));
                                        },
                                    )),
                                ),
                        );
                    }
                    if c.superseded_by.is_none() {
                        row = row.child(
                            div().flex().flex_wrap().gap_1().children(
                                [
                                    (litshop_core::OrganizationMergeChoice::Base, "基准"),
                                    (litshop_core::OrganizationMergeChoice::Local, "本地"),
                                    (litshop_core::OrganizationMergeChoice::Remote, "远端"),
                                ]
                                .into_iter()
                                .enumerate()
                                .map(|(j, (decision, label))| {
                                    let id = c.id.clone();
                                    button(
                                        ("definition-choice", index * 3 + j),
                                        crate::i18n::selected(crate::i18n::choice_label(label), choice == Some(decision)),
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            if let Err(e) = this.review_organization_merge(
                                                Some((id.clone(), decision)),
                                                false,
                                                cx,
                                            ) {
                                                this.report(Err(e), "");
                                            }
                                            cx.notify();
                                        },
                                    ))
                                }),
                            ),
                        );
                    }
                    row
                }));
            if let Some(candidate) = r.candidate.as_ref() {
                card = card
                    .child(heading(crate::i18n::format_text("sync.dialog.organization-candidate",&[("collections",candidate.collections.len().to_string()),("searches",candidate.saved_searches.len().to_string())])))
                    .child(
                        button(
                            "copy-organization-merged-candidate",
                            crate::i18n::action("copy-organization-merged-candidate"),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(candidate) = this
                                .services
                                .organization_review
                                .as_ref()
                                .and_then(|r| r.candidate.as_ref())
                            {
                                match serde_json::to_string_pretty(candidate) {
                                    Ok(t) => {
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(t))
                                    }
                                    Err(e) => this.report(Err(e.into()), ""),
                                }
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        button(
                            "approve-organization-candidate",
                            if approved {
                                crate::i18n::action("approve-organization-candidate-approve")
                            } else {
                                crate::i18n::action("approve-organization-candidate")
                            },
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Err(e) = this.approve_organization_candidate(cx) {
                                this.report(Err(e), "");
                            }
                            cx.notify();
                        })),
                    );
            }
        }
        card
    }
    fn render_organization_sync_preview(&self, cx: &mut Context<Self>) -> Option<Div> {
        let meta = self.services.sync_preview.as_ref()?.metadata.as_ref()?;
        let snapshot_summary = |label: &str, value: &Option<litshop_sync::LibraryMetadataSnapshot>| {
            if let Some(v) = value {
                let n = v.content["collections"].as_array().map_or(0, Vec::len);
                let q = v.content["saved_searches"].as_array().map_or(0, Vec::len);
                let bytes = serde_json::to_vec(v).unwrap_or_default();
                let digest = format!("{:x}", Sha256::digest(&bytes));
                crate::i18n::format_text("sync.dialog.organization-summary",&[("label",label.to_owned()),("collections",n.to_string()),("searches",q.to_string()),("sha",digest[..16].to_owned())])
            } else {
                crate::i18n::format_text("dynamic.sync.unknown-previous",&[("label",format!("{label}"))])
            }
        };
        let conflict = meta.action == litshop_sync::SyncAction::Conflict;
        let details = self.services.sync_dialog.preview_details_open;
        if !conflict && !self.desktop.show_diagnostics && !details {
            return Some(div().flex().gap_2().text_sm().child(crate::i18n::text("sync-organization")).child(muted(sync_action_label(meta.action))));
        }

        let mut card = card()
            .child(heading(crate::i18n::text("ui.services-ui.library-organization-sync-preview")))
            .child(muted(format!("{}: {}", sync_action_label(meta.action),crate::sync_preview_text::reason(crate::sync_preview_text::Scope::Organization,meta.action,&meta.reason,details))));
        for (i, (label, value)) in [
            (crate::i18n::text("sync.dialog.base"), &meta.base),
            (crate::i18n::text("sync.dialog.local"), &meta.local),
            (crate::i18n::text("sync.dialog.remote"), &meta.remote),
        ]
        .into_iter()
        .enumerate()
        {
            let snapshot = value.clone();
            card = card.child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(muted(snapshot_summary(label, value)))
                    .children(snapshot.map(|s| {
                        button(("copy-organization-snapshot", i), crate::i18n::action("copy-organization-snapshot")).on_click(
                            cx.listener(move |this, _, _, cx| {
                                match serde_json::to_string_pretty(&s) {
                                    Ok(json) => {
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                            json,
                                        ));
                                        this.report(Ok(()), crate::i18n::text("status.complete-organization-snapshot-copied"));
                                    }
                                    Err(e) => this.report(Err(e.into()), ""),
                                }
                                cx.notify();
                            }),
                        )
                    })),
            );
        }
        if conflict {
            card=card.child(muted(crate::i18n::text("ui.services-ui.organization-definitions-diverge-review-complete-snapshots-and-choose-th")))
                .child(div().flex().gap_1().children([("采用本地定义",litshop_sync::MetadataConflictChoice::Local),("采用远端定义",litshop_sync::MetadataConflictChoice::Remote)].into_iter().enumerate().map(|(i,(label,choice))|button(("organization-conflict-choice",i),crate::i18n::selected(crate::i18n::choice_label(label), self.services.metadata_choice==Some(choice))).on_click(cx.listener(move|this,_,_,cx|{
                    if MessageDialog::new().set_title(crate::i18n::choice_label(label).full.to_string()).set_description(crate::i18n::text("dialog.services-ui.confirm-this-authenticated-snapshot-the-preview-is-revalidated-at")).set_buttons(MessageButtons::YesNo).show()==MessageDialogResult::Yes{this.services.metadata_choice=Some(choice);this.services.organization_approval=None;}cx.notify();
                })))));
        }
        if conflict
            && self
                .services
                .sync_preview
                .as_ref()
                .is_some_and(|p| p.pending_transaction_id.is_none())
        {
            card = card.child(self.render_organization_merge_review(cx));
        }
        Some(card)
    }
    fn render_sync_preview_rows(
        &self,
        preview: &litshop_sync::LibrarySyncPreview,
        group: crate::sync_preview_rows::RowGroup,
        indices: Vec<usize>,
        details: bool,
        reviewed_config: bool,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        use crate::sync_preview_rows::{ReviewedConflictRow, RowGroup};
        if indices.is_empty() { return None; }
        let count = indices.len();
        let row_height = group.row_height(details, self.desktop.show_diagnostics);
        let preview_id = preview.preview_id.clone();
        let list_id=SharedString::from(format!("{}:{}:{details}",group.list_id(),preview_id));
        // Independent fixed-height virtual lists: a sparse conflict never
        // inflates ordinary rows or buries unresolved actions behind them.
        Some(div().w_full().flex_shrink_0().child(uniform_list(list_id,count,cx.processor(move |this:&mut Workbench,range:std::ops::Range<usize>,_,cx|{
            range.map(|visual_index|{
                // Even during a stale layout pass keep the uniform row size,
                // with an inert placeholder rather than a mismapped control.
                let inert=||div().h(px(row_height));
                let Some(index)=indices.get(visual_index).copied() else {return inert();};
                let Some(current)=this.services.sync_preview.as_ref().filter(|p|p.preview_id==preview_id) else {return inert();};
                let Some(unit)=current.units.get(index).cloned() else {return inert();};
                if (group==RowGroup::Conflicts)!=(unit.action==litshop_sync::SyncAction::Conflict) {return inert();}
                let approved=this.services.merged_approvals.contains_key(&unit.unit_id);
                let title=this.rows.iter().find(|(id,_)|id==&unit.unit_id).map(|(_,title)|display_untrusted(title,240))
                    // An off-page/remote-only unit cannot be named by this
                    // desktop projection. Show its exact stable identity
                    // rather than an indistinguishable generic row.
                    .unwrap_or_else(||format!("{} · {}",crate::i18n::text("sync.dialog.unit"),display_untrusted(&unit.unit_id,100)));
                div().h(px(row_height)).flex().flex_col().gap_1().border_b_1().border_color(rgb(BORDER)).pb_1()
                    .child(div().text_sm().truncate().child(format!("{}  ·  {}",sync_action_label(unit.action),title)))
                    .children((details || this.desktop.show_diagnostics || group==RowGroup::Conflicts).then(||muted(crate::sync_preview_text::reason(crate::sync_preview_text::Scope::Unit,unit.action,&unit.reason,details))))
                    .children((group==RowGroup::Conflicts).then(||muted(crate::i18n::format_text("dynamic.sync.conflict-identities",&[("local",format!("{}",unit.local.as_ref().map(|s|s.tree_sha256.as_str()).unwrap_or(crate::i18n::text("dynamic-label.none")))),("remote",format!("{}",unit.remote.as_ref().map(|s|s.plan_id.as_str()).unwrap_or(crate::i18n::text("dynamic-label.none"))))]))))
                    .children((group==RowGroup::Conflicts&&this.job.is_none()&&reviewed_config).then(||{
                        let row=ReviewedConflictRow::new(preview_id.clone(),index,unit.clone());
                        let stage=row.clone();
                        div().flex().flex_wrap().gap_1()
                        .children((!approved).then(||pref_button(("coordinator-stage",index),crate::i18n::action("coordinator-stage")).on_click(cx.listener(move|this,_,_,cx|{
                            if let Some(id)=stage.unit_id(this.services.sync_preview.as_ref()).filter(|id|!this.services.merged_approvals.contains_key(id)) {
                                if let Err(e)=this.coordinated_stage_conflict(id,cx){this.report(Err(e),"");}
                            }
                            cx.notify();
                        }))))
                        .child(pref_button(("coordinator-approve-merge",index),if approved{crate::i18n::action("coordinator-approve-merge-revoke")}else{crate::i18n::action("coordinator-approve-merge")}).on_click(cx.listener(move|this,_,_,cx|{
                            if let Some(id)=row.unit_id(this.services.sync_preview.as_ref()).filter(|id|this.services.merged_approvals.contains_key(id)==approved) {
                                if let Err(e)=this.coordinated_approve_merge(id,cx){this.report(Err(e),"");}
                            }
                            cx.notify();
                        })))
                    }))
            }).collect::<Vec<Div>>()
        })).w_full().h(px((count.min(match group {RowGroup::Conflicts=>2,RowGroup::Ordinary=>6}) as f32)*row_height))))
    }
    pub(super) fn render_coordinated_sync(&self, cx: &mut Context<Self>) -> Div {
        let preview = self.services.sync_preview.as_ref();
        let details = self.services.sync_dialog.preview_details_open;
        let reviewed_config = self
            .services
            .config(Some("catalog"), cx)
            .ok()
            .is_some_and(|cfg| self.services.sync_binding == Some(cfg.binding()));
        let unresolved = preview.map_or(0, |p| {
            p.units
                .iter()
                .filter(|u| {
                    u.action == litshop_sync::SyncAction::Conflict
                        && !self.services.merged_approvals.contains_key(&u.unit_id)
                })
                .count()
        });
        let org_unresolved = preview.is_some_and(|p| {
            p.metadata
                .as_ref()
                .is_some_and(|m| m.action == litshop_sync::SyncAction::Conflict)
        }) && self.services.metadata_choice.is_none()
            && self.services.organization_approval.is_none();
        let idle = self.job.is_none();
        let can_commit = idle && reviewed_config && unresolved == 0 && !org_unresolved;
        div().flex().flex_col().gap_2()
          .children(self.services.sync_status.as_ref().map(|s|muted(if s.pending_transaction_id.is_some(){crate::i18n::text("sync-status-pending")}else if s.baseline_catalog_id.is_some(){crate::i18n::text("sync-status-complete")}else{crate::i18n::text("sync-status-none")})))
          .child(div().flex().flex_wrap().gap_1()
             .children(idle.then(||pref_button("coordinator-preview",crate::i18n::action("coordinator-preview")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.coordinated_preview(cx){this.report(Err(e),"");}cx.notify();}))))
             .children(preview.filter(|p|p.pending_transaction_id.is_none()&&can_commit).map(|_|pref_button("coordinator-run",crate::i18n::action("coordinator-run")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.coordinated_execute(false,cx){this.report(Err(e),"");}cx.notify();}))))
             .children(preview.filter(|p|p.pending_transaction_id.is_some()&&idle&&reviewed_config).map(|_|pref_button("coordinator-resume",crate::i18n::action("coordinator-resume")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.coordinated_execute(true,cx){this.report(Err(e),"");}cx.notify();}))))
             .children(preview.filter(|p|p.pending_transaction_id.is_some()&&idle&&reviewed_config).map(|_|pref_button("coordinator-abandon",crate::i18n::action("coordinator-abandon")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.coordinated_abandon(false,cx){this.report(Err(e),"");}cx.notify();}))))
             .children(preview.map(|_|pref_button("coordinator-details",crate::i18n::action(if details{"sync.dialog.hide"}else{"sync.dialog.details"})).on_click(cx.listener(|this,_,_,cx|{this.services.sync_dialog.preview_details_open=!this.services.sync_dialog.preview_details_open;cx.notify();})))))
          .children((preview.is_some()&&!reviewed_config).then(||muted(crate::i18n::text("ui.services-ui.configuration-changed-preview-again"))))
          .children((unresolved>0||org_unresolved).then(||muted(crate::i18n::format_text("dynamic.sync.unresolved",&[("count",format!("{unresolved}")),("state",format!("{}",crate::i18n::text(if org_unresolved{"dynamic-label.review-pending"}else{"dynamic-label.review-cleared"})))]))))
          .children(self.services.pending_abandon.as_ref().map(|tx|card().child(heading(crate::i18n::text("ui.services-ui.review-releasing-the-durable-sync-transaction")))
             .child(muted(crate::i18n::format_text("dynamic.sync.detach-transaction",&[("tx",format!("{tx}"))])))
             .child(div().flex().gap_1()
                 .child(pref_button("coordinator-confirm-abandon",crate::i18n::action("coordinator-confirm-abandon")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.coordinated_abandon(true,cx){this.report(Err(e),"");}cx.notify();})))
                 .child(pref_button("coordinator-cancel-abandon",crate::i18n::action("coordinator-cancel-abandon")).on_click(cx.listener(|this,_,_,cx|{this.services.pending_abandon=None;cx.notify();}))))))
          .children(preview.map(|p|{
             use crate::sync_preview_rows::{PreviewGroups,RowGroup};
             let count=p.units.len();
             let groups=PreviewGroups::gather(&p.units,|id|self.services.merged_approvals.contains_key(id));
             let conflicts=groups.conflicts.len();
             let pushes=groups.pushes;
             let pulls=groups.pulls;
             div().flex().flex_col().gap_1()
               .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(format!("{} {count}   {} {pushes}   {} {pulls}   {} {conflicts}",crate::i18n::text("sync-count-items"),crate::i18n::text("sync-count-upload"),crate::i18n::text("sync-count-download"),crate::i18n::text("sync-count-conflicts"))))
               .children(self.desktop.show_diagnostics.then(||muted(crate::i18n::format_text("dynamic.sync.preview",&[("preview",format!("{}",p.preview_id)),("catalog",format!("{:?}",p.remote_catalog_id))]))))
               .children(p.warnings.iter().map(|w|muted(crate::sync_preview_text::warning(w,details))))
               .children(self.render_sync_preview_rows(p,RowGroup::Conflicts,groups.conflicts,details,reviewed_config,cx))
               .children(self.render_sync_preview_rows(p,RowGroup::Ordinary,groups.ordinary,details,reviewed_config,cx))
          }))
          .children(self.render_organization_sync_preview(cx))
    }
    fn catalog_inspect(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let cfg = self.services.config(Some("catalog"), cx)?;
        self.start_job(
            "认证远端文献目录",
            false,
            move |_, _| {
                let catalog = cfg.client()?.read_library_catalog(&cfg.key)?;
                let (catalog_id, entries) = match catalog {
                    Some(c) => (Some(c.catalog_id), c.entries),
                    None => (None, vec![]),
                };
                let message = if catalog_id.is_some() {
                    crate::i18n::format_text("dynamic.sync.verified-remote",&[("count",format!("{}",entries.len()))])
                } else {
                    "远端尚无提交的库目录；若有独立文献，请使用下方独立发现、恢复和新目录审阅。"
                        .into()
                };
                Ok(jobs::Outcome {
                    catalog: Some(CatalogView {
                        catalog_id,
                        entries,
                        binding: cfg.binding(),
                    }),
                    message,
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn catalog_preview_unit(&mut self, id: String, cx: &mut Context<Self>) -> Result<()> {
        let cfg = self.services.config(Some("catalog"), cx)?;
        let view = self.services.catalog.clone().context("请先检查远端目录")?;
        anyhow::ensure!(
            view.binding == cfg.binding(),
            "服务器、凭据或密钥配置改变；重新认证"
        );
        let catalog_id = view.catalog_id.context("目录未提交")?;
        self.start_job("仅下载并校验确切文献元数据（包括 V2 元数据包）",false,move|_,_|{
            let client=cfg.client()?;
            let token=client.open_library_catalog(Some(&catalog_id),&cfg.key)?.context("目录不存在")?;
            let unit=native::preview_catalog_unit(&client,&token,&id,&cfg.key)?;
            Ok(jobs::Outcome{service_output:Some(crate::i18n::format_text("dynamic.sync.authenticated-metadata",&[("title",format!("{}",unit.title)),("id",format!("{}",unit.id)),("revision",format!("{}",unit.revision)),("state",format!("{}",crate::i18n::text(if unit.deleted{"dynamic-label.tombstone"}else{"dynamic-label.active"}))),("attachments",format!("{}",unit.attachments.len())),("notes",format!("{}",unit.notes.len())),("annotations",format!("{}",unit.annotations.len())),("metadata",format!("{}",serde_json::to_string_pretty(&unit.metadata)?))])),
                message:"认证元数据已读取；未下载媒体附件".into(),skip_refresh:true,..Default::default()})
        },cx)
    }
    fn catalog_restore(&mut self, unit: Option<String>, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(self.guard_switch(cx), "先处理当前草稿");
        let cfg = self.services.config(Some("catalog"), cx)?;
        let view = self
            .services
            .catalog
            .clone()
            .context("请先检查远端库目录")?;
        anyhow::ensure!(cfg.binding() == view.binding, "远端配置更改；请重新认证");
        let catalog_id = view.catalog_id.context("远端没有已提交目录")?;
        let all = unit.is_none();
        let entries = view
            .entries
            .into_iter()
            .filter(|e| unit.as_ref().is_none_or(|id| id == &e.unit_id))
            .collect::<Vec<_>>();
        anyhow::ensure!(all || !entries.is_empty(), "没有选中的目录文献");
        // Native row/all recovery buttons explicitly confirm exact historical
        // snapshot; divergent or already-tombstoned local data is not overwritten.
        let (ocr, languages) = self.recovery_ocr_config(cx);
        self.start_job(
            "按认证目录恢复完整原生文献与组织候选",
            true,
            move |lib, control| {
                let client = cfg.client()?;
                let verified = client
                    .open_library_catalog(Some(&catalog_id), &cfg.key)?
                    .context("目录已不可读")?;
                let old_org = lib.organization_snapshot()?;
                let organization = if all {
                    verified
                        .catalog()
                        .metadata
                        .as_ref()
                        .map(litshop_sync_native::decode_organization)
                        .transpose()?
                } else {
                    None
                };
                if let Some(org) = organization.as_ref() {
                    anyhow::ensure!(
                        old_org == litshop_core::OrganizationSnapshot::default() || &old_org == org,
                        "本地组织定义与目录分歧；请使用全库协调器审阅或恢复到新库；未修改文献"
                    );
                }
                let stage = native::safe_inbox(lib)?;
                let total = entries.len();
                let mut good = Vec::new();
                let mut errors = Vec::new();
                for (i, entry) in entries.iter().enumerate() {
                    if control.cancelled() {
                        break;
                    }
                    control.report(format!(
                        "认证目录恢复 {}/{}：{}",
                        i + 1,
                        total,
                        entry.unit_id
                    ));
                    match native::restore_catalog_entry(
                        &client, lib, &cfg.key, &verified, entry, &stage,
                    ) {
                        Ok(id) => good.push(id),
                        Err(e) => errors.push(format!("{}: {e:#}", entry.unit_id)),
                    }
                }
                let mut org_restored = false;
                if all && good.len() == total && errors.is_empty() {
                    if let Some(org) = organization.as_ref() {
                        let result = (|| -> Result<()> {
                            if let Some(ctl) = verified.catalog().organization_control.as_ref() {
                                let dest =
                                    stage.join(format!("organization-{}-catalog", ctl.plan_id));
                                let actual = client.download_catalog_organization_control(
                                    &verified, &dest, &cfg.key,
                                )?;
                                anyhow::ensure!(
                                    actual.plan_id == ctl.plan_id
                                        && actual.tree_sha256 == ctl.tree_sha256,
                                    "组织控制认证版本不匹配"
                                );
                                let path = dest.join("organization.control");
                                anyhow::ensure!(
                                    litshop_core::inspect_organization_control(&path)?.current == *org,
                                    "组织控制内容与认证目录不匹配"
                                );
                                if old_org == litshop_core::OrganizationSnapshot::default() {
                                    lib.restore_organization_control(&path)?;
                                } else {
                                    lib.retain_organization_control(&path, org)?;
                                }
                            } else {
                                lib.apply_organization_snapshot(&old_org, org)?;
                            }
                            Ok(())
                        })();
                        match result {
                            Ok(()) => org_restored = true,
                            Err(e) => errors.push(crate::i18n::format_text("dynamic.sync.organization-error",&[("error",format!("{e:#}"))])),
                        }
                    }
                }
                let projection = lib.refresh_projection(true)?;
                if !projection.warnings.is_empty() {
                    errors.extend(
                        projection
                            .warnings
                            .iter()
                            .map(|w| crate::i18n::format_text("dynamic.index.coverage-warning",&[("warning",format!("{w}"))])),
                    );
                }
                if let Err(e) = lib.verify_index() {
                    errors.push(crate::i18n::format_text("dynamic.index.validation-error",&[("error",format!("{e:#}"))]));
                }
                let text = all.then(|| {
                    crate::sync_recovery_ui::rebuild_fulltext_scope_report(
                        lib,
                        Some(&good),
                        ocr,
                        languages,
                        &control,
                    )
                });
                let text_summary = text
                    .as_ref()
                    .map(|r| r.summary())
                    .unwrap_or_else(|| "单文献恢复后可按需重建 PDF/OCR 全文。".into());
                let msg = format!(
                    "目录恢复：{} / {} 文献已验证恢复或相同；{} 项问题。组织定义 {}。{}",
                    good.len(),
                    total,
                    errors.len(),
                    if org_restored {
                        "已恢复"
                    } else if all {
                        "未恢复或无认证定义"
                    } else {
                        "单文献恢复不修改组织"
                    },
                    text_summary
                );
                let details = format!(
                    "{msg}\n{}\n{}",
                    errors.join("\n"),
                    text.as_ref().map(|r| r.details()).unwrap_or_default()
                );
                Ok(jobs::Outcome {
                    message: msg,
                    selected: if total == 1 {
                        good.first().cloned()
                    } else {
                        None
                    },
                    service_output: Some(details),
                    fulltext_recovery: text,
                    pdf_index_queue: Some(lib.pending_pdf_indexes()?),
                    index_changed: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn sync_scrub(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let cfg = self.services.config(self.selected.as_deref(), cx)?;
        self.start_job(
            "深度下载校验远程分片（不修改远端）",
            false,
            move |_, _| {
                let report = cfg.client()?.scrub_remote_unit(&cfg.unit_id, &cfg.key)?;
                let message = if report.healthy && report.head_still_current == Some(true) {
                    "远端当前版本深度校验通过"
                } else if report.healthy {
                    "所检查版本内容健康；远端 HEAD 未确认"
                } else {
                    "发现远端数据异常；没有自动修复"
                };
                Ok(jobs::Outcome {
                    message: message.into(),
                    service_output: Some(serde_json::to_string_pretty(&report)?),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn sync_inspect(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let cfg = self.services.config(self.selected.as_deref(), cx)?;
        native::native_id(&cfg.unit_id)?;
        self.services.remote_plan = None;
        self.start_job(
            "认证远端文献计划与传输布局",
            false,
            move |_, _| {
                let client = cfg.client()?;
                let manifest = client.read_remote_unit_manifest(&cfg.unit_id, &cfg.key)?;
                let details = match manifest.as_ref() {
                    Some(m) => {
                        native::is_packed(m)?;
                        format!(
                            "远端计划：{} · {} 文件 · {} · 树校验 {} · 父计划 {:?}",
                            m.plan_id,
                            m.files.len(),
                            if m.transport.is_some() {
                                "V2 原生压缩元数据"
                            } else {
                                "V1 兼容"
                            },
                            m.tree_sha256,
                            m.parent_plan_id
                        )
                    }
                    None => "远端尚无此文献，可明确创建首版；已有管理目录时使用协调器".into(),
                };
                Ok(jobs::Outcome {
                    message: details.clone(),
                    remote_plan: Some(RemotePlan {
                        unit_id: cfg.unit_id.clone(),
                        details,
                        binding: cfg.binding(),
                        manifest,
                    }),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn sync_upload(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let cfg = self.services.config(self.selected.as_deref(), cx)?;
        native::native_id(&cfg.unit_id)?;
        let plan = self
            .services
            .remote_plan
            .clone()
            .context("先获取并认证远端版本")?;
        anyhow::ensure!(
            plan.binding == cfg.binding() && plan.unit_id == cfg.unit_id,
            "远端配置、密钥或文献变化；重新检查"
        );
        anyhow::ensure!(
            plan.manifest.is_none(),
            "已有远端版本，直接上传可能越过共同基线；请使用 V2 全库协调器"
        );
        self.start_job(
            "校验并创建首个独立远端文献版本",
            false,
            move |lib, control| {
                let client = cfg.client()?;
                anyhow::ensure!(
                    client.read_library_catalog(&cfg.key)?.is_none(),
                    "已有认证管理目录；禁止绕过协调器直接提交"
                );
                anyhow::ensure!(
                    client
                        .read_remote_unit_manifest(&cfg.unit_id, &cfg.key)?
                        .is_none(),
                    "远端已出现版本；重新预览协调同步"
                );
                let (inventory, descriptor) = native::physical_inventory(lib, &cfg.unit_id)?;
                let source = lib.unit_path(&cfg.unit_id)?;
                let dir = lib.root().join("device").join("sync-journals");
                std::fs::create_dir_all(&dir)?;
                // Only nonsecret account/endpoint identifiers enter the local
                // journal name; the protocol separately binds encrypted state.
                let mut scope_digest = Sha256::new();
                scope_digest.update(litshop_sync_native::maintenance_server_identity(&cfg.server,&cfg.key).as_bytes());
                scope_digest.update([0]);
                scope_digest.update(cfg.user.as_bytes());
                let scope = format!("{:x}", scope_digest.finalize());
                let journal = dir.join(format!("{}-{}.json", cfg.unit_id, &scope[..16]));
                let options = SyncOptions {
                    key: cfg.key,
                    chunk_size: cfg.chunk_size,
                };
                control.report("按原生物理文件与认证分片上传；失败保留日志");
                let manifest = if let Some(desc) = descriptor.as_ref() {
                    client.upload_unit_inventory_typed(
                        &cfg.unit_id,
                        &source,
                        &inventory,
                        &options,
                        &journal,
                        None,
                        desc,
                    )?
                } else {
                    client.upload_unit_inventory(
                        &cfg.unit_id,
                        &source,
                        &inventory,
                        &options,
                        &journal,
                        None,
                    )?
                };
                let msg = crate::i18n::format_text("dynamic.sync.first-remote",&[("plan",format!("{}",manifest.plan_id))]);
                Ok(jobs::Outcome {
                    message: msg.clone(),
                    clear_sync_preview: true,
                    remote_plan: Some(RemotePlan {
                        unit_id: cfg.unit_id.clone(),
                        details: msg,
                        binding: cfg.binding(),
                        manifest: Some(manifest),
                    }),
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn sync_preview_conflict(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let cfg = self.services.config(self.selected.as_deref(), cx)?;
        native::native_id(&cfg.unit_id)?;
        let plan = self
            .services
            .remote_plan
            .clone()
            .context("先认证远端单元计划")?;
        anyhow::ensure!(
            plan.binding == cfg.binding() && plan.unit_id == cfg.unit_id,
            "远端配置改变；重新认证"
        );
        let expected = plan.manifest.context("远端没有文献计划")?;
        self.start_job(
            "下载确切认证远端候选分支并审阅共同基准",
            false,
            move |lib, _| {
                let stage = native::safe_inbox(lib)?
                    .join(format!("{}-{}-merge", cfg.unit_id, expected.plan_id));
                let manifest = cfg.client()?.download_unit_revision(
                    &cfg.unit_id,
                    &expected.plan_id,
                    &stage,
                    &cfg.key,
                )?;
                anyhow::ensure!(manifest == expected, "远端确切计划不匹配；候选没有写入本地");
                let preview = lib.preview_unit_merge(&cfg.unit_id, &stage)?;
                Ok(jobs::Outcome {
                    message: "双方已校验；逐项选择后才提交新的本地修订。".into(),
                    conflict: Some(Workbench::conflict_review_from_stage(
                        preview,
                        stage,
                        expected.plan_id,
                    )),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn sync_download(&mut self, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(self.guard_switch(cx), "先处理未保存草稿");
        let cfg = self.services.config(self.selected.as_deref(), cx)?;
        native::native_id(&cfg.unit_id)?;
        let plan = self
            .services
            .remote_plan
            .clone()
            .context("先验证远端计划")?;
        anyhow::ensure!(
            plan.binding == cfg.binding() && plan.unit_id == cfg.unit_id,
            "远端配置或文献改变；重新检查"
        );
        let expected = plan.manifest.context("远端没有可恢复文献")?;
        self.start_job(
            "按认证计划恢复独立文献（V2 追加/精确原件）",
            false,
            move |lib, control| {
                let client = cfg.client()?;
                anyhow::ensure!(
                    client
                        .read_remote_unit_manifest(&cfg.unit_id, &cfg.key)?
                        .as_ref()
                        == Some(&expected),
                    "远端当前计划已变化；重新审阅"
                );
                let msg = native::recover_direct(&client, lib, &cfg.key, &expected, &control)?;
                let mut outcome =
                    jobs::Outcome::select(crate::i18n::format_text("dynamic.sync.fulltext-rebuild",&[("message",format!("{msg}"))]), cfg.unit_id);
                outcome.clear_sync_preview = true;
                Ok(outcome)
            },
            cx,
        )
    }
    fn render_citations(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let ids = if self.batch_selected.is_empty() {
            vec![self.selected_id()?]
        } else {
            self.batch_selected.iter().cloned().collect()
        };
        let style = self
            .services
            .citation_style
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let locale = self
            .services
            .citation_locale
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let locator = self
            .services
            .citation_locator
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let backend = litshop_citations::CitationBackend::Native;
        let label = "运行原生 CSL 引用与参考文献引擎…";
        self.start_job(
            label,
            false,
            move |lib, _| {
                let request = CitationRequest {
                    api_version: 1,
                    document_id: "desktop-preview".into(),
                    document_revision: 1,
                    style,
                    locale: (!locale.is_empty()).then_some(locale),
                    clusters: vec![CitationCluster {
                        id: "cluster-1".into(),
                        items: ids
                            .into_iter()
                            .map(|unit_id| CitationItemRequest {
                                unit_id,
                                locator: (!locator.is_empty()).then_some(locator.clone()),
                                label: Some("page".into()),
                                ..Default::default()
                            })
                            .collect(),
                        ..Default::default()
                    }],
                    ..Default::default()
                };
                let result = litshop_citations::render_with_backend(lib, &request, &backend)?;
                let mut text = format!(
                    "引文引擎：{}\n样式：{}\n\n引文\n",
                    backend.capabilities(),
                    result.style
                );
                for c in result.clusters {
                    text.push_str(&c.text.plain);
                    text.push('\n');
                }
                text.push_str("\n参考文献\n");
                for b in result.bibliography {
                    text.push_str(&b.text.plain);
                    text.push('\n');
                }
                if !result.warnings.is_empty() {
                    text.push_str("\n警告：");
                    text.push_str(&result.warnings.join("；"));
                }
                let mut out = jobs::Outcome::message("CSL 引用预览已完成。");
                out.service_output = Some(text);
                Ok(out)
            },
            cx,
        )
    }
    fn lookup_identifier(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let raw = self.services.identifier.read(cx).value().trim().to_owned();
        let identifier = litshop_capture::parse_identifier_text(&raw)?;
        self.start_job(
            "通过用户选择的公开文献标识查询元数据…",
            false,
            move |_, _| {
                let result = litshop_capture::resolve_identifier(&identifier)?;
                let mut out = jobs::Outcome::message("元数据已查询，请确认后建库。");
                out.record_preview = Some(result);
                Ok(out)
            },
            cx,
        )
    }
    fn import_record_preview(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let record = self
            .services
            .record_preview
            .clone()
            .context("请先查询文献标识")?;
        self.start_job(
            "转换元数据并建立独立文献单元",
            false,
            move |lib, _| {
                let ids = litshop_capture::import_records(lib, vec![record])?;
                let mut out = jobs::Outcome::message(crate::i18n::format_text("dynamic.metadata.processed",&[("count",format!("{}",ids.len()))]));
                out.selected = ids.first().cloned();
                out.clear_record_preview = true;
                Ok(out)
            },
            cx,
        )
    }
    fn lookup_feed(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let url = self.services.feed_url.read(cx).value().trim().to_owned();
        self.start_job(
            "下载并解析用户选择的 RSS / Atom feed",
            false,
            move |_, _| {
                let entries = litshop_capture::fetch_feed(&url)?;
                let mut out =
                    jobs::Outcome::message(crate::i18n::format_text("dynamic.import.discovered",&[("count",format!("{}",entries.len()))]));
                out.feed_preview = Some(entries);
                Ok(out)
            },
            cx,
        )
    }
    fn import_feed_preview(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let entries = self.services.feed_preview.clone();
        if entries.is_empty() {
            return Err(anyhow!("没有可导入的 feed 条目"));
        }
        self.start_job(
            "导入已确认的 Feed 文献条目",
            false,
            move |lib, _| {
                let ids = litshop_capture::import_feed_entries(lib, &entries)?;
                Ok(jobs::Outcome::message(format!(
                    "处理 {} 条 Feed 文献",
                    ids.len()
                )))
            },
            cx,
        )
    }
    /// The same owner-bound inbound MCP settings are hosted by Agent settings.
    /// This does not create a second server, grant store or settings shell.
    pub(super) fn render_agent_mcp_settings(&self, cx: &mut Context<Self>) -> Div {
        div().flex().flex_col().gap_3().min_w_0()
            .child(pref_group(crate::i18n::text("text.mcp"))

                .child(div().flex().gap_2()
                    .child(pref_button("mcp-toggle",if self.mcp_rx.is_some(){crate::i18n::action("mcp-toggle-stop")}else{crate::i18n::action("mcp-toggle")}).on_click(cx.listener(|this,_,_,cx|{if this.mcp_rx.is_some(){this.stop_mcp();}else{let r=this.start_mcp(cx);this.report(r,crate::i18n::text("status.starting-mcp"));}cx.notify();})))
                    .children(self.mcp_rx.is_none().then(||pref_button("mcp-write-mode",if self.mcp_write_enabled{crate::i18n::action("mcp-write-mode-write")}else{crate::i18n::action("mcp-write-mode")}).on_click(cx.listener(|this,_,_,cx|{
                        if this.mcp_write_enabled{this.mcp_write_enabled=false;}else if MessageDialog::new().set_title(crate::i18n::text("dialog.services-ui.allow-mcp-write-requests")).set_description(crate::i18n::text("dialog.services-ui.every-change-still-requires-reviewing-its-exact-difference-and-co")).set_buttons(MessageButtons::YesNo).show()==MessageDialogResult::Yes{this.mcp_write_enabled=true;}cx.notify();
                    }))))))
            .child(self.mcp_management_card(cx))
            .child(self.mcp_prompt_catalog_card(cx))
            .children(self.services.mcp_audit_output.as_ref().map(|output| {
                pref_group(crate::i18n::text("item-type.report"))
                    .child(div().id("mcp-audit-output").max_h(px(240.)).overflow_y_scroll().text_sm().child(output.clone()))
                    .child(div().flex().gap_2()
                        .child(pref_button("mcp-audit-copy",crate::i18n::action("copy-service-output")).on_click(cx.listener(|this,_,_,cx|{
                            if let Some(output)=&this.services.mcp_audit_output{cx.write_to_clipboard(ClipboardItem::new_string(output.clone()));}
                            cx.notify();
                        })))
                        .child(pref_button("mcp-audit-dismiss",crate::i18n::action("close-services")).on_click(cx.listener(|this,_,_,cx|{
                            this.services.mcp_audit_output=None;cx.notify();
                        }))))
            }))
    }
    pub(super) fn render_services(&self,cx:&mut Context<Self>)->AnyElement{
        self.render_service_page(self.desktop.service_tab,cx)
    }
    /// A pane of the owned LiteratureSearchDialog. The Workbench keeps its
    /// existing writer, DOI/feed previews and browser connector authority.
    /// It is not a settings category and never changes service_tab.
    pub(super) fn render_capture_services(&self,cx:&mut Context<Self>)->AnyElement{
        let body=self.render_service_page(crate::desktop_ui::ServiceTab::Capture,cx);
        div().flex_1().min_h_0().min_w_0().flex().flex_col().child(body)
            .children(self.job.is_some().then(||self.render_operation_status(cx)))
            .into_any_element()
    }
    fn render_service_page(&self,tab:crate::desktop_ui::ServiceTab,cx:&mut Context<Self>)->AnyElement{
        let s = &self.services;
        let busy = self.job.is_some();
        let field = |label:&str,input:&Entity<InputState>| div().flex().items_center().gap_2().min_h(px(36.)).items_start()
            .child(div().w(px(82.)).flex_shrink_0().text_right().text_sm().text_color(rgb(MUTED)).pt_2().child(label.to_owned()))
            .child(div().flex_1().min_w_0().child(Input::new(input).disabled(busy)));
        use crate::desktop_ui::ServiceTab;
        use crate::design_system as ds;
        use gpui_component::{button::Button,menu::{DropdownMenu,PopupMenuItem},Sizable};
        let mode_weak=cx.weak_entity();
        let mode_menu=Button::new("dav-mode").label(if s.encrypted_compat{crate::i18n::compact("text.legacy-encrypted-library")}else{crate::i18n::compact("text.plain-library")}).small()
            .dropdown_menu(move|menu,_,_|{
                let plain=mode_weak.clone();let legacy=mode_weak.clone();
                menu.item(PopupMenuItem::new(crate::i18n::text("text.plain-library")).on_click(move|_,window,cx|{let _=plain.update(cx,|this,cx|{if this.services.encrypted_compat{this.switch_dav_mode(false,window,cx);}cx.notify();});}))
                    .item(PopupMenuItem::new(crate::i18n::text("text.legacy-encrypted-library")).on_click(move|_,window,cx|{let _=legacy.update(cx,|this,cx|{if !this.services.encrypted_compat{this.switch_dav_mode(true,window,cx);}cx.notify();});}))
            });
        let locale_weak=cx.weak_entity();
        let locale_menu=Button::new("settings-language-menu")
            .label(match crate::i18n::preferred_locale(){crate::i18n::Locale::ZhCn=>crate::i18n::compact("settings-language-zh"),crate::i18n::Locale::EnUs=>crate::i18n::compact("settings-language-en")})
            .small().dropdown_menu(move|menu,_,_|{
                let zh=locale_weak.clone();let en=locale_weak.clone();
                menu.item(PopupMenuItem::new(crate::i18n::text("settings-language-zh")).on_click(move|_,_,cx|{
                    let _=zh.update(cx,|this,cx|{let res=crate::i18n::save_preference(crate::i18n::Locale::ZhCn,&this.root);this.report(res,crate::i18n::text("settings-language-restart"));cx.notify();});
                })).item(PopupMenuItem::new(crate::i18n::text("settings-language-en")).on_click(move|_,_,cx|{
                    let _=en.update(cx,|this,cx|{let res=crate::i18n::save_preference(crate::i18n::Locale::EnUs,&this.root);this.report(res,crate::i18n::text("settings-language-restart"));cx.notify();});
                }))
            });
        let pane=div().id("service-pane").flex_1().min_w_0().min_h_0().overflow_y_scroll().px_4().py_3().flex().flex_col().gap_3().bg(rgb(ds::SURFACE))
            .children((!tab.sync_backup()&&tab!=ServiceTab::Capture).then(||div().text_size(px(18.)).text_color(rgb(ds::INK)).child(match tab{
                ServiceTab::General=>crate::i18n::text("settings-general"),
                ServiceTab::Sync|ServiceTab::Recovery=>crate::i18n::text("text.sync-and-backup"),
                ServiceTab::Security=>crate::i18n::text("text.mcp-authorization"),
                ServiceTab::Plugins=>crate::i18n::text("text.plugins"),
                ServiceTab::Citations=>crate::i18n::text("text.citations"),
                ServiceTab::Capture=>crate::i18n::text("text.capture-tools"),
                ServiceTab::Translation=>crate::i18n::text("reader.assistant.translate"),
                ServiceTab::Agent=>crate::i18n::text("text.ai-assistant")})))
            .children((tab==ServiceTab::General).then(||pref_group(crate::i18n::text("settings-general"))
                .child(div().flex().items_center().gap_3().child(muted(crate::i18n::text("settings-language"))).child(locale_menu))
                .children((crate::i18n::preferred_locale()!=crate::i18n::locale()).then(||muted(crate::i18n::text("settings-language-restart"))))))
            .children((tab==ServiceTab::Security).then(||self.render_agent_mcp_settings(cx)))
            .children((tab==ServiceTab::Sync).then(||pref_group(crate::i18n::text("text.webdav"))
                
                .child(div().flex().gap_2()
                    .child(pref_button("save-dav-profile",crate::i18n::action("save-dav-profile")).on_click(cx.listener(|this,_,_,cx|{let res=this.save_sync_profile(cx);this.report(res,crate::i18n::text("status.settings-saved"));cx.notify();})))
                    .child(pref_button("load-dav-profile",crate::i18n::action("load-dav-profile")).on_click(cx.listener(|this,_,window,cx|{let res=this.load_sync_profile(window,cx);this.report(res,crate::i18n::text("status.settings-loaded"));cx.notify();}))))
                .child(field(crate::i18n::text("setting-field-0"),&s.sync_url)).child(field(crate::i18n::text("setting-field-1"),&s.sync_user)).child(field(crate::i18n::text("setting-field-2"),&s.sync_password))
                .child(div().flex().items_center().gap_2().child(div().w(px(82.)).text_right().text_sm().text_color(rgb(MUTED)).child(crate::i18n::text("setting-field-3"))).child(mode_menu))
                .children(s.encrypted_compat.then(||field(crate::i18n::text("setting-field-4"),&s.sync_key)))
                .children(s.encrypted_compat.then(||div().flex().gap_2().pl(px(90.))
                    .child(pref_button("copy-key",crate::i18n::action("copy-key")).on_click(cx.listener(|this,_,_,cx|{let key=this.services.sync_key.read(cx).value().to_string();if litshop_sync::hex_key(key.trim()).is_ok(){cx.write_to_clipboard(ClipboardItem::new_string(key));this.report(Ok(()),crate::i18n::text("status.copied"));}else{this.report(Err(anyhow!("密钥无效")),"");}cx.notify();})))))
                .children((!s.encrypted_compat).then(||div().flex().items_center().gap_2().pl(px(90.))
                    .child(pref_button("dav-connect",crate::i18n::action("dav-connect")).on_click(cx.listener(|this,_,_,cx|{let r=this.connect_plaintext(false,cx);this.report(r,"");cx.notify();})))
                    .child(pref_button("dav-new",crate::i18n::action("dav-new")).on_click(cx.listener(|this,_,_,cx|{let server=this.services.sync_url.read(cx).value().trim().to_owned();
                        let user=this.services.sync_user.read(cx).value().to_string();
                        let pw=this.services.sync_password.read(cx).value().to_string();
                        match DavClient::new(&server,None,None){Ok(_)=>this.services.plain_create_review=Some(credentials_binding(&server,&user,&pw)),Err(e)=>this.report(Err(e),"")}
                        cx.notify();})))
                    .children(s.plain_connection.filter(|c|c.endpoint==endpoint_binding(s.sync_url.read(cx).value().trim(),&s.sync_user.read(cx).value())).map(|c|muted(if c.verified_credentials==Some(credentials_binding(s.sync_url.read(cx).value().trim(),&s.sync_user.read(cx).value(),&s.sync_password.read(cx).value())){"已连接"}else{"已配置"})))))
                .children((!s.encrypted_compat && s.plain_create_review.is_some()).then(||div().flex().flex_col().gap_1().p_2().bg(rgb(0xFFF7E3)).child(muted(crate::i18n::text("ui.services-ui.create-an-independent-remote-library-the-server-can-read-files")))
                    .child(div().flex().gap_2().child(pref_button("dav-confirm-new",crate::i18n::action("dav-confirm-new")).on_click(cx.listener(|this,_,_,cx|{let r=this.connect_plaintext(true,cx);this.report(r,"");cx.notify();}))).child(pref_button("dav-cancel-new",crate::i18n::action("dav-cancel-new")).on_click(cx.listener(|this,_,_,cx|{this.services.plain_create_review=None;cx.notify();}))))))
                .child(ds::action("sync-advanced-toggle",if s.sync_advanced{"chevron-down"}else{"chevron-right"},crate::i18n::action("sync-advanced-toggle"),true).justify_start().on_click(cx.listener(|this,_,_,cx|{this.services.sync_advanced=!this.services.sync_advanced;cx.notify();})))
                .children(s.sync_advanced.then(||field(crate::i18n::text("setting-field-5"),&s.sync_chunk)))
                .children(self.desktop.show_diagnostics.then(||field(crate::i18n::text("setting-field-6"),&s.sync_unit)))
                .children(s.remote_plan.as_ref().map(|p|muted(p.details.clone())))
                .child(div().flex().gap_2().child(pref_button("coordinator-preview",crate::i18n::action("coordinator-preview-sync")).on_click(cx.listener(|this,_,_,cx| { if let Err(e)=this.coordinated_preview(cx){this.report(Err(e),"");}cx.notify(); })))
                        .children(s.sync_preview.is_some().then(||pref_button("open-sync-review",crate::i18n::action("open-sync-review")).on_click(cx.listener(|this,_,_,cx| { this.request_sync_dialog(cx);cx.notify(); })))))
                .children(s.sync_advanced.then(||div().flex().flex_wrap().gap_2()
                    .child(ds::action("remote-inspect","info",crate::i18n::action("remote-inspect"),true).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.sync_inspect(cx){this.report(Err(e),"");}cx.notify();})))
                    .child(ds::action("remote-push","sync",crate::i18n::action("remote-push"),true).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.sync_upload(cx){this.report(Err(e),"");}cx.notify();})))
                    .child(ds::action("remote-conflict-preview","sort",crate::i18n::action("remote-conflict-preview"),true).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.sync_preview_conflict(cx){this.report(Err(e),"");}cx.notify();}))))))) 
            .children((tab==ServiceTab::Recovery).then(||self.library_backup_card(cx)))
            .children((tab==ServiceTab::Recovery).then(||pref_group(crate::i18n::text("import-recovery.title"))
                .child(div().flex().child(pref_button("import-recovery-open",crate::i18n::action("import-recovery.open")).on_click(cx.listener(|this,_,window,cx|{
                    if let Err(e)=this.open_import_recovery(window,cx){this.report(Err(e),"");}cx.notify();
                }))))))
            .children((tab==ServiceTab::Recovery).then(||self.render_independent_recovery(cx)))
            .children((tab==ServiceTab::Recovery).then(||div().flex().items_center().gap_2()
                .child(ds::action("recover-directory","folder",crate::i18n::action("recover-directory"),true).on_click(cx.listener(|this,_,window,cx|{if let Err(e)=this.open_package_panel(package_ui::PackageMode::RecoverDirectory,window,cx){this.report(Err(e),"");}cx.notify();})))
                .child(ds::action("repair-index","refresh",crate::i18n::action("repair-index"),true).on_click(cx.listener(|this,_,_,cx|{
                    let result=this.start_job("扫描文献修订并重建派生索引",false,move|lib,_|{
                        let report=lib.refresh_projection(true)?;let status=lib.index_status()?;let queue=lib.pending_plaintext_indexes()?;let semantic=lib.pending_semantic_indexes()?;let pdf=lib.pending_pdf_indexes()?;
                        let message=if status.complete&&status.source_coverage_complete&&report.warnings.is_empty(){crate::i18n::text("dynamic-label.index-rebuilt").to_owned()}else{crate::i18n::format_text("dynamic.index.scan-complete",&[("pending",format!("{}",status.pending)),("warnings",format!("{}",report.warnings.len()))])};
                        Ok(jobs::Outcome{message,plaintext_index_queue:Some(queue),semantic_index_queue:Some(semantic),pdf_index_queue:Some(pdf),index_changed:true,..Default::default()})
                    },cx);if let Err(e)=result{this.report(Err(e),"");}cx.notify();
                })))
                .child(ds::action("recovery-index-progress","info",crate::i18n::action("recovery-index-progress"),true).on_click(cx.listener(|this,_,_,cx|{this.services.recovery_index_details=!this.services.recovery_index_details;cx.notify();})))))
            .children((tab==ServiceTab::Recovery && s.recovery_index_details).then(||self.render_operation_diagnostics(cx)))
            
            .children((tab==ServiceTab::Recovery).then(||pref_group(crate::i18n::text("text.remote-snapshot"))
                    
                    .child(div().flex().flex_wrap().gap_1()
                        .child(pref_button("catalog-inspect",crate::i18n::action("catalog-inspect")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.catalog_inspect(cx){this.report(Err(e),"");}cx.notify();})))

                        .child(pref_button("catalog-recover-all",crate::i18n::action("catalog-recover-all")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.catalog_restore(None,cx){this.report(Err(e),"");}cx.notify();}))))
                    .children(s.catalog.as_ref().map(|c|{
                        let count=c.entries.len();
                        div().flex().flex_col().gap_1().child(muted(crate::i18n::format_text("dynamic.sync.catalog-count",&[("catalog",format!("{:?}",c.catalog_id)),("count",format!("{}",count))])))
                            .child(uniform_list("remote-catalog-items",count,cx.processor(|this:&mut Workbench,range:std::ops::Range<usize>,_,cx|{
                                range.filter_map(|i|this.services.catalog.as_ref()?.entries.get(i).cloned().map(|entry|{
                                    let id=entry.unit_id.clone();let preview_id=id.clone();
                                    div().h(px(45.)).flex().items_center().gap_2().child(muted(format!("{} {}",if entry.tombstone{"已删除"}else{"活动"},entry.unit_id)))
                                        .child(pref_button(("catalog-preview",i),crate::i18n::action("catalog-preview")).on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.catalog_preview_unit(preview_id.clone(),cx){this.report(Err(e),"");}cx.notify();})))
                                        .child(pref_button(("catalog-unit",i),if entry.tombstone{crate::i18n::action("catalog-unit-restore")}else{crate::i18n::action("catalog-unit")}).on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.catalog_restore(Some(id.clone()),cx){this.report(Err(e),"");}cx.notify();})))
                                })).collect::<Vec<_>>()
                            })).h(px(170.)))
                    }))))
            .children((tab==ServiceTab::Recovery).then(||ds::action("recovery-advanced-toggle",if s.recovery_advanced{"chevron-down"}else{"chevron-right"},crate::i18n::action("recovery-advanced-toggle"),true).justify_start().on_click(cx.listener(|this,_,_,cx|{this.services.recovery_advanced=!this.services.recovery_advanced;cx.notify();}))))
            .children((tab==ServiceTab::Recovery && s.recovery_advanced).then(||pref_group(crate::i18n::text("text.maintenance"))
                .child(self.render_maintenance(cx))
                .child(self.render_scrub_schedule(cx))
                .child(div().flex().flex_wrap().gap_2()
                    .child(pref_button("remote-scrub",crate::i18n::action("remote-scrub")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.sync_scrub(cx){this.report(Err(e),"");}cx.notify();})))
                    .child(pref_button("remote-storage-inspect",crate::i18n::action("remote-storage-inspect")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.inspect_compaction_status(cx){this.report(Err(e),"");}cx.notify();})))
                    .child(pref_button("remote-gate-repair-preview",crate::i18n::action("remote-gate-repair-preview")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.preview_direct_gate_repair(cx){this.report(Err(e),"");}cx.notify();})))
                    .child(pref_button("remote-pull",crate::i18n::action("remote-pull")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.sync_download(cx){this.report(Err(e),"");}cx.notify();}))))))
            .children((tab==ServiceTab::Recovery).then(||self.render_gate_repair_review(cx)).flatten())
            .children((tab==ServiceTab::Plugins).then(||self.render_plugins(cx)))
            .children((tab==ServiceTab::Plugins).then(||self.render_provider_result(cx)).flatten())
            .children((tab==ServiceTab::Citations).then(||pref_group(crate::i18n::text("text.citation-styles"))
                
                .child(muted(crate::i18n::text("dynamic-label.native-citations")))
                .child(muted(crate::i18n::text("citation.external-mxc-unavailable")))
                .child(field(crate::i18n::text("setting-field-7"),&s.citation_style)).child(field(crate::i18n::text("setting-field-8"),&s.citation_locale)).child(field(crate::i18n::text("setting-field-14"),&s.citation_locator))
                .child(div().flex().gap_1().children(["apa","ieee","chicago-author-date"].into_iter().enumerate().map(|(i,style)|
                    pref_button(("csl-style",i),crate::i18n::data(style)).on_click(cx.listener(move|this,_,window,cx|{this.services.citation_style.update(cx,|s,cx|s.set_value(style,window,cx));cx.notify();}))
                )))
                .child(div().flex().flex_wrap().gap_1()
                    .child(pref_button("render-csl",crate::i18n::action("render-csl-render")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.render_citations(cx){this.report(Err(e),"");}cx.notify();})))
                    .child(pref_button("csl-list",crate::i18n::action("csl-list")).on_click(cx.listener(|this,_,_,cx|{
                        this.services.output=litshop_citations::list_styles().join("\n");cx.notify();
                    })))
                    .child(pref_button("bib-import",crate::i18n::action("bib-import")).on_click(cx.listener(|this,_,window,cx|{
                        let request=crate::file_picker::Request::file().filter("BibTeX / RIS / CSL JSON",&["bib","ris","json"]);
                        if let Err(e)=this.pick_path(request,window,cx,|this,path,_,cx|this.start_job("解析并转换文献交换文件",false,move|lib,_|{
                            let ids=litshop_capture::import_bibliography(lib,&path)?;
                            Ok(jobs::Outcome::message(crate::i18n::format_text("dynamic.library.processed",&[("count",format!("{}",ids.len()))])))
                        },cx)){this.report(Err(e),"");cx.notify();}
                    }))))))
            .children((tab==ServiceTab::Capture).then(||self.render_browser_connector(cx)))
            .children((tab==ServiceTab::Capture).then(||pref_group(crate::i18n::text("text.capture-tools"))
                .child(field(crate::i18n::text("setting-field-10"),&s.identifier))
                .child(pref_button("lookup-metadata",crate::i18n::action("lookup-metadata")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.lookup_identifier(cx){this.report(Err(e),"");}cx.notify();})))
                .children(s.record_preview.as_ref().map(|record|div().flex().flex_col().gap_1().child(heading(record.title.clone()))
                    .child(muted(crate::i18n::format_text("dynamic.library.authors",&[("creators",format!("{}",record.metadata.creators.join("、")))])))
                    .child(pref_button("add-record",crate::i18n::action("add-record")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.import_record_preview(cx){this.report(Err(e),"");}cx.notify();})))))
                .child(field(crate::i18n::text("setting-field-11"),&s.feed_url))
                .child(pref_button("feed-lookup",crate::i18n::action("feed-lookup")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.lookup_feed(cx){this.report(Err(e),"");}cx.notify();})))
                .children((!s.feed_preview.is_empty()).then(||div().flex().flex_col().gap_1().child(muted(crate::i18n::format_text("dynamic.import.preview",&[("count",format!("{}",s.feed_preview.len()))])))
                    .children(s.feed_preview.iter().take(5).map(|entry|muted(entry.title.clone())))
                    .child(pref_button("feed-import",crate::i18n::action("feed-import")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.import_feed_preview(cx){this.report(Err(e),"");}cx.notify();})))))))
            .children(matches!(tab,ServiceTab::Translation|ServiceTab::Agent).then(||self.render_reader_model_setting(tab,cx)))
            .children((!s.output.is_empty() && !matches!(tab,ServiceTab::Agent|ServiceTab::Translation) && tab!=ServiceTab::Citations && tab!=ServiceTab::Security).then(||ds::action("service-report-toggle",if s.output_open{"chevron-down"}else{"chevron-right"},crate::i18n::action("service-report-toggle"),true).justify_start().on_click(cx.listener(|this,_,_,cx|{this.services.output_open=!this.services.output_open;cx.notify();}))))
            .children((!s.output.is_empty() && (s.output_open || tab==ServiceTab::Citations) && !matches!(tab,ServiceTab::Security|ServiceTab::Agent|ServiceTab::Translation)).then(||card().child(heading(crate::i18n::text("item-type.report")))
                .child(div().id("service-output").max_h(px(400.)).overflow_y_scroll().child(s.output.clone()))
                .child(div().flex().gap_1()
                    .child(pref_button("copy-service-output",crate::i18n::action("copy-service-output")).on_click(cx.listener(|this,_,_,cx|{
                        cx.write_to_clipboard(ClipboardItem::new_string(this.services.output.clone()));
                        this.report(Ok(()),crate::i18n::text("status.service-output-copied"));cx.notify();
                    })))
                    .child(pref_button("append-service-output",crate::i18n::action("append-service-output")).on_click(cx.listener(|this,_,window,cx|{
                        if !this.services.output.is_empty(){let prior=this.note_input.read(cx).value().to_string();let output=format!("{prior}\n\n{}",this.services.output);this.note_input.update(cx,|s,cx|s.set_value(output,window,cx));this.desktop.inspector=crate::desktop_ui::Inspector::Notes;this.desktop.quick_note=true;this.desktop.inspector_visible=true;this.report(Ok(()),crate::i18n::text("status.appended-to-note-draft-review-and-save"));cx.notify();}
                    }))))))
            ;
        // Acquisition has its own native caption and pane selector.
        if tab==ServiceTab::Capture{return pane.into_any_element();}
        // This content is owned by OperationDialog, which supplies its caption.
        // Sync/Recovery share one sidebar category; inner switches preserve
        // the original exact Recovery state used by reviewed restoration.
        let right=div().flex_1().min_h_0().min_w_0().flex().flex_col()
            .children(tab.sync_backup().then(||div().w_full().flex_shrink_0().flex().items_center().gap_2().px_4().py_2()
                .border_b_1().border_color(rgb(ds::LINE))
                .children([(ServiceTab::Sync,"text.synchronization"),(ServiceTab::Recovery,"text.backup")].into_iter().enumerate().map(|(i,(page,key))|{
                    ds::dialog_button(("sync-backup-section",i),crate::i18n::selected(crate::i18n::action(key),page==tab))
                        .on_click(cx.listener(move|this,_,_,cx|{
                            if this.desktop.service_tab.sync_backup(){this.desktop.service_tab=page;this.services.output_open=false;cx.notify();}
                        }))
                }))))
            .child(pane);
        div().flex().flex_1().min_h_0().min_w_0().h_full().bg(rgb(ds::SURFACE))
            .children((tab!=ServiceTab::Security).then(||div().w(px(168.)).flex_shrink_0().h_full().flex().flex_col().gap_1().px_2().py_2().bg(rgb(ds::SIDEBAR)).border_r_1().border_color(rgb(ds::LINE))
                .children(crate::desktop_ui::SETTINGS_PAGES.iter().copied().enumerate().map(|(i,(page,key))|{
                    let selected=page.same_settings_section(tab);
                    div().id(("service-page-tab",i)).tab_index(0).h(px(34.)).px_3().flex().items_center().rounded_sm().cursor_pointer()
                        .bg(rgb(if selected{ds::SELECTED}else{ds::SIDEBAR})).text_color(rgb(ds::INK))
                        .hover(|s|s.bg(rgb(if selected{ds::SELECTED}else{ds::HOVER})))
                        .child(if page.sync_backup(){crate::i18n::text(key)}else{crate::i18n::compact(key)})
                        .on_click(cx.listener(move|this,_,_,cx|{
                            // Reselecting this category must not reset a live
                            // backup/recovery subpage.
                            if !page.same_settings_section(this.desktop.service_tab){
                                this.desktop.service_tab=page;this.services.output_open=false;cx.notify();
                            }
                        }))
                }))))
            .child(right).into_any_element()


    }
}

#[cfg(test)]
mod plaintext_preferences_tests {
    use super::*;
    #[test]
    fn reviewed_sync_binding_never_crosses_mode_identity_or_credentials() {
        let base=SyncConfig{server:"https://example.org/dav/".into(),user:"user".into(),password:"secret".into(),key:WireEncoding::Encrypted([7;32]),chunk_size:64*1024*1024,unit_id:"catalog".into()};
        let p=PlaintextKey::from_library_id("fcd50d05-3d3a-4084-a494-971eba946271").unwrap();
        let q=PlaintextKey::from_library_id("15b6be65-ac47-46d2-ab19-5ec5a802c175").unwrap();
        let mut ordinary=base.clone();ordinary.key=WireEncoding::Plaintext(p);
        assert_ne!(base.binding(),ordinary.binding());
        let mut other=ordinary.clone();other.key=WireEncoding::Plaintext(q);
        assert_ne!(ordinary.binding(),other.binding());
        other=ordinary.clone();other.password="changed".into();
        assert_ne!(ordinary.binding(),other.binding());
        assert_ne!(endpoint_binding(&ordinary.server,&ordinary.user),endpoint_binding(&ordinary.server,"different"));
        assert_ne!(credentials_binding(&ordinary.server,&ordinary.user,"secret"),credentials_binding(&ordinary.server,&ordinary.user,"different"));
        assert_eq!(litshop_sync_native::maintenance_server_identity(&base.server,&base.key),base.server);
        assert_ne!(litshop_sync_native::maintenance_server_identity(&ordinary.server,&ordinary.key),base.server);
    }
}
