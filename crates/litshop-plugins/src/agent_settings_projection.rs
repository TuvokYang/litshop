//! Trusted local host presentation of the *actual* existing Agent registry and
//! a reviewed workspace preference. Does not read a filesystem path or
//! mutate a profile, create a permission grant, invoke ACP or probe a provider.
//! No ordinary progress RPC should expose this owner-only metadata.
use crate::{
    agent_catalog::builtin_agent_catalog,
    agent_profiles::{AgentProfile,AgentRegistry,AgentRoleKind,ConfigValue,ResearchTemplate,ResearchTransport},
    approval_policy::{ApprovalMode,ApprovalPolicies,WorkspaceAccessPolicy},
};
use serde::Serialize;
use crate::acp_sessions::{NegotiatedCapabilities,SessionPhase,SessionStatus};
use std::{collections::BTreeMap,path::Path};
pub use litshop_model_catalog::{Catalog,LongDecodeOutputReference,PriceMeter,ReadTokenBasis,KNOWN_CAPABILITY_KEYS as CATALOG_CAPABILITY_KEYS};

/// This projection is deliberately separate from catalog rows (which may
/// contain service URLs, internal keys or additional metadata) and from the
/// peer's exact mutable ACP configuration.
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="snake_case")]
pub enum ModelInformationSource { Acp, CatalogReference, AcpWithCatalogReference }

#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
pub struct AcpPromptOverview {
    pub text:bool,pub image:bool,pub audio:bool,pub embedded_context:bool,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
pub struct ModelOfferIdentity { pub provider_id:String,pub api_model_id:String }
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
pub struct ModelPriceInfo {
    pub meter:PriceMeter,
    pub rate_micros_per_million_tokens:Option<u64>,
    pub currency:Option<String>,
    pub timezone:Option<String>,
    pub read_basis:Option<ReadTokenBasis>,
    pub context_min_tokens:Option<u64>,
    pub context_max_tokens_exclusive:Option<u64>,
    pub time_start_minute:Option<u16>,
    pub time_end_minute:Option<u16>,
    pub weekday_mask:Option<u8>,
    pub source:ModelInformationSource,
}
/// Catalog reference only: no selected deployment, model configuration, or
/// provider usage/billing association. All candidate/price rows are bounded.
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
pub struct ModelCatalogOfferReference {
    pub provider_id:String,pub provider_name:Option<String>,pub public_base_url:Option<String>,
    pub api_model_id:String,pub context_window:Option<u64>,pub max_input_tokens:Option<u64>,pub max_output_tokens:Option<u64>,
    pub capability_overrides:BTreeMap<String,bool>,pub price_info:Vec<ModelPriceInfo>,pub prices_truncated:bool,
    pub catalog_long_decode:Option<LongDecodeOutputReference>,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
pub struct ModelCatalogReference {
    pub model_vendor:Option<String>,pub model_name:Option<String>,pub ambiguous:bool,pub truncated:bool,
    pub offers:Vec<ModelCatalogOfferReference>,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
pub struct AgentModelOverview {
    pub model:Option<String>,
    pub context_window:Option<u64>,
    pub context_source:Option<ModelInformationSource>,
    pub max_input_tokens:Option<u64>,
    pub max_input_source:Option<ModelInformationSource>,
    pub max_output_tokens:Option<u64>,
    pub max_output_source:Option<ModelInformationSource>,
    pub source:ModelInformationSource,
    /// Intrinsic reference claims only. A missing key is unknown, NOT false.
    /// Never use this map to enable a transport, command or permission.
    pub capabilities:BTreeMap<String,bool>,
    pub capability_source:Option<ModelInformationSource>,
    /// Actual ACP transport support. False remains false even when the model
    /// catalog describes a capable underlying model.
    pub acp_prompt_capabilities:Option<AcpPromptOverview>,
    pub price_info:Vec<ModelPriceInfo>,
    pub offer_id:Option<ModelOfferIdentity>,
    pub catalog_reference:Option<ModelCatalogReference>,
    pub catalog_long_decode:Option<LongDecodeOutputReference>,
}

/// The trusted native host initializes the device-local catalog once on a
/// background lane. It is not a provider connection or automatic update.
/// No caller/model-provided root, provider URL or workspace is used.
pub fn open_default_model_catalog()->anyhow::Result<Catalog>{
    let path=crate::agent_profiles::default_registry_path()?.with_file_name("model-catalog.sqlite3");
    let parent=path.parent().ok_or_else(||anyhow::anyhow!("Missing device model catalog directory"))?;
    let mut b=std::fs::DirBuilder::new();b.recursive(true);
    #[cfg(unix)] {use std::os::unix::fs::DirBuilderExt;b.mode(0o700);}
    b.create(parent)?;
    let meta=std::fs::symlink_metadata(parent)?;
    anyhow::ensure!(meta.is_dir()&&!meta.file_type().is_symlink(),"Invalid device model catalog directory");
    #[cfg(windows)] {
        use std::os::windows::fs::MetadataExt;
        anyhow::ensure!(meta.file_attributes()&0x400==0,"Invalid device model catalog directory");
    }
    Catalog::open_seeded(&path)
}
/// Owner RPC may read only an already reviewed exact device-local file. No
/// initialization/migration is performed against an arbitrary root.
pub fn open_existing_model_catalog(path:&Path)->anyhow::Result<Catalog>{
    Catalog::open_existing(path)
}


#[derive(Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub struct AgentProfileRow {
    pub id:String,
    pub revision:u64,
    pub name:String,
    pub enabled:bool,
    pub roles:Vec<AgentRoleKind>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub provider:Option<String>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub context_budget:Option<u32>,
    pub transport:ResearchTransport,
    pub tool_count:usize,
    pub policies:ApprovalPolicies,
    pub require_os_isolation:bool,
    pub os_isolation_available:bool,
    #[serde(skip_serializing_if="Option::is_none")]
    pub model:Option<String>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub thinking:Option<String>,
    pub model_configured:bool,
    pub thinking_configured:bool,
    #[serde(skip_serializing_if="Option::is_none")]
    pub model_overview:Option<AgentModelOverview>,
    pub connection:ConnectionSummary,
    pub prompt:PromptSummary,
}
#[derive(Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub struct ConnectionSummary{
    pub kind:&'static str,pub timeout_seconds:u64,pub working_directory:&'static str,
    pub environment_ref_count:usize,pub persistent_auth:bool,pub require_os_isolation:bool,pub os_isolation_available:bool,
}
#[derive(Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub struct PromptSummary{pub template:&'static str,pub custom_configured:bool}
#[derive(Debug,Serialize)]
pub struct NetworkSummary{pub mode:&'static str,pub source:&'static str}
/// Only exact public model-name grammar. A vendor may use arbitrary opaque
/// option values (including account or credential references); suppress
/// those rather than treating an arbitrary ConfigValue as display metadata.
pub fn public_model_label(value:&str)->bool{
    if value.len()>64||!value.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||matches!(b,b'-'|b'.')){return false}
    let mut tokens=value.split('-');
    let Some(family)=tokens.next() else{return false};
    if !matches!(family,"gpt"|"claude"|"gemini"|"deepseek"|"grok"|"qwen"|"mistral"|"llama"|"o1"|"o3"|"o4"){return false}
    let mut suffix=false;
    for token in tokens{
        suffix=true;
        let version=token.strip_prefix('v').or_else(||token.strip_prefix('r')).unwrap_or(token);
        let number=!version.is_empty()&&version.len()<=10&&version.split('.').all(|p|!p.is_empty()&&p.len()<=4&&p.bytes().all(|b|b.is_ascii_digit()));
        let dated=token.len()==8&&token.bytes().all(|b|b.is_ascii_digit())&&
            token[..4].parse::<u16>().is_ok_and(|y|(2020..=2099).contains(&y))&&
            token[4..6].parse::<u8>().is_ok_and(|m|(1..=12).contains(&m))&&
            token[6..].parse::<u8>().is_ok_and(|d|(1..=31).contains(&d));
        if !number&&!dated&&!matches!(token,"mini"|"nano"|"codex"|"pro"|"astra"|"preview"|"turbo"|"chat"|"latest"|"max"|"medium"|"low"|"high"|"sonnet"|"haiku"|"opus"|"flash"|"lite"|"thinking"|"reasoner"|"large"|"small"|"instruct"|"sol"|"carbon"|"neon"|"helium"|"fable"|"transcribe"|"realtime"|"tts"){return false}
    }
    suffix||matches!(family,"o1"|"o3"|"o4")
}
pub fn public_thinking_label(value:&str)->bool{
    matches!(value,"none"|"off"|"minimal"|"low"|"medium"|"high"|"xhigh"|"max"|"auto"|"default"|"extra-high")
}
fn selected(profile:&AgentProfile,ids:&[&str],public:fn(&str)->bool)->(bool,Option<String>){
    let mut choices=profile.config_choices.iter().filter(|c|ids.contains(&c.id.as_str()));
    let first=choices.next();
    let configured=first.is_some();
    // Multiple aliases may conflict; never pick an arbitrary winner.
    let value=if choices.next().is_none(){
        first.and_then(|c|match &c.value{ConfigValue::Select(value) if public(value)=>Some(value.clone()),_=>None})
    }else{None};
    (configured,value)
}
// Exact category-less ACP model selector aliases already accepted by the
// live projection. A saved choice remains a configured reference only.
const MODEL_CHOICE_IDS:&[&str]=&["model","model_id","modelId","modelSelection","model_selection"];
/// Saved choices only; never imply that a provider has negotiated them.
pub fn saved_model_choice(profile:&AgentProfile)->(bool,Option<String>){
    selected(profile,MODEL_CHOICE_IDS,public_model_label)
}
pub fn saved_thinking_choice(profile:&AgentProfile)->(bool,Option<String>){
    selected(profile,&["thinking","thinking_level","thinkingLevel","thought_level","thoughtLevel","reasoning","reasoning_effort","reasoningEffort","effort"],public_thinking_label)
}
fn live_status<'a>(profile:&AgentProfile,status:Option<&'a SessionStatus>)->Option<&'a SessionStatus>{
    status.filter(|s|s.binding.profile_id==profile.id&&s.binding.profile_revision==profile.revision&&
        matches!(s.phase,SessionPhase::Ready|SessionPhase::Running)&&s.negotiated.is_some())
}

