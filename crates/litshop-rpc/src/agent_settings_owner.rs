//! Native local settings authority; separate from the ordinary read-only
//! research/browser lane and metadata writer. No user-supplied path via RPC,
//! no profile command, provider launch, credential reads, or scope changes.
use crate::{roots::RootBinding, *};
use anyhow::Result;
use litshop_plugins::{
    agent_profiles::{AgentRegistry,AgentRoleKind,ResearchTransport},
    agent_settings_projection::{profile_rows,profile_rows_with_catalog,open_existing_model_catalog,network_rows,PreparedRoleChange,
        AgentModelOverview as ProjectedModelOverview,ModelInformationSource,PriceMeter,ReadTokenBasis,Catalog},
    approval_policy::ApprovalMode,
};
use sha2::{Digest,Sha256};
use std::path::Path;
type Wire<T> = std::result::Result<T,RpcError>;

fn missing()->RpcError{RpcError::new(-32070,"Owner agent settings were not enabled at startup")}
fn changed()->RpcError{RpcError::new(-32071,"Agent settings changed or unavailable; refresh the reviewed view")}
fn invalid()->RpcError{RpcError::new(-32602,"Invalid agent settings request")}
fn uuid()->String{uuid::Uuid::new_v4().to_string()}
fn role_to_wire(role:AgentRoleKind)->i32{
    (match role{AgentRoleKind::Coordinator=>AgentSettingsRole::Coordinator,AgentRoleKind::Executor=>AgentSettingsRole::Executor,
        AgentRoleKind::Verifier=>AgentSettingsRole::Verifier,AgentRoleKind::Writer=>AgentSettingsRole::Writer,
        AgentRoleKind::Reviewer=>AgentSettingsRole::Reviewer,AgentRoleKind::Translator=>AgentSettingsRole::Translator,
        AgentRoleKind::Assistant=>AgentSettingsRole::Assistant,AgentRoleKind::Researcher=>AgentSettingsRole::Researcher}) as i32
}
fn wire_to_role(role:i32)->Wire<AgentRoleKind>{
    Ok(match AgentSettingsRole::try_from(role).map_err(|_|invalid())?{
        AgentSettingsRole::Coordinator=>AgentRoleKind::Coordinator,
        AgentSettingsRole::Executor=>AgentRoleKind::Executor,
        AgentSettingsRole::Verifier=>AgentRoleKind::Verifier,
        AgentSettingsRole::Writer=>AgentRoleKind::Writer,
        AgentSettingsRole::Reviewer=>AgentRoleKind::Reviewer,
        AgentSettingsRole::Translator=>AgentRoleKind::Translator,
        AgentSettingsRole::Assistant=>AgentRoleKind::Assistant,
        AgentSettingsRole::Researcher=>AgentRoleKind::Researcher,
        AgentSettingsRole::Unspecified=>return Err(invalid()),
    })
}
fn mode(m:ApprovalMode)->i32{
    (match m{ApprovalMode::Manual=>AgentSettingsApprovalMode::Manual,ApprovalMode::ScopedAuto=>AgentSettingsApprovalMode::ScopedAuto,
        ApprovalMode::Reviewer=>AgentSettingsApprovalMode::Reviewer}) as i32
}
fn transport(t:ResearchTransport)->i32{
    (match t{ResearchTransport::Native=>AgentSettingsTransport::Native,ResearchTransport::Xml=>AgentSettingsTransport::Xml,
        ResearchTransport::Both=>AgentSettingsTransport::Both}) as i32
}
fn model_source(s:ModelInformationSource)->i32{
    (match s{ModelInformationSource::Acp=>AgentModelInformationSource::Acp,
        ModelInformationSource::CatalogReference=>AgentModelInformationSource::CatalogReference,
        ModelInformationSource::AcpWithCatalogReference=>AgentModelInformationSource::AcpWithCatalogReference}) as i32
}
fn model_price_wire(p:litshop_plugins::agent_settings_projection::ModelPriceInfo)->AgentModelPriceInfo{
    AgentModelPriceInfo{
        meter:(match p.meter{PriceMeter::Input=>AgentModelPriceMeter::Input,PriceMeter::Output=>AgentModelPriceMeter::Output,PriceMeter::CacheRead=>AgentModelPriceMeter::CacheRead,PriceMeter::CacheWrite=>AgentModelPriceMeter::CacheWrite}) as i32,
        rate_micros_per_million_tokens:p.rate_micros_per_million_tokens,currency:p.currency,
        read_basis:p.read_basis.map(|v|(match v{ReadTokenBasis::Fresh=>AgentModelReadTokenBasis::Fresh,ReadTokenBasis::Inclusive=>AgentModelReadTokenBasis::Inclusive}) as i32),
        context_min_tokens:p.context_min_tokens,context_max_tokens_exclusive:p.context_max_tokens_exclusive,
        time_start_minute:p.time_start_minute.map(u32::from),time_end_minute:p.time_end_minute.map(u32::from),weekday_mask:p.weekday_mask.map(u32::from),source:model_source(p.source),timezone:p.timezone,
    }
}
fn long_decode_wire(v:litshop_plugins::agent_settings_projection::LongDecodeOutputReference)->AgentModelLongDecodeReference{
    AgentModelLongDecodeReference{default_max_output_tokens:v.default_max_output_tokens,conditional_max_output_tokens:v.conditional_max_output_tokens,shared_context_tokens:v.shared_context_tokens}
}
fn model_overview_wire(value:ProjectedModelOverview)->Option<AgentModelOverview>{
    let result=AgentModelOverview{
        model:value.model,context_window:value.context_window,context_source:value.context_source.map(model_source),
        max_input_tokens:value.max_input_tokens,max_input_source:value.max_input_source.map(model_source),
        max_output_tokens:value.max_output_tokens,max_output_source:value.max_output_source.map(model_source),source:model_source(value.source),
        capabilities:value.capabilities.into_iter().collect(),capability_source:value.capability_source.map(model_source),
        acp_prompt_capabilities:value.acp_prompt_capabilities.map(|p|AgentModelPromptCapabilities{text:p.text,image:p.image,audio:p.audio,embedded_context:p.embedded_context}),
        price_info:value.price_info.into_iter().map(model_price_wire).collect(),
        offer_id:value.offer_id.map(|o|AgentModelOfferIdentity{provider_id:o.provider_id,api_model_id:o.api_model_id}),
        catalog_long_decode:value.catalog_long_decode.map(long_decode_wire),
        catalog_reference:value.catalog_reference.map(|r|AgentModelCatalogReference{model_vendor:r.model_vendor,model_name:r.model_name,ambiguous:r.ambiguous,truncated:r.truncated,
            offers:r.offers.into_iter().map(|o|AgentModelCatalogOfferReference{provider_id:o.provider_id,provider_name:o.provider_name,public_base_url:o.public_base_url,api_model_id:o.api_model_id,
                context_window:o.context_window,max_input_tokens:o.max_input_tokens,max_output_tokens:o.max_output_tokens,capability_overrides:o.capability_overrides.into_iter().collect(),
                price_info:o.price_info.into_iter().map(model_price_wire).collect(),prices_truncated:o.prices_truncated,catalog_long_decode:o.catalog_long_decode.map(long_decode_wire)}).collect()}),
    };
    // This separate settings daemon has no live SessionStatus. A reference
    // cannot masquerade as a negotiated result, even if future projection
    // changes accidentally produce one. Optional overview failure hides only
    // model metadata rather than disabling unrelated owner settings.
    (result.source==AgentModelInformationSource::CatalogReference as i32&&crate::client::valid_model_overview(&result)).then_some(result)
}
struct View{id:String,registry:AgentRegistry}
pub(crate) struct PreparedReview{pub(crate) challenge:ReviewAgentSettingsRole,change:PreparedRoleChange}
pub(crate) struct AgentSettingsOwner{
    root:RootBinding,
    session:String,
    startup_role_writes:bool,
    owner_active:bool,
    role_review_active:bool,
    rules_read_active:bool,
    rules_write:crate::native_owner_rules_write::OwnerRulesWriteLane,
    rules_guard:litshop_plugins::execution_result_guard::ResultGuard,
    view:Option<View>,
}
impl AgentSettingsOwner{
    pub(crate) fn open(root:&Path,allow_role_writes:bool)->Result<Self>{
        let value=Self{root:RootBinding::open(root)?,session:uuid(),startup_role_writes:allow_role_writes,
            owner_active:false,role_review_active:false,rules_read_active:false,rules_write:Default::default(),rules_guard:Default::default(),view:None};
        // Read and validate only; absent registry is a truthful empty catalog,
        // not creation. Root must already exist and be physically bound.
        value.read_registry()?;
        Ok(value)
    }
    pub(crate) fn activate(&mut self,host:Option<&HostCapabilities>){
        self.rules_write.activate(false,false,false,false);
        self.owner_active=host.is_some_and(|h|h.agent_settings_owner);
        self.role_review_active=self.owner_active&&self.startup_role_writes&&host.is_some_and(|h|h.agent_role_review);
        self.rules_read_active=self.owner_active&&host.is_some_and(|h|h.native_owner_rules_read);
    }
    pub(crate) fn active(&self)->bool{self.owner_active}
    pub(crate) fn session(&self)->&str{if self.owner_active{&self.session}else{""}}
    pub(crate) fn can_review(&self)->bool{self.role_review_active}
    pub(crate) fn rules_read_enabled(&self)->bool{self.owner_active&&self.rules_read_active}
    pub(crate) fn owner_rules_read(&self,request:NativeOwnerRulesRead)->Wire<NativeOwnerRulesView>{
        use crate::owner_rules_read as rules;
        if !self.rules_read_enabled(){return Err(rules::unavailable())}
        let scope=request.scope.ok_or_else(rules::invalid)?;
        if rules::scope_level(&scope)?!=NativeOwnerRuleLevel::Global||scope.owner_session!=self.session{return Err(rules::invalid())}
        rules::verify_rules_store(&self.root).map_err(|_|rules::stale())?;
        let guard=litshop_plugins::execution_result_guard::ResultGuard::default();
        let review=litshop_research::owner_rule_policy::OwnerRuleEditReview::prepare_global(&self.registry_path(),vec![],&guard).map_err(|_|rules::stale())?;
        let view=rules::checked_view(scope,review.expected_revision(),review.current_rules(),&guard).map_err(|_|rules::stale())?;
        rules::verify_rules_store(&self.root).map_err(|_|rules::stale())?;
        Ok(view) // inert read; drop review without approval or write
    }

