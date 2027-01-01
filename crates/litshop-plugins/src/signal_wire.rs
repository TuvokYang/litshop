//! Shared native/XML syntax for one frozen-graph signal. Model supplies data
//! and an output-port name only; source, attempts, destination and approval
//! are resolved from actual host actor and immutable graph.
use anyhow::{ensure,Context,Result};
use serde_json::{json,Value};
pub const TOOL:&str="emit_signal";
pub const KEYS:&[&str]=&["output_port","data"];
const MAX_BYTES:usize=24*1024;
pub fn parse(args:&Value)->Result<(&str,&Value)>{
    let o=args.as_object().context("Signal arguments must be an object")?;
    ensure!(o.len()==2&&o.keys().all(|k|KEYS.contains(&k.as_str()))&&serde_json::to_vec(args)?.len()<=MAX_BYTES,"Invalid signal shape or byte budget");
    let port=o.get("output_port").and_then(Value::as_str).context("Output port required")?;
    ensure!(!port.is_empty()&&port.len()<=64&&port.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_'||b==b'-'),"Invalid output port");
    let data=o.get("data").filter(|v|v.is_object()).context("Typed signal data required")?;
    Ok((port,data))
}
pub fn definition(ports:&[String])->Value{
    json!({"name":TOOL,"description":"Emit evidence through one declared output port.",
        "inputSchema":{"type":"object","additionalProperties":false,"required":["output_port","data"],"properties":{
            "output_port":{"type":"string","enum":ports},
            "data":{"type":"object","additionalProperties":false,"required":["summary"],"properties":{
                "summary":{"type":"string","minLength":1,"maxLength":128},
                "references":{"type":"array","maxItems":16,"items":{"type":"object","additionalProperties":false,
                    "required":["reference_id","reference_generation","unit_id","unit_revision","status"],"properties":{
                        "reference_id":{"type":"string"},"reference_generation":{"type":"integer","minimum":1},
                        "unit_id":{"type":"string"},"unit_revision":{"type":"integer","minimum":1},"status":{"enum":["attached","missing","detached"]},
                        "doi":{"type":["string","null"]},"locator":{"type":["object","null"],"properties":{"kind":{"enum":["pdf_page","section"]},"page":{"type":"integer","minimum":1},"title":{"type":"string"}}}}}},
                "artifacts":{"type":"array","maxItems":16,"items":{"type":"object","required":["relative_path","sha256"],"additionalProperties":false,
                    "properties":{"relative_path":{"type":"string"},"sha256":{"type":"string","minLength":64,"maxLength":64}}}},
                "remaining_todo_ids":{"type":"array","maxItems":32,"items":{"type":"string"}},
                "verification":{"type":["object","null"],"additionalProperties":false,"required":["category","outcome","summary","reference_ids","artifact_paths"],"properties":{
                    "category":{"enum":["literature_authenticity","citation_support","experiment_reproduction","code_reproduction"]},
                    "outcome":{"enum":["supported","not_supported","inconclusive"]},"summary":{"type":"string","maxLength":128},
                    "reference_ids":{"type":"array","maxItems":16,"items":{"type":"string"}},"artifact_paths":{"type":"array","maxItems":16,"items":{"type":"string"}}}}
            }}
        }}
    })
}
#[cfg(test)]
mod tests{use super::*;#[test]fn rejects_model_supplied_routing_identity(){assert!(parse(&json!({"output_port":"plan_ready","data":{"summary":"evidence"}})).is_ok());assert!(parse(&json!({"output_port":"plan_ready","data":{},"session_epoch":"fake"})).is_err());}}
