//! Fixed built-in role guidance, independent of model profiles, host paths,
//! permission policy and tool registration. These templates are selected only
//! using a host-reviewed research role, never by model-supplied strings.
use crate::study_project::StudyAgentRole;

pub fn guidance(role:StudyAgentRole)->&'static str{
    match role{
        StudyAgentRole::Coordinator=>include_str!("role_workspace_guidance/coordinator.md"),
        StudyAgentRole::Executor=>include_str!("role_workspace_guidance/executor.md"),
        StudyAgentRole::Verifier=>include_str!("role_workspace_guidance/verifier.md"),
        StudyAgentRole::Writer=>include_str!("role_workspace_guidance/writer.md"),
        StudyAgentRole::Reviewer=>include_str!("role_workspace_guidance/reviewer.md"),
        StudyAgentRole::Researcher=>include_str!("role_workspace_guidance/researcher.md"),
        StudyAgentRole::Custom=>include_str!("role_workspace_guidance/custom.md"),
    }.trim_end()
}
/// Preserve a single replaceable role recommendation section, distinct
/// from shared workspace conventions and the actual capability directory.
/// The template never receives a private profile.
pub(crate) fn append(text:&mut String,role:StudyAgentRole){
    if !text.is_empty(){text.push_str("\n\n");}
    text.push_str("Default role-specific workspace guidance (recommendations, relative to the research workspace):\n");
    text.push_str(guidance(role));
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn role_guidance_is_bounded_distinct_relative_and_not_a_tool_grant(){
        use StudyAgentRole::*;
        let exec=guidance(Executor);let writer=guidance(Writer);
        for needle in ["pyproject.toml","src/<package>/","src/python/<package>/","src/cpp/","scikit-build-core","pybind11","CLI/EXE","CMake/CTest","scripts/*.py","pip install","tmp/"]{
            assert!(exec.contains(needle),"{needle}");
        }
        for needle in ["LaTeX","writing/main.tex","writing/sections/","writing/figures/","writing/tables/","writing/refs.bib","writing/appendices/","results/","tmp/latex/","version and license"]{
            assert!(writer.contains(needle),"{needle}");
        }
        assert!(!exec.contains("writing/main.tex")&&!writer.contains("scikit-build-core"));
        let mut common=String::new();crate::prompt_framework::PromptAssembler::workspace(&mut common);
        assert!(common.contains(".venv/")&&common.contains("node_modules/")&&common.contains("root tmp/ directory"));
        assert!(!exec.contains(".venv/")&&!exec.contains("node_modules/"));

        assert!(guidance(Verifier).contains("numerical tolerances")&&guidance(Reviewer).contains("statistical validity"));
        for needle in ["literature authenticity","DOI","original passage","supports the particular claim","unconfirmed","incorrect","insufficient evidence"]{assert!(guidance(Verifier).contains(needle),"{needle}");}
        assert!(guidance(Coordinator).contains("shared evidence lineage"));
        assert!(guidance(Researcher).contains("testable hypotheses")&&guidance(Researcher).contains("unrun")&&guidance(Researcher).contains("research/plans/"));
        let mut variants=std::collections::BTreeSet::new();
        for role in StudyAgentRole::ALL{
            let value=guidance(role);
            assert!(value.len()<=2500&&variants.insert(value)&&!value.contains('\0'));
            for forbidden in ["/home/","/Users/","C:\\","profile_id","owner_scope","automatic authorization","grant token","run_program"]{
                assert!(!value.contains(forbidden));
            }
            let mut assembled="BASE".to_owned();append(&mut assembled,role);
            assert_eq!(assembled.matches("Default role-specific workspace guidance").count(),1);
        }
    }
}
