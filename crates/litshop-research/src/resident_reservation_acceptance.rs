//! Controlled actual native/XML ACP reservation acceptance. The fixture is
//! isolated from device profiles and never queries an external source.
use super::*;
use crate::{
    delegated_run_policy::DelegatedRoleSelection,
    native_research_owner::{NativeMainAction, NativeResearchNotice},
    study_project::{LiteratureSnapshot, StudyAgentRole},
    study_scheduler::{DelegationIntent, MainWorkflowSelection, TaskSpec},
};
use litshop_plugins::agent_profiles::{AgentProfile, AgentRoles, AgentRegistry, ResearchAccess, ResearchTransport};
use std::{collections::{BTreeMap, BTreeSet}, path::{Path, PathBuf}, time::{Duration, Instant}};

#[test]
fn actual_native_and_xml_reservation_is_excluded_from_group_and_rebinds_same_task() -> Result<()> {
    let temp = tempfile::tempdir()?;
    for xml in [false, true] {
        let root = temp.path().canonicalize()?.join(format!("litshop-reservation-{}", uuid::Uuid::new_v4()));
        for dir in ["config/litshop", "home", "cache", "data", "tmp"] {
            std::fs::create_dir_all(root.join(dir))?;
        }
        let output = std::process::Command::new(std::env::current_exe()?)
            .args(["--exact", "study_runner::resident_reservation_acceptance::isolated_reservation_worker", "--ignored", "--nocapture"])
            .env_clear().env("PATH", "/usr/bin:/bin").env("HOME", root.join("home"))
            .env("XDG_CONFIG_HOME", root.join("config")).env("XDG_CACHE_HOME", root.join("cache"))
            .env("XDG_DATA_HOME", root.join("data")).env("TMPDIR", root.join("tmp"))
            .env("LITSHOP_TEST_RESERVATION_ROOT", &root)
            .env("LITSHOP_TEST_RESERVATION_XML", if xml { "1" } else { "0" }).output()?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        ensure!(output.status.success() && stdout.contains("isolated_reservation_worker ... ok"),
            "Actual reservation fixture xml={xml} failed: {}
{}", stdout, String::from_utf8_lossy(&output.stderr));
    }
    Ok(())
}

fn await_ready(runner: &mut StudyRunner) -> Result<crate::native_research_owner::NativeMainView> {
    let limit = Instant::now() + Duration::from_secs(30);
    loop {
        runner.poll()?;
        if let Some(view) = runner.native_coordinator_status()?.filter(|v| v.can_send()) { return Ok(view); }
        ensure!(Instant::now() < limit, "Actual Coordinator unavailable");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn exact_roles(role: StudyAgentRole) -> AgentRoles {
    AgentRoles { coordinator: role == StudyAgentRole::Coordinator, executor: role == StudyAgentRole::Executor,
        verifier: role == StudyAgentRole::Verifier, researcher: false, reviewer: false, writer: false,
        translator: false, assistant: false }
}

fn fresh_profile(registry: &mut AgentRegistry, project: &StudyProject, snapshot: &crate::study_project::StudySnapshot,
    python: &Path, peer: &Path, role: StudyAgentRole, mode: &str) -> Result<crate::study_project::StudySnapshot> {
    let mut profile = AgentProfile::new(format!("Reservation fixture {role:?}"), python.to_path_buf())?;
    profile.args = vec![peer.to_str().context("Synthetic peer path")?.into(), mode.into()];
    profile.roles = exact_roles(role);
    profile.timeout_seconds = 20;
    profile.research_transport = if mode == "xml" { ResearchTransport::Xml } else { ResearchTransport::Native };
    profile.research_access = if role == StudyAgentRole::Coordinator { ResearchAccess::ReadWrite } else { ResearchAccess::Off };
    if role == StudyAgentRole::Coordinator {
        profile.research_tools = Some(BTreeSet::from([litshop_plugins::todo_wire::DELEGATE.into()]));
    }
    registry.insert(profile.clone())?;
    project.declare_agent(snapshot.generation, role, &format!("{role:?}"), &profile.id, &profile.name)
}

#[test]
#[ignore = "isolated actual synthetic native/XML ACP fixture"]
fn isolated_reservation_worker() -> Result<()> {
    let base = PathBuf::from(std::env::var_os("LITSHOP_TEST_RESERVATION_ROOT").context("Fresh fixture root required")?);
    let suffix = base.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix("litshop-reservation-")).context("Invalid fixture root")?;
    ensure!(uuid::Uuid::parse_str(suffix)?.get_version_num() == 4 && base.canonicalize()? == base && !base.join("library").exists(), "Refusing nonfresh fixture");
    let xml = std::env::var("LITSHOP_TEST_RESERVATION_XML").as_deref() == Ok("1");
    let library = base.join("library");
    let mut lib = litshop_core::Library::open(&library)?;
    let unit = lib.create("Controlled linked reference with no DOI")?;
    let manifest = lib.load(&unit)?;
    drop(lib);
    let project = StudyProject::create(&base.join("studies"), &library, "Reserved verifier research", "Local controlled fixture")?;
    let mut project_snapshot = project.link(project.snapshot()?.generation, LiteratureSnapshot::from_manifest(&manifest)?)?;
    let reference = project_snapshot.references.iter().find(|r| r.current().is_some_and(|v| v.literature.unit_id == unit)).context("Linked fixture reference")?.id.clone();
    let schedule = project.root().join("schedule");
    std::fs::create_dir(&schedule)?;
    let store = StudyStore::create(&schedule, "Reservation fixture", "")?;
    let peer = base.join("peer.py");
    std::fs::write(&peer, include_str!("../tests/fixtures/resident_reservation_agent.py"))?;
    let python = PathBuf::from("/usr/bin/python3").canonicalize()?;
    let registry_path = litshop_plugins::agent_profiles::default_registry_path()?;
    ensure!(!registry_path.exists(), "Fresh isolated profile registry required");
    let mut registry = AgentRegistry::load(&registry_path)?;
    for (role, mode) in [(StudyAgentRole::Coordinator, if xml {"xml"} else {"native"}),
        (StudyAgentRole::Executor, "executor"), (StudyAgentRole::Verifier, "verifier")] {
        project_snapshot = fresh_profile(&mut registry, &project, &project_snapshot, &python, &peer, role, mode)?;
    }
    registry.save(&registry_path)?;
    let coordinator = project_snapshot.agent_bindings.iter().find(|b| b.role == StudyAgentRole::Coordinator).unwrap().id.clone();
    let roles = project_snapshot.agent_bindings.iter().filter(|b| matches!(b.role, StudyAgentRole::Executor | StudyAgentRole::Verifier))
        .map(|b| DelegatedRoleSelection { binding_id: b.id.clone(), allow_profile_auth: false }).collect::<Vec<_>>();
    let workflow = MainWorkflowSelection { metadata: true, checklist: false, delegate: true, result_proposal: false };
    let mut runner = StudyRunner::new_with_result_guard(store, 2, Default::default())?;
    let launch = runner.prepare_native_coordinator(&project, &coordinator, workflow)?;
    assert_eq!(launch.review().uses_xml(), xml);
    runner.start_native_coordinator(launch, true)?;
    let ready = await_ready(&mut runner)?;
    let first_epoch = ready.epoch.clone();
    let turn = runner.native_coordinator_control(ready, NativeMainAction::Send("Reserve resident and organize ordinary tasks".into()), true)?.context("Actual Coordinator prompt not admitted")?;
    let limit = Instant::now() + Duration::from_secs(30);
    loop {
        runner.poll()?;
        if !xml && runner.native_coordinator_status()?.is_some_and(|s| s.completed_turn == Some(turn) && s.can_send()) { break; }
        if xml {
            let terminal = runner.state().native_owner.as_ref().and_then(|owner| {
                let main = runner.native_coordinator_progress().ok().flatten()?;
                owner.coordinator_sessions().logical_terminal(&main.conversation_id)
            }).filter(|receipt| receipt.final_turn.is_some_and(|t| t >= turn));
            if let Some(receipt) = terminal {
                ensure!(receipt.reason == litshop_plugins::agent_loop::TerminalReason::Completed, "Actual XML logical completion failed");
                break;
            }
        }
        ensure!(runner.native_coordinator_progress()?.is_some_and(|m|matches!(m.phase,crate::study_scheduler::CoordinatorPhase::Reserved|crate::study_scheduler::CoordinatorPhase::RecordedActive)),"Actual Coordinator terminated before reservation topology completed");
        ensure!(Instant::now() < limit, "Actual Coordinator reservation deadline");
        std::thread::sleep(Duration::from_millis(10));
    }
    let before = runner.snapshot()?;
    assert_eq!(before.tasks.len(), 3);
    assert!(before.tasks.iter().all(|t| t.status == TaskStatus::Pending && t.active_run.is_none()));
    let progress = runner.native_coordinator_progress()?.context("Actual Coordinator delegation journal")?;
    let reservation = progress.resident_reservation.context("Typed reservation receipt")?;
    let reserved = reservation.task_id.clone();
    let pending = before.tasks.iter().find(|t| t.id == reserved).context("Reserved task")?;
    assert_eq!(pending.title, "Dedicated verify");
    assert_eq!(progress.delegations[&reserved].intent, DelegationIntent::ResidentVerifier);
    assert_eq!(progress.delegations.values().filter(|d| d.intent == DelegationIntent::OneShot).count(), 2);
    assert!(progress.resident_verifier.is_none());
    assert_eq!(runner.state().store.resident_task_id()?.as_deref(), Some(reserved.as_str()));
    assert_eq!(runner.active_count(), 0);
    assert!(runner.native_resident_owner_view(&project)?.is_none_or(|v| v.actor.is_none() && v.attempt_id.is_none()));
    let choices = runner.native_resident_choices(&project)?;
    assert_eq!(choices.len(), 1);
    assert_eq!(choices[0].task_id, reserved);
    assert!(!choices[0].renewal_required);
    // Direct ordinary claim and dependency admission are also fenced, not
    // merely hidden upstream by the native chooser.
    let claim = runner.store_mut()?.claim_ready(2, &BTreeMap::from([(reserved.clone(), pending.revision)]));
    assert!(!claim.is_ok_and(|rows| !rows.is_empty()), "Ordinary scheduler claim accepted reserved task");
    assert!(runner.store_mut()?.add_task(TaskSpec { prompt_config: None, title: "Bad dependency".into(), prompt: "Must reject reserved dependency".into(),
        dependencies: vec![reserved.clone()], parent_id: None }).is_err());
    assert_eq!(runner.snapshot()?, before);

    // Activating group scope now would select the reserved Verifier as an
    // ordinary role match if reservation fencing were missing.
    let denied = runner.prepare_native_delegated_runs(&project, roles.clone(), 2)?;
    assert!(runner.approve_native_delegated_runs(denied, false, None).is_err());
    let approved = runner.prepare_native_delegated_runs(&project, roles, 2)?;
    runner.approve_native_delegated_runs(approved, true, None)?;
    let ordinary: BTreeSet<_> = before.tasks.iter().filter(|t| t.id != reserved).map(|t| t.id.clone()).collect();
    let mut admitted = BTreeSet::new();
    let limit = Instant::now() + Duration::from_secs(30);
    loop {
        runner.poll()?;
        for notice in runner.native_owner_notices() {
            match notice {
                NativeResearchNotice::DelegatedRunStarted { task_id, .. } => assert!(ordinary.contains(&task_id) && admitted.insert(task_id)),
                other => anyhow::bail!("Unexpected actual group notice: {other:?}"),
            }
        }
        let now = runner.snapshot()?;
        let held = now.tasks.iter().find(|t| t.id == reserved).unwrap();
        assert_eq!(held.status, TaskStatus::Pending);
        assert!(held.active_run.is_none());
        assert!(now.tasks.iter().filter(|t| ordinary.contains(&t.id)).all(|t| !matches!(t.status, TaskStatus::Failed | TaskStatus::Interrupted)));
        if runner.active_count() == 0 && now.tasks.iter().filter(|t| ordinary.contains(&t.id)).all(|t| t.status == TaskStatus::Succeeded) { break; }
        ensure!(Instant::now() < limit, "Ordinary group did not complete");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(admitted, ordinary);
    let finished=runner.snapshot()?;
    let outputs=finished.tasks.iter().filter(|t| ordinary.contains(&t.id)).filter_map(|t|t.last_output.as_deref()).collect::<BTreeSet<_>>();
    assert_eq!(outputs,BTreeSet::from(["ACTUAL-ORDINARY-executor","ACTUAL-ORDINARY-verifier"]),"Both exact ordinary ACP workers actually completed");
    assert_eq!(runner.dashboard()?.timelines.get(&reserved).map_or(0, |t| t.attempt_count), 0);
    runner.revoke_native_delegated_runs();

    // An inert owner review must not survive Coordinator replacement.
    let stale = runner.prepare_native_resident_launch(&project, &reserved, pending.revision, vec![reference.clone()], false)?;
    let ready = await_ready(&mut runner)?;
    runner.native_coordinator_control(ready, NativeMainAction::Close, true)?;
    let limit = Instant::now() + Duration::from_secs(20);
    while runner.native_owner_live() {
        runner.poll()?;
        ensure!(Instant::now() < limit, "Old Coordinator not reaped");
        std::thread::sleep(Duration::from_millis(10));
    }
    // Closing the old Coordinator leaves the pre-first reservation inert:
    // the two ordinary actual results are complete without fabricating a
    // resident run, cancellation or scientific verification.
    let unassigned=runner.state().store.result_completion(&project_snapshot.id,project_snapshot.generation)?;
    let proof=unassigned.resident_service.context("Missing inert reservation result witness")?;
    assert_eq!(proof.task_id,reserved);assert_eq!(proof.status,TaskStatus::Pending);
    assert_eq!(proof.reservation_sequence,Some(reservation.sequence));assert!(proof.assignment_sequence.is_none());
    assert_eq!(proof.attempt_count,0);assert_eq!(proof.coordinator_epoch,first_epoch);
    let launch = runner.prepare_native_coordinator(&project, &coordinator, workflow)?;
    runner.start_native_coordinator(launch, true)?;
    let ready = await_ready(&mut runner)?;
    assert_ne!(ready.epoch, first_epoch);
    assert!(runner.start_native_resident_launch(stale, true).is_err());
    let choices = runner.native_resident_choices(&project)?;
    assert_eq!(choices.len(), 1);
    assert_eq!(choices[0].task_id, reserved);
    assert!(choices[0].can_renew && choices[0].renewal_required && choices[0].reservation_rebind);
    assert!(runner.prepare_native_resident_launch(&project, &reserved, choices[0].task_revision, vec![reference.clone()], false).is_err());
    assert!(runner.prepare_native_resident_renewal(&project, vec![reference.clone()]).is_err(),"Pre-first rebind must not review source references");
    let review = runner.prepare_native_resident_renewal(&project, vec![])?;
    assert!(review.is_reservation_rebind() && review.references().is_empty());
    assert!(runner.approve_native_resident_renewal(review, false).is_err());
    let review = runner.prepare_native_resident_renewal(&project, vec![])?;
    assert!(review.is_reservation_rebind() && review.references().is_empty());
    assert_eq!(runner.approve_native_resident_renewal(review, true)?, reserved);
    let current = runner.native_coordinator_progress()?.unwrap().resident_reservation.unwrap();
    assert_eq!(current.task_id, reserved);
    assert_eq!(current.origin_sequence, reservation.origin_sequence);
    assert!(current.sequence > reservation.sequence);
    let choice = runner.native_resident_choices(&project)?.pop().context("Same re-bound reservation")?;
    assert!(!choice.renewal_required);
    let review = runner.prepare_native_resident_launch(&project, &reserved, choice.task_revision, vec![reference], false)?;
    assert!(runner.start_native_resident_launch(review, false).is_err());
    let reference = runner.native_resident_references(&project)?.pop().context("Exact linked fixture reference")?.reference_id;
    let review = runner.prepare_native_resident_launch(&project, &reserved, choice.task_revision, vec![reference], false)?;
    let attempt = runner.start_native_resident_launch(review, true)?;
    let limit = Instant::now() + Duration::from_secs(20);
    let live = loop {
        runner.poll()?;
        if let Some(live) = runner.native_resident_owner_view(&project)?.filter(|v| v.phase == NativeResidentOwnerPhase::NeedsSourceReview && v.actor.is_some()) { break live; }
        ensure!(Instant::now() < limit, "Same resident was not actually launched");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(live.task_id, reserved);
    assert_eq!(live.attempt_id.as_deref(), Some(attempt.as_str()));
    assert!(live.provider.is_none() && !live.local_only);
    runner.stop_native_resident_exact(&project, &live, true)?;
    runner.shutdown_blocking()?;
    let store = StudyStore::open(&schedule)?;
    assert_eq!(store.resident_task_id()?.as_deref(), Some(reserved.as_str()));
    let progress = store.coordinator_progress()?.unwrap();
    assert_eq!(progress.resident_reservation.unwrap().origin_sequence, reservation.origin_sequence);
    assert_eq!(progress.resident_verifier.unwrap().task_id, reserved);
    assert_eq!(store.dashboard()?.timelines[&reserved].attempt_count, 1);
    assert!(store.snapshot()?.tasks.iter().all(|t| t.active_run.is_none()));
    let completion=store.result_completion(&project_snapshot.id,project_snapshot.generation)?;
    let proof=completion.resident_service.as_ref().context("Missing stopped resident result witness")?;
    assert_eq!(proof.task_id,reserved);assert_eq!(proof.status,TaskStatus::Cancelled);assert_eq!(proof.attempt_count,1);
    assert_eq!(proof.delegation_sequence,reservation.origin_sequence);
    assert_eq!(proof.reservation_sequence,Some(current.sequence));assert!(proof.assignment_sequence.is_some_and(|v|v>current.sequence));
    drop(store);
    // Exercise actual released result path on the new reservation topology,
    // not only an in-memory completion predicate.
    use crate::{research_result::{ResearchResultManifest,ResultFileRole},research_result_controller::{ArchiveProject,ArchiveLifetime},
        research_result_service::{ArchiveRequest,ArchiveFileRequest,ArchiveConfirmation,ArchiveCommitOutcome}};
    std::fs::write(project.workspace().join("report.md"),b"# Actual ordinary deliverables")?;
    let mut lib=litshop_core::Library::open(&library)?;
    let lifetime=ArchiveLifetime::default();let guard=lifetime.guard();
    let inspected=ArchiveProject::inspect(lib.root(),project.root(),&guard)?;
    let review=inspected.prepare(&lib,ArchiveRequest{title:"Reservation result".into(),selected:vec![ArchiveFileRequest{path:"report.md".into(),role:ResultFileRole::FinalReport}],remote_snapshot:None},true,&guard,&||true)?;
    assert_eq!(review.view().preview.contents.resident_service,completion.resident_service);
    let approval=ArchiveConfirmation{candidate_unit_id:review.view().preview.unit_id.clone(),review_sha256:review.view().review_sha256.clone(),approved:true};
    let ArchiveCommitOutcome::Published{selection}=review.confirm(&mut lib,approval,&||true)? else{anyhow::bail!("Actual reservation result not sealed")};
    let manifest=ResearchResultManifest::from_unit(&lib.load(&selection.selected_unit_id)?)?;
    assert_eq!(manifest.contents.resident_service,completion.resident_service);
    assert_eq!(manifest.contents.tasks.iter().find(|t|t.id==reserved).unwrap().status,TaskStatus::Cancelled);
    Ok(())
}
