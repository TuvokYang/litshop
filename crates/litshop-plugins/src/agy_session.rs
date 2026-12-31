//! Antigravity's opt-in session/new system-instruction carrier. This is not a
//! custom-tools capability, a permission grant, or a model turn.
use serde_json::Value;

/// Exact advertised AGY-specific append carrier for session/new only.
pub(crate) fn append_advertised(caps:&Value)->bool {
    caps.pointer("/_meta/antigravity/systemPrompt/append").and_then(Value::as_bool)==Some(true)
}
/// Read-only new-session capability, not proof that instructions have been
/// accepted, that load/resume accepts the carrier, or that tools are granted.
pub(crate) fn supports_new_session_instructions(caps:&Value)->bool {
    caps.pointer("/sessionCapabilities/systemPrompt").is_some_and(Value::is_object)
        || append_advertised(caps)
}
pub(crate) fn append_on_new(caps: &Value, reviewed: Option<&str>, params: &mut Value) -> bool {
    let Some(prompt) = reviewed else { return false };
    if params.get("systemPrompt").is_some()
        || !append_advertised(caps)
    {
        return false;
    }
    params["_meta"]["antigravity"]["systemPrompt"]["append"] = Value::String(prompt.to_owned());
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn negotiated_real_agy_capabilities_add_only_reviewed_instructions() {
        // Observed from the unmodified Google Linux 1.6.2 binary, ACP v1.
        let caps = json!({"_meta":{"antigravity":{"tier":true,"systemPrompt":{"append":true},"autoReview":true,"turnUsage":true}},"mcpCapabilities":{"http":true}});
        let mut params = json!({"cwd":"/scratch","mcpServers":[],"_meta":{"unrelated":{"v":1}}});
        assert!(supports_new_session_instructions(&caps));
        assert!(append_on_new(&caps, Some("研究规范"), &mut params));
        assert_eq!(
            params,
            json!({"cwd":"/scratch","mcpServers":[],"_meta":{"unrelated":{"v":1},"antigravity":{"systemPrompt":{"append":"研究规范"}}}})
        );
    }

    #[test]
    fn no_unadvertised_instruction_or_implicit_transport_change() {
        let cases = [
            json!(null),
            json!({}),
            json!({"mcpCapabilities":{"http":true}}),
            json!({"_meta":{"antigravity":{"systemPrompt":true}}}),
            json!({"_meta":{"antigravity":{"systemPrompt":{"append":false}}}}),
            json!({"_meta":{"antigravity":{"systemPrompt":{"append":"true"}}}}),
        ];
        for caps in cases {
            assert!(!supports_new_session_instructions(&caps));
            let baseline = json!({"mcpServers":[]});
            let mut p = baseline.clone();
            assert!(!append_on_new(&caps, Some("private"), &mut p));
            assert_eq!(p, baseline);
        }
    }

    #[test]
    fn no_duplicate_when_generic_field_was_used_and_no_default_prompt() {
        let caps = json!({"_meta":{"antigravity":{"systemPrompt":{"append":true}}}});
        let base = json!({"systemPrompt":{"mode":"append"},"mcpServers":[]});
        let mut p = base.clone();
        assert!(!append_on_new(&caps, Some("abc"), &mut p));
        assert_eq!(p, base);
        assert!(supports_new_session_instructions(&json!({"sessionCapabilities":{"systemPrompt":{}}})));
        assert!(!supports_new_session_instructions(&json!({"sessionCapabilities":{"systemPrompt":true}})));
        let mut p = json!({});
        assert!(!append_on_new(&caps, None, &mut p));
        assert_eq!(p, json!({}));
    }
}
