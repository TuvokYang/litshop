//! Actual local daemon subprocess. Only synthetic owner-config paths and
//! mock native human decisions; no provider installation/auth/network.
use anyhow::Result;
use litshop_plugins::agent_profiles::{AgentProfile,AgentRegistry,ProfileChoice,ConfigValue,ResearchTemplate};
use litshop_rpc::{
    application_request::Method,application_response::Result as Reply,client::{Client,SpawnOptions},
    frame::Direction,*,
};
use std::{
    path::{Path,PathBuf},
    process::{Command,Stdio},
    sync::{Arc,atomic::{AtomicBool,AtomicUsize,Ordering}},
};
fn daemon()->PathBuf{env!("CARGO_BIN_EXE_litshopd").into()}
struct LocalOwner{calls:Arc<AtomicUsize>,approve:Arc<AtomicBool>}
impl HostBridge for LocalOwner{
    fn capabilities(&self)->HostCapabilities{HostCapabilities{agent_settings_owner:true,agent_role_review:true,preview_capability:true,..Default::default()}}
    fn preview_capability(&mut self,_kind:DocumentKind)->PreviewAvailability{PreviewAvailability::Unsupported}
    fn review_agent_settings_role(&mut self,review:&ReviewAgentSettingsRole)->bool{
        let requested=review.requested.as_ref().expect("review request");
        assert_eq!(review.profile_name,"Synthetic owner profile");
        assert!(matches!(AgentSettingsRole::try_from(requested.role),Ok(AgentSettingsRole::Writer|AgentSettingsRole::Translator|AgentSettingsRole::Assistant|AgentSettingsRole::Researcher)));
        assert!(review.old_enabled&&!requested.enabled);
        self.calls.fetch_add(1,Ordering::SeqCst);
        self.approve.load(Ordering::SeqCst)
    }
}
fn owner(calls:&Arc<AtomicUsize>,approve:&Arc<AtomicBool>)->Box<dyn HostBridge>{
    Box::new(LocalOwner{calls:calls.clone(),approve:approve.clone()})
}
fn opts(lib:&Path)->SpawnOptions{SpawnOptions::new(daemon(),lib.to_owned(),"test-native-owner")}
fn fixture()->Result<(tempfile::TempDir,PathBuf,PathBuf,AgentProfile)>{fixture_with_model("gpt-5.2-codex")}
fn fixture_with_model(model:&str)->Result<(tempfile::TempDir,PathBuf,PathBuf,AgentProfile)>{
    let tmp=tempfile::tempdir()?;let lib=tmp.path().join("library");drop(litshop_core::Library::open(&lib)?);
    let config=tmp.path().join("config");std::fs::create_dir(&config)?;
    let path=config.join("agent-profiles.json");
    let mut registry=AgentRegistry::load(&path)?;
    let mut profile=AgentProfile::new("Synthetic owner profile".into(),std::env::current_exe()?)?;
    profile.context_budget=litshop_plugins::agent_runtime_options::ContextBudget::parse("128k")?;
    profile.custom_prompt="PRIVATE_PROMPT_NEVER_ON_WIRE".into();
    profile.research_template=ResearchTemplate::Verify;
    profile.environment_refs=vec!["PRIVATE_TOKEN_ENV".into()];
    profile.config_choices=vec![
        ProfileChoice{id:"model".into(),value:ConfigValue::Select(model.into())},
        ProfileChoice{id:"thinking".into(),value:ConfigValue::Select("high".into())},
        ProfileChoice{id:"other".into(),value:ConfigValue::Select("PRIVATE_CONFIG_VALUE".into())},
    ];
    registry.insert(profile.clone())?;registry.save(&path)?;
    Ok((tmp,lib,config,profile))
}
fn change(view:&AgentSettingsProfiles)->ChangeAgentSettingsRole{
    ChangeAgentSettingsRole{settings_session:view.settings_session.clone(),view_id:view.view_id.clone(),
        profile_id:view.profiles[0].id.clone(),expected_profile_revision:view.profiles[0].revision,
        role:AgentSettingsRole::Writer as i32,enabled:false}
}
#[test]
fn native_global_saved_rules_read_is_exact_and_never_initializes_or_grants_write()->Result<()>{
    use litshop_research::owner_rule_policy::OwnerRuleEditReview;
    use litshop_plugins::execution_result_guard::ResultGuard;
    struct RulesHost;
    impl HostBridge for RulesHost{
        fn capabilities(&self)->HostCapabilities{HostCapabilities{agent_settings_owner:true,native_owner_rules_read:true,..Default::default()}}
        fn preview_capability(&mut self,_:DocumentKind)->PreviewAvailability{PreviewAvailability::Unsupported}
    }
    let (_tmp,lib,config,_)=fixture()?;
    let path=config.join("study-owner-rules.sqlite3");
    let mut ordinary=Client::connect_with_host(opts(&lib),Box::new(RulesHost))?;assert!(!ordinary.capabilities().native_owner_rules_read);ordinary.stop();
    let mut client=Client::connect_with_agent_settings(opts(&lib),Box::new(RulesHost),config.clone(),false)?;
    assert!(client.capabilities().native_owner_rules_read&&!client.capabilities().agent_role_review);
    let scope=NativeOwnerRuleScope{owner_session:client.capabilities().agent_settings_session.clone(),level:NativeOwnerRuleLevel::Global as i32,..Default::default()};
    let empty=client.native_owner_rules_read(scope.clone())?;assert_eq!(empty.saved_revision,0);assert!(empty.rules.is_empty()&&!path.exists());
    let guard=ResultGuard::default();
    OwnerRuleEditReview::prepare_global(&config.join("agent-profiles.json"),vec!["Use local workspace relative paths.".into()],&guard)?.approve_global(true,&guard)?;
    let before=std::fs::read(&path)?;
    let view=client.native_owner_rules_read(scope.clone())?;assert_eq!(view.saved_revision,1);assert_eq!(view.rules,vec!["Use local workspace relative paths."]);
    assert_eq!(std::fs::read(&path)?,before);
    let mut foreign=scope.clone();foreign.project_id=Some(uuid::Uuid::new_v4().to_string());assert!(client.native_owner_rules_read(foreign).is_err());
    client.stop();Ok(())
}