/// A model selection is information, not a provider identity. Accept only an
/// unambiguous currently negotiated selector or read-only legacy value, never
/// an arbitrary provider label or cached earlier selection.
fn actual_model(caps:&NegotiatedCapabilities)->Option<&str>{
    let mut candidates=caps.options.iter().filter(|o|
        o.category.as_deref()==Some("model")||
        o.legacy==Some(crate::acp::LegacySelector::Model)||
        (o.category.is_none()&&MODEL_CHOICE_IDS.contains(&o.id.as_str())&&o.research_control_allowed()));
    let first=candidates.next();
    if candidates.next().is_some(){return None;}
    let value=match first{
        Some(o)=>match &o.current{
            ConfigValue::Select(value) if o.values.iter().any(|(v,_)|v==&o.current)=>{
                // A retained read-only legacy ID may conflict with a
                // category-less modern selector. Do not select either.
                if caps.reported_current_model().is_some_and(|legacy|legacy!=value.as_str()){return None;}
                Some(value.as_str())
            },
            _=>None,
        },
        None=>caps.reported_current_model(),
    }?;
    public_model_label(value).then_some(value)
}
fn selected_public_model(profile:&AgentProfile,status:Option<&SessionStatus>)->Option<String>{
    if let Some(status)=live_status(profile,status){
        // A change is in flight; do not show old model's reference or quote.
        if status.config_pending{return None;}
        return actual_model(status.negotiated.as_deref()?).map(str::to_owned);
    }
    saved_model_choice(profile).1
}
fn catalog_capabilities(raw:&serde_json::Value)->BTreeMap<String,bool>{
    CATALOG_CAPABILITY_KEYS.iter().filter_map(|key|raw.get(*key)?.as_bool().map(|v|((*key).to_owned(),v))).collect()
}

fn actual_overview(profile:&AgentProfile,status:Option<&SessionStatus>)->Option<AgentModelOverview>{
    let status=live_status(profile,status)?;
    let caps=status.negotiated.as_ref()?.prompt_capabilities;
    let context=(!status.config_pending).then_some(status.usage.context.as_ref()).flatten()
        .filter(|c|c.size>0&&c.size<=9_007_199_254_740_991&&c.used<=c.size).map(|c|c.size);
    Some(AgentModelOverview{
        model:selected_public_model(profile,Some(status)),context_window:context,
        context_source:context.map(|_|ModelInformationSource::Acp),
        max_input_tokens:None,max_input_source:None,max_output_tokens:None,max_output_source:None,
        source:ModelInformationSource::Acp,capabilities:BTreeMap::new(),capability_source:None,
        acp_prompt_capabilities:Some(AcpPromptOverview{text:caps.text,image:caps.image,audio:caps.audio,embedded_context:caps.embedded_resource}),
        price_info:vec![],offer_id:None,catalog_reference:None,catalog_long_decode:None,
    })
}
/// No filesystem, catalog, prices or provider identity is inferred from ACP.
pub fn model_overview(profile:&AgentProfile,status:Option<&SessionStatus>)->Option<AgentModelOverview>{
    actual_overview(profile,status)
}
fn reference_shell(model:Option<String>)->AgentModelOverview{
    AgentModelOverview{model,context_window:None,context_source:None,max_input_tokens:None,
        max_input_source:None,max_output_tokens:None,max_output_source:None,source:ModelInformationSource::CatalogReference,
        capabilities:BTreeMap::new(),capability_source:None,acp_prompt_capabilities:None,price_info:vec![],offer_id:None,catalog_reference:None,catalog_long_decode:None}
}
fn overlay_reference(out:&mut AgentModelOverview,context:Option<u64>,max_input:Option<u64>,max_output:Option<u64>,capabilities:BTreeMap<String,bool>){
    let reference=ModelInformationSource::CatalogReference;
    if out.source==ModelInformationSource::Acp{
        out.source=ModelInformationSource::AcpWithCatalogReference;
    }
    if out.context_window.is_none(){out.context_window=context;out.context_source=context.map(|_|reference);}
    // No actual ACP max-input or max-output negotiated field in this host.
    if out.max_input_tokens.is_none(){out.max_input_tokens=max_input;out.max_input_source=max_input.map(|_|reference);}
    if out.max_output_tokens.is_none(){out.max_output_tokens=max_output;out.max_output_source=max_output.map(|_|reference);}
    out.capability_source=(!capabilities.is_empty()).then_some(reference);
    out.capabilities=capabilities;
}

