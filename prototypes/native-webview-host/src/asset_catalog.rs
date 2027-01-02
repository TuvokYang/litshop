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
