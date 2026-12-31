//! Canonical native/XML input admission for independently granted study TODOs.
//! Parsing grants no project, journal, execution or filesystem authority.
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::collections::BTreeSet;
pub const READ_TOOLS: &[&str] = &[
    "list_study_tasks",
    "get_study_task",
    "list_study_task_history",
    "list_study_task_checkpoints",
    "inspect_study_task_dependencies",
];
pub const DELEGATE:&str="delegate_study_task";
/// Pending work intent only. It creates neither a session nor permissions.
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq,serde::Serialize,serde::Deserialize)]
#[serde(rename_all="snake_case")]
pub enum DelegationIntent{#[default] OneShot,ResidentVerifier}
impl DelegationIntent{pub fn is_one_shot(&self)->bool{*self==Self::OneShot}}
pub const WRITE_TOOLS: &[&str] = &[
    DELEGATE,
    "add_study_task",
    "update_study_task",
    "invalidate_study_task",
    "append_study_task_checkpoint",
];
pub fn is_todo_tool(name: &str) -> bool {
    READ_TOOLS.contains(&name) || WRITE_TOOLS.contains(&name)
}
#[derive(Clone, Debug)]
pub struct TodoSpec {
    pub title: String,
    pub prompt: String,
    pub dependencies: Vec<String>,
    pub parent_id: Option<String>,
}
#[derive(Clone, Debug)]
pub struct CheckpointInput {
    pub stage: String,
    pub narrative: String,
    pub blockers: Vec<String>,
    pub sources: Vec<(String, u64)>,
}
#[derive(Clone, Debug)]
pub enum TodoInvocation {
    List {
        offset: usize,
        limit: usize,
        expected_schedule: Option<u64>,
    },
    Get {
        id: String,
        expected: u64,
        expected_schedule: u64,
    },
    Dependencies {
        id: String,
        expected: u64,
        expected_schedule: u64,
        offset: usize,
        limit: usize,
    },
    History {
        after: u64,
        limit: usize,
        expected_schedule: u64,
        task_id: Option<String>,
    },
    Delegate {expected_schedule:u64,spec:TodoSpec,candidate_id:String,rules:Vec<String>,role_prompt_override:Option<String>,intent:DelegationIntent},
    Add {
        expected_schedule: u64,
        spec: TodoSpec,
    },
    Update {
        id: String,
        expected: u64,
        expected_schedule: u64,
        spec: TodoSpec,
    },
    Invalidate {
        id: String,
        expected: u64,
        expected_schedule: u64,
        reason: String,
    },
    Checkpoints {
        id: String,
        expected: u64,
        expected_schedule: u64,
        after: u64,
        limit: usize,
    },
    AppendCheckpoint {
        id: String,
        expected: u64,
        expected_schedule: u64,
        input: CheckpointInput,
    },
}
fn id(v: &Value) -> Result<String> {
    let s = v.as_str().context("TODO ID required")?;
    ensure!(
        uuid::Uuid::parse_str(s).is_ok_and(|u| !u.is_nil() && u.to_string() == s),
        "invalid canonical TODO ID"
    );
    Ok(s.to_owned())
}
fn uint(v: &Value, min: u64, max: u64) -> Result<u64> {
    let n = v.as_u64().context("TODO integer required")?;
    ensure!((min..=max).contains(&n), "TODO integer outside bounds");
    Ok(n)
}
fn text(v: &Value, max: usize, empty: bool) -> Result<String> {
    let s = v.as_str().context("TODO text required")?;
    ensure!(
        s.len() <= max && (empty || !s.trim().is_empty()) && !s.contains('\0'),
        "invalid TODO text"
    );
    Ok(s.to_owned())
}
fn spec(v: &Value) -> Result<TodoSpec> {
    let deps = v["dependencies"]
        .as_array()
        .context("TODO dependencies required")?;
    ensure!(deps.len() <= 64, "TODO dependency limit");
    let dependencies = deps.iter().map(id).collect::<Result<Vec<_>>>()?;
    ensure!(
        dependencies.iter().collect::<BTreeSet<_>>().len() == dependencies.len(),
        "duplicate TODO dependency"
    );
    let parent_id = if v["parent_id"].is_null() {
        None
    } else {
        Some(id(&v["parent_id"])?)
    };
    Ok(TodoSpec {
        title: text(&v["title"], 512, false)?,
        prompt: text(&v["prompt"], 16384, true)?,
        dependencies,
        parent_id,
    })
}
pub fn allowed_keys(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "list_study_tasks" => &["offset", "limit", "expected_schedule_revision"],
        "inspect_study_task_dependencies" => &["id", "expected_revision", "expected_schedule_revision", "offset", "limit"],
        "get_study_task" => &["id", "expected_revision", "expected_schedule_revision"],
        "list_study_task_history" => &["after", "limit", "expected_schedule_revision", "task_id"],
        "list_study_task_checkpoints" => &[
            "id",
            "expected_revision",
            "expected_schedule_revision",
            "after",
            "limit",
        ],
        "append_study_task_checkpoint" => &[
            "id",
            "expected_revision",
            "expected_schedule_revision",
            "stage",
            "narrative",
            "blockers",
            "sources",
        ],
        DELEGATE => &["expected_schedule_revision","title","prompt","dependencies","candidate_id","rules","role_prompt_override","intent"],
        "add_study_task" => &[
            "expected_schedule_revision",
            "title",
            "prompt",
            "dependencies",
            "parent_id",
        ],
        "update_study_task" => &[
            "id",
            "expected_revision",
            "expected_schedule_revision",
            "title",
            "prompt",
            "dependencies",
            "parent_id",
        ],
        "invalidate_study_task" => &[
            "id",
            "expected_revision",
            "expected_schedule_revision",
            "reason",
        ],
        _ => return None,
    })
}
pub fn parse(name: &str, v: &Value) -> Result<TodoInvocation> {
    let keys = allowed_keys(name).context("unknown TODO tool")?;
    let obj = v.as_object().context("TODO arguments object required")?;
    ensure!(
        obj.keys().all(|k| keys.contains(&k.as_str())) && serde_json::to_vec(v)?.len() <= 32 * 1024,
        "unknown or excessive TODO arguments"
    );
    let expected_schedule = || uint(&v["expected_schedule_revision"], 1, 100000);
    let expected = || uint(&v["expected_revision"], 1, 100000);
    Ok(match name {
        "list_study_tasks" => {
            let offset = uint(&v["offset"], 0, 4096)? as usize;
            let expected_schedule = v
                .get("expected_schedule_revision")
                .map(|x| uint(x, 1, 100000))
                .transpose()?;
            ensure!(
                offset == 0 || expected_schedule.is_some(),
                "TODO page requires exact schedule revision"
            );
            TodoInvocation::List {
                offset,
                limit: uint(&v["limit"], 1, 32)? as usize,
                expected_schedule,
            }
        }
        "inspect_study_task_dependencies" => TodoInvocation::Dependencies {
            id: id(&v["id"])?,
            expected: expected()?,
            expected_schedule: expected_schedule()?,
            offset: uint(&v["offset"], 0, 4096)? as usize,
            limit: uint(&v["limit"], 1, 32)? as usize,
        },
        "get_study_task" => TodoInvocation::Get {
            id: id(&v["id"])?,
            expected: expected()?,
            expected_schedule: expected_schedule()?,
        },
        "list_study_task_history" => TodoInvocation::History {
            after: uint(&v["after"], 0, 100000)?,
            limit: uint(&v["limit"], 1, 32)? as usize,
            expected_schedule: expected_schedule()?,
            task_id: v.get("task_id").map(id).transpose()?,
        },
        DELEGATE => {
            let spec=spec(v)?; ensure!(!spec.prompt.trim().is_empty(),"Subtask requires a prompt");
            let candidate_id=id(&v["candidate_id"])?;
            let rules=v.get("rules").map(|r|->Result<Vec<String>>{let list=r.as_array().context("Coordinator rules must be an array")?;ensure!(list.len()<=8,"Too many Coordinator rules");list.iter().map(|s|text(s,1024,false)).collect()}).transpose()?.unwrap_or_default();
            let role_prompt_override=v.get("role_prompt_override").map(|s|text(s,4096,false)).transpose()?;
            let intent=match v.get("intent"){None=>DelegationIntent::OneShot,Some(v)=>serde_json::from_value::<DelegationIntent>(v.clone()).context("Unknown delegation intent")?};
            ensure!(intent.is_one_shot()||spec.dependencies.is_empty(),"Persistent verifier cannot be a dependency-bound one-shot task");
            TodoInvocation::Delegate{expected_schedule:expected_schedule()?,spec,candidate_id,rules,role_prompt_override,intent}
        }
        "add_study_task" | "update_study_task" => {
            ensure!(
                obj.contains_key("parent_id"),
                "explicit TODO parent_id required"
            );
            let spec = spec(v)?;
            if name == "add_study_task" {
                TodoInvocation::Add {
                    expected_schedule: expected_schedule()?,
                    spec,
                }
            } else {
                TodoInvocation::Update {
                    id: id(&v["id"])?,
                    expected: expected()?,
                    expected_schedule: expected_schedule()?,
                    spec,
                }
            }
        }
        "list_study_task_checkpoints" => TodoInvocation::Checkpoints {
            id: id(&v["id"])?,
            expected: expected()?,
            expected_schedule: expected_schedule()?,
            after: uint(&v["after"], 0, 100000)?,
            limit: uint(&v["limit"], 1, 32)? as usize,
        },
        "append_study_task_checkpoint" => {
            let stage = v["stage"].as_str().context("checkpoint stage required")?;
            ensure!(
                [
                    "observation",
                    "milestone",
                    "blocked",
                    "decision",
                    "next_step"
                ]
                .contains(&stage),
                "invalid checkpoint stage"
            );
            let blockers = v["blockers"]
                .as_array()
                .context("checkpoint blocker list required")?;
            ensure!(
                blockers.len() <= 16 && (stage != "blocked" || !blockers.is_empty()),
                "invalid checkpoint blockers"
            );
            let blockers = blockers
                .iter()
                .map(|v| text(v, 1024, false))
                .collect::<Result<Vec<_>>>()?;
            let sources = v["sources"]
                .as_array()
                .context("checkpoint reference list required")?;
            ensure!(sources.len() <= 8, "checkpoint reference limit");
            let mut seen = BTreeSet::new();
            let mut resolved = Vec::new();
            for source in sources {
                let object = source
                    .as_object()
                    .context("checkpoint source object required")?;
                ensure!(
                    object.len() == 2
                        && object.contains_key("reference_id")
                        && object.contains_key("reference_generation"),
                    "exact bound reference identity only"
                );
                let reference = id(&source["reference_id"])?;
                let generation = uint(&source["reference_generation"], 2, u64::MAX)?;
                ensure!(
                    seen.insert((reference.clone(), generation)),
                    "duplicate checkpoint reference"
                );
                resolved.push((reference, generation));
            }
            TodoInvocation::AppendCheckpoint {
                id: id(&v["id"])?,
                expected: expected()?,
                expected_schedule: expected_schedule()?,
                input: CheckpointInput {
                    stage: stage.into(),
                    narrative: text(&v["narrative"], 16384, false)?,
                    blockers,
                    sources: resolved,
                },
            }
        }
        "invalidate_study_task" => TodoInvocation::Invalidate {
            id: id(&v["id"])?,
            expected: expected()?,
            expected_schedule: expected_schedule()?,
            reason: text(&v["reason"], 16384, false)?,
        },
        _ => unreachable!(),
    })
}