/// Display labels from the validated catalog, not arbitrary ACP selectors.
pub fn public_catalog_label(value:&str)->bool{
    !value.is_empty()&&value.len()<=128&&value.trim()==value&&crate::execution_result_guard::ResultGuard::default().check_bytes(value.as_bytes()).is_ok()&&value.chars().all(|c|c.is_ascii_alphanumeric()||matches!(c,' '|'-'|'_'|'.'|'('|')'|'+'|'&'|'\u{00C0}'..='\u{00D6}'|'\u{00D8}'..='\u{00F6}'|'\u{00F8}'..='\u{017F}'|'\u{3041}'..='\u{3096}'|'\u{30A1}'..='\u{30FA}'|'\u{3400}'..='\u{4DBF}'|'\u{4E00}'..='\u{9FFF}'|'\u{AC00}'..='\u{D7A3}'))
}
pub fn public_catalog_provider_id(value:&str)->bool{
    !value.is_empty()&&value.len()<=128&&value.as_bytes()[0].is_ascii_alphanumeric()&&crate::execution_result_guard::ResultGuard::default().check_bytes(value.as_bytes()).is_ok()&&
        value.bytes().all(|c|c.is_ascii_lowercase()||c.is_ascii_digit()||matches!(c,b'-'|b'_'|b'.'))
}
/// Only the known public service endpoints in the reference catalog are
/// exposed. A new or locally configured/private URL is never guessed to be
/// public from syntax, and is not fetched/resolved. Extend this verified map
/// when adding new official public catalog deployments.
pub fn public_catalog_endpoint(provider_id:&str,base_url:&str)->bool{
    match provider_id{
        "openai"|"openai-audio"|"openai-realtime"=>base_url=="https://api.openai.com/v1",
        "google"=>base_url=="https://generativelanguage.googleapis.com/v1beta",
        "anthropic"=>base_url=="https://api.anthropic.com",
        "deepseek"=>base_url=="https://api.deepseek.com",
        "deepseek-anthropic"=>base_url=="https://api.deepseek.com/anthropic",
        _=>false,
    }
}
fn reference_price(p:litshop_model_catalog::Price,provider:&litshop_model_catalog::Provider)->ModelPriceInfo{
    ModelPriceInfo{meter:p.meter,rate_micros_per_million_tokens:p.rate_micros_per_million_tokens,
        currency:provider.currency.clone(),timezone:provider.timezone.clone(),read_basis:provider.read_basis,
        context_min_tokens:p.context_min_tokens,context_max_tokens_exclusive:p.context_max_tokens_exclusive,
        time_start_minute:p.time_start_minute,time_end_minute:p.time_end_minute,weekday_mask:p.weekday_mask,
        source:ModelInformationSource::CatalogReference}
}
const SAFE_REFERENCE_NUMBER:u64=9_007_199_254_740_991;
fn safe_long_decode(v:Option<LongDecodeOutputReference>)->Option<LongDecodeOutputReference>{
    v.filter(|r|r.default_max_output_tokens<=SAFE_REFERENCE_NUMBER&&r.conditional_max_output_tokens<=SAFE_REFERENCE_NUMBER&&r.shared_context_tokens.is_none_or(|n|n<=SAFE_REFERENCE_NUMBER))
}
fn catalog_reference(page:litshop_model_catalog::CatalogReferencePage)->ModelCatalogReference {
    let label=|value:&str|public_catalog_label(value).then(||value.to_owned());
    let mut truncated=page.truncated;
    let mut offers=Vec::new();
    if let Some(model)=page.model.as_ref(){
        for entry in page.offers{
            let provider=&entry.provider;let offer=entry.offer;
            if !public_catalog_provider_id(&provider.id){truncated=true;continue}
            let mut prices_truncated=entry.prices_truncated;
            let mut price_info=Vec::new();
            for p in entry.prices{
                // Do not turn an unrepresentably large interval into a
                // different tier when bridging to JS numbers.
                if p.context_min_tokens.is_some_and(|n|n>SAFE_REFERENCE_NUMBER)||p.context_max_tokens_exclusive.is_some_and(|n|n>SAFE_REFERENCE_NUMBER){
                    prices_truncated=true;continue
                }
                let mut row=reference_price(p,provider);
                if row.rate_micros_per_million_tokens.is_some_and(|n|n>SAFE_REFERENCE_NUMBER){row.rate_micros_per_million_tokens=None}
                price_info.push(row);
            }
            truncated|=prices_truncated;
            let limits=litshop_model_catalog::reference_output_limits(model,Some(&offer));
            offers.push(ModelCatalogOfferReference{provider_id:provider.id.clone(),provider_name:label(&provider.name),
                public_base_url:provider.base_url.as_ref().filter(|url|public_catalog_endpoint(&provider.id,url)).cloned(),
                api_model_id:offer.api_model_id,context_window:offer.context_override.or(model.context_window).filter(|n|*n<=SAFE_REFERENCE_NUMBER),
                max_input_tokens:offer.input_override.or(model.max_input).filter(|n|*n<=SAFE_REFERENCE_NUMBER),
                max_output_tokens:limits.ordinary.filter(|n|*n<=SAFE_REFERENCE_NUMBER),
                capability_overrides:catalog_capabilities(&offer.capabilities),price_info,prices_truncated,catalog_long_decode:safe_long_decode(limits.long_decode)});
        }
    }
    ModelCatalogReference{model_vendor:page.model.as_ref().and_then(|m|label(&m.vendor)),
        model_name:page.model.as_ref().and_then(|m|label(&m.name)),ambiguous:page.ambiguous,truncated,offers}
}
/// Exact case-sensitive catalog match to a single canonical model only. Many
/// commercial offers may refer to that model; none identifies this ACP peer's
/// actual endpoint or tariff. The directory only fills missing observations.
/// Errors should hide the reference metadata; callers can use model_overview
/// directly without blocking ACP or settings.
pub fn model_overview_with_catalog(profile:&AgentProfile,status:Option<&SessionStatus>,catalog:Option<&Catalog>)->anyhow::Result<Option<AgentModelOverview>>{
    let actual=actual_overview(profile,status);
    let selected=selected_public_model(profile,status);
    let Some((catalog,selected))=catalog.zip(selected.as_ref())else{return Ok(actual)};
    let Some(page)=catalog.reference_candidates(selected,litshop_model_catalog::MAX_REFERENCE_ROWS)?else{return Ok(actual)};
    let mut out=actual.unwrap_or_else(||reference_shell(Some(selected.clone())));
    if let Some(reference)=page.model.as_ref(){
        let limits=litshop_model_catalog::reference_output_limits(reference,None);
        overlay_reference(&mut out,reference.context_window.filter(|n|*n<=SAFE_REFERENCE_NUMBER),reference.max_input.filter(|n|*n<=SAFE_REFERENCE_NUMBER),limits.ordinary.filter(|n|*n<=SAFE_REFERENCE_NUMBER),catalog_capabilities(&reference.capabilities));
        out.catalog_long_decode=safe_long_decode(limits.long_decode);
    }else if out.source==ModelInformationSource::Acp{out.source=ModelInformationSource::AcpWithCatalogReference;}
    out.catalog_reference=Some(catalog_reference(page));
    Ok(Some(out))
}

