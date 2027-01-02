//! Exact Angular CSS role images. No request path can add another media file.
//! Each emitted media entry must be byte-identical to its registered icon.
pub const ROLE_MEDIA: &[(&str, &str)] = &[
    ("media/agent-coordinator.svg", "icons/agent-coordinator.svg"),
    ("media/agent-executor.svg", "icons/agent-executor.svg"),
    ("media/agent-researcher.svg", "icons/agent-researcher.svg"),
    ("media/agent-reviewer.svg", "icons/agent-reviewer.svg"),
    ("media/agent-verifier.svg", "icons/agent-verifier.svg"),
    ("media/agent-writer.svg", "icons/agent-writer.svg"),
];
pub fn role_media_icon(name: &str) -> Option<&'static str> {
    ROLE_MEDIA.iter().find(|(media, _)| *media == name).map(|(_, icon)| *icon)
}

/// Exact Angular CLI chunk form used by the independently manifest-bound
/// asset graph. Names still require an exact compiled-table match.
pub fn angular_chunk_name(name: &str) -> bool {
    name.strip_prefix("chunk-").and_then(|rest|rest.strip_suffix(".js"))
        .is_some_and(|stem|stem.len()==8&&stem.bytes().all(|b|b.is_ascii_uppercase()||b.is_ascii_digit()))
}
