use super::{approval_visible,i18n};
use anyhow::{Context,Result};
use litshop_plugins::agent_profiles::AgentRegistry;

pub(super) fn remove_profile_checked(path:&std::path::Path,projects:&std::path::Path,library:&std::path::Path,id:&str,revision:u64)->Result<AgentRegistry>{
    use litshop_research::study_project::{list_project_paths,StudyProject};
    let _lease=litshop_plugins::agent_profiles::ProfileUseLease::exclusive(path,id).context(i18n::text("agent.delete.busy"))?;
    for root in list_project_paths(projects,library)?{
        let project=StudyProject::open(&root,library)?;let state=project.snapshot()?;
        let routes=project.role_routing()?;
        anyhow::ensure!(!litshop_research::study_project::StudyAgentRole::SELECTABLE.into_iter().any(|role|routes.selected(&state,role).is_some_and(|b|b.profile_id==id)), "{}: {}",i18n::text("agent.delete.role"),approval_visible(&state.name));
        anyhow::ensure!(!state.agent_bindings.iter().any(|b|!b.retired&&b.profile_id==id),"{}: {}",i18n::text("agent.delete.role"),approval_visible(&state.name));
    }
    let mut registry=AgentRegistry::load(path)?;registry.remove(id,revision)?;registry.save(path)?;Ok(registry)
}

#[cfg(test)]
mod deletion_tests {
    use super::*;
    use litshop_plugins::agent_profiles::AgentProfile;
    use litshop_research::study_project::{StudyAgentRole, StudyProject};
    #[test]
    fn selected_last_stale_in_use_and_bound() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let lib = tmp.path().join("library");
        let projects = tmp.path().join("projects");
        std::fs::create_dir(&lib)?;
        let reg = tmp.path().join("registry.json");
        let program = std::env::current_exe()?;
        let a=AgentProfile::new("First".into(),program.clone())?;
        let b=AgentProfile::new("Second".into(),program)?;
        let mut registry=AgentRegistry::load(&reg)?;
        registry.insert(a.clone())?;registry.insert(b.clone())?;
        registry.set_default(Some(&b.id))?;registry.save(&reg)?;
        let before=std::fs::read(&reg)?;
        let locked=litshop_plugins::agent_profiles::ProfileUseLease::exclusive(&reg,&a.id)?;
        assert!(remove_profile_checked(&reg,&projects,&lib,&a.id,1).is_err());
        drop(locked);
        assert!(remove_profile_checked(&reg,&projects,&lib,&a.id,2).is_err());
        assert_eq!(before,std::fs::read(&reg)?);
        let next=remove_profile_checked(&reg,&projects,&lib,&a.id,1)?;
        assert_eq!(next.profiles,vec![b.clone()]);
        let project=StudyProject::create(&projects,&lib,"Thesis","")?;
        let state=project.snapshot()?;
        let bound=project.declare_agent(state.generation,StudyAgentRole::Executor,"Research",&b.id,&b.name)?;
        assert!(remove_profile_checked(&reg,&projects,&lib,&b.id,1).is_err());
        let retired=project.retire_agent(bound.generation,&bound.agent_bindings[0].id)?;
        let routes=project.save_role_routing(&retired,0,&[(StudyAgentRole::Coordinator,Some(b.clone()))],&reg)?;
        assert!(remove_profile_checked(&reg,&projects,&lib,&b.id,1).is_err());
        project.save_role_routing(&retired,routes.revision,&[(StudyAgentRole::Coordinator,None)],&reg)?;
        let transcript=tmp.path().join("transcript");std::fs::write(&transcript,"preserved")?;
        let empty=remove_profile_checked(&reg,&projects,&lib,&b.id,1)?;
        assert!(empty.profiles.is_empty()&&empty.default_id.is_none());
        assert!(AgentRegistry::load(&reg)?.profiles.is_empty());
        assert_eq!(std::fs::read(&transcript)?,b"preserved");
        assert_eq!(project.snapshot()?.agent_bindings,retired.agent_bindings);
        Ok(())
    }
}