/// A host-only owner review token for a specific offer, separate from an
/// automatic intrinsic model match. No profile mutation, provider credential
/// access, network activity or parameter/permission grant is possible here.
/// Until a frontend explicitly implements this owner flow, no offer/price is
/// included in either profile_rows or ordinary model_overview.
pub struct ReviewedModelOffer {
    profile_id:String,profile_revision:u64,selection:String,live_identity:Option<(String,u64)>,
    overview:litshop_model_catalog::ModelOverview,
}
fn live_identity(profile:&AgentProfile,status:Option<&SessionStatus>)->Option<(String,u64)>{
    live_status(profile,status).map(|s|(s.session_epoch.clone(),s.config_revision))
}
pub fn prepare_model_offer_reference(profile:&AgentProfile,status:Option<&SessionStatus>,catalog:&Catalog,provider_id:&str,api_model_id:&str)->anyhow::Result<ReviewedModelOffer>{
    let selection=selected_public_model(profile,status).ok_or_else(||anyhow::anyhow!("Current public model selection unavailable"))?;
    anyhow::ensure!(selection==api_model_id,"Reviewed offer must match the exact selected model ID");
    let overview=catalog.resolve(provider_id,api_model_id)?.ok_or_else(||anyhow::anyhow!("Reviewed model offer unavailable"))?;
    Ok(ReviewedModelOffer{profile_id:profile.id.clone(),profile_revision:profile.revision,
        selection,live_identity:live_identity(profile,status),overview})
}
pub fn model_overview_with_reviewed_offer(profile:&AgentProfile,status:Option<&SessionStatus>,catalog:&Catalog,review:ReviewedModelOffer,owner_confirmed:bool)->anyhow::Result<Option<AgentModelOverview>>{
    if !owner_confirmed{return model_overview_with_catalog(profile,status,Some(catalog));}
    anyhow::ensure!(review.profile_id==profile.id&&review.profile_revision==profile.revision&&
        selected_public_model(profile,status).as_deref()==Some(review.selection.as_str())&&
        live_identity(profile,status)==review.live_identity,"Model selection or session changed; review again");
    let current=catalog.resolve(&review.overview.offer.provider_id,&review.selection)?
        .ok_or_else(||anyhow::anyhow!("Reviewed model offer unavailable"))?;
    anyhow::ensure!(current==review.overview,"Model offer changed; review again");
    let mut out=actual_overview(profile,status).unwrap_or_else(||reference_shell(Some(review.selection)));
    let mut capabilities=catalog_capabilities(&current.model.capabilities);
    capabilities.extend(catalog_capabilities(&current.offer.capabilities));
    let limits=litshop_model_catalog::reference_output_limits(&current.model,Some(&current.offer));
    overlay_reference(&mut out,current.context_window(),current.max_input(),limits.ordinary,capabilities);
    out.catalog_long_decode=safe_long_decode(limits.long_decode);
    out.offer_id=Some(ModelOfferIdentity{provider_id:current.offer.provider_id.clone(),api_model_id:current.offer.api_model_id.clone()});
    out.price_info=current.prices.into_iter().map(|p|reference_price(p,&current.provider)).collect();
    Ok(Some(out))
}

fn template(value:ResearchTemplate)->&'static str{match value{
    ResearchTemplate::None=>"none",ResearchTemplate::DeepRead=>"deep_read",ResearchTemplate::Review=>"review",
    ResearchTemplate::Evidence=>"evidence",ResearchTemplate::Methods=>"methods",ResearchTemplate::Gaps=>"gaps",
    ResearchTemplate::Verify=>"verify",ResearchTemplate::Synthesis=>"synthesis",ResearchTemplate::Reproduce=>"reproduce",
}}
/// Load only the caller-reviewed fixed device settings path. Project route
/// mode and assignment precedence; never resolve/probe a route, expose an
/// endpoint, bypass list, environment value or proxy credential.
pub fn network_rows(registry:&AgentRegistry,path:&std::path::Path)->anyhow::Result<std::collections::BTreeMap<String,NetworkSummary>>{
    use litshop_network::{ProxyManager,ProxyRoute,ProxyTarget};
    let routes=ProxyManager::load(path)?;
    Ok(registry.profiles.iter().map(|p|{
        let target=ProxyTarget::Agent(p.id.clone());
        let source=if routes.routes().contains_key(&target){"profile"}
            else if routes.routes().contains_key(&ProxyTarget::AgentDefault){"agent_default"}
            else if routes.routes().contains_key(&ProxyTarget::Default){"application_default"}else{"default"};
        let mode=match routes.route(&target){ProxyRoute::Direct=>"direct",ProxyRoute::System=>"system",ProxyRoute::Explicit{..}=>"explicit"};
        (p.id.clone(),NetworkSummary{mode,source})
    }).collect())
}

/// Keeps provider/model observations distinct from declared configuration.
/// A managed pin identifies the declared provider; an arbitrary executable
/// basename does not. This projection neither reads nor returns its path.
/// The caller may separately present actual negotiated model/thinking/caps
/// only with an independently held session receipt.
pub fn profile_rows(registry:&AgentRegistry)->anyhow::Result<Vec<AgentProfileRow>>{
    profile_rows_with_catalog(registry,None)
}
pub fn profile_rows_with_catalog(registry:&AgentRegistry,catalog:Option<&Catalog>)->anyhow::Result<Vec<AgentProfileRow>>{
    registry.validate()?;
    // The native settings protocol returns one bounded profile page. Avoid
    // multiplying a 64-row reference view by every configured profile.
    let mut reference_bytes=64*1024usize;
    registry.profiles.iter().map(|profile|{
        let (model_configured,model)=saved_model_choice(profile);
        let (thinking_configured,thinking)=saved_thinking_choice(profile);
        let mut model_overview=model_overview_with_catalog(profile,None,catalog)?;
        if let Some(reference)=model_overview.as_mut().and_then(|v|v.catalog_reference.as_mut()){
            let length=serde_json::to_vec(reference)?.len();
            if length>reference_bytes{
                if !reference.offers.is_empty(){reference.offers.clear();reference.truncated=true;}
            }else{reference_bytes-=length;}
        }
        Ok(AgentProfileRow{
        id:profile.id.clone(),revision:profile.revision,name:profile.name.clone(),
        enabled:profile.enabled,
        // Eligibility remains a configured preference even for a disabled
        // profile. Do not silently rewrite saved role selections.
        roles:crate::agent_profiles::AgentRoles::ALL.into_iter().filter(|role|profile.roles.allows(*role)).collect(),
        provider:profile.managed_pin.as_ref().and_then(|pin|builtin_agent_catalog().into_iter().find(|entry|entry.kind==pin.kind).map(|entry|entry.id.to_owned())),
        context_budget:profile.context_budget.0.map(|n|n.get()),
        transport:profile.research_transport,
        tool_count:profile.tool_ceiling().len(),
        policies:profile.approval_policies,
        require_os_isolation:profile.require_os_isolation,
        os_isolation_available:crate::agent_profiles::AgentProfile::os_isolation_available(),
        model,thinking,model_configured,thinking_configured,
        model_overview,
        connection:ConnectionSummary{
            kind:if profile.managed_pin.is_some(){"managed"}else{"custom"},timeout_seconds:profile.timeout_seconds,
            working_directory:if profile.cwd.is_some(){"configured"}else{"temporary"},environment_ref_count:profile.environment_refs.len(),
            persistent_auth:profile.persistent_auth_home,require_os_isolation:profile.require_os_isolation,
            os_isolation_available:AgentProfile::os_isolation_available(),
        },
        prompt:PromptSummary{template:template(profile.research_template),custom_configured:!profile.custom_prompt.trim().is_empty()},
    })}).collect()
}

// Preferences and grants are never merged. This is a read-only projection
// for the owner settings view. Only the actual host may attach edit controls
// after separately verifying the exact current session/workspace lease. In
// particular, a requested Execute checkbox does not claim an MXC backend.
#[derive(Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub struct WorkspacePolicyRow {
    pub operation:&'static str,
    pub inside:bool,
    pub outside:bool,
    pub inside_editable:bool,
    pub outside_editable:bool,
    #[serde(skip_serializing_if="Option::is_none")]
    pub effective_inside:Option<bool>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub mode:Option<ApprovalMode>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub reviewer_available:Option<bool>,
}
/// When no actual saved/selected session policy is present, return None.
/// Legacy restored sessions must supply legacy(), not new_session().
pub fn workspace_policy_rows(policy:Option<WorkspaceAccessPolicy>,profile:Option<ApprovalPolicies>)->Option<Vec<WorkspacePolicyRow>>{
    let policy=policy?;
    let row=|operation,inside,outside,mode,effective_inside|WorkspacePolicyRow{
        operation,inside,outside,inside_editable:false,outside_editable:false,
        effective_inside,mode,reviewer_available:mode.map(|_|false),
    };
    Some(vec![
        row("read",policy.inside.read,policy.outside.read,None,None),
        row("edit",policy.inside.write,policy.outside.write,profile.map(|p|p.for_reviewed_workspace(Some(policy)).edit),None),
        // At this source revision, no native isolated program-run backend
        // is admitted by the runtime. Keep the preference but no false grant.
        row("execute",policy.inside.execute,policy.outside.execute,profile.map(|p|p.execute),Some(false)),
    ])
}

