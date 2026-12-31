//! A bounded explanation of the verified scheduler's actual dependency
//! projection. Organizational parent_id edges are deliberately excluded.
//! No execution, recovery, mutation, or inference about scientific validity.
use crate::study_scheduler::{StudySnapshot, StudyTask, TaskStatus, MAX_STUDY_TASKS};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// One deterministic shortest path pointer for every discovered predecessor.
/// Returning pointers rather than full paths bounds even deep/diamond DAGs.
fn walk<'a>(
    tasks: &BTreeMap<&'a str, &'a StudyTask>,
    target: &'a str,
    blocked_only: bool,
) -> Result<BTreeMap<&'a str, (usize, &'a str)>> {
    let mut found = BTreeMap::new();
    let mut queue = VecDeque::from([(target, 0usize)]);
    while let Some((id, depth)) = queue.pop_front() {
        let task = tasks.get(id).context("dependency absent from verified projection")?;
        let mut edges = if blocked_only { &task.blocked_by } else { &task.dependencies }
            .iter().map(String::as_str).collect::<Vec<_>>();
        edges.sort_unstable();
        for dep in edges {
            ensure!(dep != target && tasks.contains_key(dep), "invalid dependency projection");
            if let std::collections::btree_map::Entry::Vacant(entry) = found.entry(dep) {
                entry.insert((depth + 1, id));
                queue.push_back((dep, depth + 1));
            }
        }
    }
    Ok(found)
}

pub(crate) fn inspect(
    snapshot: &StudySnapshot,
    usable: &BTreeSet<String>,
    id: &str,
    expected: u64,
    offset: usize,
    limit: usize,
) -> Result<Value> {
    ensure!(snapshot.tasks.len() <= MAX_STUDY_TASKS && (1..=32).contains(&limit), "dependency inspection exceeds bound");
    let tasks: BTreeMap<&str, &StudyTask> = snapshot.tasks.iter().map(|task| (task.id.as_str(), task)).collect();
    ensure!(tasks.len() == snapshot.tasks.len(), "duplicate dependency node");
    let target = tasks.get(id).filter(|task| task.revision == expected).context("task revision changed")?;
    let all = walk(&tasks, target.id.as_str(), false)?;
    let blocked = walk(&tasks, target.id.as_str(), true)?;
    let mut entries = all.into_iter().collect::<Vec<_>>();
    entries.sort_unstable_by_key(|(id, (depth, _))| (*depth, *id));
    ensure!(offset <= entries.len(), "dependency cursor outside predecessor closure");
    let end = (offset + limit).min(entries.len());
    let frontier_count = blocked.keys().filter(|id| tasks[**id].blocked_by.is_empty()).count();
    let unavailable_count = entries.iter().filter(|(id, _)| !usable.contains(*id)).count();
    let items = entries[offset..end].iter().map(|(id, (depth, toward))| {
        let task = tasks[id];
        let available = usable.contains(*id);
        let block = blocked.get(id);
        // The authoritative usability set includes consumed dependency-revision
        // fences; a succeeded node can remain unusable after upstream edits
        // even when its present prerequisites are again usable.
        let reason = if available {
            "usable"
        } else if task.status != TaskStatus::Succeeded {
            "not_succeeded"
        } else if !task.blocked_by.is_empty() {
            "upstream_unusable"
        } else {
            "recorded_result_fence_unusable"
        };
        json!({
            "id":id,"revision":task.revision,"status":task.status,
            "depth":depth,"toward_target":toward,
            "result_usable":available,"usability_reason":reason,
            "blocking_path_toward_target":block.map(|(_,parent)|parent),
            "blocking_depth":block.map(|(depth,_)|depth),
            "blocking_frontier":block.is_some() && task.blocked_by.is_empty()
        })
    }).collect::<Vec<_>>();
    Ok(json!({
        "schedule_revision":snapshot.revision,"task_id":target.id,"task_revision":target.revision,
        "task_status":target.status,"task_result_usable":usable.contains(&target.id),
        "direct_dependencies_ready":target.blocked_by.is_empty(),
        "predecessor_count":entries.len(),"unusable_predecessor_count":unavailable_count,
        "blocking_path_node_count":blocked.len(),"blocking_frontier_count":frontier_count,
        "offset":offset,"items":items,
        "next_offset":if end<entries.len(){Some(end)}else{None},
        "data_is_untrusted":true,"scientific_validity_verified":false
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn task(id:String,dep:Option<String>,status:TaskStatus,blocked:bool)->StudyTask{
        let dependencies=dep.into_iter().collect::<Vec<_>>();
        StudyTask{prompt_config:None, id,title:"untrusted title".into(),prompt:"private prompt".into(),dependencies:dependencies.clone(),parent_id:None,status,revision:1,last_output:None,active_run:None,blocked_by:if blocked {dependencies} else {vec![]},result_usable:false,assigned_agent:None}
    }
    #[test]
    fn deep_chain_has_bounded_pages_and_unique_pointer_depths()->Result<()> {
        let tasks=(0..MAX_STUDY_TASKS).map(|n|task(format!("node{n:04}"),if n>0 {Some(format!("node{:04}",n-1))}else{None},TaskStatus::Pending,true)).collect();
        let snapshot=StudySnapshot{title:"".into(),goal:"".into(),revision:1,tasks};
        let id=format!("node{:04}",MAX_STUDY_TASKS-1);
        let p=inspect(&snapshot,&BTreeSet::new(),&id,1,MAX_STUDY_TASKS-33,32)?;
        assert_eq!(p["items"].as_array().unwrap().len(),32);
        assert_eq!(p["predecessor_count"],MAX_STUDY_TASKS-1);
        assert_eq!(p["blocking_frontier_count"],1);
        assert_eq!(p["items"][31]["id"],"node0000");
        assert_eq!(p["items"][31]["blocking_depth"],MAX_STUDY_TASKS-1);
        assert!(p["next_offset"].is_null());
        assert!(inspect(&snapshot,&BTreeSet::new(),&id,2,0,1).is_err());
        assert!(inspect(&snapshot,&BTreeSet::new(),&id,1,MAX_STUDY_TASKS,1).is_err());
        assert!(serde_json::to_vec(&p)?.len()<32*1024);
        Ok(())
    }
    #[test]
    fn stale_succeeded_result_without_upstream_blocker_not_reported_usable()->Result<()>{
        let tasks=vec![task("a".into(),None,TaskStatus::Succeeded,false),
            task("b".into(),Some("a".into()),TaskStatus::Succeeded,false),
            task("c".into(),Some("b".into()),TaskStatus::Pending,true)];
        let snapshot=StudySnapshot{title:"".into(),goal:"".into(),revision:1,tasks};
        let p=inspect(&snapshot,&BTreeSet::from(["a".into()]),"c",1,0,8)?;
        assert_eq!(p["items"][0]["id"],"b");
        assert_eq!(p["items"][0]["usability_reason"],"recorded_result_fence_unusable");
        assert_eq!(p["items"][0]["blocking_frontier"],true);
        assert_eq!(p["items"][1]["result_usable"],true);
        assert_eq!(p["items"][1]["blocking_path_toward_target"],Value::Null);
        Ok(())
    }
}
