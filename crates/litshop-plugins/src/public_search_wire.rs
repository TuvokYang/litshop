//! Public metadata discovery accepts only literal bounded search text and limit.
use anyhow::{ensure, Context, Result};
use serde_json::Value;
pub(crate) fn is_public_search_tool(name: &str) -> bool {
    crate::agent_profiles::PUBLIC_NETWORK_TOOLS.contains(&name)
}
pub(crate) fn validate(args: &Value) -> Result<()> {
    let obj = args.as_object().context("public search arguments must be an object")?;
    ensure!(obj.len() == 2 && obj.keys().all(|n| matches!(n.as_str(), "query" | "limit")), "public search requires only query and limit");
    let query = args["query"].as_str().context("query must be text")?;
    ensure!(!query.trim().is_empty() && query == query.trim() && query.len() <= 512 && !query.chars().any(char::is_control), "invalid public search query");
    ensure!(args["limit"].as_u64().is_some_and(|n| (1..=10).contains(&n)), "invalid public search limit");
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*; use serde_json::json;
    #[test] fn exact_bounded_query() {
        assert!(validate(&json!({"query":"科学 & research","limit":10})).is_ok());
        for args in [json!({"query":"x","limit":11}),json!({"query":"x","limit":1,"provider":"other"}),json!({"query":"x","limit":1.0}),json!({"query":" x","limit":1}),json!({"query":"a\nb","limit":1}),json!({"query":"a".repeat(513),"limit":1})] {assert!(validate(&args).is_err());}
    }
}
