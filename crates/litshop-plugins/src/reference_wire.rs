//! Exact argument and terminal receipt schema for independently selected
//! project reference mutation candidates. No filesystem or network authority.
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
pub const READ_TOOLS: &[&str] = &["list_study_reference_candidates"];
pub const WRITE_TOOLS: &[&str] = &["link_study_reference", "replace_study_reference"];
pub fn is_reference_tool(n: &str) -> bool {
    READ_TOOLS.contains(&n) || WRITE_TOOLS.contains(&n)
}
pub fn allowed_keys(n: &str) -> Option<&'static [&'static str]> {
    Some(match n {
        "list_study_reference_candidates" => &["offset", "limit"],
        "link_study_reference" => &[
            "expected_project_generation",
            "unit_id",
            "expected_literature_revision",
        ],
        "replace_study_reference" => &[
            "expected_project_generation",
            "reference_id",
            "unit_id",
            "expected_literature_revision",
        ],
        _ => return None,
    })
}
#[derive(Debug)]
pub enum ReferenceInvocation {
    List {
        offset: usize,
        limit: usize,
    },
    Link {
        generation: u64,
        unit_id: String,
        revision: u64,
    },
    Replace {
        generation: u64,
        reference_id: String,
        unit_id: String,
        revision: u64,
    },
}
fn uuid(v: &Value) -> Result<String> {
    let s = v.as_str().context("reference unit/lineage ID required")?;
    ensure!(
        ::uuid::Uuid::parse_str(s).is_ok_and(|u| !u.is_nil() && u.to_string() == s),
        "invalid canonical reference ID"
    );
    Ok(s.into())
}
fn number(v: &Value, min: u64, max: u64) -> Result<u64> {
    let n = v.as_u64().context("reference integer required")?;
    ensure!((min..=max).contains(&n), "reference integer outside bound");
    Ok(n)
}
pub fn parse(n: &str, v: &Value) -> Result<ReferenceInvocation> {
    let keys = allowed_keys(n).context("unknown reference tool")?;
    let obj = v
        .as_object()
        .context("reference argument object required")?;
    ensure!(
        obj.len() == keys.len()
            && obj.keys().all(|k| keys.contains(&k.as_str()))
            && serde_json::to_vec(v)?.len() <= 4096,
        "exact reference arguments required"
    );
    Ok(match n {
        "list_study_reference_candidates" => ReferenceInvocation::List {
            offset: number(&v["offset"], 0, 16)? as usize,
            limit: number(&v["limit"], 1, 16)? as usize,
        },
        "link_study_reference" => ReferenceInvocation::Link {
            generation: number(&v["expected_project_generation"], 1, u64::MAX - 1)?,
            unit_id: uuid(&v["unit_id"])?,
            revision: number(&v["expected_literature_revision"], 1, u64::MAX)?,
        },
        "replace_study_reference" => ReferenceInvocation::Replace {
            generation: number(&v["expected_project_generation"], 1, u64::MAX - 1)?,
            reference_id: uuid(&v["reference_id"])?,
            unit_id: uuid(&v["unit_id"])?,
            revision: number(&v["expected_literature_revision"], 1, u64::MAX)?,
        },
        _ => unreachable!(),
    })
}
/// Only this exact tiny schema may cross the revoked project authority after
/// verified atomic publication. No citation data, paths, or new capabilities.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReferenceCommitReceipt {
    pub reference_id: String,
    pub generation: u64,
    pub committed: bool,
    pub terminal: bool,
    pub requires_fresh_scope: bool,
}
pub fn terminal_receipt(name: &str, args: &Value, value: &Value) -> Option<ReferenceCommitReceipt> {
    let expected = if name==crate::acquisition_wire::COMMIT {
        match crate::acquisition_wire::parse(name,args).ok()?{
            crate::acquisition_wire::Invocation::Commit{generation,reference_id,..}=>(generation,Some(reference_id)),
            _=>return None,
        }
    }else{match parse(name, args).ok()? {
        ReferenceInvocation::Link { generation, .. } => (generation, None),
        ReferenceInvocation::Replace {
            generation,
            reference_id,
            ..
        } => (generation, Some(reference_id)),
        _ => return None,
    }};
    let receipt: ReferenceCommitReceipt = serde_json::from_value(value.clone()).ok()?;
    if !receipt.committed
        || !receipt.terminal
        || !receipt.requires_fresh_scope
        || receipt.generation != expected.0.checked_add(1)?
        || uuid(&Value::String(receipt.reference_id.clone())).is_err()
        || expected.1.is_some_and(|id| id != receipt.reference_id)
    {
        return None;
    }
    Some(receipt)
}