#[test]
fn native_owner_read_role_review_deny_approve_and_stale_view()->Result<()>{
    let (_tmp,lib,config,profile)=fixture()?;
    let registry=config.join("agent-profiles.json");let before=std::fs::read(&registry)?;
    let calls=Arc::new(AtomicUsize::new(0));let approve=Arc::new(AtomicBool::new(false));
    // Even a custom HostBridge declaring settings cannot enable it without
    // the distinct owner-reviewed startup mode.
    let mut ordinary=Client::connect_with_host(opts(&lib),owner(&calls,&approve))?;
    assert!(!ordinary.capabilities().agent_settings_owner&&!ordinary.capabilities().agent_role_review);
    assert!(ordinary.list_agent_settings_profiles().is_err());ordinary.stop();
    let mut read=Client::connect_with_agent_settings(opts(&lib),owner(&calls,&approve),config.clone(),false)?;
    assert!(read.capabilities().agent_settings_owner&&!read.capabilities().agent_role_review);
    let rows=read.list_agent_settings_profiles()?;
    assert_eq!(rows.profiles.len(),1);let row=&rows.profiles[0];
    assert_eq!(row.id,profile.id);assert_eq!(row.revision,1);assert_eq!(row.context_budget,Some(128000));
    assert_eq!(row.roles.len(),8);assert!(row.declared_provider.is_none());
    assert_eq!(row.model.as_deref(),Some("gpt-5.2-codex"));assert_eq!(row.thinking.as_deref(),Some("high"));
    assert_eq!(row.connection.as_ref().unwrap().environment_ref_count,1);
    assert_eq!(row.prompt.as_ref().unwrap().template,"verify");
    assert!(row.prompt.as_ref().unwrap().custom_configured);
    assert_eq!(row.network.as_ref().unwrap().source,"default");
    assert!(rows.global_resources_available&&rows.global_resources.len()==5&&rows.global_resources.iter().all(|r|r.selected));
    assert!(!config.join("study-extensions.sqlite3").exists()&&!config.join("network-routes.json").exists());
    assert!(!format!("{rows:?}").contains("PRIVATE_"));
    assert!(!format!("{rows:?}").contains(&profile.program.to_string_lossy().to_string()));
    assert!(read.change_agent_settings_role(change(&rows)).is_err());read.stop();
    assert_eq!(std::fs::read(&registry)?,before);assert_eq!(calls.load(Ordering::SeqCst),0);
    let mut writer=Client::connect_with_agent_settings(opts(&lib),owner(&calls,&approve),config.clone(),true)?;
    assert!(writer.capabilities().agent_settings_owner&&writer.capabilities().agent_role_review);
    let initial=writer.list_agent_settings_profiles()?;
    let first=change(&initial);let denial=writer.change_agent_settings_role(first.clone())?;
    assert!(!denial.applied);assert_eq!(std::fs::read(&registry)?,before);
    assert_eq!(calls.load(Ordering::SeqCst),1);
    assert!(writer.change_agent_settings_role(first).is_err()); // stale view no reverse prompt
    assert_eq!(calls.load(Ordering::SeqCst),1);
    let fresh=writer.list_agent_settings_profiles()?;
    approve.store(true,Ordering::SeqCst);
    let result=writer.change_agent_settings_role(change(&fresh))?;
    assert!(result.applied);let rows=result.snapshot.expect("fresh snapshot");
    assert_eq!(rows.profiles[0].revision,2);
    assert!(!rows.profiles[0].roles.contains(&(AgentSettingsRole::Writer as i32)));
    assert!(rows.profiles[0].roles.contains(&(AgentSettingsRole::Reviewer as i32)));
    assert_eq!(calls.load(Ordering::SeqCst),2);
    assert!(rows.profiles[0].roles.contains(&(AgentSettingsRole::Translator as i32)));
    assert!(rows.profiles[0].roles.contains(&(AgentSettingsRole::Assistant as i32)));
    let mut translator=change(&rows);translator.role=AgentSettingsRole::Translator as i32;
    let translated=writer.change_agent_settings_role(translator)?;assert!(translated.applied);
    let rows=translated.snapshot.expect("fresh translator role snapshot");
    assert_eq!(rows.profiles[0].revision,3);
    assert!(!rows.profiles[0].roles.contains(&(AgentSettingsRole::Translator as i32)));
    assert!(rows.profiles[0].roles.contains(&(AgentSettingsRole::Assistant as i32)));
    let mut assistant=change(&rows);assistant.role=AgentSettingsRole::Assistant as i32;
    let assisted=writer.change_agent_settings_role(assistant)?;assert!(assisted.applied);
    let rows=assisted.snapshot.expect("fresh assistant role snapshot");
    assert_eq!(rows.profiles[0].revision,4);
    assert!(!rows.profiles[0].roles.contains(&(AgentSettingsRole::Assistant as i32)));
    assert!(rows.profiles[0].roles.contains(&(AgentSettingsRole::Coordinator as i32)));
    assert_eq!(calls.load(Ordering::SeqCst),4);
    assert!(rows.profiles[0].roles.contains(&(AgentSettingsRole::Researcher as i32)));
    let mut researcher=change(&rows);researcher.role=AgentSettingsRole::Researcher as i32;
    let researched=writer.change_agent_settings_role(researcher)?;assert!(researched.applied);
    let rows=researched.snapshot.expect("fresh researcher role snapshot");
    assert_eq!(rows.profiles[0].revision,5);
    assert!(!rows.profiles[0].roles.contains(&(AgentSettingsRole::Researcher as i32)));
    assert!(rows.profiles[0].roles.contains(&(AgentSettingsRole::Coordinator as i32)));
    assert_eq!(calls.load(Ordering::SeqCst),5);
    let actual=AgentRegistry::load(&registry)?;
    assert!(!actual.profiles[0].roles.translator&&!actual.profiles[0].roles.assistant&&!actual.profiles[0].roles.researcher);
    assert_eq!(actual.profiles[0].config_choices,profile.config_choices);
    assert!(!actual.profiles[0].roles.writer);assert_eq!(actual.profiles[0].research_tools,profile.research_tools);
    assert_eq!(actual.profiles[0].custom_prompt,profile.custom_prompt);
    writer.stop();
    Ok(())
}
#[test]
fn forged_host_capability_without_startup_root_stays_disabled()->Result<()>{
    let (_tmp,lib,config,_)=fixture()?;let path=config.join("agent-profiles.json");let before=std::fs::read(&path)?;
    let mut child=Command::new(daemon()).arg("--library").arg(&lib).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let mut input=child.stdin.take().unwrap();let mut output=child.stdout.take().unwrap();
    let mut exchange=|id,method|->Result<Reply>{
        write_frame(&mut input,&Frame{direction:Some(Direction::ApplicationRequest(ApplicationRequest{request_id:id,method:Some(method)}))})?;
        let response=read_frame(&mut output)?.expect("response");
        match response.direction{Some(Direction::ApplicationResponse(r))=>{assert_eq!(r.request_id,id);Ok(r.result.unwrap())},_=>panic!("unexpected reverse review")}
    };
    let init=exchange(1,Method::Initialize(Initialize{protocol_version:1,client_name:"forged progress".into(),host:Some(HostCapabilities{agent_settings_owner:true,agent_role_review:true,native_owner_rules_read:true,..Default::default()})}))?;
    assert!(matches!(init,Reply::Capabilities(c) if !c.agent_settings_owner&&!c.agent_role_review&&!c.native_owner_rules_read&&c.agent_settings_session.is_empty()));
    let request=ListAgentSettingsProfiles{settings_session:uuid::Uuid::new_v4().to_string()};
    assert!(matches!(exchange(2,Method::ListAgentSettingsProfiles(request.clone()))?,Reply::Error(e) if e.code==-32070));
    let write=ChangeAgentSettingsRole{settings_session:request.settings_session,view_id:"made-up".into(),profile_id:"made-up".into(),expected_profile_revision:1,role:AgentSettingsRole::Writer as i32,enabled:false};
    assert!(matches!(exchange(3,Method::ChangeAgentSettingsRole(write))?,Reply::Error(e) if e.code==-32070));
    let rules=NativeOwnerRulesRead{scope:Some(NativeOwnerRuleScope{owner_session:uuid::Uuid::new_v4().to_string(),level:NativeOwnerRuleLevel::Global as i32,..Default::default()})};
    assert!(matches!(exchange(4,Method::NativeOwnerRulesRead(rules))?,Reply::Error(e) if e.code==-32172));

    drop(exchange);drop(input);assert!(child.wait()?.success());assert_eq!(std::fs::read(&path)?,before);
    Ok(())
}
#[test]
fn changed_catalog_or_replaced_physical_root_never_rebinds()->Result<()>{
    let (tmp,lib,config,_)=fixture()?;
    let registry_path=config.join("agent-profiles.json");
    let calls=Arc::new(AtomicUsize::new(0));let approve=Arc::new(AtomicBool::new(true));
    let mut client=Client::connect_with_agent_settings(opts(&lib),owner(&calls,&approve),config.clone(),true)?;
    let view=client.list_agent_settings_profiles()?;
    let mut registry=AgentRegistry::load(&registry_path)?;
    let second=AgentProfile::new("Unrelated new profile".into(),std::env::current_exe()?)?;
    registry.insert(second)?;registry.save(&registry_path)?;
    let after=std::fs::read(&registry_path)?;
    assert!(client.change_agent_settings_role(change(&view)).is_err());
    assert_eq!(calls.load(Ordering::SeqCst),0);assert_eq!(std::fs::read(&registry_path)?,after);
    // Same-path directory swap and exact copy of registry still do not
    // silently rebind physical authority, even with matching profile data.
    let old=tmp.path().join("preserved-config");
    std::fs::rename(&config,&old)?;
    std::fs::create_dir(&config)?;std::fs::write(&registry_path,&after)?;
    assert!(client.list_agent_settings_profiles().is_err());
    assert_eq!(std::fs::read(&registry_path)?,after);assert_eq!(std::fs::read(old.join("agent-profiles.json"))?,after);
    assert_eq!(calls.load(Ordering::SeqCst),0);
    client.stop();Ok(())
}