/// Exact owner-reviewed role preference mutation using the existing registry,
/// not a second profile/settings persistence store. The local owner host
/// creates this from its trusted registry path; the webview must never supply
/// that path. A role is routing eligibility only, not an active tool grant.
pub struct PreparedRoleChange {
    path:std::path::PathBuf,
    before:AgentRegistry,
    profile_id:String,
    profile_revision:u64,
    role:AgentRoleKind,
    enabled:bool,
}
impl PreparedRoleChange {
    pub fn prepare(path:&std::path::Path,profile_id:&str,expected_revision:u64,role:AgentRoleKind,enabled:bool)->anyhow::Result<Self>{
        use anyhow::{Context,ensure};
        let before=AgentRegistry::load(path)?;
        let current=before.profiles.iter().find(|p|p.id==profile_id).context("Agent profile is unavailable")?;
        ensure!(current.revision==expected_revision&&current.roles.allows(role)!=enabled,"Stale or unchanged role preference");
        Ok(Self{path:path.to_owned(),before,profile_id:profile_id.into(),profile_revision:expected_revision,role,enabled})
    }
    pub fn role(&self)->AgentRoleKind{self.role}
    pub fn enabled(&self)->bool{self.enabled}
    pub fn matches_registry(&self,registry:&AgentRegistry)->bool{self.before.profiles==registry.profiles&&self.before.default_id==registry.default_id}
    pub fn profile_id(&self)->&str{&self.profile_id}
    pub fn profile_revision(&self)->u64{self.profile_revision}
    pub fn profile_name(&self)->&str{
        &self.before.profiles.iter().find(|p|p.id==self.profile_id).expect("prepared exact profile").name
    }
    /// Consumes the reviewed request. A denial writes nothing. A profile in
    /// use, expired snapshot, or changed catalog is never silently rebound.
    /// Active/other project roles and ceilings are not rewritten.
    pub fn confirm(self,owner_confirmed:bool)->anyhow::Result<Option<AgentRegistry>>{
        use anyhow::{Context,ensure};
        if !owner_confirmed{return Ok(None)}
        let _lease=crate::agent_profiles::ProfileUseLease::exclusive(&self.path,&self.profile_id)?;
        let mut current=AgentRegistry::load(&self.path)?;
        ensure!(current.profiles==self.before.profiles&&current.default_id==self.before.default_id,"Agent registry changed; review again");
        let mut profile=current.profiles.iter().find(|p|p.id==self.profile_id).cloned().context("Agent profile removed")?;
        ensure!(profile.revision==self.profile_revision,"Stale agent profile revision");
        profile.roles.set(self.role,self.enabled);
        profile.revision=profile.revision.checked_add(1).context("Agent profile revision overflow")?;
        current.update(profile,self.profile_revision)?;
        current.save(&self.path)?;
        Ok(Some(current))
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::agent_profiles::{AgentProfile,AgentRoles};
    use std::path::PathBuf;
    #[test]
    fn actual_registry_projection_only_contains_preference_metadata()->anyhow::Result<()>{
        let program=if cfg!(windows){PathBuf::from(r"C:\private\agent.exe")}else{PathBuf::from("/private/agent")};
        let mut profile=AgentProfile::new("Owner agent".into(),program)?;
        profile.roles=AgentRoles::legacy();
        profile.context_budget=crate::agent_runtime_options::ContextBudget::parse("128k")?;
        profile.custom_prompt="PRIVATE_SYSTEM_PROMPT".into();
        let mut registry=AgentRegistry::default();registry.insert(profile)?;
        let row=serde_json::to_value(profile_rows(&registry)?)?;
        let data=row.to_string();
        assert!(!data.contains("private")&&!data.contains("PRIVATE_SYSTEM_PROMPT")&&!data.contains("program")&&!data.contains("configChoices")&&!data.contains("provider")&&!data.contains("\"model\""));
        assert_eq!(row[0]["contextBudget"],128000);
        assert_eq!(row[0]["roles"],serde_json::json!(["coordinator","executor","reviewer","translator","assistant","researcher"]));
        Ok(())
    }
    #[test]
    fn saved_categories_redact_opaque_options_and_route_endpoints()->anyhow::Result<()>{
        use crate::agent_profiles::ProfileChoice;
        use litshop_network::{ProxyManager,ProxyRoute,ProxyTarget};
        let temp=tempfile::tempdir()?;
        let mut p=AgentProfile::new("Owner agent".into(),std::env::current_exe()?)?;
        p.cwd=Some(temp.path().join("PRIVATE_WORKSPACE"));
        p.environment_refs=vec!["PRIVATE_TOKEN_NAME".into()];p.persistent_auth_home=true;p.require_os_isolation=true;
        p.research_template=ResearchTemplate::Verify;p.custom_prompt="PRIVATE_PROMPT_BODY".into();
        p.config_choices=vec![
            ProfileChoice{id:"model".into(),value:ConfigValue::Select("gpt-5.2-codex".into())},
            ProfileChoice{id:"reasoning_effort".into(),value:ConfigValue::Select("high".into())},
            ProfileChoice{id:"custom".into(),value:ConfigValue::Select("PRIVATE_OPTION".into())},
        ];
        let mut registry=AgentRegistry::default();registry.insert(p.clone())?;
        let rows=profile_rows(&registry)?;
        let json=serde_json::to_value(&rows)?;
        assert_eq!(json[0]["model"],"gpt-5.2-codex");assert_eq!(json[0]["thinking"],"high");
        assert_eq!(json[0]["connection"]["workingDirectory"],"configured");
        assert_eq!(json[0]["connection"]["environmentRefCount"],1);
        assert_eq!(json[0]["prompt"]["template"],"verify");
        assert_eq!(json[0]["prompt"]["customConfigured"],true);
        assert!(!json.to_string().contains("PRIVATE_"));
        registry.profiles[0].config_choices[0].value=ConfigValue::Select("/private/opaque-model".into());
        registry.profiles[0].config_choices[1].value=ConfigValue::Select("custom-secret-effort".into());
        let row=profile_rows(&registry)?.pop().unwrap();
        assert!(row.model_configured&&row.thinking_configured&&row.model.is_none()&&row.thinking.is_none());
        assert!(!public_model_label("gpt-sk-private-token")&&!public_model_label("gpt-00000000000000"));
        let path=temp.path().join("network-routes.json");
        let mut proxy=ProxyManager::default();
        proxy.set_route(ProxyTarget::Default,ProxyRoute::System)?;
        proxy.set_route(ProxyTarget::Agent(p.id.clone()),ProxyRoute::Explicit{endpoint:"http://private-proxy.example:8080".into(),bypass:vec![]})?;
        proxy.save(&path)?;
        let routes=network_rows(&registry,&path)?;
        assert_eq!(routes[&p.id].mode,"explicit");assert_eq!(routes[&p.id].source,"profile");
        assert!(!serde_json::to_string(&routes)?.contains("private-proxy"));
        std::fs::write(&path,"invalid PRIVATE_ROUTE")?;
        assert!(network_rows(&registry,&path).is_err());
        Ok(())
    }
    fn live_model_fixture(profile:&AgentProfile,state:&serde_json::Value,caps:&serde_json::Value)->SessionStatus{
        use crate::acp_sessions::{SessionBinding,SessionUsageSnapshot};
        use crate::agent_telemetry::{ContextUsage,CumulativeUsage};
        use std::sync::Arc;
        SessionStatus{
            local_id:"local-owner".into(),session_epoch:"exact-test-epoch".into(),
            binding:SessionBinding{profile_id:profile.id.clone(),profile_revision:profile.revision,executable_sha256:"0".repeat(64),
                auxiliary_fingerprint:None,cwd_fingerprint:None,managed:None},
            phase:SessionPhase::Ready,active_turn:None,completed_turn:None,started_turn_count:Some(0),cumulative_tool_calls:Some(0),
            remote_id:None,error:None,connection_failure:None,updates_truncated:false,
            negotiated:Some(Arc::new(NegotiatedCapabilities::from_attach(caps,state,0))),
            transport_observation:Some(crate::transport_probe::ObservedToolCapabilities::from_initialize(caps)),
            config_revision:1,cache_reuse_warning_revision:None,runtime_revision:1,config_pending:false,quota_pending:false,supports_account_quota:false,
            usage:Arc::new(SessionUsageSnapshot{context:Some(ContextUsage{used:42,size:128_000,breakdown:None,cost:None,cumulative:CumulativeUsage::Unchanged}),..Default::default()}),
            host_context_budget:profile.context_budget,turn_statistics:None,last_turn_telemetry:None,
            telemetry_persist_failed:false,transcript_persist_failed:false,runtime_error:None,
        }
    }
    #[test]
    fn saved_exact_model_selection_aliases_resolve_reference_and_live_model_wins()->anyhow::Result<()>{
        use crate::agent_profiles::ProfileChoice;
        use serde_json::json;
        let catalog=Catalog::bundled_reference()?;
        let temp=tempfile::tempdir()?;
        for id in ["modelSelection","model_selection"]{
            let mut profile=AgentProfile::new("Owner model fixture".into(),std::env::current_exe()?)?;
            profile.config_choices=vec![ProfileChoice{id:id.into(),value:ConfigValue::Select("gemini-4-carbon".into())}];
            let mut registry=AgentRegistry::default();registry.insert(profile)?;
            let path=temp.path().join(id).join("agents.json");
            registry.save(&path)?;
            let mut registry=AgentRegistry::load(&path)?;
            let row=profile_rows_with_catalog(&registry,Some(&catalog))?.pop().unwrap();
            assert!(row.model_configured);assert_eq!(row.model.as_deref(),Some("gemini-4-carbon"));
            let overview=row.model_overview.unwrap();
            assert_eq!(overview.context_window,Some(1_048_576));
            assert_eq!(overview.max_output_tokens,Some(65_536));
            assert_eq!(overview.source,ModelInformationSource::CatalogReference);
            assert!(overview.offer_id.is_none()&&overview.price_info.is_empty()&&overview.acp_prompt_capabilities.is_none());

            let profile=&registry.profiles[0];
            let status=live_model_fixture(profile,&json!({"configOptions":[{"id":id,"name":"Model","type":"select",
                "currentValue":"gpt-6.3-astra","options":[{"value":"gpt-6.3-astra","name":"Astra"}]}]}),&json!({}));
            let actual=model_overview_with_catalog(profile,Some(&status),Some(&catalog))?.unwrap();
            assert_eq!(actual.model.as_deref(),Some("gpt-6.3-astra"));
            assert_eq!(actual.context_window,Some(128_000));
            assert_eq!(actual.context_source,Some(ModelInformationSource::Acp));
            assert!(actual.offer_id.is_none()&&actual.price_info.is_empty());
            // A fresh but private/opaque negotiated selector may not fall
            // back to the saved public model, even with a matching catalog.
            let opaque=live_model_fixture(profile,&json!({"configOptions":[{"id":id,"name":"Model","type":"select",
                "currentValue":"/private/opaque-model","options":[{"value":"/private/opaque-model","name":"Private choice"}]}]}),&json!({}));
            let unknown=model_overview_with_catalog(profile,Some(&opaque),Some(&catalog))?.unwrap();
            assert!(unknown.model.is_none()&&unknown.catalog_reference.is_none());

            registry.profiles[0].config_choices.push(ProfileChoice{id:"model_id".into(),value:ConfigValue::Select("gpt-6.3-astra".into())});
            let ambiguous=profile_rows_with_catalog(&registry,Some(&catalog))?.pop().unwrap();
            assert!(ambiguous.model_configured&&ambiguous.model.is_none()&&ambiguous.model_overview.is_none());
            registry.profiles[0].config_choices.pop();
            registry.profiles[0].config_choices[0].value=ConfigValue::Select("/private/opaque-model".into());
            let opaque=profile_rows_with_catalog(&registry,Some(&catalog))?.pop().unwrap();
            assert!(opaque.model_configured&&opaque.model.is_none()&&opaque.model_overview.is_none());
            assert!(!serde_json::to_string(&opaque)?.contains("/private/"));
        }
        Ok(())
    }
    #[test]
    fn actual_acp_model_projection_never_guesses_provider_limits_or_transport()->anyhow::Result<()>{
        use crate::agent_profiles::ProfileChoice;
        use serde_json::json;
        let mut profile=AgentProfile::new("Owner agent".into(),std::env::current_exe()?)?;
        profile.context_budget=crate::agent_runtime_options::ContextBudget::parse("256k")?;
        profile.config_choices=vec![ProfileChoice{id:"model".into(),value:ConfigValue::Select("gpt-4.1".into())}];
        let state=json!({"configOptions":[{"id":"model","category":"model","name":"Model","type":"select",
            "currentValue":"gpt-5.2-codex","options":[{"value":"gpt-5.2-codex","name":"Current"}]}]});
        let mut status=live_model_fixture(&profile,&state,&json!({"promptCapabilities":{"image":false,"audio":true}}));
        let actual=model_overview(&profile,Some(&status)).unwrap();
        assert_eq!(actual.model.as_deref(),Some("gpt-5.2-codex"));
        assert_eq!(actual.context_window,Some(128_000));assert_eq!(actual.context_source,Some(ModelInformationSource::Acp));
        assert_eq!(actual.source,ModelInformationSource::Acp);
        assert_eq!(actual.max_input_tokens,None);assert_eq!(actual.max_output_tokens,None);
        assert!(actual.offer_id.is_none()&&actual.price_info.is_empty()&&actual.capabilities.is_empty());
        assert_eq!(actual.acp_prompt_capabilities,Some(AcpPromptOverview{text:true,image:false,audio:true,embedded_context:false}));
        status.config_pending=true;
        let pending=model_overview(&profile,Some(&status)).unwrap();
        assert!(pending.model.is_none()&&pending.context_window.is_none());
        status.config_pending=false;status.binding.profile_revision+=1;
        assert!(model_overview(&profile,Some(&status)).is_none());
        status.binding.profile_revision=profile.revision;status.phase=SessionPhase::Closed;
        assert!(model_overview(&profile,Some(&status)).is_none());
        let opaque=live_model_fixture(&profile,&json!({"models":{"currentModelId":"/private/account/model"}}),&json!({}));
        let actual=model_overview(&profile,Some(&opaque)).unwrap();
        assert!(actual.model.is_none(),"never substitute saved gpt-4.1 for an unknown current ACP value");
        assert!(!serde_json::to_string(&actual)?.contains("/private/"));
        let conflict=live_model_fixture(&profile,&json!({"models":{"currentModelId":"gpt-4.1"},
            "configOptions":[{"id":"model","name":"Model","type":"select","currentValue":"gpt-5.2-codex",
            "options":[{"value":"gpt-5.2-codex","name":"Current"}]}]}),&json!({}));
        assert!(model_overview(&profile,Some(&conflict)).unwrap().model.is_none());
        assert!(model_overview(&profile,None).is_none(),"saved byte budget and model ID alone do not negotiate anything");
        assert!(public_model_label("claude-sonnet-4-20250514")&&!public_model_label("gpt-00000000000000"));
        for public in ["gpt-6.2-sol","gemini-4-carbon","gemini-4-neon","gemini-helium","claude-fable-5-2","gpt-transcribe","gpt-realtime-2.1-mini","gemini-3.8-flash-tts"]{assert!(public_model_label(public),"{public}");}
        Ok(())
    }
    #[test]
    fn acp_actual_context_wins_and_reference_capabilities_are_not_transport(){
        use serde_json::json;
        let mut overview=reference_shell(Some("gpt-4.1".into()));
        overview.source=ModelInformationSource::Acp;
        overview.context_window=Some(64_000);overview.context_source=Some(ModelInformationSource::Acp);
        overview.acp_prompt_capabilities=Some(AcpPromptOverview{text:true,image:false,audio:false,embedded_context:false});
        overlay_reference(&mut overview,Some(1_000_000),None,Some(32_000),catalog_capabilities(&json!({
            "image_input":true,"audio_input":null,"reasoning":false,"unknown":"not a display value"
        })));
        assert_eq!(overview.source,ModelInformationSource::AcpWithCatalogReference);
        assert_eq!(overview.context_window,Some(64_000));assert_eq!(overview.context_source,Some(ModelInformationSource::Acp));
        assert_eq!(overview.max_output_tokens,Some(32_000));assert_eq!(overview.max_output_source,Some(ModelInformationSource::CatalogReference));
        assert_eq!(overview.max_input_tokens,None);
        assert_eq!(overview.capabilities,BTreeMap::from([("image_input".into(),true),("reasoning".into(),false)]));
        assert!(!overview.acp_prompt_capabilities.unwrap().image);
        assert!(overview.offer_id.is_none()&&overview.price_info.is_empty());
    }
    #[test]
    fn gemini_reference_output_ordinary_conditional_and_actual_acp_context_are_distinct()->anyhow::Result<()>{
        use crate::agent_profiles::ProfileChoice;
        use serde_json::json;
        let catalog=Catalog::bundled_reference()?;
        for id in ["gemini-4-carbon","gemini-4-neon","gemini-helium"]{
            let mut profile=AgentProfile::new("Gemini fixture".into(),std::env::current_exe()?)?;
            profile.config_choices=vec![ProfileChoice{id:"model".into(),value:ConfigValue::Select(id.into())}];
            let expected=LongDecodeOutputReference{default_max_output_tokens:65_536,conditional_max_output_tokens:1_048_576,shared_context_tokens:Some(1_048_576)};
            let view=model_overview_with_catalog(&profile,None,Some(&catalog))?.unwrap();
            assert_eq!(view.context_window,Some(1_048_576));assert_eq!(view.max_output_tokens,Some(65_536));
            assert_eq!(view.catalog_long_decode.as_ref(),Some(&expected));assert_eq!(view.max_output_source,Some(ModelInformationSource::CatalogReference));
            let google=view.catalog_reference.as_ref().unwrap().offers.iter().find(|v|v.provider_id=="google").unwrap();
            assert_eq!(google.max_output_tokens,Some(65_536));assert_eq!(google.catalog_long_decode.as_ref(),Some(&expected));assert!(view.offer_id.is_none());
            let status=live_model_fixture(&profile,&json!({"models":{"currentModelId":id}}),&json!({}));
            let live=model_overview_with_catalog(&profile,Some(&status),Some(&catalog))?.unwrap();
            assert_eq!(live.context_window,Some(128_000));assert_eq!(live.context_source,Some(ModelInformationSource::Acp));
            assert_eq!(live.max_output_tokens,Some(65_536));assert_eq!(live.catalog_long_decode.as_ref(),Some(&expected));
            let exact=prepare_model_offer_reference(&profile,Some(&status),&catalog,"google",id)?;
            let exact=model_overview_with_reviewed_offer(&profile,Some(&status),&catalog,exact,true)?.unwrap();
            assert_eq!(exact.context_window,Some(128_000));assert_eq!(exact.max_output_tokens,Some(65_536));assert_eq!(exact.catalog_long_decode.as_ref(),Some(&expected));
            // Future actual ACP max-output facts must likewise take priority.
            let mut observed=live.clone();observed.max_output_tokens=Some(4096);observed.max_output_source=Some(ModelInformationSource::Acp);
            overlay_reference(&mut observed,Some(1_048_576),None,Some(65_536),BTreeMap::new());
            assert_eq!(observed.max_output_tokens,Some(4096));assert_eq!(observed.catalog_long_decode.as_ref(),Some(&expected));
        }
        Ok(())
    }
    #[test]
    fn exact_catalog_reference_only_and_reviewed_offer_are_separate()->anyhow::Result<()>{
        use crate::agent_profiles::ProfileChoice;
        use litshop_model_catalog::{CatalogDocument,CatalogMeta,Model,Offer,Provider,Price};
        use serde_json::json;
        let temp=tempfile::tempdir()?;
        let mut catalog=Catalog::open(temp.path().join("fixture.sqlite3"))?;
        let provider=|id:&str|Provider{id:id.into(),name:id.into(),base_url:Some("https://fixture.invalid/private-route".into()),
            protocol:"openai".into(),currency:Some("USD".into()),timezone:Some("UTC".into()),read_basis:Some(ReadTokenBasis::Inclusive),source_url:None};
        let mut doc=CatalogDocument{
            meta:CatalogMeta{schema_version:1,catalog_version:1,generated_at_ms:1,source_url:None},
            models:vec![Model{id:"canonical/model-a".into(),vendor:"Fixture vendor".into(),name:"Fixture Model".into(),family:None,
                context_window:Some(1_000_000),max_input:Some(100_000),max_output:Some(32_000),description:None,
                capabilities:json!({"image_input":true,"reasoning":false,"extra_info":true}),parameters:json!({}),source_url:None}],
            providers:vec![provider("direct"),provider("broker")],
            offers:vec![
                Offer{provider_id:"direct".into(),api_model_id:"gpt-4.1".into(),model_id:"canonical/model-a".into(),context_override:Some(200_000),
                    input_override:Some(80_000),output_override:Some(2048),capabilities:json!({"image_input":false}),parameters:json!({}),source_url:None},
                Offer{provider_id:"broker".into(),api_model_id:"gpt-4.1".into(),model_id:"canonical/model-a".into(),context_override:None,
                    input_override:None,output_override:None,capabilities:json!({}),parameters:json!({}),source_url:None},
            ],
            // Synthetic reference tariff, never a real-provider price claim.
            prices:vec![Price{id:"fixture-price".into(),provider_id:"direct".into(),api_model_id:"gpt-4.1".into(),meter:PriceMeter::Output,
                rate_micros_per_million_tokens:Some(123_456),context_min_tokens:None,context_max_tokens_exclusive:None,
                time_start_minute:None,time_end_minute:None,weekday_mask:None,source_url:Some("https://fixture.invalid/price".into())}],
        };
        catalog.apply_snapshot(None,&doc)?;
        let mut profile=AgentProfile::new("Owner agent".into(),std::env::current_exe()?)?;
        profile.config_choices=vec![ProfileChoice{id:"model".into(),value:ConfigValue::Select("gpt-4.1".into())}];
        let mut registry=AgentRegistry::default();registry.insert(profile.clone())?;
        let static_rows=profile_rows_with_catalog(&registry,Some(&catalog))?;
        let reference=static_rows[0].model_overview.as_ref().unwrap();
        assert_eq!(reference.source,ModelInformationSource::CatalogReference);
        assert_eq!(reference.context_window,Some(1_000_000),"canonical reference, not direct or broker deployment override");
        assert_eq!(reference.max_output_tokens,Some(32_000));
        assert_eq!(reference.capabilities.get("image_input"),Some(&true));
        assert!(!reference.capabilities.contains_key("extra_info"));
        assert!(reference.offer_id.is_none()&&reference.price_info.is_empty()&&reference.acp_prompt_capabilities.is_none());
        let offers=reference.catalog_reference.as_ref().unwrap();
        assert_eq!(offers.model_vendor.as_deref(),Some("Fixture vendor"));
        assert_eq!(offers.offers.len(),2);assert!(!offers.ambiguous&&!offers.truncated);
        let direct=offers.offers.iter().find(|o|o.provider_id=="direct").unwrap();
        assert_eq!(direct.max_output_tokens,Some(2048));
        assert_eq!(direct.price_info[0].rate_micros_per_million_tokens,Some(123_456));
        assert!(offers.offers.iter().all(|o|o.public_base_url.is_none()),"unknown or private route never projected as a public URL");
        assert!(!serde_json::to_string(reference)?.contains("private-route"));
        assert!(public_catalog_label("公开模型 Café カタカナ"));
        assert!(!public_catalog_label("e\u{0301}"));
        assert!(!public_catalog_label("foo\u{202E}"));
        assert!(public_catalog_endpoint("openai","https://api.openai.com/v1"));
        assert!(!public_catalog_endpoint("openai","https://api.openai.com/v1?token=private"));
        assert!(!public_catalog_endpoint("openai","https://127.0.0.1/v1"));
        let status=live_model_fixture(&profile,&json!({"models":{"currentModelId":"gpt-4.1"}}),&json!({"promptCapabilities":{"image":false}}));
        let actual=model_overview_with_catalog(&profile,Some(&status),Some(&catalog))?.unwrap();
        assert_eq!(actual.context_window,Some(128_000));assert_eq!(actual.context_source,Some(ModelInformationSource::Acp));
        assert_eq!(actual.max_output_tokens,Some(32_000));assert_eq!(actual.max_output_source,Some(ModelInformationSource::CatalogReference));
        assert_eq!(actual.acp_prompt_capabilities.as_ref().unwrap().image,false);
        assert!(actual.price_info.is_empty()&&actual.offer_id.is_none());
        let prepare=||prepare_model_offer_reference(&profile,Some(&status),&catalog,"direct","gpt-4.1");
        let denied=model_overview_with_reviewed_offer(&profile,Some(&status),&catalog,prepare()?,false)?.unwrap();
        assert!(denied.offer_id.is_none()&&denied.price_info.is_empty());
        let stale=prepare()?;let mut changed_status=status.clone();changed_status.config_revision+=1;
        assert!(model_overview_with_reviewed_offer(&profile,Some(&changed_status),&catalog,stale,true).is_err());
        let exact=model_overview_with_reviewed_offer(&profile,Some(&status),&catalog,prepare()?,true)?.unwrap();
        assert_eq!(exact.context_window,Some(128_000),"even selected offer cannot overwrite measured ACP context");
        assert_eq!(exact.max_output_tokens,Some(2048));assert_eq!(exact.capabilities.get("image_input"),Some(&false));
        assert_eq!(exact.offer_id.as_ref().unwrap().provider_id,"direct");
        assert_eq!(exact.price_info[0].rate_micros_per_million_tokens,Some(123_456));
        assert!(!serde_json::to_string(&exact)?.contains("https://"),"no endpoint or source URL in the owner projection");
        let _=exact;
        // Add another canonical model under the exact same API model name.
        // Neither a familiar family prefix nor a provider preference can
        // choose one automatically.
        doc.meta.catalog_version=2;
        let mut other=doc.models[0].clone();other.id="canonical/model-b".into();doc.models.push(other);
        doc.offers[1].model_id="canonical/model-b".into();
        catalog.apply_snapshot(Some(1),&doc)?;
        let ambiguous_rows=profile_rows_with_catalog(&registry,Some(&catalog))?;
        let ambiguous=ambiguous_rows[0].model_overview.as_ref().expect("explicit catalog ambiguity marker");
        assert_eq!(ambiguous.source,ModelInformationSource::CatalogReference);
        assert_eq!(ambiguous.model.as_deref(),Some("gpt-4.1"));
        assert!(ambiguous.context_window.is_none()&&ambiguous.context_source.is_none()
            &&ambiguous.max_input_tokens.is_none()&&ambiguous.max_input_source.is_none()
            &&ambiguous.max_output_tokens.is_none()&&ambiguous.max_output_source.is_none()
            &&ambiguous.capabilities.is_empty()&&ambiguous.capability_source.is_none()
            &&ambiguous.acp_prompt_capabilities.is_none()&&ambiguous.catalog_long_decode.is_none()
            &&ambiguous.offer_id.is_none()&&ambiguous.price_info.is_empty());
        let candidates=ambiguous.catalog_reference.as_ref().unwrap();
        assert!(candidates.ambiguous&&!candidates.truncated&&candidates.model_vendor.is_none()
            &&candidates.model_name.is_none()&&candidates.offers.is_empty());
        let still_actual=model_overview_with_catalog(&profile,Some(&status),Some(&catalog))?.unwrap();
        assert_eq!(still_actual.source,ModelInformationSource::AcpWithCatalogReference);
        assert_eq!(still_actual.context_window,Some(128_000));
        assert_eq!(still_actual.context_source,Some(ModelInformationSource::Acp));
        assert_eq!(still_actual.acp_prompt_capabilities,actual.acp_prompt_capabilities);
        assert_eq!(still_actual.catalog_reference.as_ref(),Some(candidates));
        assert!(still_actual.max_input_tokens.is_none()&&still_actual.max_input_source.is_none()
            &&still_actual.max_output_tokens.is_none()&&still_actual.max_output_source.is_none()
            &&still_actual.capabilities.is_empty()&&still_actual.capability_source.is_none()
            &&still_actual.catalog_long_decode.is_none()&&still_actual.price_info.is_empty()&&still_actual.offer_id.is_none());
        Ok(())
    }
    #[test]
    fn policy_projection_does_not_invent_grants_or_legacy_defaults(){
        assert!(workspace_policy_rows(None,None).is_none());
        let old=workspace_policy_rows(Some(WorkspaceAccessPolicy::legacy()),None).unwrap();
        assert!(old.iter().all(|r|!r.inside&&!r.outside&&!r.inside_editable&&!r.outside_editable));
        let new=workspace_policy_rows(Some(WorkspaceAccessPolicy::new_session()),Some(ApprovalPolicies::default())).unwrap();
        assert!(new.iter().all(|r|r.inside&&!r.outside&&!r.inside_editable&&!r.outside_editable));
        assert_eq!(new[2].effective_inside,Some(false));
        assert_eq!(new[0].effective_inside,None);
    }
    #[test]
    fn role_edit_exact_owner_confirmation_and_stale_registry()->anyhow::Result<()>{
        let temp=tempfile::tempdir()?;let path=temp.path().join("profiles.json");
        let mut registry=AgentRegistry::load(&path)?;
        let profile=AgentProfile::new("First".into(),std::env::current_exe()?)?;
        registry.insert(profile.clone())?;registry.save(&path)?;
        let prepare=||PreparedRoleChange::prepare(&path,&profile.id,1,AgentRoleKind::Writer,false);
        let bytes=std::fs::read(&path)?;
        assert!(prepare()?.confirm(false)?.is_none());assert_eq!(std::fs::read(&path)?,bytes);
        let stale=prepare()?;
        let saved=prepare()?.confirm(true)?.unwrap();
        assert_eq!(saved.profiles[0].revision,2);assert!(!saved.profiles[0].roles.writer);
        assert!(saved.profiles[0].roles.reviewer);
        assert_eq!(saved.profiles[0].research_tools,profile.research_tools);
        let after=std::fs::read(&path)?;
        assert!(stale.confirm(true).is_err());assert_eq!(std::fs::read(&path)?,after);
        assert_eq!(AgentRegistry::load(&path)?.profiles,saved.profiles);
        Ok(())
    }

}
