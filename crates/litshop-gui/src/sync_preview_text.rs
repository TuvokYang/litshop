//! Local presentation of the coordinator's finite diagnostic vocabulary.
//! Exact scope/action/string matching preserves persisted/wire preview bytes;
//! unrecognized or untrusted text is never guessed at or used as authority.
use litshop_sync::SyncAction::{self, *};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scope {
    Unit,
    Organization,
}

const UNIT: &[(SyncAction, &str, &str)] = &[
    (
        Conflict,
        "known catalog unit disappeared; absence is not deletion",
        "sync.reason.unit-disappeared",
    ),
    (
        RecoverMissingLocal,
        "local unit missing; recover exact remote state, never infer deletion",
        "sync.reason.unit-local-missing",
    ),
    (
        Unchanged,
        "unchanged since device baseline",
        "sync.reason.unit-unchanged",
    ),
    (
        Converged,
        "local and remote complete fingerprints agree",
        "sync.reason.unit-agree",
    ),
    (
        Conflict,
        "identical native tree has contradictory tombstone state",
        "sync.reason.unit-tombstone",
    ),
    (
        Push,
        "only local committed content changed",
        "sync.reason.unit-local-changed",
    ),
    (
        Pull,
        "only remote committed content changed",
        "sync.reason.unit-remote-changed",
    ),
    (
        Conflict,
        "both local and remote changed; semantic merge/review required",
        "sync.reason.unit-diverged",
    ),
    (
        Converged,
        "local and remote complete fingerprints agree without prior baseline",
        "sync.reason.unit-unbased-agree",
    ),
    (
        Conflict,
        "different local and remote content without a common synchronized baseline",
        "sync.reason.unit-unbased-diverged",
    ),
    (
        Push,
        "new local committed unit",
        "sync.reason.unit-new-local",
    ),
    (
        Pull,
        "new remote committed unit",
        "sync.reason.unit-new-remote",
    ),
    (Unchanged, "no unit", "sync.reason.unit-none"),
];
const ORGANIZATION: &[(SyncAction, &str, &str)] = &[
    (
        Conflict,
        "Adapter has no local organization snapshot; unknown is not empty",
        "sync.reason.org-unknown-local",
    ),
    (
        Unchanged,
        "Organization unchanged from authenticated baseline",
        "sync.reason.org-unchanged",
    ),
    (
        Converged,
        "Organization contents match",
        "sync.reason.org-agree",
    ),
    (
        Push,
        "Initialize organization metadata on legacy/empty remote",
        "sync.reason.org-initialize",
    ),
    (
        Pull,
        "Only remote organization changed",
        "sync.reason.org-remote-changed",
    ),
    (
        Push,
        "Only local organization changed",
        "sync.reason.org-local-changed",
    ),
    (
        Conflict,
        "Known remote organization disappeared; explicit local recovery required",
        "sync.reason.org-disappeared",
    ),
    (
        Conflict,
        "Independent or unbased organization edits; select exact version explicitly",
        "sync.reason.org-diverged",
    ),
];
const WARNING: &[(&str, &str)] = &[
    ("No published remote library catalog. Initial synchronization requires a verified empty independent-unit discovery; existing roots require explicit recovery and catalog reconstruction.", "sync-no-catalog"),
    ("unfinished device transaction; resume or explicitly abandon; new approval is blocked", "sync.reason.warning-pending"),
];
const UNKNOWN: &str = "sync.reason.unknown";

fn reason_key(scope: Scope, action: SyncAction, reason: &str) -> &'static str {
    let table = match scope {
        Scope::Unit => UNIT,
        Scope::Organization => ORGANIZATION,
    };
    table
        .iter()
        .find_map(|(expected, raw, key)| (*expected == action && *raw == reason).then_some(*key))
        .unwrap_or(UNKNOWN)
}
fn warning_key(warning: &str) -> &'static str {
    WARNING
        .iter()
        .find_map(|(raw, key)| (*raw == warning).then_some(*key))
        .unwrap_or(UNKNOWN)
}

/// Raw protocol diagnostic is allowed only in an explicitly selected Details
/// view. Known strings fit the bounded display intact; arbitrary long/control
/// text is sanitized, never interpolated into a trusted localization template.
pub(super) fn reason(scope: Scope, action: SyncAction, raw: &str, details: bool) -> String {
    if details {
        crate::display_untrusted(raw, 300)
    } else {
        crate::i18n::text(reason_key(scope, action, raw)).to_owned()
    }
}
pub(super) fn warning(raw: &str, details: bool) -> String {
    if details {
        crate::display_untrusted(raw, 300)
    } else {
        crate::i18n::text(warning_key(raw)).to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sync_reason_vocabulary_exact_scope_action_and_text_only() {
        for (scope, table) in [(Scope::Unit, UNIT), (Scope::Organization, ORGANIZATION)] {
            for (action, raw, key) in table {
                assert_eq!(reason_key(scope, *action, raw), *key);
                assert_eq!(
                    reason_key(scope, *action, &format!("{raw} injected")),
                    UNKNOWN
                );
                assert_eq!(
                    reason_key(
                        scope,
                        if *action == Conflict { Push } else { Conflict },
                        raw
                    ),
                    UNKNOWN
                );
                let other = if scope == Scope::Unit {
                    Scope::Organization
                } else {
                    Scope::Unit
                };
                assert_eq!(reason_key(other, *action, raw), UNKNOWN);
                assert_eq!(reason(scope, *action, raw, true), *raw);
                assert_eq!(reason(scope, *action, raw, false), crate::i18n::text(key));
            }
        }
        for (raw, key) in WARNING {
            assert_eq!(warning_key(raw), *key);
            assert_eq!(warning_key(&format!("{raw} arbitrary detail")), UNKNOWN);
            assert_eq!(warning(raw, true), *raw);
            assert_eq!(warning(raw, false), crate::i18n::text(key));
        }
        let unknown = "both local and remote changed; semantic merge/review required [extra]";
        assert_eq!(reason_key(Scope::Unit, Conflict, unknown), UNKNOWN);
        assert_ne!(reason(Scope::Unit, Conflict, unknown, false), unknown);
        assert_eq!(reason(Scope::Unit, Conflict, unknown, true), unknown);
    }
}
