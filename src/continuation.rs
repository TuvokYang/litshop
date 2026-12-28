//! Bounded local continuation scheduler shared by independent recovery and
//! explicit local continuation. Core owns authenticated cursor validation,
//! not this adapter; it never changes native authority or contacts a server.
use litshop_core::{Library, SourceCoverageRange, SourceCoverageState};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Default, Serialize)]
pub struct PlainReport {
    pub steps: u32,
    pub new_covered_bytes: u64,
    pub errors: BTreeMap<String, String>,
}
#[derive(Debug, Default, Serialize)]
pub struct SemanticReport {
    pub steps: u32,
    pub completed_sources: u32,
    pub errors: BTreeMap<String, String>,
}

pub fn advance(
    lib: &mut Library,
    eligible: Option<&BTreeSet<String>>,
    plaintext_steps: u32,
    semantic_steps: u32,
) -> (PlainReport, SemanticReport) {
    let allowed = |id: &String| eligible.is_none_or(|ids| ids.contains(id));
    let mut plain = PlainReport::default();
    // Preserve the existing deterministic plaintext policy (unit/attachment ID).
    for _ in 0..plaintext_steps {
        let cursors = match lib.pending_plaintext_indexes() {
            Ok(c) => c,
            Err(error) => {
                plain
                    .errors
                    .insert("projection".into(), format!("{error:#}"));
                break;
            }
        };
        let Some(cursor) = cursors.into_iter().find(|c| {
            allowed(&c.unit_id)
                && !plain
                    .errors
                    .contains_key(&format!("{}/{}", c.unit_id, c.attachment_id))
        }) else {
            break;
        };
        let label = format!("{}/{}", cursor.unit_id, cursor.attachment_id);
        match lib.advance_plaintext_index(&cursor, 4 * 1024 * 1024) {
            Ok(progress) => {
                plain.steps += 1;
                let end = progress
                    .next
                    .as_ref()
                    .map(|x| x.next_byte)
                    .unwrap_or_else(|| {
                        progress
                            .coverage
                            .ranges
                            .iter()
                            .filter_map(|r| match r {
                                SourceCoverageRange::Bytes { end_byte, .. } => Some(*end_byte),
                                _ => None,
                            })
                            .max()
                            .unwrap_or(cursor.next_byte)
                    });
                plain.new_covered_bytes = plain
                    .new_covered_bytes
                    .saturating_add(end.saturating_sub(cursor.next_byte));
                if progress.next.as_ref() == Some(&cursor) {
                    plain.errors.insert(
                        label,
                        "plaintext cursor did not advance; explicit review required".into(),
                    );
                }
            }
            Err(error) => {
                plain.errors.insert(label, format!("{error:#}"));
            }
        }
    }
    let mut semantic = SemanticReport::default();
    // Whole semantic records use a separate bounded queue. Round-robin over
    // locally eligible identities; no-progress is never silently retried.
    let mut previous: Option<String> = None;
    let label = |c: &litshop_core::SemanticIndexCursor| format!("{}/{}", c.unit_id, c.attachment_id);
    for _ in 0..semantic_steps {
        let mut cursors = match lib.pending_semantic_indexes() {
            Ok(c) => c,
            Err(error) => {
                semantic
                    .errors
                    .insert("projection".into(), format!("{error:#}"));
                break;
            }
        };
        cursors.retain(|c| allowed(&c.unit_id) && !semantic.errors.contains_key(&label(c)));
        cursors.sort_by_cached_key(label);
        let pos = previous
            .as_ref()
            .and_then(|p| cursors.iter().position(|c| label(c) > *p))
            .unwrap_or(0);
        let Some(cursor) = cursors.into_iter().nth(pos) else {
            break;
        };
        let current = label(&cursor);
        previous = Some(current.clone());
        match lib.advance_semantic_index(&cursor, 32 * 1024 * 1024, 1000) {
            Ok(progress) => {
                semantic.steps += 1;
                if progress.next.as_ref() == Some(&cursor) {
                    semantic.errors.insert(
                        current,
                        "semantic cursor did not advance; explicit review required".into(),
                    );
                } else if progress.coverage.state == SourceCoverageState::Complete
                    && progress.next.is_none()
                {
                    semantic.completed_sources += 1;
                }
            }
            Err(error) => {
                semantic.errors.insert(current, format!("{error:#}"));
            }
        }
    }
    (plain, semantic)
}