#[test]
fn unavailable_optional_categories_do_not_create_or_repair_settings()->Result<()>{
    let (_tmp,lib,config,_)=fixture()?;
    std::fs::write(config.join("study-extensions.sqlite3"),b"bad extension catalog")?;
    std::fs::write(config.join("network-routes.json"),b"bad private routes")?;
    let calls=Arc::new(AtomicUsize::new(0));let approve=Arc::new(AtomicBool::new(false));
    let mut c=Client::connect_with_agent_settings(opts(&lib),owner(&calls,&approve),config.clone(),false)?;
    let rows=c.list_agent_settings_profiles()?;
    assert_eq!(rows.profiles.len(),1);assert!(rows.profiles[0].network.is_none());
    assert!(!rows.global_resources_available&&rows.global_resources.is_empty());
    assert_eq!(std::fs::read(config.join("study-extensions.sqlite3"))?,b"bad extension catalog");
    assert_eq!(std::fs::read(config.join("network-routes.json"))?,b"bad private routes");
    c.stop();Ok(())
}

#[test]
fn reviewed_catalog_model_projection_is_intrinsic_reference_not_an_offer()->Result<()>{
    use litshop_plugins::agent_settings_projection::Catalog;
    let (_tmp,lib,config,_profile)=fixture()?;
    let catalog_path=config.join("model-catalog.sqlite3");
    let calls=Arc::new(AtomicUsize::new(0));let approve=Arc::new(AtomicBool::new(false));
    let mut owner_client=Client::connect_with_agent_settings(opts(&lib),owner(&calls,&approve),config.clone(),false)?;
    let empty=owner_client.list_agent_settings_profiles()?;
    assert!(empty.profiles[0].model_overview.is_none()&&!catalog_path.exists());
    // The explicit setup fixture creates a local catalog; listing itself
    // never opens a provider or initializes missing database/schema.
    let mut catalog=Catalog::open(&catalog_path)?;
    let doc=serde_json::from_value(serde_json::json!({
       "meta":{"schema_version":1,"catalog_version":1,"generated_at_ms":1},
       "models":[{"id":"gpt-5.2-codex","vendor":"fixture","name":"Fixture model","context_window":200000,"max_input":180000,"max_output":32000,
          "capabilities":{"image_input":true,"audio_input":false,"pdf_input":null,"web_search":true,"internal_label":"PRIVATE_CATALOG_MARKER"}}],
       "providers":[{"id":"test-provider","name":"Fixture provider","protocol":"test","currency":"USD","read_basis":"fresh","timezone":"UTC","base_url":"https://example.invalid/v1"}],
       "offers":[{"provider_id":"test-provider","api_model_id":"gpt-5.2-codex","model_id":"gpt-5.2-codex","context_override":190000}],
       "prices":[{"id":"test-price","provider_id":"test-provider","api_model_id":"gpt-5.2-codex","meter":"input","rate_micros_per_million_tokens":1230000,"context_min_tokens":100001,"context_max_tokens_exclusive":200000,"time_start_minute":1320,"time_end_minute":360,"source_url":"https://example.invalid/pricing"}]
    }))?;
    assert!(catalog.initialize_if_empty(&doc)?);
    drop(catalog);
    let rows=owner_client.list_agent_settings_profiles()?;
    let p=&rows.profiles[0];let o=p.model_overview.as_ref().expect("exact unique catalog hit");
    assert_eq!(o.source,AgentModelInformationSource::CatalogReference as i32);
    assert_eq!(o.context_window,Some(200000)); // intrinsic, never offer override
    assert_eq!(o.context_source,Some(AgentModelInformationSource::CatalogReference as i32));
    assert_eq!(o.max_input_tokens,Some(180000));assert_eq!(o.max_output_tokens,Some(32000));
    assert_eq!(o.capabilities.get("image_input"),Some(&true));assert_eq!(o.capabilities.get("audio_input"),Some(&false));
    assert_eq!(o.capabilities.get("web_search"),Some(&true));assert!(!o.capabilities.contains_key("pdf_input"));
    assert!(o.acp_prompt_capabilities.is_none()&&o.offer_id.is_none()&&o.price_info.is_empty());
    let refs=o.catalog_reference.as_ref().unwrap();
    assert_eq!(refs.model_vendor.as_deref(),Some("fixture"));assert_eq!(refs.offers.len(),1);
    let candidate=&refs.offers[0];assert_eq!(candidate.provider_id,"test-provider");assert_eq!(candidate.context_window,Some(190000));
    assert!(candidate.public_base_url.is_none());assert_eq!(candidate.price_info[0].context_min_tokens,Some(100001));
    assert_eq!(candidate.price_info[0].time_start_minute,Some(1320));assert_eq!(candidate.price_info[0].time_end_minute,Some(360));
    assert_eq!(p.context_budget,Some(128000)); // independent host estimate
    let printed=format!("{rows:?}");
    assert!(!printed.contains("PRIVATE_CATALOG_MARKER")&&!printed.contains("example.invalid"));
    owner_client.stop();assert_eq!(calls.load(Ordering::SeqCst),0);
    Ok(())
}

