//! Bounded, display-only ACP telemetry. Context window, model/turn token counts,
//! accumulated usage and account allowances are deliberately separate.
//! Never reads provider credentials, local provider databases or quota websites.
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

const MAX_INTEGER: u64 = 9_007_199_254_740_991;
const MAX_AMOUNT: f64 = 1e12;
const MAX_POOLS: usize = 32;
const MAX_METERS: usize = 32;
const MAX_PAYLOAD: usize = 128 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub total_tokens: u64,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cached_read_tokens: Option<u64>,
    pub cached_write_tokens: Option<u64>,
    pub thought_tokens: Option<u64>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelCallUsage {
    pub model: Option<String>,
    pub counts: TokenUsage,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TurnUsage {
    pub counts: TokenUsage,
    pub source: TurnUsageSource,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TurnUsageSource {
    LegacyAcp,
    Gemini0741,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReportedCost {
    pub amount: f64,
    pub unit: String,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum CumulativeUsage {
    Unchanged,
    Clear,
    Reported(TokenUsage),
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ContextUsage {
    pub used: u64,
    pub size: u64,
    pub cost: Option<ReportedCost>,
    pub cumulative: CumulativeUsage,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum QuotaPoolState {
    Available,
    Exhausted,
    Unavailable,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum QuotaMeterStatus {
    Ok,
    Warning,
    Exceeded,
    Unknown,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuotaMeter {
    pub meter_id: String,
    pub label: Option<String>,
    pub used_percent: Option<f64>,
    pub used: Option<f64>,
    pub limit: Option<f64>,
    pub remaining: Option<f64>,
    pub unit: Option<String>,
    pub window: Option<String>,
    pub resets_at: Option<String>,
    pub status: Option<QuotaMeterStatus>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuotaPool {
    pub pool_id: String,
    pub label: Option<String>,
    pub state: Option<QuotaPoolState>,
    pub meters: Vec<QuotaMeter>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AccountQuota {
    pub pools: Vec<QuotaPool>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum TelemetryUpdate {
    Context(ContextUsage),
    ModelCall(ModelCallUsage),
    Turn(TurnUsage),
    AccountQuota(Option<AccountQuota>),
}

fn bounded_payload(value: &Value) -> Result<()> {
    ensure!(
        value.is_object() && serde_json::to_vec(value)?.len() <= MAX_PAYLOAD,
        "Invalid or oversized telemetry object"
    );
    Ok(())
}
fn count(value: &Value) -> Result<u64> {
    value
        .as_u64()
        .filter(|n| *n <= MAX_INTEGER)
        .context("Invalid telemetry token count")
}
fn opt_count(value: &Value, key: &str) -> Result<Option<u64>> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(x) => Ok(Some(count(x)?)),
    }
}
fn text(value: &Value, max: usize) -> Result<String> {
    let s = value
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control))
        .context("Invalid telemetry text")?;
    // No URL, email or raw keychain/account strings from arbitrary labels.
    ensure!(
        !s.contains("://") && !s.contains('@') && !s.contains('?') && !s.contains('#'),
        "Telemetry text contains unsupported locator"
    );
    Ok(s.into())
}
fn opt_text(value: &Value, key: &str, max: usize) -> Result<Option<String>> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => Ok(Some(text(v, max)?)),
    }
}
fn unit(value: &Value) -> Result<String> {
    let s = text(value, 32)?;
    ensure!(
        s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
            || s.len() == 3 && s.bytes().all(|b| b.is_ascii_uppercase()),
        "Invalid telemetry unit"
    );
    Ok(s)
}
fn opt_number(value: &Value, key: &str, max: f64, signed: bool) -> Result<Option<f64>> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => Ok(Some(
            v.as_f64()
                .filter(|n| n.is_finite() && n.abs() <= max && (signed || *n >= 0.))
                .context("Invalid telemetry amount")?,
        )),
    }
}
fn tokens(value: &Value) -> Result<TokenUsage> {
    ensure!(value.is_object(), "Invalid token usage object");
    let result = TokenUsage {
        total_tokens: count(&value["totalTokens"])?,
        input_tokens: opt_count(value, "inputTokens")?,
        output_tokens: opt_count(value, "outputTokens")?,
        cached_read_tokens: opt_count(value, "cachedReadTokens")?,
        cached_write_tokens: opt_count(value, "cachedWriteTokens")?,
        thought_tokens: opt_count(value, "thoughtTokens")?,
    };
    ensure!(
        result.input_tokens.is_none_or(|x| x <= result.total_tokens)
            && result
                .output_tokens
                .is_none_or(|x| x <= result.total_tokens),
        "Token breakdown exceeds total"
    );
    if let (Some(i), Some(o)) = (result.input_tokens, result.output_tokens) {
        ensure!(
            i.checked_add(o) == Some(result.total_tokens),
            "Inconsistent token total"
        );
    }
    let cached = result
        .cached_read_tokens
        .unwrap_or(0)
        .checked_add(result.cached_write_tokens.unwrap_or(0))
        .context("Token overflow")?;
    ensure!(
        cached <= result.input_tokens.unwrap_or(result.total_tokens)
            && result.thought_tokens.unwrap_or(0)
                <= result.output_tokens.unwrap_or(result.total_tokens),
        "Invalid token subcategory"
    );
    Ok(result)
}

pub fn parse_context_usage(value: &Value) -> Result<ContextUsage> {
    bounded_payload(value)?;
    ensure!(
        value["sessionUpdate"] == "usage_update",
        "Wrong context telemetry variant"
    );
    let used = count(&value["used"])?;
    let size = count(&value["size"])?;
    ensure!(size > 0, "Unknown context size");
    let cost = match value.get("cost") {
        None | Some(Value::Null) => None,
        Some(v) => Some(ReportedCost {
            amount: opt_number(v, "amount", MAX_AMOUNT, false)?.context("Missing cost")?,
            unit: unit(&v["currency"])?,
        }),
    };
    let cumulative = match value.get("cumulativeUsage") {
        None => CumulativeUsage::Unchanged,
        Some(Value::Null) => CumulativeUsage::Clear,
        Some(v) => CumulativeUsage::Reported(tokens(v)?),
    };
    Ok(ContextUsage {
        used,
        size,
        cost,
        cumulative,
    })
}
pub fn parse_model_call_usage(value: &Value) -> Result<ModelCallUsage> {
    bounded_payload(value)?;
    ensure!(
        value["sessionUpdate"] == "token_usage",
        "Wrong model telemetry variant"
    );
    Ok(ModelCallUsage {
        model: opt_text(value, "model", 160)?,
        counts: tokens(&value["usage"])?,
    })
}
/// The older draft prompt-response field differs from cumulativeUsage.
/// Never add this to per-call measurements or cumulative totals.
pub fn parse_turn_usage(value: &Value, gemini_0741: bool) -> Result<Option<TurnUsage>> {
    if let Some(usage) = value.get("usage").filter(|x| !x.is_null()) {
        bounded_payload(usage)?;
        return Ok(Some(TurnUsage {
            counts: tokens(usage)?,
            source: TurnUsageSource::LegacyAcp,
        }));
    }
    // Only the exact reviewed managed Gemini 0.74.1 pin uses this fallback.
    // Despite the field name, these are tokens, not account quotas.
    if gemini_0741 {
        if let Some(v) = value
            .pointer("/_meta/quota/token_count")
            .filter(|v| !v.is_null())
        {
            bounded_payload(v)?;
            let i = count(&v["input_tokens"])?;
            let o = count(&v["output_tokens"])?;
            let total = i
                .checked_add(o)
                .filter(|t| *t <= MAX_INTEGER)
                .context("Token overflow")?;
            return Ok(Some(TurnUsage {
                counts: TokenUsage {
                    total_tokens: total,
                    input_tokens: Some(i),
                    output_tokens: Some(o),
                    cached_read_tokens: None,
                    cached_write_tokens: None,
                    thought_tokens: None,
                },
                source: TurnUsageSource::Gemini0741,
            }));
        }
    }
    Ok(None)
}
pub fn quota_advertised(capabilities: &Value) -> bool {
    capabilities.get("quota").is_some_and(Value::is_object)
}
/// Pinned adapter emits RFC3339 UTC timestamps. Accept bounded UTC and numeric
/// offset syntax including milliseconds; never infer a reset or timezone.
fn reset_time(value: &Value) -> Result<String> {
    let s = text(value, 40)?;
    let b = s.as_bytes();
    let digits = |start: usize, end: usize| -> Option<u32> {
        let x = b.get(start..end)?;
        if !x.iter().all(u8::is_ascii_digit) {
            return None;
        }
        std::str::from_utf8(x).ok()?.parse().ok()
    };
    ensure!(
        b.len() >= 20
            && b[4] == b'-'
            && b[7] == b'-'
            && b[10] == b'T'
            && b[13] == b':'
            && b[16] == b':',
        "Invalid reset timestamp"
    );
    let y = digits(0, 4).context("Invalid reset year")?;
    let m = digits(5, 7).context("Invalid reset month")?;
    let d = digits(8, 10).context("Invalid reset day")?;
    let h = digits(11, 13).context("Invalid reset hour")?;
    let min = digits(14, 16).context("Invalid reset minute")?;
    let sec = digits(17, 19).context("Invalid reset second")?;
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
        2 => 28,
        _ => 0,
    };
    ensure!(
        y > 0 && d > 0 && d <= days && h < 24 && min < 60 && sec <= 60,
        "Invalid reset timestamp components"
    );
    let mut i = 19;
    if b.get(i) == Some(&b'.') {
        i += 1;
        let start = i;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        ensure!(i > start && i - start <= 9, "Invalid reset fraction");
    }
    if b.get(i) == Some(&b'Z') {
        ensure!(i + 1 == b.len(), "Invalid reset suffix");
    } else {
        ensure!(
            matches!(b.get(i), Some(b'+' | b'-'))
                && i + 6 == b.len()
                && b[i + 3] == b':'
                && digits(i + 1, i + 3).is_some_and(|v| v < 24)
                && digits(i + 4, i + 6).is_some_and(|v| v < 60),
            "Invalid reset offset"
        );
    }
    Ok(s)
}
fn duration(value: &Value) -> Result<String> {
    let s = text(value, 32)?;
    ensure!(
        s.starts_with('P')
            && s.len() > 1
            && s[1..].bytes().all(|b| b.is_ascii_digit()
                || matches!(b, b'Y' | b'M' | b'W' | b'D' | b'T' | b'H' | b'S' | b'.'))
            && s.bytes().any(|b| b.is_ascii_digit()),
        "Invalid quota window"
    );
    // This is a provider-supplied display label, never used for scheduling.
    Ok(s)
}
pub fn parse_account_quota(value: &Value) -> Result<AccountQuota> {
    bounded_payload(value)?;
    let pools = value["pools"].as_array().context("Missing quota pools")?;
    ensure!(pools.len() <= MAX_POOLS, "Quota pool budget exceeded");
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for p in pools {
        ensure!(p.is_object(), "Invalid quota pool");
        let pool_id = text(&p["poolId"], 128)?;
        ensure!(seen.insert(pool_id.clone()), "Duplicate quota pool");
        let state = match opt_text(p, "state", 48)?.as_deref() {
            None => None,
            Some("available") => Some(QuotaPoolState::Available),
            Some("exhausted") => Some(QuotaPoolState::Exhausted),
            Some(_) => Some(QuotaPoolState::Unavailable),
        };
        let meters = p["meters"].as_array().context("Missing quota meters")?;
        ensure!(meters.len() <= MAX_METERS, "Quota meter budget exceeded");
        let mut meter_seen = BTreeSet::new();
        let mut rows = Vec::new();
        for m in meters {
            ensure!(m.is_object(), "Invalid quota meter");
            let meter_id = text(&m["meterId"], 128)?;
            ensure!(meter_seen.insert(meter_id.clone()), "Duplicate quota meter");
            let status = match opt_text(m, "status", 48)?.as_deref() {
                None => None,
                Some("ok") => Some(QuotaMeterStatus::Ok),
                Some("warning") => Some(QuotaMeterStatus::Warning),
                Some("exceeded") => Some(QuotaMeterStatus::Exceeded),
                Some(_) => Some(QuotaMeterStatus::Unknown),
            };
            rows.push(QuotaMeter {
                meter_id,
                label: opt_text(m, "label", 160)?,
                used_percent: opt_number(m, "usedPercent", 1e6, false)?,
                used: opt_number(m, "used", MAX_AMOUNT, false)?,
                limit: opt_number(m, "limit", MAX_AMOUNT, false)?,
                remaining: opt_number(m, "remaining", MAX_AMOUNT, true)?,
                unit: m
                    .get("unit")
                    .filter(|v| !v.is_null())
                    .map(unit)
                    .transpose()?,
                window: m
                    .get("window")
                    .filter(|v| !v.is_null())
                    .map(duration)
                    .transpose()?,
                resets_at: m
                    .get("resetsAt")
                    .filter(|v| !v.is_null())
                    .map(reset_time)
                    .transpose()?,
                status,
            });
        }
        // Ignore URLs, descriptions, raw extension metadata and account identity.
        out.push(QuotaPool {
            pool_id,
            label: opt_text(p, "label", 160)?,
            state,
            meters: rows,
        });
    }
    Ok(AccountQuota { pools: out })
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn quota_actual_codex_wire_is_not_tokens_or_guessed_remaining() {
        let snapshot=parse_account_quota(&json!({"pools":[{"poolId":"codex","label":"Codex","meters":[{"meterId":"primary","label":"5h limit","usedPercent":42,"window":"PT5H","resetsAt":"2026-10-06T18:00:00.000Z"}]},{"poolId":"credits","meters":[{"meterId":"balance","unit":"credits","remaining":12.25}]}],"_meta":{"access_token":"SECRET"}})).unwrap();
        assert_eq!(snapshot.pools[0].meters[0].used_percent, Some(42.));
        assert_eq!(snapshot.pools[0].meters[0].remaining, None);
        assert_eq!(snapshot.pools[1].meters[0].remaining, Some(12.25));
        assert!(!serde_json::to_string(&snapshot).unwrap().contains("SECRET"));
        assert!(parse_account_quota(&json!({"pools":[]}))
            .unwrap()
            .pools
            .is_empty());
        assert!(!quota_advertised(&json!({"quota":true})));
        assert!(quota_advertised(&json!({"quota":{}})));
    }
    #[test]
    fn malformed_quotas_and_unknown_states_are_safe() {
        for x in [
            json!({"pools":[{"poolId":"x","meters":[{"meterId":"x","usedPercent":-1}]}]}),
            json!({"pools":[{"poolId":"x","meters":[{"meterId":"x","used":"2"}]}]}),
            json!({"pools":[{"poolId":"x","meters":[{"meterId":"x","resetsAt":"2026-02-30T18:00:00Z"}]}]}),
            json!({"pools":[{"poolId":"x","meters":[{"meterId":"x"},{"meterId":"x"}]}]}),
            json!({"pools":[{"poolId":"x","meters":[]},{"poolId":"x","meters":[]}]}),
        ] {
            assert!(parse_account_quota(&x).is_err());
        }
        let q=parse_account_quota(&json!({"pools":[{"poolId":"x","state":"new_state","meters":[{"meterId":"x","usedPercent":105,"status":"new_status"}]}]})).unwrap();
        assert_eq!(q.pools[0].state, Some(QuotaPoolState::Unavailable));
        assert_eq!(q.pools[0].meters[0].status, Some(QuotaMeterStatus::Unknown));
        assert_eq!(q.pools[0].meters[0].used_percent, Some(105.));
    }
    #[test]
    fn usage_channels_are_separate_and_exact() {
        let c=parse_context_usage(&json!({"sessionUpdate":"usage_update","used":53,"size":200,"cost":{"amount":0.045,"currency":"USD"},"cumulativeUsage":{"totalTokens":48,"inputTokens":43,"outputTokens":5}})).unwrap();
        assert_eq!((c.used, c.size), (53, 200));
        assert!(matches!(c.cumulative, CumulativeUsage::Reported(_)));
        let c = parse_context_usage(
            &json!({"sessionUpdate":"usage_update","used":4,"size":200,"cumulativeUsage":null}),
        )
        .unwrap();
        assert_eq!(c.cumulative, CumulativeUsage::Clear);
        let m=parse_model_call_usage(&json!({"sessionUpdate":"token_usage","model":"model-x","usage":{"totalTokens":8,"inputTokens":5,"outputTokens":3}})).unwrap();
        assert_eq!(m.counts.total_tokens, 8);
        let q = json!({"_meta":{"quota":{"token_count":{"input_tokens":4,"output_tokens":2}}}});
        assert!(parse_turn_usage(&q, false).unwrap().is_none());
        assert_eq!(
            parse_turn_usage(&q, true)
                .unwrap()
                .unwrap()
                .counts
                .total_tokens,
            6
        );
        assert!(parse_turn_usage(
            &json!({"usage":{"totalTokens":1,"inputTokens":1,"outputTokens":2}}),
            false
        )
        .is_err());
        assert!(parse_model_call_usage(
            &json!({"sessionUpdate":"token_usage","usage":{"totalTokens":9007199254740992u64}})
        )
        .is_err());
    }
}