#[cfg(test)]
mod delegation_intent_tests{
    use super::*;use serde_json::json;
    #[test]
    fn omitted_intent_is_one_shot_and_only_exact_value_reserves(){
        let mut args=json!({"expected_schedule_revision":1,"title":"Persistent candidate","prompt":"Check sources","dependencies":[],"candidate_id":uuid::Uuid::new_v4().to_string()});
        assert!(matches!(parse(DELEGATE,&args).unwrap(),TodoInvocation::Delegate{intent:DelegationIntent::OneShot,..}));
        args["intent"]=json!("resident_verifier");assert!(matches!(parse(DELEGATE,&args).unwrap(),TodoInvocation::Delegate{intent:DelegationIntent::ResidentVerifier,..}));
        args["dependencies"]=json!([uuid::Uuid::new_v4().to_string()]);assert!(parse(DELEGATE,&args).is_err());args["dependencies"]=json!([]);
        for invalid in [json!(null),json!(true),json!("resident"),json!("ResidentVerifier")]{args["intent"]=invalid;assert!(parse(DELEGATE,&args).is_err());}
        args["intent"]=json!("one_shot");assert!(matches!(parse(DELEGATE,&args).unwrap(),TodoInvocation::Delegate{intent:DelegationIntent::OneShot,..}));
    }
}