#[test]
fn exact_gemini_catalog_models_report_ordinary_and_conditional_reference_without_provider_selection()->Result<()>{
    for id in ["gemini-4-carbon","gemini-4-neon","gemini-helium"]{
        let (_tmp,lib,config,_)=fixture_with_model(id)?;
        let calls=Arc::new(AtomicUsize::new(0));let approve=Arc::new(AtomicBool::new(false));
        let mut client=Client::connect_with_agent_settings(opts(&lib),owner(&calls,&approve),config.clone(),false)?;
        let rows=client.list_agent_settings_profiles()?;let o=rows.profiles[0].model_overview.as_ref().unwrap();
        assert_eq!(o.model.as_deref(),Some(id));assert_eq!(o.context_window,Some(1_048_576));assert_eq!(o.max_output_tokens,Some(65_536));
        assert_eq!(o.max_output_source,Some(AgentModelInformationSource::CatalogReference as i32));assert!(o.offer_id.is_none()&&o.price_info.is_empty()&&o.acp_prompt_capabilities.is_none());
        let expected=AgentModelLongDecodeReference{default_max_output_tokens:65_536,conditional_max_output_tokens:1_048_576,shared_context_tokens:Some(1_048_576)};
        assert_eq!(o.catalog_long_decode.as_ref(),Some(&expected));
        let google=o.catalog_reference.as_ref().unwrap().offers.iter().find(|v|v.provider_id=="google").unwrap();
        assert_eq!(google.max_output_tokens,Some(65_536));assert_eq!(google.catalog_long_decode.as_ref(),Some(&expected));
        assert!(!config.join("model-catalog.sqlite3").exists());client.stop();assert_eq!(calls.load(Ordering::SeqCst),0);
    }
    Ok(())
}