    /// Private authoring gate: no current production startup calls this.
    pub(crate) fn enable_rules_writer(&mut self,startup:bool,review_host:bool,cancellable_input:bool){
        let active=self.rules_read_enabled();self.rules_write.activate(active,startup,review_host,cancellable_input);
    }
    /// Actual settings-only disclosure policy. There is no Agent execution
    /// credential registry/secret lease in this native configuration daemon.
    pub(crate) fn rules_guard(&self)->litshop_plugins::execution_result_guard::ResultGuard{self.rules_guard.clone()}
    pub(crate) fn rules_writer_enabled(&self)->bool{self.rules_read_enabled()&&self.rules_write.enabled()}
    fn check_rules_write_scope(&self,scope:&NativeOwnerRuleScope)->Wire<()>{
        use crate::owner_rules_read as rules;
        if !self.rules_read_enabled()||!self.rules_write.enabled(){return Err(rules::unavailable())}
        if rules::scope_level(scope)?!=NativeOwnerRuleLevel::Global||scope.owner_session!=self.session{return Err(rules::invalid())}
        rules::verify_rules_store(&self.root).map_err(|_|rules::stale())
    }
    pub(crate) fn open_rules_edit(&mut self,req:crate::native_owner_rules_write::OpenEdit,guard:&litshop_plugins::execution_result_guard::ResultGuard)
        ->Wire<crate::native_owner_rules_write::EditView>{
        use crate::{native_owner_rules_write::HeldReview,owner_rules_read as rules};
        self.rules_write.invalidate();
        self.check_rules_write_scope(&req.scope)?;
        let review=litshop_research::owner_rule_policy::OwnerRuleEditReview::prepare_global(&self.registry_path(),vec![],guard).map_err(|_|rules::stale())?;
        self.check_rules_write_scope(&req.scope)?;
        self.rules_write.open(req,HeldReview::Global(review),guard)
    }
    pub(crate) fn prepare_rules_commit(&mut self,req:crate::native_owner_rules_write::CommitEdit)
        ->Wire<crate::native_owner_rules_write::PreparedRulesCommit>{
        use crate::{native_owner_rules_write::HeldReview,owner_rules_read as rules};
        let mut held=self.rules_write.take_edit(&req)?;
        self.check_rules_write_scope(held.scope())?;
        let guard=held.guard().clone();
        let HeldReview::Global(review)=&mut held.review else{return Err(rules::stale())};
        review.verify_global_edit_current(&guard).map_err(|_|rules::stale())?;
        review.set_proposed_rules(req.next_rules.clone(),&guard).map_err(|_|rules::stale())?;
        self.check_rules_write_scope(&req.scope)?;
        self.rules_write.prepare(held,&req)
    }
    pub(crate) fn apply_rules_commit(&mut self,prepared:crate::native_owner_rules_write::PreparedRulesCommit,
        decision:&crate::native_owner_rules_write::RulesDecision)->Wire<litshop_research::owner_rule_policy::OwnerRuleEditResult>{
        use crate::{native_owner_rules_write::{HeldReview,verify_after_commit},owner_rules_read as rules};
        let scope=prepared.challenge().view.scope.clone();
        let (review,guard,approved)=self.rules_write.redeem(prepared,decision,&scope)?;
        let HeldReview::Global(review)=review else{return Err(rules::stale())};
        let current=self.check_rules_write_scope(&scope).is_ok();
        let result=review.approve_global_guarded(approved&&current,&guard);
        Ok(verify_after_commit(result,||self.check_rules_write_scope(&scope).is_ok()))
    }
    fn registry_path(&self)->std::path::PathBuf{self.root.path().join("agent-profiles.json")}
    fn verify_controls(&self,profile_id:Option<&str>)->Result<()>{
        self.root.verify_optional_plain_file("agent-profiles.json")?;
        self.root.verify_optional_plain_file("agent-profiles.json.lock")?;
        if let Some(id)=profile_id{
            self.root.verify_optional_plain_file(&format!("agent-use-{:x}.lock",Sha256::digest(id.as_bytes())))?;
        }
        Ok(())
    }
    fn read_registry(&self)->Result<AgentRegistry>{
        self.verify_controls(None)?;
        let registry=AgentRegistry::load(&self.registry_path())?;
        self.verify_controls(None)?;
        Ok(registry)
    }
    fn issue_view(&mut self)->Wire<AgentSettingsProfiles>{
        let registry=self.read_registry().map_err(|_|changed())?;
        let rows=(||->Result<_>{
            let verify=||->Result<()>{
                for file in ["model-catalog.sqlite3","model-catalog.sqlite3-wal","model-catalog.sqlite3-shm","model-catalog.sqlite3-journal"]{
                    self.root.verify_optional_plain_file(file)?;
                }Ok(())
            };
            verify()?;
            // Only this exact reviewed local configuration directory; no
            // initialization, seed writes, provider calls, or arbitrary paths.
            let path=self.root.path().join("model-catalog.sqlite3");
            let missing=|p:&Path|matches!(std::fs::symlink_metadata(p),Err(e) if e.kind()==std::io::ErrorKind::NotFound);
            let absent=||missing(&path)&&["model-catalog.sqlite3-wal","model-catalog.sqlite3-shm","model-catalog.sqlite3-journal"].iter().all(|f|missing(&self.root.path().join(f)));
            let use_bundled=absent();
            let catalog=if use_bundled{
                // A true first run has no catalog or recovery sidecars;
                // validated embedded seed remains an immutable reference in
                // memory. Never create/change files in a reviewed read root.
                Catalog::bundled_reference()?
            }else{open_existing_model_catalog(&path)?};
            let rows=profile_rows_with_catalog(&registry,Some(&catalog))?;
            verify()?;
            anyhow::ensure!(!use_bundled||absent(),"Catalog appeared during reference lookup");
            Ok(rows)
        })().or_else(|_|profile_rows(&registry)).map_err(|_|changed())?;
        let routes=(||->Result<_>{
            self.root.verify_optional_plain_file("network-routes.json")?;
            let routes=network_rows(&registry,&self.root.path().join("network-routes.json"))?;
            self.root.verify_optional_plain_file("network-routes.json")?;
            Ok(routes)
        })().ok();
        let resources=(||->Result<_>{
            let verify=||->Result<()>{
                for file in ["study-extensions.sqlite3","study-extensions.sqlite3-journal","study-extensions.sqlite3-wal","study-extensions.sqlite3-shm"]{
                    self.root.verify_optional_plain_file(file)?;
                }Ok(())
            };
            verify()?;
            let resources=litshop_research::study_extensions::global_builtin_selections(&self.registry_path())?
                .into_iter().map(|r|AgentSettingsGlobalResource{id:r.id,name:r.name,module:r.module.into(),selected:r.selected}).collect::<Vec<_>>();
            verify()?;Ok(resources)
        })().ok();
        // Optional categories fail independently; they never invent a
        // default on corruption or enable a new settings capability.
        self.verify_controls(None).map_err(|_|changed())?;
        let profiles=rows.into_iter().map(|p| {
            let network=routes.as_ref().and_then(|rows|rows.get(&p.id)).map(|n|AgentSettingsNetwork{mode:n.mode.into(),source:n.source.into()});
            Ok(AgentSettingsProfile{
            id:p.id,revision:p.revision,name:p.name,enabled:p.enabled,
            roles:p.roles.into_iter().map(role_to_wire).collect(),
            declared_provider:p.provider,context_budget:p.context_budget,transport:transport(p.transport),
            tool_count:u32::try_from(p.tool_count).map_err(|_|changed())?,
            edit:mode(p.policies.edit),delete:mode(p.policies.delete),execute:mode(p.policies.execute),external:mode(p.policies.external),
            model:p.model,thinking:p.thinking,model_configured:Some(p.model_configured),thinking_configured:Some(p.thinking_configured),
            connection:Some(AgentSettingsConnection{kind:p.connection.kind.into(),timeout_seconds:u32::try_from(p.connection.timeout_seconds).map_err(|_|changed())?,
                working_directory:p.connection.working_directory.into(),environment_ref_count:u32::try_from(p.connection.environment_ref_count).map_err(|_|changed())?,
                persistent_auth:p.connection.persistent_auth,require_os_isolation:p.connection.require_os_isolation,os_isolation_available:p.connection.os_isolation_available}),
            prompt:Some(AgentSettingsPrompt{template:p.prompt.template.into(),custom_configured:p.prompt.custom_configured}),
            network,model_overview:p.model_overview.and_then(model_overview_wire),
        })}).collect::<Wire<Vec<_>>>()?;
        let id=uuid();
        let reply=AgentSettingsProfiles{settings_session:self.session.clone(),view_id:id.clone(),
            profiles,role_review_available:self.role_review_active,global_resources_available:resources.is_some(),global_resources:resources.unwrap_or_default()};
        self.view=Some(View{id,registry});
        Ok(reply)
    }
    pub(crate) fn list(&mut self,request:ListAgentSettingsProfiles)->Wire<AgentSettingsProfiles>{
        if !self.owner_active||request.settings_session!=self.session{return Err(missing())}
        self.issue_view()
    }
    pub(crate) fn prepare(&mut self,request:ChangeAgentSettingsRole)->Wire<PreparedReview>{
        if !self.role_review_active||request.settings_session!=self.session{return Err(missing())}
        let role=wire_to_role(request.role)?;
        let view=self.view.take().ok_or_else(changed)?;
        if request.view_id!=view.id{return Err(changed())}
        let reviewed=view.registry.profiles.iter().find(|p|p.id==request.profile_id).ok_or_else(changed)?;
        if reviewed.revision!=request.expected_profile_revision||reviewed.roles.allows(role)==request.enabled{return Err(changed())}
        self.verify_controls(Some(&request.profile_id)).map_err(|_|changed())?;
        let change=PreparedRoleChange::prepare(&self.registry_path(),&request.profile_id,request.expected_profile_revision,role,request.enabled).map_err(|_|changed())?;
        if !change.matches_registry(&view.registry){return Err(changed())}
        self.verify_controls(Some(&request.profile_id)).map_err(|_|changed())?;
        let challenge=ReviewAgentSettingsRole{review_id:uuid(),profile_name:reviewed.name.clone(),old_enabled:reviewed.roles.allows(role),requested:Some(request)};
        Ok(PreparedReview{challenge,change})
    }
    pub(crate) fn finish(&mut self,prepared:PreparedReview,decision:AgentSettingsRoleDecision)->Wire<AgentSettingsRoleResult>{
        self.view=None;
        let request=prepared.challenge.requested.as_ref().ok_or_else(invalid)?;
        if !self.role_review_active||request.settings_session!=self.session
            ||decision.review_id!=prepared.challenge.review_id||decision.requested.as_ref()!=Some(request){
            return Err(invalid());
        }
        self.verify_controls(Some(&request.profile_id)).map_err(|_|changed())?;
        let updated=prepared.change.confirm(decision.approved).map_err(|_|changed())?;
        // Once confirm returned success the change is committed. A later
        // projection error must not claim it was denied or rolled back;
        // return actual outcome and omit unavailable refreshed snapshot.
        let snapshot=if self.verify_controls(Some(&request.profile_id)).is_ok(){self.issue_view().ok()}else{None};
        Ok(AgentSettingsRoleResult{applied:updated.is_some(),snapshot})
    }
}
