//! Actual application client; run off the UI event loop. Timeout or cancel
//! closes the private native Research owner stream and preserves its writer
//! until children are joined. Other daemon modes retain their existing
//! process termination behavior. No automatic reconnect/replay.
use crate::{
    application_request::Method, application_response::Result as Reply, frame::Direction,
    host_request::Method as HostMethod, host_response::Result as HostReply, *,
};
use anyhow::{bail, ensure, Context, Result};
use std::{
    io::BufReader,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
#[derive(Clone)]
pub struct AbortHandle(Arc<AtomicBool>);
impl AbortHandle {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
}
pub struct SpawnOptions {
    pub executable: PathBuf,
    pub library: PathBuf,
    pub research_base: Option<PathBuf>,
    pub client_name: String,
    pub timeout: Duration,
    /// Deliberate, reviewed application-only metadata writer authorization.
    /// Never turn this on just because a Core writer is available.
    pub metadata_writes: bool,
}
impl SpawnOptions {
    pub fn new(executable: PathBuf, library: PathBuf, client_name: impl Into<String>) -> Self {
        Self {
            executable,
            library,
            research_base: None,
            client_name: client_name.into(),
            timeout: Duration::from_secs(20),
            metadata_writes: false,
        }
    }
}
/// Strict display boundary; no unknown capabilities, raw profile selectors,
/// unsafe offer locator, unbounded values or provenance mislabeling.
pub(crate) fn valid_model_overview(o:&AgentModelOverview)->bool{
    use AgentModelInformationSource as S;
    const MAX_SAFE:u64=9_007_199_254_740_991;
    let source=|v:i32|S::try_from(v).ok().filter(|s|*s!=S::Unspecified);
    let Some(origin)=source(o.source)else{return false};
    let allowed=|v:i32|source(v).is_some_and(|s|matches!(s,S::Acp|S::CatalogReference)
        &&(origin==S::AcpWithCatalogReference||origin==s));
    let count=|n:Option<u64>,src:Option<i32>|match(n,src){
        (None,None)=>true,(Some(n),Some(src))=>n>0&&n<=MAX_SAFE&&allowed(src),_=>false,
    };
    let public_identity=|v:&str,max:usize|!v.is_empty()&&v.len()<=max&&!v.starts_with('/')&&!v.contains("..")&&!v.contains("://")&&
        !(v.as_bytes().get(1)==Some(&b':')&&v.as_bytes().get(2)==Some(&b'/'))&&
        v.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'|b'.'|b'/'|b':'|b'+'|b'@'));
    let reference=origin!=S::Acp;
    let valid_price=|p:&AgentModelPriceInfo| reference&&source(p.source)==Some(S::CatalogReference)
            &&matches!(AgentModelPriceMeter::try_from(p.meter),Ok(AgentModelPriceMeter::Input|AgentModelPriceMeter::Output|AgentModelPriceMeter::CacheRead|AgentModelPriceMeter::CacheWrite))
            &&p.rate_micros_per_million_tokens.is_none_or(|n|n<=MAX_SAFE)
            &&p.currency.as_ref().is_none_or(|c|c.len()==3&&c.bytes().all(|b|b.is_ascii_uppercase()))
            &&p.read_basis.is_none_or(|b|matches!(AgentModelReadTokenBasis::try_from(b),Ok(AgentModelReadTokenBasis::Fresh|AgentModelReadTokenBasis::Inclusive)))
            &&p.context_min_tokens.is_none_or(|n|n<=MAX_SAFE)
            &&p.context_max_tokens_exclusive.is_none_or(|n|n>0&&n<=MAX_SAFE&&p.context_min_tokens.is_none_or(|min|min<n))
            &&p.time_start_minute.is_none_or(|n|n<1440)
            &&p.time_end_minute.is_none_or(|n|n<=1440)
            &&p.time_start_minute.is_some()==p.time_end_minute.is_some()
            &&p.time_start_minute.is_none_or(|start|Some(start)!=p.time_end_minute)
            &&p.weekday_mask.is_none_or(|n|n>0&&n<=127)
            &&p.timezone.as_ref().is_none_or(|s|public_identity(s,128));
    let long_decode=|v:&AgentModelLongDecodeReference|{
        v.default_max_output_tokens>0&&v.conditional_max_output_tokens>v.default_max_output_tokens&&v.conditional_max_output_tokens<=MAX_SAFE
            &&v.shared_context_tokens.is_none_or(|n|n>=v.conditional_max_output_tokens&&n<=MAX_SAFE)
    };
    let long_ok=o.catalog_long_decode.as_ref().is_none_or(|v|reference&&o.model.is_some()&&long_decode(v)
        &&!o.catalog_reference.as_ref().is_some_and(|r|r.ambiguous)
        &&(o.max_output_source==Some(S::Acp as i32)||o.max_output_source==Some(S::CatalogReference as i32)&&o.max_output_tokens==Some(v.default_max_output_tokens))
        &&v.shared_context_tokens.is_none_or(|n|o.context_source==Some(S::Acp as i32)||o.context_source==Some(S::CatalogReference as i32)&&o.context_window==Some(n)));
    let refs_ok=o.catalog_reference.as_ref().is_none_or(|r|{
        use litshop_plugins::agent_settings_projection::{public_catalog_label,public_catalog_provider_id,public_catalog_endpoint,CATALOG_CAPABILITY_KEYS};
        let mut ids=std::collections::BTreeSet::new();
        let limits=|n:Option<u64>|n.is_none_or(|n|n>0&&n<=MAX_SAFE);
        reference&&o.model.is_some()&&r.model_vendor.as_ref().is_none_or(|v|public_catalog_label(v))&&r.model_name.as_ref().is_none_or(|v|public_catalog_label(v))
            &&(!r.ambiguous||(r.model_vendor.is_none()&&r.model_name.is_none()&&r.offers.is_empty()&&!r.truncated))
            &&r.offers.len()<=64&&r.offers.iter().map(|v|1+v.price_info.len()).sum::<usize>()<=64
            &&r.offers.iter().all(|v|public_catalog_provider_id(&v.provider_id)&&ids.insert(v.provider_id.as_str())&&o.model.as_deref()==Some(v.api_model_id.as_str())
                &&v.provider_name.as_ref().is_none_or(|s|public_catalog_label(s))&&v.public_base_url.as_ref().is_none_or(|url|public_catalog_endpoint(&v.provider_id,url))
                &&limits(v.context_window)&&limits(v.max_input_tokens)&&limits(v.max_output_tokens)
                &&v.context_window.is_none_or(|c|v.max_input_tokens.is_none_or(|n|n<=c)&&v.max_output_tokens.is_none_or(|n|n<=c))
                &&v.capability_overrides.keys().all(|k|CATALOG_CAPABILITY_KEYS.contains(&k.as_str()))
                &&v.catalog_long_decode.as_ref().is_none_or(|r|long_decode(r)&&v.max_output_tokens==Some(r.default_max_output_tokens)&&r.shared_context_tokens.is_none_or(|n|v.context_window==Some(n)))
                &&(!v.prices_truncated||r.truncated)&&v.price_info.iter().all(&valid_price))
    });
    o.model.as_ref().is_none_or(|v|litshop_plugins::agent_settings_projection::public_model_label(v))
        &&count(o.context_window,o.context_source)&&count(o.max_input_tokens,o.max_input_source)&&count(o.max_output_tokens,o.max_output_source)
        &&o.capabilities.len()<=litshop_plugins::agent_settings_projection::CATALOG_CAPABILITY_KEYS.len()
        &&o.capabilities.keys().all(|k|litshop_plugins::agent_settings_projection::CATALOG_CAPABILITY_KEYS.contains(&k.as_str()))
        &&match o.capability_source{None=>o.capabilities.is_empty(),Some(src)=>reference&&source(src)==Some(S::CatalogReference)}
        &&(o.acp_prompt_capabilities.is_none()||origin!=S::CatalogReference)
        &&o.offer_id.as_ref().is_none_or(|v|reference&&public_identity(&v.provider_id,128)&&public_identity(&v.api_model_id,256))
        &&o.price_info.len()<=64&&(o.price_info.is_empty()||o.offer_id.is_some())
        &&o.price_info.iter().all(&valid_price)&&refs_ok&&long_ok

}
#[cfg(test)]
mod model_overview_validation_tests{
    use super::*;
    #[test]
    fn model_provenance_and_price_scope_are_fail_closed(){
        let reference=AgentModelInformationSource::CatalogReference as i32;
        let acp=AgentModelInformationSource::Acp as i32;
        let mut o=AgentModelOverview{model:Some("gpt-6.2-sol".into()),context_window:Some(100_000),context_source:Some(reference),source:reference,..Default::default()};
        o.capabilities.insert("web_search".into(),true);
        o.capabilities.insert("audio_input".into(),false);
        o.capability_source=Some(reference);
        assert!(valid_model_overview(&o));
        let mut catalog=o.clone();catalog.catalog_reference=Some(AgentModelCatalogReference{model_vendor:Some("OpenAI".into()),model_name:Some("GPT-6.2 Sol".into()),ambiguous:false,truncated:false,
            offers:vec![AgentModelCatalogOfferReference{provider_id:"openai".into(),provider_name:Some("OpenAI API".into()),public_base_url:Some("https://api.openai.com/v1".into()),api_model_id:"gpt-6.2-sol".into(),
                context_window:Some(100_000),max_output_tokens:Some(4096),..Default::default()}]});
        assert!(valid_model_overview(&catalog));
        let mut gemini=AgentModelOverview{model:Some("gemini-4-carbon".into()),source:reference,context_window:Some(1_048_576),context_source:Some(reference),
            max_output_tokens:Some(65_536),max_output_source:Some(reference),catalog_long_decode:Some(AgentModelLongDecodeReference{default_max_output_tokens:65_536,conditional_max_output_tokens:1_048_576,shared_context_tokens:Some(1_048_576)}),..Default::default()};
        assert!(valid_model_overview(&gemini));gemini.max_output_tokens=Some(1_048_576);assert!(!valid_model_overview(&gemini));
        gemini.source=AgentModelInformationSource::AcpWithCatalogReference as i32;gemini.max_output_source=Some(acp);gemini.max_output_tokens=Some(4096);
        gemini.context_window=Some(128_000);gemini.context_source=Some(acp);assert!(valid_model_overview(&gemini));
        gemini.source=acp;assert!(!valid_model_overview(&gemini));

        let mut long=catalog.clone();long.catalog_reference.as_mut().unwrap().offers[0].price_info.push(AgentModelPriceInfo{
            meter:AgentModelPriceMeter::Input as i32,rate_micros_per_million_tokens:Some(1234),currency:Some("USD".into()),
            time_start_minute:Some(1320),time_end_minute:Some(360),timezone:Some(format!("Region/{}","A".repeat(80))),source:reference,..Default::default()});
        assert!(valid_model_overview(&long),"valid long catalog timezone is not an absent or unconditional tariff");

        let mut forged=catalog.clone();forged.catalog_reference.as_mut().unwrap().offers[0].public_base_url=Some("https://localhost/private".into());assert!(!valid_model_overview(&forged));
        let mut forged=catalog.clone();forged.catalog_reference.as_mut().unwrap().offers[0].api_model_id="gpt-5".into();assert!(!valid_model_overview(&forged));
        let mut forged=catalog.clone();forged.catalog_reference.as_mut().unwrap().ambiguous=true;assert!(!valid_model_overview(&forged));
        let mut forged=o.clone();forged.context_source=Some(acp);assert!(!valid_model_overview(&forged));
        let mut forged=o.clone();forged.capabilities.insert("arbitrary_private_field".into(),true);assert!(!valid_model_overview(&forged));
        let mut forged=o.clone();forged.model=Some("opaque-private-model-name".into());assert!(!valid_model_overview(&forged));
        let mut forged=o.clone();forged.acp_prompt_capabilities=Some(Default::default());assert!(!valid_model_overview(&forged));
        let price=AgentModelPriceInfo{meter:AgentModelPriceMeter::Input as i32,currency:Some("USD".into()),rate_micros_per_million_tokens:Some(0),source:reference,..Default::default()};
        o.price_info.push(price);
        assert!(!valid_model_overview(&o));
        o.offer_id=Some(AgentModelOfferIdentity{provider_id:"fixture".into(),api_model_id:"gpt-6.2-sol".into()});
        assert!(valid_model_overview(&o));
        o.offer_id.as_mut().unwrap().api_model_id="C:/private/model".into();assert!(!valid_model_overview(&o));
    }
}
fn valid_agent_settings_view(view:&AgentSettingsProfiles,session:&str,can_review:bool)->bool{
    use std::collections::BTreeSet;
    let uuid=|v:&str|uuid::Uuid::parse_str(v).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==v);
    let safe=|v:&str,cap:usize|!v.trim().is_empty()&&v.len()<=cap&&!v.chars().any(char::is_control);
    let mut ids=BTreeSet::new();
    let mut resources=BTreeSet::new();
    view.settings_session==session&&uuid(&view.view_id)&&view.role_review_available==can_review&&view.profiles.len()<=64
        &&view.global_resources.len()<=16&&(view.global_resources_available||view.global_resources.is_empty())
        &&view.global_resources.iter().all(|r|safe(&r.name,256)&&matches!(r.module.as_str(),"skills"|"workflows")
            &&r.id.starts_with(&format!("builtin/{}/",r.module))&&safe(&r.id,128)
            &&r.id.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||matches!(b,b'-'|b'/'))&&resources.insert(&r.id))
        &&view.profiles.iter().all(|p|safe(&p.id,64)&&p.id.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_')
            &&ids.insert(&p.id)&&p.revision>0&&safe(&p.name,256)&&p.roles.len()<=8
            &&p.roles.iter().all(|r|matches!(AgentSettingsRole::try_from(*r),Ok(AgentSettingsRole::Coordinator|AgentSettingsRole::Executor|AgentSettingsRole::Verifier|AgentSettingsRole::Writer|AgentSettingsRole::Reviewer|AgentSettingsRole::Translator|AgentSettingsRole::Assistant|AgentSettingsRole::Researcher)))
            &&p.roles.iter().collect::<BTreeSet<_>>().len()==p.roles.len()
            &&p.declared_provider.as_ref().is_none_or(|v|safe(v,64))
            &&p.context_budget.is_none_or(|n|n>0)
            &&p.model_overview.as_ref().is_none_or(valid_model_overview)
            &&p.model.as_ref().is_none_or(|v|p.model_configured==Some(true)&&litshop_plugins::agent_settings_projection::public_model_label(v))
            &&p.thinking.as_ref().is_none_or(|v|p.thinking_configured==Some(true)&&litshop_plugins::agent_settings_projection::public_thinking_label(v))
            &&p.connection.as_ref().is_none_or(|c|matches!(c.kind.as_str(),"managed"|"custom")
                &&matches!(c.working_directory.as_str(),"temporary"|"configured")&&(1..=3600).contains(&c.timeout_seconds)&&c.environment_ref_count<=32)
            &&p.prompt.as_ref().is_none_or(|v|matches!(v.template.as_str(),"none"|"deep_read"|"review"|"evidence"|"methods"|"gaps"|"verify"|"synthesis"|"reproduce"))
            &&p.network.as_ref().is_none_or(|n|matches!(n.mode.as_str(),"direct"|"system"|"explicit")
                &&matches!(n.source.as_str(),"profile"|"agent_default"|"application_default"|"default"))
            &&matches!(AgentSettingsTransport::try_from(p.transport),Ok(AgentSettingsTransport::Native|AgentSettingsTransport::Xml|AgentSettingsTransport::Both))
            &&p.tool_count<=64
            &&[p.edit,p.delete,p.execute,p.external].iter().all(|m|matches!(AgentSettingsApprovalMode::try_from(*m),Ok(AgentSettingsApprovalMode::Manual|AgentSettingsApprovalMode::ScopedAuto|AgentSettingsApprovalMode::Reviewer))))
}
pub struct Client {
    child: Option<Child>,
    writer: Option<mpsc::SyncSender<Frame>>,
    reader: mpsc::Receiver<Result<Frame>>,
    write_worker: Option<JoinHandle<()>>,
    read_worker: Option<JoinHandle<()>>,
    abort: AbortHandle,
    timeout: Duration,
    next_id: u64,
    last_reverse_id:u64,
    host: Box<dyn HostBridge>,
    caps: Option<Capabilities>,
    native_research_startup:bool,
    native_research_config:Option<PathBuf>,
    research_shutdown_pending:Arc<AtomicBool>,
}
impl Client {
    pub fn connect(options: SpawnOptions) -> Result<Self> {
        Self::connect_with_host(options, Box::new(NoHost))
    }
    pub fn connect_with_host(options: SpawnOptions, host: Box<dyn HostBridge>) -> Result<Self> {
        Self::connect_with_host_and_progress_archive(options,host,None)
    }
    /// The archive base is a host-startup path only, never a protobuf
    /// parameter. Existing connect APIs deliberately opt out by default.
    pub fn connect_with_progress_archive(options:SpawnOptions,archive_base:PathBuf)->Result<Self>{
        Self::connect_with_host_and_progress_archive(options,Box::new(NoHost),Some(archive_base))
    }
    pub fn connect_with_host_and_progress_archive(options: SpawnOptions, host: Box<dyn HostBridge>,archive_base:Option<PathBuf>) -> Result<Self> {
        Self::connect_reviewed(options,host,archive_base,None,None,None,None)
    }
    /// Native local host call only, after explicit owner selection of the
    /// configuration directory and optional exact role review capability.
    /// Ordinary/default clients always pass None and cannot advertise owner
    /// settings. No provider launch or program permissions are implied.
    pub fn connect_with_agent_settings(options:SpawnOptions,host:Box<dyn HostBridge>,settings_root:PathBuf,allow_role_writes:bool)->Result<Self>{
        Self::connect_reviewed(options,host,None,Some((settings_root,allow_role_writes)),None,None,None)
    }
    /// Explicit local owner directory for .research import/export, independent
    /// from the read-only task history archive.
    pub fn connect_with_research_archive(options:SpawnOptions,base:PathBuf,history_root:PathBuf)->Result<Self>{
        Self::connect_reviewed(options,Box::new(NoHost),None,None,Some((base,history_root)),None,None)
    }
    /// Explicit reviewed native owner application only; never use this from
    /// a browser preview adapter. The daemon does not inherit credentials or
    /// arbitrary environment references from the caller. Native provider auth
    /// is a separately reviewed advertised method, not a credential input.
    pub fn connect_with_native_independent_agent(options:SpawnOptions,host:Box<dyn HostBridge>,
        config_root:PathBuf,workspace_base:Option<PathBuf>)->Result<Self>{
        Self::connect_reviewed(options,host,None,None,None,Some((config_root,workspace_base)),None)
    }
    /// Native owner explicitly selects the one project and device config
    /// roots. No ordinary browser/read-only client can request this startup.
    pub fn connect_with_native_research_owner(options:SpawnOptions,host:Box<dyn HostBridge>,project_root:PathBuf,config_root:PathBuf,project_id:String,project_generation:u64)->Result<Self>{
        Self::connect_reviewed(options,host,None,None,None,None,Some((project_root,config_root,project_id,project_generation)))
    }
    fn connect_reviewed(options:SpawnOptions,host:Box<dyn HostBridge>,archive_base:Option<PathBuf>,settings:Option<(PathBuf,bool)>,research_archive:Option<(PathBuf,PathBuf)>,
        native:Option<(PathBuf,Option<PathBuf>)>,native_research:Option<(PathBuf,PathBuf,String,u64)>)->Result<Self>{
        ensure!(research_archive.as_ref().is_none_or(|(p,h)|p.is_absolute()&&h.is_absolute()&&options.research_base.is_some()&&!options.metadata_writes&&settings.is_none()),"Explicit local research archive owner roots required");
        ensure!(archive_base.as_ref().is_none_or(|p|p.is_absolute()&&options.research_base.is_some()),"Explicit reviewed research and archive bases required");
        let declared=host.capabilities();
        ensure!(native_research.as_ref().is_none_or(|(project,config,id,generation)|crate::native_independent_agent::uuid(id)&&*generation>0&&project.is_absolute()&&config.is_absolute()&&config.file_name().is_some_and(|x|x=="litshop")&&declared.native_research_review&&!options.metadata_writes&&options.research_base.is_none()&&settings.is_none()&&native.is_none()&&research_archive.is_none()&&archive_base.is_none()),"Explicit reviewed native Research owner startup required");
        ensure!(native.as_ref().is_none_or(|(root,base)|root.is_absolute()&&root.file_name().is_some_and(|s|s=="litshop")
            &&base.as_ref().is_none_or(|b|b.is_absolute())&&declared.independent_chat_owner&&declared.native_independent_agent_review
            &&!options.metadata_writes&&options.research_base.is_none()&&settings.is_none()&&research_archive.is_none()&&archive_base.is_none()),
            "Explicit reviewed native independent Agent host and separate roots required");
        ensure!(settings.as_ref().is_none_or(|(p,write)|p.is_absolute()&&declared.agent_settings_owner&&(!*write||declared.agent_role_review)),"Explicit reviewed native settings host required");
        ensure!(
            options.executable.is_absolute()
                && options.library.is_absolute()
                && options
                    .research_base
                    .as_ref()
                    .is_none_or(|p| p.is_absolute()),
            "Explicit absolute executable and root paths required"
        );
        ensure!(
            !options.timeout.is_zero() && options.timeout <= Duration::from_secs(120),
            "Invalid RPC deadline"
        );
        let program = options
            .executable
            .canonicalize()
            .context("Reviewed application daemon unavailable")?;
        ensure!(
            program.is_file(),
            "Application daemon must be a regular file"
        );
        let mut command = Command::new(&program);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            ensure!(
                program
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("exe")),
                "Application daemon must be a native executable"
            );
            command.creation_flags(0x08000000);
        }
        command.arg("--library").arg(&options.library);
        if let Some(base) = &options.research_base {
            command.arg("--research-base").arg(base);
        }
        if let Some(base)=archive_base.as_ref(){
            command.arg("--research-progress-archive-base").arg(base);
        }
        if let Some((base,history))=research_archive.as_ref(){command.arg("--research-archive-base").arg(base).arg("--research-history-root").arg(history);}
        if let Some((root,allow_role_writes))=&settings{
            command.arg("--agent-settings-root").arg(root);
            if *allow_role_writes{command.args(["--agent-role-writes","allow"]);}
        }
        if let Some((root,base))=&native{
            let reviewed=crate::roots::RootBinding::open(root)?;
            ensure!(reviewed.path()==root,"Canonical native Agent configuration directory required");
            command.arg("--native-independent-agent-root").arg(root);
            if let Some(base)=base{command.arg("--independent-chat-workspace-base").arg(base);}
        }
        if let Some((project,config,id,generation))=&native_research{
            let p=crate::roots::RootBinding::open(project)?;let c=crate::roots::RootBinding::open(config)?;
            ensure!(p.path()==project&&c.path()==config,"Canonical native Research owner roots required");
            command.arg("--native-research-root").arg(project).arg("--native-research-config-root").arg(config).arg("--native-research-project-id").arg(id).arg("--native-research-project-generation").arg(generation.to_string());
        }
        if options.metadata_writes {
            command.args(["--metadata-writes", "allow"]);
        }
        command
            .current_dir(
                program
                    .parent()
                    .context("Daemon installation directory unavailable")?,
            )
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for key in ["SystemRoot", "WINDIR", "TEMP", "TMP", "LANG", "LC_ALL"] {
            if let Some(v) = std::env::var_os(key) {
                command.env(key, v);
            }
        }
        if let Some((root,_))=&native{
            let parent=root.parent().context("Missing native Agent configuration parent")?;
            #[cfg(windows)] command.env("LOCALAPPDATA",parent);
            #[cfg(not(windows))] command.env("XDG_CONFIG_HOME",parent);
            // Standard executable lookup is needed by some reviewed ACP peers;
            // never forward arbitrary profile refs, tokens, HOME or proxy env.
            for key in ["PATH","COMSPEC","TMPDIR"]{
                if let Some(value)=std::env::var_os(key){command.env(key,value);}
            }
        }
        if let Some((_,config,_,_))=&native_research{
            let parent=config.parent().context("Missing native Research config parent")?;
            #[cfg(windows)] command.env("LOCALAPPDATA",parent);
            #[cfg(not(windows))] command.env("XDG_CONFIG_HOME",parent);
            for key in ["PATH","COMSPEC","TMPDIR"]{if let Some(value)=std::env::var_os(key){command.env(key,value);}}
        }
        let mut child = command
            .spawn()
            .context("Could not start reviewed application daemon")?;
        let mut input = child.stdin.take().context("RPC input unavailable")?;
        let output = child.stdout.take().context("RPC output unavailable")?;
        let (writer, rx) = mpsc::sync_channel::<Frame>(1);
        let (tx, reader) = mpsc::sync_channel(4);
        let write_worker = thread::spawn(move || {
            while let Ok(frame) = rx.recv() {
                if write_frame(&mut input, &frame).is_err() {
                    break;
                }
            }
        });
        let read_worker = thread::spawn(move || {
            let mut stdout = BufReader::new(output);
            loop {
                match read_frame(&mut stdout) {
                    Ok(Some(frame)) => {
                        if tx.send(Ok(frame)).is_err() {
                            break;
                        }
                    }
                    Ok(None) => {
                        let _ = tx.send(Err(anyhow::anyhow!("Application daemon disconnected")));
                        break;
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e));
                        break;
                    }
                }
            }
        });
        let mut client = Self {
            child: Some(child),
            writer: Some(writer),
            reader,
            write_worker: Some(write_worker),
            read_worker: Some(read_worker),
            abort: AbortHandle(Arc::new(AtomicBool::new(false))),
            timeout: options.timeout,
            next_id: 1,
            last_reverse_id:0,
            host,
            caps: None,
            // Set before initialize: the daemon may have obtained a writer
            // even if its capability reply is lost or rejected.
            native_research_startup:native_research.is_some(),
            native_research_config:native_research.as_ref().map(|(_,config,_,_)|config.clone()),
            research_shutdown_pending:Arc::new(AtomicBool::new(false)),
        };
        // Native owner settings explicitly selected by the local startup
        // method only. Other active Host methods remain unavailable.
        let advertised = HostCapabilities {
            preview_capability: declared.preview_capability,
            agent_settings_owner:settings.is_some()&&declared.agent_settings_owner,
            agent_role_review:settings.as_ref().is_some_and(|(_,allow)|*allow)&&declared.agent_role_review,
            independent_chat_owner:native.is_some()&&declared.independent_chat_owner,
            native_independent_agent_review:native.is_some()&&declared.native_independent_agent_review,
            native_independent_agent_auth:native.is_some()&&declared.native_independent_agent_auth,
            native_research_review:native_research.is_some()&&declared.native_research_review,
            native_graph_review:native_research.is_some()&&declared.native_research_review&&declared.native_graph_review,
            native_resident_review:native_research.is_some()&&declared.native_research_review&&declared.native_resident_review,
            native_task_replacement_review:native_research.is_some()&&declared.native_research_review&&declared.native_task_replacement_review,
            native_owner_rules_read:declared.native_owner_rules_read&&((settings.is_some()&&declared.agent_settings_owner)||(native_research.is_some()&&declared.native_research_review)),
            native_resident_original_editor:native_research.is_some()&&declared.native_research_review&&declared.native_resident_review&&declared.native_resident_original_editor,
            ..Default::default()
        };
        let caps = match client.request(Method::Initialize(Initialize {
            protocol_version: PROTOCOL_VERSION,
            client_name: options.client_name,
            host: Some(advertised),
        }))? {
            Reply::Capabilities(c) => c,
            _ => bail!("Expected application capabilities"),
        };
        ensure!(caps.native_graph_control==(native_research.is_some()&&declared.native_research_review&&declared.native_graph_review),"Unexpected native GraphControl scope");
        ensure!(caps.native_resident_verification==(native_research.is_some()&&declared.native_research_review&&declared.native_resident_review),"Unexpected native resident verification scope");
        ensure!(caps.native_task_replacement==(native_research.is_some()&&declared.native_research_review&&declared.native_task_replacement_review),"Unexpected native task replacement scope");
        ensure!(caps.native_owner_rules_read==(declared.native_owner_rules_read&&((settings.is_some()&&declared.agent_settings_owner)||(native_research.is_some()&&declared.native_research_review))),"Unexpected native owner Rules scope");
        // This existing client uses direct serial stdio only; do not claim
        // cancellation or authoring until its own exact native pump exists.
        ensure!(!caps.native_owner_rules_write&&!caps.native_review_cancellation,"Unexpected native Rules authoring capability");
        ensure!(caps.native_resident_original_selection==(native_research.is_some()&&declared.native_research_review&&declared.native_resident_review&&declared.native_resident_original_editor),"Unexpected native original source scope");
        ensure!(caps.native_research_owner==native_research.is_some()&&(if caps.native_research_owner{crate::native_independent_agent::uuid(&caps.native_research_session)}else{caps.native_research_session.is_empty()}),"Unexpected native Research owner scope");
        ensure!(!caps.independent_agent_runtime&&caps.independent_agent_session.is_empty()
            &&caps.independent_chat_read==native.is_some()
            &&caps.independent_chat_create==native.as_ref().is_some_and(|(_,base)|base.is_some())
            &&(if caps.independent_chat_read{crate::native_independent_agent::uuid(&caps.independent_chat_session)}else{caps.independent_chat_session.is_empty()})
            &&caps.native_independent_agent_owner==native.is_some()
            &&caps.native_independent_agent_auth==(native.is_some()&&declared.native_independent_agent_auth)
            &&(if caps.native_independent_agent_owner{crate::native_independent_agent::uuid(&caps.native_independent_agent_session)}else{caps.native_independent_agent_session.is_empty()}),
            "Unexpected standalone owner scope");
        ensure!(
            caps.protocol_version == PROTOCOL_VERSION
                && caps.library_read
                && caps.mutation == options.metadata_writes
                && caps.committed_event_poll == options.metadata_writes
                && (if options.metadata_writes {
                    uuid::Uuid::parse_str(&caps.owner_session).is_ok()
                } else {
                    caps.owner_session.is_empty()
                })
                && !caps.inbound_mcp_owner && caps.inbound_mcp_session.is_empty()
                && !caps.synthetic_agent_runtime && caps.synthetic_agent_session.is_empty()
                && caps.research_archive_owner==research_archive.is_some()
                && (if caps.research_archive_owner {uuid::Uuid::parse_str(&caps.research_archive_session).is_ok()}else{caps.research_archive_session.is_empty()})
                && !caps.event_subscription
                && caps.agent_settings_owner==settings.is_some()
                && caps.agent_role_review==settings.as_ref().is_some_and(|(_,allow)|*allow)
                && (if caps.agent_settings_owner {
                    uuid::Uuid::parse_str(&caps.agent_settings_session).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==caps.agent_settings_session)
                }else{caps.agent_settings_session.is_empty()})
                && (!caps.research_progress_events||caps.research_progress)
                && (!caps.research_coordinator_progress||caps.research_progress)
                && (!caps.research_progress_coordinator_events||(caps.research_progress_events&&caps.research_coordinator_progress))
                && (!caps.research_coordinator_history||(caps.research_coordinator_progress&&archive_base.is_some()))
                && (!caps.research_task_history||(caps.research_progress&&archive_base.is_some()))
                && (!caps.research_handoff_history||caps.research_progress)
                && (!caps.research_board_signals||caps.research_progress&&caps.research_handoff_history)
                && (!caps.research_evidence||caps.research_progress)
                && (if caps.research_progress {
                    caps.research_read&&options.research_base.is_some()
                        && uuid::Uuid::parse_str(&caps.research_progress_session).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==caps.research_progress_session)
                        && (1..=crate::progress::MAX_VIEWS).contains(&caps.research_progress_max_views)
                        && (1..=crate::progress::MAX_PROGRESS_PAGE).contains(&caps.research_progress_max_page)
                        && (1..=crate::progress::IDLE_MS).contains(&caps.research_progress_idle_ms)
                }else{
                    caps.research_progress_session.is_empty()&&caps.research_progress_max_views==0
                        &&caps.research_progress_max_page==0&&caps.research_progress_idle_ms==0
                })
                && caps.max_frame_bytes == MAX_FRAME_BYTES as u32
                && caps.max_page == MAX_PAGE
                && caps.desktop_cell_max_batch<=MAX_DESKTOP_CELL_BATCH,
            "Unsupported application daemon capabilities"
        );
        client.caps = Some(caps);
        Ok(client)
    }
    pub fn capabilities(&self) -> &Capabilities {
        self.caps.as_ref().expect("initialized client")
    }
    pub fn abort_handle(&self) -> AbortHandle {
        self.abort.clone()
    }
    pub fn list(&mut self, p: ListItems) -> Result<ItemPage> {
        match self.request(Method::ListLibrary(p))? {
            Reply::ItemPage(v) => Ok(v),
            _ => self.unexpected(),
        }
    }
    pub fn list_sealed_research_results(&mut self,p:ListSealedResearchResults)->Result<SealedResearchResultsPage>{
        ensure!(self.capabilities().sealed_research_result_list,"Sealed result list capability unavailable");
        match self.request(Method::ListSealedResearchResults(p.clone()))?{
            Reply::SealedResearchResultsPage(page) if crate::result_wire::valid_list(&p,&page)=>Ok(page),
            _=>self.unexpected(),
        }
    }
    pub fn search(&mut self, p: SearchItems) -> Result<ItemPage> {
        match self.request(Method::SearchLibrary(p))? {
            Reply::ItemPage(v) => Ok(v),
            _ => self.unexpected(),
        }
    }
    pub fn read_desktop_cells(&mut self,expected:&[(String,u64)])->Result<Vec<DesktopCellRow>>{
        let limit=self.capabilities().desktop_cell_max_batch;
        ensure!(limit>0&&limit<=MAX_DESKTOP_CELL_BATCH&&expected.len()<=limit as usize,"Desktop cell read unavailable or oversized");
        let items=expected.iter().map(|(id,revision)|DesktopCellIdentity{id:id.clone(),revision:*revision}).collect();
        match self.request(Method::ReadDesktopCells(ReadDesktopCells{items}))?{
            Reply::DesktopCells(page) if crate::native_read::valid_cell_batch(expected,&page.rows)=>Ok(page.rows),
            _=>self.unexpected(),
        }
    }
    pub fn get(&mut self, p: GetItem) -> Result<ItemDetail> {
        let expected=p.id.clone();
        match self.request(Method::GetItem(p))? {
            Reply::ItemDetail(v) if v.summary.as_ref().is_some_and(|s|s.id==expected)&&crate::result_wire::valid_detail(&v)
                &&v.verification.as_ref().is_none_or(|r|v.summary.as_ref().is_some_and(|s|crate::evidence_wire::valid_verification(r,s.revision,true))) => Ok(v),
            _ => self.unexpected(),
        }
    }
    pub fn start_research_archive(&mut self,mut request:StartResearchArchive)->Result<ResearchArchiveStatus>{
        ensure!(self.capabilities().research_archive_owner,"Research archive owner mode unavailable");
        request.owner_session=self.capabilities().research_archive_session.clone();
        match self.request(Method::StartResearchArchive(request))?{
            Reply::ResearchArchiveStatus(s)=>Ok(s),_=>bail!("Expected research archive status")
        }
    }
    pub fn poll_research_archive(&mut self,job_id:String,cancel:bool)->Result<ResearchArchiveStatus>{
        ensure!(self.capabilities().research_archive_owner,"Research archive owner mode unavailable");
        let req=ResearchArchiveJob{job_id,owner_session:self.capabilities().research_archive_session.clone()};
        let method=if cancel{Method::CancelResearchArchive(req)}else{Method::ReadResearchArchive(req)};
        match self.request(method)?{Reply::ResearchArchiveStatus(s)=>Ok(s),_=>bail!("Expected research archive status")}
    }
    pub fn research_list(&mut self, p: ListResearch) -> Result<ResearchPage> {
        match self.request(Method::ListResearch(p))? {
            Reply::ResearchPage(v) => Ok(v),
            _ => self.unexpected(),
        }
    }
    fn progress_session(&self)->Result<String>{
        let c=self.capabilities();
        ensure!(c.research_progress,"Research progress unavailable on this application daemon");
        Ok(c.research_progress_session.clone())
    }
    pub fn open_research_progress(&mut self,project_id:String,expected_project_generation:u64)->Result<ResearchProgressHeader>{
        let session=self.progress_session()?;
        match self.request(Method::OpenResearchProgress(OpenResearchProgress{progress_session:session,
            project_id:project_id.clone(),expected_project_generation}))?{
            Reply::ResearchProgressOpened(v) if v.scope.as_ref().is_some_and(|s|
                s.project_id==project_id&&s.project_generation==expected_project_generation&&
                uuid::Uuid::parse_str(&s.view_id).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==s.view_id))=>Ok(v),
            _=>self.unexpected(),
        }
    }
    pub fn read_research_progress_page(&mut self,scope:ResearchProgressScope,selection:ResearchProgressSelection,
        cursor:Option<ResearchProgressCursor>,limit:u32)->Result<ResearchProgressPage>{
        let session=self.progress_session()?;
        ensure!((1..=self.capabilities().research_progress_max_page).contains(&limit),"Invalid research progress page limit");
        let offset=cursor.as_ref().map(|c|c.next_offset).unwrap_or(0);
        ensure!(cursor.as_ref().is_none_or(|c|c.view_id==scope.view_id&&c.selection.as_ref()==Some(&selection)),"Progress cursor belongs to another view or selection");
        let reply=self.request(Method::ReadResearchProgressPage(ReadResearchProgressPage{progress_session:session,
            scope:Some(scope.clone()),selection:Some(selection.clone()),cursor,limit}))?;
        let Reply::ResearchProgressPage(v)=reply else{return self.unexpected()};
        use research_progress_page::Rows;use research_progress_selection::Kind;
        // Explicit known role numbers only. Custom is legacy wire6, never
        // a new selectable/delegatable role; an unknown number must not
        // be silently presented as a generic Researcher.
        let known_role=|value:i32|ResearchRole::try_from(value).is_ok_and(|r|r!=ResearchRole::Unspecified);
        let agent_role=|a:&ResearchAgentReceipt|a.role.as_ref().is_none_or(|r|known_role(r.role));
        let n=match (selection.kind.as_ref(),v.rows.as_ref()){
            (Some(Kind::Tasks(_)),Some(Rows::Tasks(r))) if r.rows.iter().all(|t|t.assigned_role.as_ref().is_none_or(|a|known_role(a.role))&&t.actual_attempt_agent.as_ref().is_none_or(agent_role)&&t.permanent_title.as_deref().is_none_or(|title|crate::progress::valid_permanent_task_title(title)&&t.revision>0&&scope.schedule_revision.is_some_and(|head|t.revision<=head)&&uuid::Uuid::parse_str(&t.id).is_ok_and(|id|id.get_version_num()==4&&id.to_string()==t.id)))=>r.rows.len(),
            (Some(Kind::Todos(_)),Some(Rows::Todos(r)))=>r.rows.len(),
            (Some(Kind::Attempts(_)),Some(Rows::Attempts(r))) if r.rows.iter().all(|t|t.actual_agent.as_ref().is_none_or(agent_role))=>r.rows.len(),
            _=>return self.unexpected(),
        };
        let end=offset.checked_add(n as u32);
        if v.scope.as_ref()!=Some(&scope)||n>limit as usize||end.is_none_or(|e|e>v.total)
            ||match &v.next{
                Some(c)=>n==0||c.view_id!=scope.view_id||c.selection.as_ref()!=Some(&selection)||Some(c.next_offset)!=end||c.next_offset>=v.total,
                None=>end!=Some(v.total),
            }{
            return self.unexpected()
        }
        Ok(v)
    }
    /// Read a bounded actual event suffix, never the raw journal body.
    /// Callers advance the high-water mark only on a complete final page.
    pub fn read_research_progress_events(&mut self,scope:ResearchProgressScope,after_sequence:u64,limit:u32)->Result<ResearchProgressEventsPage>{
        let include=self.capabilities().research_progress_coordinator_events;
        self.read_research_progress_events_selected(scope,after_sequence,limit,include)
    }
    pub fn read_research_progress_events_selected(&mut self,scope:ResearchProgressScope,after_sequence:u64,limit:u32,include_coordinator_events:bool)->Result<ResearchProgressEventsPage>{
        ensure!(!include_coordinator_events||self.capabilities().research_progress_coordinator_events,"Expanded Coordinator events unavailable");
        ensure!(self.capabilities().research_progress_events&&(1..=self.capabilities().research_progress_max_page).contains(&limit)
            &&after_sequence<=scope.schedule_revision.unwrap_or(0),"Research progress events unavailable or invalid request");
        let session=self.progress_session()?;
        let reply=self.request(Method::ReadResearchProgressEvents(ReadResearchProgressEvents{progress_session:session,scope:Some(scope.clone()),after_sequence,limit,include_coordinator_events}))?;
        let Reply::ResearchProgressEventsPage(v)=reply else{return self.unexpected()};
        let high=scope.schedule_revision.unwrap_or(0);
        let valid_id=|id:&str|uuid::Uuid::parse_str(id).is_ok_and(|u|!u.is_nil()&&u.to_string()==id);
        let mut previous=after_sequence.max(v.discarded_through);
        let rows_valid=v.events.iter().all(|row|{
            use ResearchProgressEventKind as K;
            let Ok(kind)=K::try_from(row.kind) else{return false};
            let main=matches!(kind,K::CoordinatorReserved|K::CoordinatorActivated|K::CoordinatorTitle|K::CoordinatorSummary|K::CoordinatorTodoAdded|K::CoordinatorTodoStatus|K::CoordinatorDelegated|K::CoordinatorClosed|K::CoordinatorRecovered);
            let main_valid=if main{
                let todo=matches!(kind,K::CoordinatorTodoAdded|K::CoordinatorTodoStatus);
                include_coordinator_events&&row.task_id.is_empty()&&row.attempt_id.is_none()&&row.parent_task_id.is_none()&&row.parent_attempt_id.is_none()&&row.task_status.is_none()
                    &&row.coordinator_conversation_id.as_deref().is_some_and(valid_id)
                    &&(row.child_task_id.is_some()==(kind==K::CoordinatorDelegated))
                    &&row.child_task_id.as_deref().is_none_or(|id|valid_id(id)&&row.coordinator_conversation_id.as_deref()!=Some(id))
                    &&row.todo_id.is_some()==todo&&row.todo_status.is_some()==todo
                    &&row.coordinator_owner.is_some()==(kind==K::CoordinatorTodoStatus)
                    &&(kind!=K::CoordinatorTodoAdded||row.todo_status==Some(ResearchTodoStatus::Pending as i32))
            }else{valid_id(&row.task_id)&&row.coordinator_conversation_id.is_none()&&row.child_task_id.is_none()&&row.coordinator_owner.is_none()};
            let valid=row.sequence>previous&&row.sequence<=high&&row.time_ms>0&&main_valid
                &&[row.attempt_id.as_deref(),row.parent_task_id.as_deref(),row.parent_attempt_id.as_deref(),row.todo_id.as_deref()].into_iter().flatten().all(valid_id)
                &&ResearchProgressEventKind::try_from(row.kind).is_ok_and(|k|k!=ResearchProgressEventKind::Unspecified)
                &&row.task_status.is_none_or(|status|ResearchTaskStatus::try_from(status).is_ok_and(|s|s!=ResearchTaskStatus::Unspecified))
                &&row.todo_status.is_none_or(|status|ResearchTodoStatus::try_from(status).is_ok_and(|s|s!=ResearchTodoStatus::Unspecified));
            previous=row.sequence;valid
        });
        if v.scope.as_ref()!=Some(&scope)||v.after_sequence!=after_sequence||v.high_water_sequence!=high||v.include_coordinator_events!=include_coordinator_events
            ||v.discarded_through>high||v.history_gap!=(after_sequence<v.discarded_through)||v.events.len()>limit as usize||!rows_valid
            ||v.next_after_sequence.is_some_and(|n|n!=previous||v.events.len()!=limit as usize||n>=high){
            return self.unexpected();
        }
        Ok(v)
    }
    pub fn read_coordinator_progress(&mut self,scope:ResearchProgressScope,selection:CoordinatorPageKind,offset:u32,limit:u32)->Result<CoordinatorProgressPage>{
        ensure!(self.capabilities().research_coordinator_progress&&selection!=CoordinatorPageKind::Unspecified
            &&(1..=self.capabilities().research_progress_max_page).contains(&limit),"Coordinator read unavailable or invalid");
        let session=self.progress_session()?;
        let reply=self.request(Method::ReadCoordinatorProgress(ReadCoordinatorProgress{progress_session:session,scope:Some(scope.clone()),
            selection:selection as i32,offset,limit}))?;
        let Reply::CoordinatorProgressPage(v)=reply else{return self.unexpected()};
        let high=scope.schedule_revision.unwrap_or(0);
        let id=|s:&str|uuid::Uuid::parse_str(s).is_ok_and(|u|!u.is_nil()&&u.to_string()==s);
        let role=|r:&ResearchRoleReceipt,coordinator:bool|r.project_id==scope.project_id&&r.project_generation>0&&r.project_generation<=scope.project_generation
            &&id(&r.binding_id)&&r.binding_revision>0&&!r.name.trim().is_empty()&&r.name.len()<=128
            &&if coordinator{r.role==ResearchRole::Coordinator as i32}else{[ResearchRole::Executor,ResearchRole::Verifier,ResearchRole::Reviewer,ResearchRole::Writer,ResearchRole::Researcher].iter().any(|k|*k as i32==r.role)};
        let profile=|s:&str|!s.is_empty()&&s.len()<=64&&s.bytes().all(|c|c.is_ascii_alphanumeric()||c==b'-'||c==b'_');
        let text=|t:&CoordinatorRecordedText,max:usize,revision:u64|!t.value.is_empty()&&t.value.trim()==t.value&&t.value.chars().count()<=max
            &&!t.value.chars().any(char::is_control)&&t.sequence>0&&t.sequence<=revision&&t.committed_ms>0
            &&profile(&t.source_profile_id)&&t.source_profile_revision>0
            &&t.source_role.as_ref().is_some_and(|r|role(r,true)&&r.project_generation==t.source_project_generation);
        let row_count=v.checklist.len()+v.delegations.len();
        let main_valid=match &v.main{
            None=>v.total==0&&row_count==0,
            Some(m)=>id(&m.conversation_id)&&m.revision>0&&m.revision<=high&&m.updated_ms>0
                &&profile(&m.profile_id)&&m.profile_revision>0&&m.role.as_ref().is_some_and(|r|role(r,true))
                &&CoordinatorRecordedPhase::try_from(m.recorded_phase).is_ok_and(|p|p!=CoordinatorRecordedPhase::Unspecified)
                &&m.title.as_ref().is_none_or(|t|text(t,16,m.revision))&&m.summary.as_ref().is_none_or(|t|text(t,128,m.revision))
                &&m.own_checklist_progress.as_ref().is_some_and(|c|c.done<=c.total&&c.total<=256)
                &&v.checklist.iter().all(|i|id(&i.id)&&!i.title.trim().is_empty()&&i.title.chars().count()<=128&&i.revision>0&&i.revision<=m.revision
                    &&i.created_ms>0&&i.updated_ms>=i.created_ms&&ResearchTodoStatus::try_from(i.status).is_ok_and(|s|s!=ResearchTodoStatus::Unspecified))
                &&v.delegations.iter().all(|d|id(&d.child_task_id)&&d.child_task_id!=m.conversation_id&&d.source_conversation_id==m.conversation_id
                    &&d.sequence>0&&d.sequence<=m.revision&&d.created_ms>0&&d.source_role.as_ref().is_some_and(|r|role(r,true))
                    &&d.target_role.as_ref().is_some_and(|r|role(r,false)&&d.source_role.as_ref().is_some_and(|s|s.project_generation==r.project_generation))),
        };
        let end=offset.checked_add(row_count as u32);
        if v.scope.as_ref()!=Some(&scope)||v.selection!=selection as i32||v.offset!=offset||offset>v.total
            ||(offset==v.total&&v.total!=0)||row_count>limit as usize||!main_valid
            ||(selection==CoordinatorPageKind::Checklist&&(!v.delegations.is_empty()||v.total>256))
            ||(selection==CoordinatorPageKind::Delegations&&(!v.checklist.is_empty()||v.total>4096))
            ||end.is_none_or(|n|n>v.total||v.next_offset!=(n<v.total).then_some(n)||(n<v.total&&row_count!=limit as usize)){
            return self.unexpected()
        }
        Ok(v)
    }
    pub fn read_coordinator_history(&mut self,scope:ResearchProgressScope,conversation_id:String,expected_main_revision:u64,
        cursor:Option<CoordinatorHistoryCursor>,limit:u32)->Result<CoordinatorHistoryPage>{
        ensure!(self.capabilities().research_coordinator_history&&(1..=8).contains(&limit)&&expected_main_revision>0,"Coordinator history unavailable or invalid");
        let session=self.progress_session()?;
        let reply=self.request(Method::ReadCoordinatorHistory(ReadCoordinatorHistory{progress_session:session,scope:Some(scope.clone()),
            conversation_id:conversation_id.clone(),expected_main_revision,cursor:cursor.clone(),limit}))?;
        let Reply::CoordinatorHistoryPage(v)=reply else{return self.unexpected()};
        let valid_id=|s:&str|uuid::Uuid::parse_str(s).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==s);
        let origin_human=CoordinatorHistoryOrigin::Human as i32;
        let origin_assistant=CoordinatorHistoryOrigin::Assistant as i32;
        let mut position=cursor.unwrap_or(CoordinatorHistoryCursor{turn_index:0,origin:origin_human,byte_offset:0});
        let availability=ResearchArchiveAvailability::try_from(v.availability);
        if v.scope.as_ref()!=Some(&scope)||v.conversation_id!=conversation_id||v.main_revision!=expected_main_revision
            ||!valid_id(&conversation_id)||v.total_turns>1024||v.chunks.len()>limit as usize
            ||availability.is_err()||availability.as_ref().is_ok_and(|a|*a==ResearchArchiveAvailability::Unspecified){
            return self.unexpected()
        }
        if !matches!(availability,Ok(ResearchArchiveAvailability::Available)){
            if v.total_turns!=0||!v.chunks.is_empty()||v.next.is_some(){return self.unexpected();}
            return Ok(v)
        }
        let mut previous:Option<&CoordinatorHistoryChunk>=None;
        for row in &v.chunks{
            let human=row.origin==origin_human;
            if row.turn_index!=position.turn_index||row.origin!=position.origin||row.byte_offset!=position.byte_offset||
                row.turn_index>=v.total_turns||!valid_id(&row.session_epoch)||row.turn==0||row.project_generation==0||row.project_generation>scope.project_generation||
                row.started_ms==0||row.profile_name.trim().is_empty()||row.profile_name.len()>256||row.text.len()>8192||
                (!row.message_complete&&row.text.is_empty())||row.outcome.is_some()!=row.ended_ms.is_some()||
                row.outcome.is_some_and(|n|ResearchTurnOutcome::try_from(n).is_err()||n==ResearchTurnOutcome::Unspecified as i32)||
                (!human&&row.origin!=origin_assistant)||(!human&&row.outcome.is_none())||
                (human&&(row.source_truncated||row.telemetry.is_some()))||
                row.telemetry.as_ref().is_some_and(|t|row.byte_offset!=0||!valid_id(&t.receipt_id)||t.statistics.is_none())||
                previous.is_some_and(|p|p.turn_index==row.turn_index&&(p.session_epoch!=row.session_epoch||p.turn!=row.turn||p.project_generation!=row.project_generation)){
                return self.unexpected()
            }
            if !row.message_complete{
                let Some(end)=position.byte_offset.checked_add(row.text.len() as u32)else{return self.unexpected()};
                position.byte_offset=end;
            }else if human&&row.outcome.is_some(){
                position.origin=origin_assistant;position.byte_offset=0;
            }else{position.turn_index+=1;position.origin=origin_human;position.byte_offset=0;}
            previous=Some(row);
        }
        if position.turn_index>v.total_turns||v.next!=(position.turn_index<v.total_turns).then_some(position)
            ||v.next.is_some()&&v.chunks.len()!=limit as usize{return self.unexpected()}
        Ok(v)
    }
    /// Read the same canonical bounded handoff event from either side.
    /// Detail selection is explicit and exact, never a path or model grant.
    pub fn read_handoff_history(&mut self,scope:ResearchProgressScope,participant_id:String,after_sequence:u64,limit:u32,event_id:Option<String>)->Result<HandoffHistoryPage>{
        let id=|s:&str|uuid::Uuid::parse_str(s).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==s);
        ensure!(self.capabilities().research_handoff_history&&id(&participant_id)&&(1..=32).contains(&limit)
            &&event_id.as_ref().is_none_or(|v|id(v)&&after_sequence==0&&limit==1),"Handoff history unavailable or invalid");
        let session=self.progress_session()?;
        let reply=self.request(Method::ReadHandoffHistory(ReadHandoffHistory{progress_session:session,scope:Some(scope.clone()),participant_id:participant_id.clone(),after_sequence,limit,event_id:event_id.clone()}))?;
        let Reply::HandoffHistoryPage(v)=reply else{return self.unexpected()};
        if v.scope.as_ref()!=Some(&scope)||v.participant_id!=participant_id||v.rows.len()>limit as usize
            ||event_id.is_some()&&v.rows.len()!=1||v.next_after_sequence.is_some()&&v.rows.len()!=limit as usize{return self.unexpected()}
        let endpoint=|e:&ResearchHandoffEndpoint|{
            id(&e.participant_id)&&e.revision>0&&match ResearchHandoffEndpointKind::try_from(e.kind){
                Ok(ResearchHandoffEndpointKind::Task)=>e.session_epoch.is_none()&&e.attempt_id.as_ref().is_none_or(|s|id(s)),
                Ok(ResearchHandoffEndpointKind::Coordinator)=>e.attempt_id.is_none()&&e.session_epoch.as_ref().is_some_and(|s|id(s)),
                _=>false}
        };
        let mut prior=after_sequence;let mut seen=std::collections::BTreeSet::new();
        let guard=litshop_plugins::execution_result_guard::ResultGuard::default();
        for row in &v.rows{
            let (Some(source),Some(target))=(&row.source,&row.target)else{return self.unexpected()};
            let state=ResearchHandoffState::try_from(row.state);
            let claimed=matches!(state,Ok(ResearchHandoffState::ApiClaimed|ResearchHandoffState::ApiAdmitted|ResearchHandoffState::ApiUncertain));
            let admitted=matches!(state,Ok(ResearchHandoffState::ApiAdmitted));
            let direction=if source.participant_id==participant_id{ResearchHandoffDirection::Outgoing}else if target.participant_id==participant_id{ResearchHandoffDirection::Incoming}else{return self.unexpected()};
            if !id(&row.event_id)||!seen.insert(&row.event_id)||event_id.as_ref().is_some_and(|id|id!=&row.event_id)
                ||row.project_generation==0||row.project_generation>scope.project_generation||row.sequence<=prior||row.revision<row.sequence||scope.schedule_revision.is_none_or(|head|row.revision>head)
                ||!endpoint(source)||!endpoint(target)||source.participant_id==target.participant_id||row.direction!=direction as i32
                ||ResearchHandoffKind::try_from(row.kind).is_err()||row.kind==ResearchHandoffKind::Unspecified as i32
                ||state.is_err()||row.state==ResearchHandoffState::Unspecified as i32||row.summary.trim().is_empty()||row.summary.chars().count()>128||row.summary.chars().any(char::is_control)
                ||guard.check_bytes(row.summary.as_bytes()).is_err()||row.created_ms==0||row.updated_ms<row.created_ms||row.attempts>3
                ||row.reference_count>16||row.artifact_count>16||row.todo_count>32||claimed!=row.receive_attempt_id.is_some()||claimed!=row.receive_session_epoch.is_some()
                ||row.receive_attempt_id.as_ref().is_some_and(|v|!id(v))||row.receive_session_epoch.as_ref().is_some_and(|v|!id(v))
                ||admitted!=row.admitted_turn.is_some()||row.admitted_turn==Some(0)||event_id.is_some()!=row.detail.is_some(){return self.unexpected()}
            if let Some(owner)=&row.owner_replacement{
                if !owner.owner_reviewed||!matches!(ResearchTaskStatus::try_from(owner.archived_source_status),Ok(ResearchTaskStatus::Succeeded|ResearchTaskStatus::Failed|ResearchTaskStatus::Cancelled|ResearchTaskStatus::Interrupted))
                    ||row.kind!=ResearchHandoffKind::PhaseReport as i32||row.route.is_some()||source.kind!=ResearchHandoffEndpointKind::Task as i32
                    ||target.kind!=ResearchHandoffEndpointKind::Task as i32||source.attempt_id.is_none()||target.attempt_id.is_some()
                    ||source.revision>=row.sequence||target.revision!=row.sequence{return self.unexpected()}
            }
            if let Some(route)=&row.route{
                let port=|v:&str|!v.is_empty()&&v.len()<=64&&v.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'_'|b'-'));
                let kind=match ResearchSignalKind::try_from(route.schema_kind){
                    Ok(ResearchSignalKind::ExperimentPlan)=>ResearchHandoffKind::ExperimentPlan,
                    Ok(ResearchSignalKind::Result)=>ResearchHandoffKind::Result,Ok(ResearchSignalKind::Note)=>ResearchHandoffKind::Evidence,
                    Ok(ResearchSignalKind::Verification|ResearchSignalKind::VerificationFailed|ResearchSignalKind::VerificationSupported|ResearchSignalKind::VerificationInconclusive)=>ResearchHandoffKind::Verification,
                    _=>return self.unexpected(),
                };
                if kind as i32!=row.kind||!port(&route.output_port)||!port(&route.input_slot)||route.graph_revision==0||route.schema_version!=1||route.source_turn==0||!id(&route.source_session_epoch)
                    ||!matches!(ResearchSignalProtocol::try_from(route.origin_protocol),Ok(ResearchSignalProtocol::Native|ResearchSignalProtocol::Xml))
                    ||source.kind!=ResearchHandoffEndpointKind::Task as i32||source.attempt_id.is_none()||target.kind!=ResearchHandoffEndpointKind::Task as i32||target.attempt_id.is_some(){return self.unexpected()}
            }
            if let Some(detail)=&row.detail{
                if detail.references.len()!=row.reference_count as usize||detail.artifacts.len()!=row.artifact_count as usize||detail.remaining_todo_ids.len()!=row.todo_count as usize
                    ||detail.references.iter().any(|r|!id(&r.reference_id)||!id(&r.unit_id)||r.reference_generation==0||r.unit_revision==0
                        ||ResearchHandoffReferenceStatus::try_from(r.status).is_err()||r.status==0||r.doi.as_ref().is_some_and(|d|d.len()>512||guard.check_bytes(d.as_bytes()).is_err())
                        ||match r.locator.as_ref(){Some(research_handoff_reference::Locator::PdfPage(p))=>*p==0||*p>1_000_000,Some(research_handoff_reference::Locator::SectionTitle(t))=>t.trim().is_empty()||t.chars().count()>128||guard.check_bytes(t.as_bytes()).is_err(),None=>false})
                    ||detail.artifacts.iter().any(|a|!(a.sha256.len()==64&&a.sha256.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')))||litshop_plugins::validate_workspace_relative_path(&a.relative_path).is_err())
                    ||detail.remaining_todo_ids.iter().any(|id_|!id(id_))
                    ||(row.kind==ResearchHandoffKind::Verification as i32)!=detail.verification.is_some()
                    ||detail.verification.as_ref().is_some_and(|f|ResearchHandoffVerificationCategory::try_from(f.category).is_err()||f.category==0
                        ||ResearchHandoffVerificationOutcome::try_from(f.outcome).is_err()||f.outcome==0||f.summary.trim().is_empty()||f.summary.chars().count()>128||guard.check_bytes(f.summary.as_bytes()).is_err()
                        ||f.reference_ids.len()>16||f.artifact_paths.len()>16||f.reference_ids.iter().any(|r|!detail.references.iter().any(|v|v.reference_id==*r))
                        ||f.artifact_paths.iter().any(|p|!detail.artifacts.iter().any(|v|v.relative_path==*p))){return self.unexpected()}
            }
            prior=row.sequence;
        }
        if v.next_after_sequence.is_some_and(|next|next!=prior||event_id.is_some()) {return self.unexpected()}
        Ok(v)
    }
    pub fn read_research_evidence(&mut self,scope:ResearchProgressScope,selection:ResearchEvidenceSelection,offset:u32,limit:u32)->Result<ResearchEvidencePage>{
        ensure!(self.capabilities().research_evidence&&selection!=ResearchEvidenceSelection::Unspecified&&(1..=16).contains(&limit),"Research evidence unavailable or invalid");
        let session=self.progress_session()?;let reply=self.request(Method::ReadResearchEvidence(ReadResearchEvidence{progress_session:session,scope:Some(scope.clone()),selection:selection as i32,offset,limit}))?;
        let Reply::ResearchEvidencePage(v)=reply else{return self.unexpected()};
        if !crate::evidence_wire::valid_page(&v,&scope,selection,offset,limit){return self.unexpected()}Ok(v)
    }
    pub fn read_board_signals(&mut self,scope:ResearchProgressScope,after_sequence:u64,limit:u32)->Result<BoardSignalsPage>{
        let high=scope.schedule_revision.context("Board signal journal unavailable")?;
        ensure!(self.capabilities().research_board_signals&&(1..=32).contains(&limit)&&after_sequence<=high,"Board signal read unavailable or invalid");
        let session=self.progress_session()?;
        let reply=self.request(Method::ReadBoardSignals(ReadBoardSignals{progress_session:session,scope:Some(scope.clone()),after_sequence,limit}))?;
        let Reply::BoardSignalsPage(v)=reply else{return self.unexpected()};
        if v.scope.as_ref()!=Some(&scope)||v.after_sequence!=after_sequence||v.high_water_sequence!=high||v.rows.len()>limit as usize||v.next_after_sequence.is_some()&&v.rows.len()!=limit as usize{return self.unexpected()}
        let id=|s:&str|uuid::Uuid::parse_str(s).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==s);
        let port=|s:&str|!s.is_empty()&&s.len()<=64&&s.as_bytes()[0].is_ascii_lowercase()&&s.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b==b'_');
        let guard=litshop_plugins::execution_result_guard::ResultGuard::default();let mut prior=after_sequence;let mut seen=std::collections::BTreeSet::new();
        for row in &v.rows{
            let (Some(source),Some(target),Some(route))=(&row.source,&row.target,&row.route)else{return self.unexpected()};
            let kind=match ResearchSignalKind::try_from(route.schema_kind){Ok(ResearchSignalKind::ExperimentPlan)=>ResearchHandoffKind::ExperimentPlan,Ok(ResearchSignalKind::Result)=>ResearchHandoffKind::Result,Ok(ResearchSignalKind::Note)=>ResearchHandoffKind::Evidence,Ok(ResearchSignalKind::Verification|ResearchSignalKind::VerificationFailed|ResearchSignalKind::VerificationSupported|ResearchSignalKind::VerificationInconclusive)=>ResearchHandoffKind::Verification,_=>return self.unexpected()};
            if !id(&row.event_id)||!seen.insert(&row.event_id)||row.project_generation!=scope.project_generation||row.sequence<=prior||row.revision<row.sequence||row.revision>high||row.direction!=ResearchHandoffDirection::Outgoing as i32||row.detail.is_some()||row.owner_replacement.is_some()||row.kind!=kind as i32
                ||!id(&source.participant_id)||!id(&target.participant_id)||source.participant_id==target.participant_id||source.kind!=ResearchHandoffEndpointKind::Task as i32||target.kind!=ResearchHandoffEndpointKind::Task as i32||source.revision==0||target.revision==0||source.session_epoch.is_some()||target.session_epoch.is_some()||!source.attempt_id.as_ref().is_some_and(|x|id(x))||target.attempt_id.is_some()
                ||!port(&route.output_port)||!port(&route.input_slot)||route.graph_revision==0||route.schema_version!=1||route.source_turn==0||!id(&route.source_session_epoch)||!matches!(ResearchSignalProtocol::try_from(route.origin_protocol),Ok(ResearchSignalProtocol::Native|ResearchSignalProtocol::Xml))
                ||row.summary.trim().is_empty()||row.summary.chars().count()>128||row.summary.chars().any(char::is_control)||guard.check_bytes(row.summary.as_bytes()).is_err()||row.created_ms==0||row.updated_ms<row.created_ms||row.state==0||ResearchHandoffState::try_from(row.state).is_err()||row.attempts>3||row.reference_count>16||row.artifact_count>16||row.todo_count>32{return self.unexpected()}
            let claimed=matches!(ResearchHandoffState::try_from(row.state),Ok(ResearchHandoffState::ApiClaimed|ResearchHandoffState::ApiAdmitted|ResearchHandoffState::ApiUncertain));let admitted=row.state==ResearchHandoffState::ApiAdmitted as i32;
            if claimed!=row.receive_attempt_id.is_some()||claimed!=row.receive_session_epoch.is_some()||row.receive_attempt_id.as_ref().is_some_and(|x|!id(x))||row.receive_session_epoch.as_ref().is_some_and(|x|!id(x))||admitted!=row.admitted_turn.is_some()||row.admitted_turn==Some(0){return self.unexpected()}
            prior=row.sequence;
        }
        if v.next_after_sequence.is_some_and(|next|next!=prior){return self.unexpected()}
        Ok(v)
    }
    pub fn read_task_history(&mut self,scope:ResearchProgressScope,task_id:String,attempt_id:String,expected_claim_revision:u64,
        cursor:Option<CoordinatorHistoryCursor>,limit:u32)->Result<TaskHistoryPage>{
        ensure!(self.capabilities().research_task_history&&(1..=8).contains(&limit)&&expected_claim_revision>0,"Task history unavailable or invalid");
        let session=self.progress_session()?;
        let reply=self.request(Method::ReadTaskHistory(ReadTaskHistory{progress_session:session,scope:Some(scope.clone()),task_id:task_id.clone(),
            attempt_id:attempt_id.clone(),expected_claim_revision,cursor:cursor.clone(),limit}))?;
        let Reply::TaskHistoryPage(v)=reply else{return self.unexpected()};
        let id=|s:&str|uuid::Uuid::parse_str(s).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==s);
        let human=CoordinatorHistoryOrigin::Human as i32;let assistant=CoordinatorHistoryOrigin::Assistant as i32;
        let initial=cursor.is_none();
        let mut pos=cursor.unwrap_or(CoordinatorHistoryCursor{turn_index:0,origin:human,byte_offset:0});
        let availability=ResearchArchiveAvailability::try_from(v.availability);
        if v.scope.as_ref()!=Some(&scope)||v.task_id!=task_id||v.attempt_id!=attempt_id||v.claim_revision!=expected_claim_revision
            ||!id(&task_id)||!id(&attempt_id)||v.total_turns>1024||v.chunks.len()>limit as usize
            ||availability.is_err()||availability.as_ref().is_ok_and(|a|*a==ResearchArchiveAvailability::Unspecified){return self.unexpected()}
        if let Some(c)=v.completion.as_ref(){
            let outcome=match TaskCompletionOutcome::try_from(c.outcome){
                Ok(TaskCompletionOutcome::Completed)=>"completed",Ok(TaskCompletionOutcome::Failed)=>"failed",Ok(TaskCompletionOutcome::Blocked)=>"blocked",
                _=>return self.unexpected(),
            };
            if !initial||c.tool_name!="complete"||c.task_id!=task_id||c.attempt_id!=attempt_id||c.claim_revision!=expected_claim_revision
                ||c.journal_sequence<=expected_claim_revision||scope.schedule_revision.is_none_or(|s|c.journal_sequence>s)||c.committed_ms==0
                ||c.duplicate_assistant_epoch.is_some()!=c.duplicate_assistant_turn.is_some()
                ||c.duplicate_assistant_epoch.as_ref().is_some_and(|e|!id(e)||v.session_epoch.as_ref()!=Some(e)||v.total_turns!=1
                    ||!matches!(availability,Ok(ResearchArchiveAvailability::Available)))||c.duplicate_assistant_turn==Some(0){
                return self.unexpected()
            }
            let report=serde_json::json!({"outcome":outcome,"report":c.report,
                "checklist":c.checklist.iter().map(|r|serde_json::json!({"item":r.item,"done":r.done})).collect::<Vec<_>>(),
                "dependencies":c.dependencies.iter().map(|r|serde_json::json!({"id":r.id,"resolved":r.resolved})).collect::<Vec<_>>()});
            if litshop_plugins::lifecycle_wire::parse("complete",&report).is_err(){return self.unexpected()}
            // Optional actual timing is not inferred from a scheduler commit.
            // New servers must carry an exact observed physical invocation.
            if let Some(t)=&c.actual_timing{
                if !id(&t.session_epoch)||v.session_epoch.as_ref()!=Some(&t.session_epoch)||t.turn==0||t.started_ms==0
                    ||t.call_sha256.len()!=64||!t.call_sha256.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))
                    ||t.ended_ms.is_none_or(|e|e<t.started_ms)||t.elapsed_ms.is_none()||t.outcome!="returned"{
                    return self.unexpected()
                }
            }
        }
        if !matches!(availability,Ok(ResearchArchiveAvailability::Available)){
            if v.session_epoch.is_some()||v.total_turns!=0||!v.chunks.is_empty()||v.next.is_some(){return self.unexpected()}
            return Ok(v)
        }
        let Some(epoch)=v.session_epoch.as_ref().filter(|s|id(s))else{return self.unexpected()};
        if v.total_turns==0||v.chunks.is_empty(){return self.unexpected()}
        let mut previous:Option<&CoordinatorHistoryChunk>=None;
        for row in &v.chunks{
            let is_human=row.origin==human;
            if row.turn_index!=pos.turn_index||row.origin!=pos.origin||row.byte_offset!=pos.byte_offset||row.turn_index>=v.total_turns
                ||&row.session_epoch!=epoch||row.turn==0||row.project_generation==0||row.project_generation>scope.project_generation
                ||row.started_ms==0||row.ended_ms.is_none_or(|end|end<row.started_ms)||row.outcome.is_none_or(|n|ResearchTurnOutcome::try_from(n).is_err()||n==ResearchTurnOutcome::Unspecified as i32)
                ||row.profile_name.trim().is_empty()||row.profile_name.len()>256||row.text.len()>8192||(!row.message_complete&&row.text.is_empty())
                ||(!is_human&&row.origin!=assistant)||(is_human&&(row.source_truncated||row.telemetry.is_some()))
                ||(!is_human&&row.byte_offset==0&&row.telemetry.is_none())||row.telemetry.as_ref().is_some_and(|t|row.byte_offset!=0||!id(&t.receipt_id)||t.statistics.is_none())
                ||previous.is_some_and(|p|p.turn_index==row.turn_index&&(p.turn!=row.turn||p.project_generation!=row.project_generation||p.profile_name!=row.profile_name)){
                return self.unexpected()
            }
            if !row.message_complete{let Some(end)=pos.byte_offset.checked_add(row.text.len() as u32)else{return self.unexpected()};pos.byte_offset=end;}
            else if is_human{pos.origin=assistant;pos.byte_offset=0;}
            else{pos.turn_index+=1;pos.origin=human;pos.byte_offset=0;}
            previous=Some(row);
        }
        if pos.turn_index>v.total_turns||v.next!=(pos.turn_index<v.total_turns).then_some(pos)||v.next.is_some()&&v.chunks.len()!=limit as usize{return self.unexpected()}
        Ok(v)
    }
    pub fn release_research_progress(&mut self,scope:ResearchProgressScope)->Result<()>{
        let session=self.progress_session()?;
        match self.request(Method::ReleaseResearchProgress(ReleaseResearchProgress{progress_session:session,scope:Some(scope)}))?{
            Reply::Completed(_)=>Ok(()),_=>self.unexpected(),
        }
    }
    pub fn review_metadata(&mut self, p: ReviewMetadataMutation) -> Result<MutationReview> {
        match self.request(Method::ReviewMetadata(p))? {
            Reply::MutationReview(v) => Ok(v),
            _ => self.unexpected(),
        }
    }
    pub fn commit_metadata(&mut self, p: CommitMetadataMutation) -> Result<MutationReceipt> {
        match self.request(Method::CommitMetadata(p))? {
            Reply::MutationReceipt(v) => Ok(v),
            _ => self.unexpected(),
        }
    }
    pub fn cancel_review(&mut self, p: CancelMutationReview) -> Result<()> {
        match self.request(Method::CancelReview(p))? {
            Reply::Completed(_) => Ok(()),
            _ => self.unexpected(),
        }
    }
    pub fn revoke_writer(&mut self, p: RevokeMetadataWriter) -> Result<()> {
        match self.request(Method::RevokeWriter(p))? {
            Reply::Completed(_) => {
                if let Some(c) = self.caps.as_mut() {
                    c.mutation = false;
                    c.committed_event_poll = false;
                    c.metadata_recovery = false;
                    c.owner_session.clear();
                }
                Ok(())
            }
            _ => self.unexpected(),
        }
    }
    pub fn poll_committed_events(&mut self, p: PollCommittedEvents) -> Result<CommittedEvents> {
        match self.request(Method::PollCommittedEvents(p))? {
            Reply::CommittedEvents(v) => Ok(v),
            _ => self.unexpected(),
        }
    }
    pub fn inspect_metadata_recovery(
        &mut self,
        p: InspectMetadataRecovery,
    ) -> Result<RecoveryStatus> {
        match self.request(Method::InspectMetadataRecovery(p))? {
            Reply::RecoveryStatus(v) => Ok(v),
            _ => self.unexpected(),
        }
    }
    pub fn review_metadata_recovery(
        &mut self,
        p: ReviewMetadataRecovery,
    ) -> Result<RecoveryReview> {
        match self.request(Method::ReviewMetadataRecovery(p))? {
            Reply::RecoveryReview(v) => Ok(v),
            _ => self.unexpected(),
        }
    }
    pub fn commit_metadata_recovery(
        &mut self,
        p: CommitMetadataRecovery,
    ) -> Result<RecoveryOutcome> {
        match self.request(Method::CommitMetadataRecovery(p))? {
            Reply::RecoveryOutcome(v) => Ok(v),
            _ => self.unexpected(),
        }
    }
    pub fn list_agent_settings_profiles(&mut self)->Result<AgentSettingsProfiles>{
        let caps=self.capabilities();
        ensure!(caps.agent_settings_owner,"Owner settings session not enabled");
        let session=caps.agent_settings_session.clone();
        let can_review=caps.agent_role_review;
        match self.request(Method::ListAgentSettingsProfiles(ListAgentSettingsProfiles{settings_session:session.clone()}))?{
            Reply::AgentSettingsProfiles(rows) if valid_agent_settings_view(&rows,&session,can_review)=>Ok(rows),
            _=>self.unexpected(),
        }
    }
    pub fn change_agent_settings_role(&mut self,request:ChangeAgentSettingsRole)->Result<AgentSettingsRoleResult>{
        let caps=self.capabilities();
        ensure!(caps.agent_role_review&&request.settings_session==caps.agent_settings_session,"Native owner role review unavailable");
        let session=request.settings_session.clone();
        let expected=request.clone();
        match self.request(Method::ChangeAgentSettingsRole(request))?{
            Reply::AgentSettingsRoleResult(result) if result.snapshot.as_ref().is_none_or(|s|
                valid_agent_settings_view(s,&session,true)&&(!result.applied||s.profiles.iter().any(|p|
                    p.id==expected.profile_id&&expected.expected_profile_revision.checked_add(1)==Some(p.revision)&&p.roles.contains(&expected.role)==expected.enabled)))=>Ok(result),
            _=>self.unexpected(),
        }
    }
    /// Read saved owner Rules on the exact explicitly reviewed native lane.
    /// No edit or activation capability follows from this typed view.
    pub fn native_owner_rules_read(&mut self,scope:NativeOwnerRuleScope)->Result<NativeOwnerRulesView>{
        use crate::owner_rules_read as rules;
        let level=rules::scope_level(&scope).map_err(|_|anyhow::anyhow!("Invalid native owner Rules scope"))?;
        let caps=self.capabilities();
        ensure!(caps.native_owner_rules_read&&match level{
            NativeOwnerRuleLevel::Global=>caps.agent_settings_owner&&scope.owner_session==caps.agent_settings_session,
            NativeOwnerRuleLevel::Research|NativeOwnerRuleLevel::Task=>caps.native_research_owner&&scope.owner_session==caps.native_research_session,_=>false},"Exact native owner Rules unavailable");
        match self.request(Method::NativeOwnerRulesRead(NativeOwnerRulesRead{scope:Some(scope.clone())}))?{
            Reply::NativeOwnerRulesView(v)=>{
                let expected=rules::checked_view(scope,v.saved_revision,&v.rules,&litshop_plugins::execution_result_guard::ResultGuard::default())?;
                ensure!(v==expected,"Native owner Rules scope changed");Ok(v)
            },_=>self.unexpected()
        }
    }
    fn require_research_scope(&self,scope:&NativeResearchScope)->Result<()>{ensure!(self.capabilities().native_research_owner&&scope.owner_session==self.capabilities().native_research_session,"Native Research owner unavailable");Ok(())}
    pub fn native_research_profiles(&mut self,scope:NativeResearchScope)->Result<NativeResearchProfiles>{
        self.require_research_scope(&scope)?;match self.request(Method::NativeResearchProfiles(NativeResearchProfilesRequest{scope:Some(scope.clone())}))?{Reply::NativeResearchProfiles(v)=>{ensure!(v.scope.as_ref()==Some(&scope)&&crate::native_independent_agent::uuid(&v.list_id)&&v.profiles.len()<=64,"Invalid native research profile response");let mut ids=std::collections::BTreeSet::new();ensure!(v.profiles.iter().all(|p|crate::native_independent_agent::uuid(&p.selection_id)&&ids.insert(&p.selection_id)&&p.profile_revision>0&&p.name.len()<=256&&!p.name.trim().is_empty()),"Invalid native research profile choices");Ok(v)},_=>self.unexpected()}
    }
    pub fn native_research_status(&mut self,scope:NativeResearchScope)->Result<NativeResearchStatus>{
        self.require_research_scope(&scope)?;match self.request(Method::NativeResearchStatus(NativeResearchStatusRequest{scope:Some(scope.clone())}))?{Reply::NativeResearchStatus(v)=>{ensure!(v.scope.as_ref()==Some(&scope)&&crate::native_independent_agent::uuid(&v.view_id)&&v.revision>0&&v.session_epoch.as_ref().is_none_or(|e|crate::native_independent_agent::uuid(e))&&IndependentAgentPhase::try_from(v.phase).is_ok_and(|p|p!=IndependentAgentPhase::Unspecified)&&NativeResearchConnectionFailure::try_from(v.connection_failure).is_ok_and(|f|f==NativeResearchConnectionFailure::Unspecified||v.phase==IndependentAgentPhase::Failed as i32)&&v.preview_text.as_ref().is_none_or(|s|s.len()<=128*1024&&v.phase==IndependentAgentPhase::Running as i32)&&(!v.can_start||v.worker_reaped&&!v.archive_failed)&&v.can_replace.is_none_or(|can|self.capabilities().native_task_replacement&&scope.target==NativeResearchTarget::Manual as i32&&(!can||v.worker_reaped&&!v.archive_failed&&v.active_turn.is_none()&&!v.can_send&&!v.can_stop&&!v.can_close))&&(!v.worker_reaped||!v.can_send&&!v.can_stop&&!v.can_close&&v.active_turn.is_none()),"Invalid native research status response");Ok(v)},_=>self.unexpected()}
    }
    pub fn native_research_control(&mut self,req:NativeResearchControlRequest)->Result<NativeResearchControlResult>{
        self.require_research_scope(req.scope.as_ref().context("Native research scope required")?)?;match self.request(Method::NativeResearchControl(req))?{Reply::NativeResearchControlResult(v)=>Ok(v),_=>self.unexpected()}
    }
    pub fn native_research_history(&mut self,req:NativeResearchHistoryRequest)->Result<NativeResearchHistory>{
        let scope=req.scope.clone().context("Native research scope required")?;self.require_research_scope(&scope)?;let id=req.conversation_id.clone();let revision=req.expected_revision;match self.request(Method::NativeResearchHistory(req))?{Reply::NativeResearchHistory(v)=>{ensure!(v.scope.as_ref()==Some(&scope)&&v.history.as_ref().and_then(|h|h.summary.as_ref()).is_some_and(|h|h.chat_id==id&&h.revision==revision),"Invalid native research history scope");Ok(v)},_=>self.unexpected()}
    }
    pub fn native_task_replacement(&mut self,req:NativeTaskReplacementRequest)->Result<NativeTaskReplacementResult>{
        ensure!(self.capabilities().native_task_replacement,"Native task replacement unavailable");self.require_research_scope(req.scope.as_ref().context("Native task replacement scope required")?)?;
        match self.request(Method::NativeTaskReplacement(req))?{Reply::NativeTaskReplacementResult(v)=>Ok(v),_=>self.unexpected()}
    }
    pub fn native_resident_original_list(&mut self,req:NativeResidentOriginalListRequest)->Result<NativeResidentOriginalList>{
        ensure!(self.capabilities().native_resident_original_selection,"Native original source unavailable");self.require_research_scope(req.source.as_ref().and_then(|s|s.scope.as_ref()).context("Native original scope required")?)?;
        match self.request(Method::NativeResidentOriginalList(req.clone()))?{Reply::NativeResidentOriginalList(v)=>{ensure!(crate::native_resident_original::valid_list(&req,&v),"Invalid native original source list");Ok(v)},_=>self.unexpected()}
    }
    pub fn native_resident_original_open(&mut self,req:NativeResidentOriginalOpenRequest,list:&NativeResidentOriginalList)->Result<NativeResidentOriginalDisplay>{
        ensure!(self.capabilities().native_resident_original_selection,"Native original source unavailable");self.require_research_scope(req.source.as_ref().and_then(|s|s.scope.as_ref()).context("Native original scope required")?)?;
        ensure!(list.source==req.source&&list.list_id==req.list_id&&list.choices.iter().any(|c|c.selection_id==req.selection_id),"Native original selection was not issued");
        match self.request(Method::NativeResidentOriginalOpen(req.clone()))?{Reply::NativeResidentOriginalDisplay(v)=>{ensure!(self.native_research_config.as_ref().is_some_and(|config|crate::native_resident_original::valid_display_for_list(&req,&v,list,config)),"Invalid native original display");Ok(v)},_=>self.unexpected()}
    }
    pub fn native_resident_view(&mut self,req:NativeResidentViewRequest)->Result<NativeResidentView>{
        ensure!(self.capabilities().native_resident_verification,"Native resident verification unavailable");self.require_research_scope(req.scope.as_ref().context("Native resident scope required")?)?;
        match self.request(Method::NativeResidentView(req.clone()))?{Reply::NativeResidentView(v)=>{ensure!(crate::native_resident_verification::valid_view(&req,&v),"Invalid native resident view");Ok(v)},_=>self.unexpected()}
    }
    pub fn native_resident_control(&mut self,req:NativeResidentControlRequest)->Result<NativeResidentControlResult>{
        ensure!(self.capabilities().native_resident_verification,"Native resident verification unavailable");self.require_research_scope(req.scope.as_ref().context("Native resident scope required")?)?;
        match self.request(Method::NativeResidentControl(req))?{Reply::NativeResidentControlResult(v)=>Ok(v),_=>self.unexpected()}
    }
    pub fn native_graph_view(&mut self,req:NativeGraphViewRequest)->Result<NativeGraphView>{
        ensure!(self.capabilities().native_graph_control,"Native GraphControl unavailable");self.require_research_scope(req.scope.as_ref().context("Native graph scope required")?)?;
        match self.request(Method::NativeGraphView(req.clone()))?{Reply::NativeGraphView(v)=>{ensure!(crate::native_graph_control::valid_view(&req,&v),"Invalid native graph view");Ok(v)},_=>self.unexpected()}
    }
    pub fn native_graph_control(&mut self,req:NativeGraphControlRequest)->Result<NativeGraphControlResult>{
        ensure!(self.capabilities().native_graph_control,"Native GraphControl unavailable");self.require_research_scope(req.scope.as_ref().context("Native graph scope required")?)?;
        match self.request(Method::NativeGraphControl(req))?{Reply::NativeGraphControlResult(v)=>Ok(v),_=>self.unexpected()}
    }
    pub fn native_independent_profiles(&mut self)->Result<NativeIndependentProfiles>{
        ensure!(self.capabilities().native_independent_agent_owner,"Native independent Agent owner unavailable");
        let session=self.capabilities().native_independent_agent_session.clone();
        match self.request(Method::NativeIndependentProfiles(NativeIndependentProfilesRequest{owner_session:session.clone()}))?{
            Reply::NativeIndependentProfiles(v)=>{
                let mut seen=std::collections::BTreeSet::new();
                ensure!(v.owner_session==session&&crate::native_independent_agent::uuid(&v.list_id)&&v.profiles.len()<=64
                    &&v.profiles.iter().all(|p|crate::native_independent_agent::uuid(&p.selection_id)&&seen.insert(&p.selection_id)
                        &&p.profile_revision>0&&!p.name.trim().is_empty()&&p.name.len()<=256&&!p.name.chars().any(char::is_control)),
                    "Invalid native profile selector");
                Ok(v)
            },_=>self.unexpected()
        }
    }
    pub fn native_independent_status(&mut self,chat_id:&str,expected_epoch:Option<String>)->Result<NativeIndependentStatus>{
        ensure!(self.capabilities().native_independent_agent_owner,"Native independent Agent owner unavailable");
        let session=self.capabilities().native_independent_agent_session.clone();
        let req=NativeIndependentStatusRequest{owner_session:session.clone(),chat_id:chat_id.into(),expected_epoch};
        match self.request(Method::NativeIndependentStatus(req))?{
            Reply::NativeIndependentStatus(v)=>{
                let state=v.state.as_ref().context("Missing native independent state")?;
                ensure!(state.owner_session==session&&state.chat_id==chat_id&&crate::native_independent_agent::uuid(&state.view_id)
                    &&state.catalog_revision>0&&state.session_epoch.as_ref().is_none_or(|e|crate::native_independent_agent::uuid(e))
                    &&state.active_turn.is_none_or(|n|n>0)
                    &&matches!(IndependentAgentPhase::try_from(state.phase),Ok(IndependentAgentPhase::Disconnected|IndependentAgentPhase::Opening|IndependentAgentPhase::Ready|IndependentAgentPhase::Running|IndependentAgentPhase::Closing|IndependentAgentPhase::Closed|IndependentAgentPhase::Failed))
                    &&IndependentAgentOutcome::try_from(state.last_outcome).is_ok()
                    &&state.active_agent_text.as_ref().is_none_or(|s|s.len()<=64*1024&&litshop_plugins::execution_result_guard::ResultGuard::default().check_bytes(s.as_bytes()).is_ok()),
                    "Invalid native independent state");
                Ok(v)
            },_=>self.unexpected()
        }
    }
    /// This call invokes the exact reverse native HostBridge callback. There is
    /// no approve Boolean in the application request; capability alone is not
    /// sufficient. The caller must bind an actual owner action in its HostBridge.
    pub fn native_independent_control(&mut self,req:NativeIndependentControlRequest)->Result<NativeIndependentControlResult>{
        ensure!(self.capabilities().native_independent_agent_owner&&req.owner_session==self.capabilities().native_independent_agent_session,
            "Native independent owner session mismatch");
        match self.request(Method::NativeIndependentControl(req))?{
            Reply::NativeIndependentControlResult(v)=>Ok(v),_=>self.unexpected()
        }
    }
    pub fn native_list_independent_chats(&mut self,limit:u32,before:Option<u64>)->Result<IndependentChatPage>{
        ensure!(self.capabilities().native_independent_agent_owner&&self.capabilities().independent_chat_read,"Native catalog unavailable");
        let owner_session=self.capabilities().independent_chat_session.clone();
        match self.request(Method::ListIndependentChats(ListIndependentChats{owner_session,limit,before}))?{
            Reply::IndependentChatPage(v)=>Ok(v),_=>self.unexpected()
        }
    }
    /// Explicit owner creation in the reviewed startup workspace base only.
    pub fn native_create_independent_chat(&mut self,chat_id:String)->Result<IndependentChatSummary>{
        ensure!(self.capabilities().native_independent_agent_owner&&self.capabilities().independent_chat_create,"Native catalog creation unavailable");
        let owner_session=self.capabilities().independent_chat_session.clone();
        match self.request(Method::CreateIndependentChat(CreateIndependentChat{owner_session,chat_id}))?{
            Reply::IndependentChatCreated(v)=>Ok(v),_=>self.unexpected()
        }
    }
    pub fn native_read_independent_chat(&mut self,chat_id:String,revision:u64,cursor:Option<IndependentChatCursor>,limit:u32)->Result<IndependentChatHistory>{
        ensure!(self.capabilities().native_independent_agent_owner&&self.capabilities().independent_chat_read,"Native catalog unavailable");
        let owner_session=self.capabilities().independent_chat_session.clone();
        match self.request(Method::ReadIndependentChat(ReadIndependentChat{owner_session,chat_id,expected_revision:revision,cursor,limit}))?{
            Reply::IndependentChatHistory(v)=>Ok(v),_=>self.unexpected()
        }
    }

    fn unexpected<T>(&mut self) -> Result<T> {
        self.stop();
        bail!("Unexpected typed application response")
    }
    fn request(&mut self, method: Method) -> Result<Reply> {
        let result = self.exchange(method);
        if result
            .as_ref()
            .err()
            .is_some_and(|e| e.downcast_ref::<RpcError>().is_none())
        {
            self.stop();
        }
        result
    }
    fn exchange(&mut self, method: Method) -> Result<Reply> {
        ensure!(
            self.child.is_some() && !self.abort.0.load(Ordering::Acquire),
            "Application RPC session canceled or closed"
        );
        let id = self.next_id;
        ensure!(
            id <= MAX_SAFE_ID,
            "Application request ID exhausted; reconnect"
        );
        self.next_id += 1;
        let initializing = matches!(method, Method::Initialize(_));
        let role_request=match &method{Method::ChangeAgentSettingsRole(request)=>Some(request.clone()),_=>None};
        let native_request=match &method{Method::NativeIndependentControl(request)=>Some(request.clone()),_=>None};
        let native_research_request=match &method{Method::NativeResearchControl(request)=>Some(request.clone()),_=>None};
        let graph_request=match &method{Method::NativeGraphControl(request)=>Some(request.clone()),_=>None};
        let replacement_request=match &method{Method::NativeTaskReplacement(request)=>Some(request.clone()),_=>None};
        let resident_request=match &method{Method::NativeResidentControl(request)=>Some(request.clone()),_=>None};
        let native_status_request=match &method{Method::NativeIndependentStatus(request)=>Some(request.clone()),_=>None};
        let request = Frame {
            direction: Some(Direction::ApplicationRequest(ApplicationRequest {
                request_id: id,
                method: Some(method),
            })),
        };
        self.writer
            .as_ref()
            .context("Application RPC writer closed")?
            .try_send(request)
            .context("Application RPC writer unavailable")?;
        let start = Instant::now();
        let mut reverse_seen = false;
        let mut role_approved=None;
        let mut native_approved=None;
        let mut research_approved=None;
        let mut graph_approved=None;let mut graph_review=None;
        let mut replacement_approved=None;let mut replacement_review=None;
        let mut resident_approved=None;let mut resident_review=None;
        loop {
            ensure!(
                !self.abort.0.load(Ordering::Acquire),
                "Application RPC session canceled"
            );
            let remaining = self
                .timeout
                .checked_sub(start.elapsed())
                .context("Application RPC deadline exceeded")?;
            let frame = match self
                .reader
                .recv_timeout(Duration::from_millis(40).min(remaining))
            {
                Ok(value) => value?,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => bail!("Application RPC output closed"),
            };
            match frame.direction {
                Some(Direction::HostRequest(reverse)) => {
                    ensure!(
                        !reverse_seen && self.last_reverse_id.checked_add(1)==Some(reverse.request_id),
                        "Unexpected reverse Host RPC ID"
                    );
                    reverse_seen = true;
                    self.last_reverse_id=reverse.request_id;
                    let result = match reverse.method {
                        Some(HostMethod::PreviewCapability(p))
                            if initializing && self.host.capabilities().preview_capability =>
                        {
                            match DocumentKind::try_from(p.kind) {
                                Ok(DocumentKind::Pdf) => HostReply::Preview(PreviewResult {
                                    availability: self.host.preview_capability(DocumentKind::Pdf)
                                        as i32,
                                }),
                                _ => HostReply::Error(RpcError::new(
                                    -32602,
                                    "Unsupported preview kind",
                                )),
                            }
                        }
                        Some(HostMethod::ReviewAgentSettingsRole(review)) if self.caps.as_ref().is_some_and(|c|c.agent_role_review)
                            &&role_request.as_ref()==review.requested.as_ref()&&role_request.is_some()
                            &&review.requested.as_ref().is_some_and(|r|r.enabled!=review.old_enabled)
                            &&uuid::Uuid::parse_str(&review.review_id).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==review.review_id)
                            &&!review.profile_name.trim().is_empty()&&review.profile_name.len()<=256&&!review.profile_name.chars().any(char::is_control)=>{
                            let approved=self.host.review_agent_settings_role(&review);
                            role_approved=Some(approved);
                            HostReply::AgentSettingsRoleDecision(AgentSettingsRoleDecision{review_id:review.review_id,requested:review.requested,approved})
                        }
                        Some(HostMethod::ReviewNativeTaskReplacement(review)) if replacement_approved.is_none()&&self.caps.as_ref().is_some_and(|c|c.native_task_replacement)&&replacement_request.as_ref().is_some_and(|req|crate::native_task_replacement::valid_review(req,&review))=>{
                            let approved=self.host.review_native_task_replacement(&review);replacement_approved=Some(approved);replacement_review=Some(review.clone());
                            HostReply::NativeTaskReplacementDecision(NativeTaskReplacementDecision{review_id:review.review_id,request_sha256:review.request_sha256,review_sha256:review.review_sha256,approved})
                        }
                        Some(HostMethod::ReviewNativeResidentAction(review)) if resident_approved.is_none()&&self.caps.as_ref().is_some_and(|c|c.native_resident_verification)&&resident_request.as_ref().is_some_and(|req|crate::native_resident_verification::valid_review(req,&review))=>{
                            let approved=self.host.review_native_resident_action(&review);resident_approved=Some(approved);resident_review=Some(review.clone());
                            HostReply::NativeResidentActionDecision(NativeResidentActionDecision{review_id:review.review_id,request_sha256:review.request_sha256,review_sha256:review.review_sha256,approved})
                        }
                        Some(HostMethod::ReviewNativeGraphAction(review)) if graph_approved.is_none()&&self.caps.as_ref().is_some_and(|c|c.native_graph_control)&&graph_request.as_ref().is_some_and(|req|crate::native_graph_control::valid_review(req,&review))=>{
                            let approved=self.host.review_native_graph_action(&review);graph_approved=Some(approved);graph_review=Some(review.clone());
                            HostReply::NativeGraphActionDecision(NativeGraphActionDecision{review_id:review.review_id,request_sha256:review.request_sha256,review_sha256:review.review_sha256,approved})
                        }
                        Some(HostMethod::ReviewNativeResearchAction(review))
                            if research_approved.is_none()&&self.caps.as_ref().is_some_and(|c|c.native_research_owner)
                            &&native_research_request.as_ref().is_some_and(|req|crate::native_research_owner::valid_review(req,&review))=>{
                            let approved=self.host.review_native_research_action(&review);research_approved=Some(approved);
                            HostReply::NativeResearchActionDecision(NativeResearchActionDecision{review_id:review.review_id,request_sha256:review.request_sha256,review_sha256:review.review_sha256,approved})
                        }
                        Some(HostMethod::ReviewNativeIndependentAction(review))
                            if self.caps.as_ref().is_some_and(|c|c.native_independent_agent_owner)
                            &&native_request.as_ref().is_some_and(|req|crate::native_independent_agent::valid_action_review(req,&review))=>{
                            let approved=self.host.review_native_independent_action(&review);
                            native_approved=Some(approved);
                            HostReply::NativeIndependentActionDecision(NativeIndependentAgentDecision{
                                review_id:review.review_id,request_sha256:review.request_sha256,review_sha256:review.review_sha256,approved})
                        }
                        Some(HostMethod::ReviewNativeIndependentAuth(review))
                            if self.caps.as_ref().is_some_and(|c|c.native_independent_agent_auth)
                            &&native_status_request.as_ref().is_some_and(|req|crate::native_independent_agent::valid_auth_review(req,&review))=>{
                            let selected_id=self.host.review_native_independent_auth(&review)
                                .filter(|id|review.choices.iter().any(|c|&c.selection_id==id));
                            HostReply::NativeIndependentAuthDecision(NativeIndependentAgentAuthDecision{
                                review_id:review.review_id,review_sha256:review.review_sha256,selected_id})
                        }
                        _ => HostReply::Error(RpcError::new(
                            -32601,
                            "Host operation unsupported in protocol v1",
                        )),
                    };
                    ensure!(
                        !self.abort.0.load(Ordering::Acquire),
                        "Application RPC session canceled"
                    );
                    ensure!(start.elapsed()<self.timeout,"Application RPC deadline exceeded during native review");
                    self.writer
                        .as_ref()
                        .context("Application RPC writer closed")?
                        .try_send(Frame {
                            direction: Some(Direction::HostResponse(HostResponse {
                                request_id: reverse.request_id,
                                result: Some(result),
                            })),
                        })
                        .context("Host response writer unavailable")?;
                }
                Some(Direction::ApplicationResponse(response)) => {
                    ensure!(
                        response.request_id == id,
                        "Mismatched application RPC response ID"
                    );
                    return match response.result {
                        Some(Reply::Error(e)) => Err(e.into()),
                        Some(Reply::AgentSettingsRoleResult(result)) if role_request.is_some()=>{
                            ensure!(role_approved.is_some()&&(!result.applied||role_approved==Some(true)),"Role result without exact native review");
                            Ok(Reply::AgentSettingsRoleResult(result))
                        },
                        Some(Reply::NativeTaskReplacementResult(result)) if replacement_request.is_some()=>{
                            ensure!(replacement_approved==Some(true)&&replacement_review.as_ref().is_some_and(|r|crate::native_task_replacement::valid_result_review(r,&result)),"Invalid or unreviewed native task replacement outcome");Ok(Reply::NativeTaskReplacementResult(result))
                        },
                        Some(Reply::NativeResidentControlResult(result)) if resident_request.is_some()=>{
                            ensure!(resident_approved==Some(true)&&resident_review.as_ref().is_some_and(|r|crate::native_resident_verification::valid_result_review(resident_request.as_ref().unwrap(),&result,r)),"Invalid or unreviewed native resident outcome");Ok(Reply::NativeResidentControlResult(result))
                        },
                        Some(Reply::NativeGraphControlResult(result)) if graph_request.is_some()=>{
                            ensure!(graph_approved==Some(true)&&graph_review.as_ref().is_some_and(|r|crate::native_graph_control::valid_result_review(graph_request.as_ref().unwrap(),&result,r)),"Invalid or unreviewed native graph outcome");Ok(Reply::NativeGraphControlResult(result))
                        },
                        Some(Reply::NativeResearchControlResult(result)) if native_research_request.is_some()=>{
                            ensure!(research_approved==Some(true)&&result.applied,"Native research effect missing exact Host approval");
                            let req=native_research_request.as_ref().unwrap();match NativeResearchOperation::try_from(req.operation)?{
                                NativeResearchOperation::Start=>ensure!(result.session_epoch.as_ref().is_some_and(|e|crate::native_independent_agent::uuid(e))&&result.admitted_turn.is_none()&&result.reclaim_id.is_none(),"Invalid Research start receipt"),
                                NativeResearchOperation::Send=>ensure!(result.admitted_turn.is_some_and(|t|t>0)&&result.session_epoch.is_none()&&result.reclaim_id.is_none(),"Invalid Research send receipt"),
                                NativeResearchOperation::Reclaim=>ensure!(result.reclaim_id.as_ref().is_some_and(|i|crate::native_independent_agent::uuid(i))&&result.admitted_turn.is_none()&&result.session_epoch.is_none(),"Invalid Research reclaim receipt"),
                                NativeResearchOperation::Stop|NativeResearchOperation::Close=>ensure!(result.admitted_turn.is_none()&&result.reclaim_id.is_none()&&result.session_epoch.is_none(),"Invalid Research control receipt"),
                                _=>bail!("Unknown native Research operation"),
                            }Ok(Reply::NativeResearchControlResult(result))
                        }
                        Some(Reply::NativeIndependentControlResult(result)) if native_request.is_some()=>{
                            let req=native_request.as_ref().unwrap();
                            ensure!(native_approved==Some(true)&&result.applied,
                                "Native Agent result without exact approved reverse review");
                            match IndependentAgentOperation::try_from(req.operation)?{
                                IndependentAgentOperation::Start=>ensure!(result.admitted_turn.is_none()&&result.session_epoch.as_ref().is_some_and(|e|crate::native_independent_agent::uuid(e))&&result.history_persisted,
                                    "Invalid native Agent launch receipt"),
                                IndependentAgentOperation::Send=>ensure!(result.admitted_turn.is_some_and(|n|n>0)&&result.session_epoch.is_none(),"Invalid native Agent send receipt"),
                                IndependentAgentOperation::Stop|IndependentAgentOperation::Close=>ensure!(result.admitted_turn.is_none()&&result.session_epoch.is_none(),"Invalid native Agent control receipt"),
                                _=>bail!("Unknown native Agent operation"),
                            }
                            Ok(Reply::NativeIndependentControlResult(result))
                        }
                        Some(Reply::NativeGraphControlResult(_))=>bail!("Unexpected native graph mutation outcome"),
                        Some(Reply::NativeTaskReplacementResult(_))=>bail!("Unexpected native task replacement mutation outcome"),
                        Some(Reply::NativeResidentControlResult(_))=>bail!("Unexpected native resident mutation outcome"),
                        Some(result) => Ok(result),
                        None => Err(anyhow::anyhow!("Missing application RPC result")),
                    };
                }
                _ => bail!("Unexpected application RPC direction"),
            }
        }
    }
    /// If a native Research daemon did not exit inside the UI close budget,
    /// its reviewed process is still cooperatively reaping. This flag clears
    /// only once the actual daemon exit is observed. No second writer may be
    /// started on the assumption that closing its UI released the lease.
    pub fn native_research_shutdown_pending(&self)->bool{self.research_shutdown_pending.load(Ordering::Acquire)}
    pub fn stop(&mut self) {
        self.abort.cancel();
        self.writer.take();
        // Also release the bounded reply receiver: the read worker must not
        // keep a shutting-down daemon blocked on a full response channel.
        let (_,replacement)=mpsc::sync_channel(1);
        drop(std::mem::replace(&mut self.reader,replacement));
        if let Some(mut child)=self.child.take(){
            let native_independent=self.caps.as_ref().is_some_and(|c|c.native_independent_agent_owner);
            let mut exited=false;
            if native_independent||self.native_research_startup{
                let deadline=Instant::now()+Duration::from_secs(if self.native_research_startup{15}else{9});
                while Instant::now()<deadline{
                    if child.try_wait().ok().flatten().is_some(){exited=true;break;}
                    thread::sleep(Duration::from_millis(20));
                }
            }
            if !exited&&self.native_research_startup{
                // A SIGKILL here would drop the sole scheduler lock before
                // native children have necessarily exited. Keep the handle
                // under an owned background waiter; stdin EOF is the only
                // requested shutdown. Failure to spawn the waiter falls
                // back to synchronous waiting, never forcible termination.
                let pending=self.research_shutdown_pending.clone();pending.store(true,Ordering::Release);
                type ReapJob=(Child,Option<JoinHandle<()>>,Option<JoinHandle<()>>);
                let job=Arc::new(std::sync::Mutex::new(Some((child,self.write_worker.take(),self.read_worker.take()))));
                let run=|job:&std::sync::Mutex<Option<ReapJob>>,pending:&AtomicBool|{
                    if let Some((mut child,writer,reader))=job.lock().expect("Native research reaper ownership").take(){
                        if child.wait().is_ok(){pending.store(false,Ordering::Release);}
                        if let Some(w)=writer{let _=w.join();}if let Some(w)=reader{let _=w.join();}
                    }
                };
                let worker=job.clone();let flag=pending.clone();
                if thread::Builder::new().name("lit-native-research-daemon-reaper".into()).spawn(move||run(&worker,&flag)).is_err(){run(&job,&pending);}
                return
            }
            if !exited{let _=child.kill();let _=child.wait();}
        }
        if let Some(worker)=self.write_worker.take(){let _=worker.join();}
        if let Some(worker)=self.read_worker.take(){let _=worker.join();}
    }

}
impl Drop for Client {
    fn drop(&mut self) {
        self.stop();
    }
}