#[test]
fn missing_catalog_uses_bundled_reference_without_disk_writes_and_corruption_hides_metadata()->Result<()>{
    use litshop_plugins::agent_settings_projection::Catalog;
    let model="gpt-6.3-astra";
    let (_tmp,lib,config,_)=fixture_with_model(model)?;
    let path=config.join("model-catalog.sqlite3");
    let bundled=Catalog::bundled_reference()?.resolve_unique_model(model)?.expect("Known packaged model");
    assert!(bundled.context_window.is_some());
    let calls=Arc::new(AtomicUsize::new(0));let approve=Arc::new(AtomicBool::new(false));
    let mut client=Client::connect_with_agent_settings(opts(&lib),owner(&calls,&approve),config.clone(),false)?;
    let rows=client.list_agent_settings_profiles()?;
    let o=rows.profiles[0].model_overview.as_ref().expect("Read-only first-run reference");
    assert_eq!(o.context_window,bundled.context_window);
    assert_eq!(o.source,AgentModelInformationSource::CatalogReference as i32);
    assert!(o.offer_id.is_none()&&o.price_info.is_empty()&&o.acp_prompt_capabilities.is_none());
    let reference=o.catalog_reference.as_ref().unwrap();
    assert!(!reference.ambiguous);assert!(reference.offers.iter().any(|p|p.provider_id=="openai"&&p.public_base_url.as_deref()==Some("https://api.openai.com/v1")&&!p.price_info.is_empty()));
    for f in ["model-catalog.sqlite3","model-catalog.sqlite3-wal","model-catalog.sqlite3-shm","model-catalog.sqlite3-journal"]{
        assert!(!config.join(f).exists());
    }
    // Corrupt existing data is NOT first run; do not silently substitute seed
    // or modify the store. Unrelated agent settings remain usable.
    std::fs::write(&path,b"invalid fixture catalog")?;
    let after=client.list_agent_settings_profiles()?;
    assert_eq!(after.profiles[0].model.as_deref(),Some(model));
    assert!(after.profiles[0].model_overview.is_none());
    assert_eq!(std::fs::read(&path)?,b"invalid fixture catalog");
    client.stop();assert_eq!(calls.load(Ordering::SeqCst),0);
    Ok(())
}
