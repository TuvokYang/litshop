//! Requester-runtime permission review adapter. A resident reviewer is a
//! decision peer, not a permission issuer. This module owns no agent launch,
//! scheduler, retry, audit writer, grant, or dispatch path. AP-2 is the sole
//! owner of pending work, retained evidence, cancellation and the winner.
use crate::{
    study_project::{StudyAgentRole, StudySnapshot},
    study_scheduler::AttemptAgentReceipt,
};
use litshop_plugins::agent_profiles::AgentRegistry;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewKind {
    Edit,
    Delete,
    Execute,
    External,
    SecurityAlert,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceKind {
    Literature,
    Note,
    Workspace,
    Command,
    Connection,
    SensitiveLocator,
    CredentialResult,
    NetworkRequested,
    ExternalOperation,
    DisclosureBoundaryUnavailable,
}
/// Host-derived facts only. No raw arguments, file contents, credentials,
/// URLs, user-controlled instructions, or filesystem/network tools.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewFacts {
    pub kind: ReviewKind,
    pub resource: ResourceKind,
    pub affected_count: u32,
    pub changes_external_state: bool,
    pub recoverable: bool,
}
/// Exact local requester binding. The reviewer sees a digest of this entire
/// object, the exact operation and scope hashes, and only the minimal facts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReviewSubject {
    pub project_id: String,
    pub project_generation: u64,
    pub attempt_id: String,
    pub session_id: String,
    pub call_id: String,
    pub operation_sha256: String,
    pub precondition_sha256: String,
    pub scope_fingerprint: String,
    pub requester: AttemptAgentReceipt,
    pub facts: ReviewFacts,
}
#[derive(Clone, Debug, Default)]
pub enum ReviewSelection {
    #[default]
    Manual,
    /// Explicit owner-selected strategy with exact reviewed role identity.
    Reviewer(AttemptAgentReceipt),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    /// Trusted AP-2 requester preflight: existing ceiling, current scope and
    /// exact operation, risk reviewable, independently isolated reviewer
    /// process with no arbitrary tools. This adapter cannot attest isolation.
    Eligible,
    ManualRequired,
    InvalidOrRevoked,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewerEnvelope {
    pub version: u8,
    pub nonce: String,
    pub subject_sha256: String,
    pub expires_at_ms: u64,
    pub operation_sha256: String,
    pub precondition_sha256: String,
    pub scope_fingerprint: String,
    pub facts: ReviewFacts,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Approve,
    Reject,
    MoreReasonNeeded,
    ChangeRequired,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewerResponse {
    pub version: u8,
    pub nonce: String,
    pub subject_sha256: String,
    pub expires_at_ms: u64,
    pub verdict: Verdict,
    /// Display/audit only; never interpreted as instructions or authority.
    pub reason: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewBlocked {
    OwnerRequired,
    Stale,
    Cancelled,
    Expired,
    InvalidResponse,
}
/// Inert candidate decision. Only the requester's AP-2 Runtime can journal
/// this evidence, arbitrate against manual decisions and commit a winner.
/// Neither this structure nor a verified Approve is an authorization token.
#[derive(Clone, Debug, Serialize)]
pub struct ReviewEvidence {
    pub subject: ReviewSubject,
    pub reviewer: AttemptAgentReceipt,
    pub challenge: ReviewerEnvelope,
    pub response: ReviewerResponse,
}
/// One live, independent work request. Consumed on any verification
/// attempt, including malformed/late answers. Not cloneable or serializable.
/// AP-2 owns the per-attempt replay fence and sole winner, including recovery.
pub struct PendingReview {
    subject: ReviewSubject,
    reviewer: AttemptAgentReceipt,
    envelope: ReviewerEnvelope,
    deadline: Instant,
}
fn token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}
fn sha(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
fn now_ms() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis()
        .try_into()
        .ok()
}
fn role_current(
    receipt: &AttemptAgentReceipt,
    p: &StudySnapshot,
    registry: &AgentRegistry,
) -> bool {
    let Some(r) = receipt.role.as_ref() else {
        return false;
    };
    r.project_id == p.id
        && r.project_generation == p.generation
        && sha(&receipt.executable_sha256)
        && sha(&receipt.prompt_sha256)
        && p.agent_bindings.iter().any(|b| {
            !b.retired
                && b.id == r.binding_id
                && b.revision == r.binding_revision
                && b.role == r.role
                && b.profile_id == receipt.profile_id
                && b.name == r.name
                && registry.profiles.iter().any(|a| {
                    a.enabled
                        && a.id == receipt.profile_id
                        && a.revision == receipt.profile_revision
                        && a.name == receipt.profile_name
                        && b.role.allows_profile(a)
                })
        })
}
fn independent(
    s: &ReviewSubject,
    r: &AttemptAgentReceipt,
    p: &StudySnapshot,
    registry: &AgentRegistry,
) -> bool {
    s.project_id == p.id
        && s.project_generation == p.generation
        && role_current(&s.requester, p, registry)
        && role_current(r, p, registry)
        && s.requester.profile_id != r.profile_id
        && matches!((s.requester.role.as_ref(),r.role.as_ref()),(Some(a),Some(b))
            if a.binding_id!=b.binding_id&&b.role==StudyAgentRole::Reviewer)
}
fn valid(s: &ReviewSubject) -> bool {
    let f = &s.facts;
    f.affected_count > 0
        && f.affected_count <= 100
        && matches!(
            (f.kind, f.resource),
            (
                ReviewKind::Edit | ReviewKind::Delete,
                ResourceKind::Literature | ResourceKind::Note | ResourceKind::Workspace
            ) | (ReviewKind::Execute, ResourceKind::Command)
                | (ReviewKind::External, ResourceKind::Connection)
                | (ReviewKind::SecurityAlert, ResourceKind::SensitiveLocator | ResourceKind::CredentialResult |
                    ResourceKind::NetworkRequested | ResourceKind::ExternalOperation | ResourceKind::DisclosureBoundaryUnavailable)
        )
        && [&s.project_id, &s.attempt_id, &s.session_id, &s.call_id]
            .into_iter()
            .all(|v| token(v))
        && [
            &s.operation_sha256,
            &s.precondition_sha256,
            &s.scope_fingerprint,
        ]
        .into_iter()
        .all(|v| sha(v))
}
fn gate_ok(gate: Gate) -> Result<(), ReviewBlocked> {
    match gate {
        Gate::Eligible => Ok(()),
        Gate::ManualRequired => Err(ReviewBlocked::OwnerRequired),
        Gate::InvalidOrRevoked => Err(ReviewBlocked::Stale),
    }
}
impl PendingReview {
    /// The caller supplies the live work deadline, NOT the 60s manual-entry
    /// timer. Opening the manual entry needn't cancel this review.
    pub fn begin(
        selection: ReviewSelection,
        subject: ReviewSubject,
        project: &StudySnapshot,
        registry: &AgentRegistry,
        gate: impl Fn(&ReviewSubject, &AttemptAgentReceipt) -> Gate,
        lifetime: Duration,
        cancelled: bool,
    ) -> Result<Self, ReviewBlocked> {
        if subject.facts.kind==ReviewKind::SecurityAlert{
            return Err(ReviewBlocked::OwnerRequired);
        }
        Self::begin_inner(selection,subject,project,registry,gate,lifetime,cancelled)
    }
    // Only the dedicated host observation lane may construct this kind of
    // pending review; the ordinary permission path cannot treat it as a grant.
    fn begin_security_alert(
        selection:ReviewSelection,subject:ReviewSubject,project:&StudySnapshot,registry:&AgentRegistry,
        gate:impl Fn(&ReviewSubject,&AttemptAgentReceipt)->Gate,lifetime:Duration,cancelled:bool,
    )->Result<Self,ReviewBlocked>{
        if subject.facts.kind!=ReviewKind::SecurityAlert{
            return Err(ReviewBlocked::OwnerRequired);
        }
        Self::begin_inner(selection,subject,project,registry,gate,lifetime,cancelled)
    }
    fn begin_inner(
        selection:ReviewSelection,subject:ReviewSubject,project:&StudySnapshot,registry:&AgentRegistry,
        gate:impl Fn(&ReviewSubject,&AttemptAgentReceipt)->Gate,lifetime:Duration,cancelled:bool,
    )->Result<Self,ReviewBlocked>{
        if cancelled {
            return Err(ReviewBlocked::Cancelled);
        }
        let ReviewSelection::Reviewer(reviewer) = selection else {
            return Err(ReviewBlocked::OwnerRequired);
        };
        if !valid(&subject) || !independent(&subject, &reviewer, project, registry) {
            return Err(ReviewBlocked::Stale);
        }
        gate_ok(gate(&subject, &reviewer))?;
        let ms: u64 = lifetime
            .as_millis()
            .try_into()
            .map_err(|_| ReviewBlocked::Expired)?;
        if ms == 0 {
            return Err(ReviewBlocked::Expired);
        }
        let expires_at_ms = now_ms()
            .and_then(|n| n.checked_add(ms))
            .ok_or(ReviewBlocked::Expired)?;
        let deadline = Instant::now()
            .checked_add(lifetime)
            .ok_or(ReviewBlocked::Expired)?;
        let bytes = serde_json::to_vec(&(&subject, &reviewer))
            .map_err(|_| ReviewBlocked::InvalidResponse)?;
        let envelope = ReviewerEnvelope {
            version: 1,
            nonce: uuid::Uuid::new_v4().to_string(),
            subject_sha256: format!("{:x}", Sha256::digest(bytes)),
            expires_at_ms,
            operation_sha256: subject.operation_sha256.clone(),
            precondition_sha256: subject.precondition_sha256.clone(),
            scope_fingerprint: subject.scope_fingerprint.clone(),
            facts: subject.facts.clone(),
        };
        Ok(Self {
            subject,
            reviewer,
            envelope,
            deadline,
        })
    }
    pub fn envelope(&self) -> &ReviewerEnvelope {
        &self.envelope
    }
    /// Called only on the independently authenticated response channel bound
    /// to the selected reviewer. Fresh live facts + exact identity must
    /// match the pending work before producing inert evidence. Consuming
    /// self prevents a second response from reusing this challenge.
    pub fn verify(
        self,
        raw: &[u8],
        actual_reviewer: &AttemptAgentReceipt,
        current_subject: &ReviewSubject,
        project: &StudySnapshot,
        registry: &AgentRegistry,
        gate: impl Fn(&ReviewSubject, &AttemptAgentReceipt) -> Gate,
        cancelled: bool,
    ) -> Result<ReviewEvidence, ReviewBlocked> {
        if cancelled {
            return Err(ReviewBlocked::Cancelled);
        }
        if Instant::now() >= self.deadline
            || now_ms().is_none_or(|n| n >= self.envelope.expires_at_ms)
        {
            return Err(ReviewBlocked::Expired);
        }
        if current_subject != &self.subject
            || actual_reviewer != &self.reviewer
            || !independent(&self.subject, &self.reviewer, project, registry)
        {
            return Err(ReviewBlocked::Stale);
        }
        gate_ok(gate(&self.subject, &self.reviewer))?;
        if raw.len() > 4096 {
            return Err(ReviewBlocked::InvalidResponse);
        }
        let r: ReviewerResponse =
            serde_json::from_slice(raw).map_err(|_| ReviewBlocked::InvalidResponse)?;
        let e = &self.envelope;
        if r.version != 1
            || r.nonce != e.nonce
            || r.subject_sha256 != e.subject_sha256
            || r.expires_at_ms != e.expires_at_ms
            || r.reason.trim().is_empty()
            || r.reason.len() > 1024
            || r.reason.chars().any(|c| c.is_control() && c != '\n')
        {
            return Err(ReviewBlocked::InvalidResponse);
        }
        Ok(ReviewEvidence {
            subject: self.subject,
            reviewer: self.reviewer,
            challenge: self.envelope,
            response: r,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{study_project::StudyAgentBinding, study_scheduler::AttemptRoleReceipt};
    use litshop_plugins::agent_profiles::AgentProfile;
    use std::path::PathBuf;
    pub(super) fn fixture() -> (
        ReviewSubject,
        AttemptAgentReceipt,
        StudySnapshot,
        AgentRegistry,
    ) {
        let p1 = AgentProfile::new("Executor".into(), PathBuf::from("/bin/false")).unwrap();
        let p2 = AgentProfile::new("Reviewer".into(), PathBuf::from("/bin/false")).unwrap();
        let project = "p".to_string();
        let mk = |p: &AgentProfile, role: StudyAgentRole, id: &str| {
            let b = StudyAgentBinding {
                id: id.into(),
                revision: 1,
                role,
                name: p.name.clone(),
                profile_id: p.id.clone(),
                profile_name_hint: p.name.clone(),
                retired: false,
                purpose: String::new(),
                preferred: true,
            };
            let r = AttemptAgentReceipt {
                prompt_graph:None, profile_id: p.id.clone(),
                profile_revision: p.revision,
                profile_name: p.name.clone(),
                executable_sha256: "a".repeat(64),
                prompt_sha256: "b".repeat(64),
                role: Some(AttemptRoleReceipt {
                    project_id: project.clone(),
                    project_generation: 1,
                    binding_id: b.id.clone(),
                    binding_revision: 1,
                    role,
                    name: b.name.clone(),
                }),
            };
            (b, r)
        };
        let (b1, r1) = mk(&p1, StudyAgentRole::Executor, "executor");
        let (b2, r2) = mk(&p2, StudyAgentRole::Reviewer, "reviewer");
        let mut reg = AgentRegistry::default();
        reg.profiles.extend([p1, p2]);
        let snapshot = StudySnapshot {
            id: project.clone(),
            name: "P".into(),
            description: String::new(),
            generation: 1,
            references: vec![],
            agent_bindings: vec![b1, b2],
            summary_settings: None,
        };
        let s = ReviewSubject {
            project_id: project,
            project_generation: 1,
            attempt_id: "attempt".into(),
            session_id: "session".into(),
            call_id: "call".into(),
            operation_sha256: "c".repeat(64),
            precondition_sha256: "d".repeat(64),
            scope_fingerprint: "e".repeat(64),
            requester: r1,
            facts: ReviewFacts {
                kind: ReviewKind::Edit,
                resource: ResourceKind::Note,
                affected_count: 1,
                changes_external_state: false,
                recoverable: true,
            },
        };
        (s, r2, snapshot, reg)
    }
    fn begin(
        s: &ReviewSubject,
        r: &AttemptAgentReceipt,
        p: &StudySnapshot,
        reg: &AgentRegistry,
    ) -> PendingReview {
        PendingReview::begin(
            ReviewSelection::Reviewer(r.clone()),
            s.clone(),
            p,
            reg,
            |_, _| Gate::Eligible,
            Duration::from_secs(20),
            false,
        )
        .unwrap()
    }
    fn response(q: &PendingReview, v: Verdict) -> ReviewerResponse {
        let e = q.envelope();
        ReviewerResponse {
            version: 1,
            nonce: e.nonce.clone(),
            subject_sha256: e.subject_sha256.clone(),
            expires_at_ms: e.expires_at_ms,
            verdict: v,
            reason: "Review evidence checked".into(),
        }
    }
    #[test]
    fn strict_four_outcomes_return_candidate_not_grant() {
        let (s, r, p, reg) = fixture();
        for verdict in [
            Verdict::Approve,
            Verdict::Reject,
            Verdict::MoreReasonNeeded,
            Verdict::ChangeRequired,
        ] {
            let q = begin(&s, &r, &p, &reg);
            let envelope = serde_json::to_string(q.envelope()).unwrap();
            assert!(
                !envelope.contains("Executor")
                    && !envelope.contains("attempt")
                    && !envelope.contains("requester")
            );
            let raw = serde_json::to_vec(&response(&q, verdict)).unwrap();
            let evidence = q
                .verify(&raw, &r, &s, &p, &reg, |_, _| Gate::Eligible, false)
                .unwrap();
            assert_eq!(evidence.response.verdict, verdict);
            assert_eq!(evidence.subject, s);
            assert_eq!(evidence.reviewer, r);
        }
    }
    #[test]
    fn manual_unknown_risk_self_review_and_stale_profile_fail_closed() {
        let (s, r, p, reg) = fixture();
        let run = |selection, gate| {
            PendingReview::begin(
                selection,
                s.clone(),
                &p,
                &reg,
                |_, _| gate,
                Duration::from_secs(1),
                false,
            )
            .err()
        };
        assert_eq!(
            run(ReviewSelection::default(), Gate::Eligible),
            Some(ReviewBlocked::OwnerRequired)
        );
        assert_eq!(
            run(ReviewSelection::Reviewer(r.clone()), Gate::ManualRequired),
            Some(ReviewBlocked::OwnerRequired)
        );
        assert_eq!(
            run(
                ReviewSelection::Reviewer(s.requester.clone()),
                Gate::Eligible
            ),
            Some(ReviewBlocked::Stale)
        );
        let mut stale = r;
        stale.profile_revision += 1;
        assert_eq!(
            run(ReviewSelection::Reviewer(stale), Gate::Eligible),
            Some(ReviewBlocked::Stale)
        );
    }
    #[test]
    fn parallel_requests_unique_nonce_and_exact_operation() {
        let (s, r, p, reg) = fixture();
        let a = begin(&s, &r, &p, &reg);
        let b = begin(&s, &r, &p, &reg);
        assert_ne!(a.envelope().nonce, b.envelope().nonce);
        let raw = serde_json::to_vec(&response(&a, Verdict::Approve)).unwrap();
        assert_eq!(
            b.verify(&raw, &r, &s, &p, &reg, |_, _| Gate::Eligible, false)
                .err(),
            Some(ReviewBlocked::InvalidResponse)
        );
        let mut changed = s.clone();
        changed.operation_sha256 = "f".repeat(64);
        assert_eq!(
            a.verify(&raw, &r, &changed, &p, &reg, |_, _| Gate::Eligible, false)
                .err(),
            Some(ReviewBlocked::Stale)
        );
    }
    #[test]
    fn changed_scope_reviewer_cancellation_and_expiry_fail_closed() {
        let (s, r, p, reg) = fixture();
        for (gate, cancelled) in [(Gate::InvalidOrRevoked, false), (Gate::Eligible, true)] {
            let q = begin(&s, &r, &p, &reg);
            let raw = serde_json::to_vec(&response(&q, Verdict::Approve)).unwrap();
            let expected = if cancelled {
                ReviewBlocked::Cancelled
            } else {
                ReviewBlocked::Stale
            };
            assert_eq!(
                q.verify(&raw, &r, &s, &p, &reg, |_, _| gate, cancelled)
                    .err(),
                Some(expected)
            );
        }
        let q = begin(&s, &r, &p, &reg);
        let raw = serde_json::to_vec(&response(&q, Verdict::Approve)).unwrap();
        assert_eq!(
            q.verify(
                &raw,
                &s.requester,
                &s,
                &p,
                &reg,
                |_, _| Gate::Eligible,
                false
            )
            .err(),
            Some(ReviewBlocked::Stale)
        );
        let mut q = begin(&s, &r, &p, &reg);
        q.deadline = Instant::now();
        let raw = serde_json::to_vec(&response(&q, Verdict::Approve)).unwrap();
        assert_eq!(
            q.verify(&raw, &r, &s, &p, &reg, |_, _| Gate::Eligible, false)
                .err(),
            Some(ReviewBlocked::Expired)
        );
    }
    #[test]
    fn unknown_duplicate_or_extraneous_grant_fields_refused() {
        let (s, r, p, reg) = fixture();
        for suffix in [r#","nonce":"other"}"#, r#","grant":"all"}"#] {
            let q = begin(&s, &r, &p, &reg);
            let mut raw = serde_json::to_string(&response(&q, Verdict::Approve)).unwrap();
            raw.pop();
            raw.push_str(suffix);
            assert_eq!(
                q.verify(
                    raw.as_bytes(),
                    &r,
                    &s,
                    &p,
                    &reg,
                    |_, _| Gate::Eligible,
                    false
                )
                .err(),
                Some(ReviewBlocked::InvalidResponse)
            );
        }
        let q = begin(&s, &r, &p, &reg);
        let raw = serde_json::to_string(&response(&q, Verdict::Approve))
            .unwrap()
            .replace("\"approve\"", "\"allow\"");
        assert_eq!(
            q.verify(
                raw.as_bytes(),
                &r,
                &s,
                &p,
                &reg,
                |_, _| Gate::Eligible,
                false
            )
            .err(),
            Some(ReviewBlocked::InvalidResponse)
        );
    }
    #[test]
    fn verifier_role_does_not_substitute_for_permission_reviewer() {
        let (s, mut r, mut p, reg) = fixture();
        p.agent_bindings[1].role = StudyAgentRole::Verifier;
        r.role.as_mut().unwrap().role = StudyAgentRole::Verifier;
        assert_eq!(
            PendingReview::begin(
                ReviewSelection::Reviewer(r),
                s,
                &p,
                &reg,
                |_, _| Gate::Eligible,
                Duration::from_secs(20),
                false
            )
            .err(),
            Some(ReviewBlocked::Stale)
        );
    }
}

/// Project-scoped requester-side routing for independent reviewer decisions.
pub mod project_gate;
