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
    /// Older ACP response field had unspecified scope and cache semantics.
    LegacyAcp,
    Gemini0741,
    Codex2180,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum TurnUsageProvider { Unknown, Gemini0741, Codex2180 }

/// Four nonoverlapping canonical counters. Unknown is never replaced by a
/// zero. input_total is the known inclusive denominator, not a fifth bucket.
#[derive(Clone,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanonicalTokens {
    pub read: Option<u64>,
    pub write: Option<u64>,
    pub read_cache: Option<u64>,
    pub write_cache: Option<u64>,
    pub input_total: Option<u64>,
}
impl CanonicalTokens {
    pub fn inclusive(raw:&TokenUsage)->Self{
        let read=raw.input_tokens.zip(raw.cached_read_tokens).zip(raw.cached_write_tokens)
            .and_then(|((i,r),w)|i.checked_sub(r)?.checked_sub(w));
        Self{read,write:raw.output_tokens,read_cache:raw.cached_read_tokens,write_cache:raw.cached_write_tokens,input_total:raw.input_tokens}
    }
    pub fn from_turn(raw:&TurnUsage)->Self{
        match raw.source{
            TurnUsageSource::Codex2180=>{
                let c=&raw.counts;
                let input_total=c.input_tokens.zip(c.cached_read_tokens).zip(c.cached_write_tokens)
                    .and_then(|((i,r),w)|i.checked_add(r)?.checked_add(w));
                // Explicitly documented fresh input + cache + generated output.
                if input_total.zip(c.output_tokens).is_some_and(|(i,o)|i.checked_add(o)!=Some(c.total_tokens)){return Self::default();}
                Self{read:c.input_tokens,write:c.output_tokens,read_cache:c.cached_read_tokens,write_cache:c.cached_write_tokens,input_total}
            }
            TurnUsageSource::Gemini0741=>{
                let c=&raw.counts;
                if c.input_tokens.zip(c.output_tokens).is_some_and(|(i,o)|i.checked_add(o)!=Some(c.total_tokens))
                    ||c.input_tokens.zip(c.cached_read_tokens).is_some_and(|(i,r)|r>i){return Self::default();}
                Self::inclusive(c)
            },
            TurnUsageSource::LegacyAcp=>Self::default(),
        }
    }
    /// Sum only if every observed call reports a given category.
    pub fn add_observed(&mut self,next:&Self){
        let add=|a:Option<u64>,b:Option<u64>|a.zip(b).and_then(|(a,b)|a.checked_add(b));
        self.read=add(self.read,next.read);self.write=add(self.write,next.write);
        self.read_cache=add(self.read_cache,next.read_cache);self.write_cache=add(self.write_cache,next.write_cache);
        self.input_total=add(self.input_total,next.input_total);
    }
    pub fn cache_hit_percent(&self)->Option<f64>{
        let (cached,input)=self.read_cache.zip(self.input_total)?;
        (input>0&&cached<=input).then(||cached as f64/input as f64*100.)
    }
}
/// Exactly two decimals on scaled token counts; unscaled values are integers.
pub fn format_token_count(value:u64)->String{
    if value>=999_995{format!("{:.2}M",value as f64/1_000_000.)}
    else if value>=10{format!("{:.2}k",value as f64/1_000.)}
    else{value.to_string()}
}
pub fn format_quota_percent(value:f64)->String{format!("{value:.0}%")}
pub fn format_decimal(value:f64)->String{format!("{value:.2}")}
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
/// Optional exact disjoint counts reported by a peer that negotiated the
/// Litshop context breakdown extension. Missing is unknown, not zero.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextBreakdown {
    pub tools: Option<u64>,
    pub conversation: Option<u64>,
    pub system_prompt: Option<u64>,
    pub mcp: Option<u64>,
    /// Used tokens not assigned to these reported, disjoint categories.
    pub unclassified: u64,
}
pub const CONTEXT_BREAKDOWN_EXTENSION: &str = "litshop.contextBreakdown";
pub fn context_breakdown_advertised(caps: &Value) -> bool {
    caps.get("_meta").and_then(|m|m.get(CONTEXT_BREAKDOWN_EXTENSION))
        == Some(&serde_json::json!({"version":1}))
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ContextUsage {
    pub used: u64,
    pub size: u64,
    #[serde(default)]
    pub breakdown: Option<ContextBreakdown>,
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
fn raw_tokens(value: &Value) -> Result<TokenUsage> {
    ensure!(value.is_object(), "Invalid token usage object");
    let raw=TokenUsage {
        total_tokens: count(&value["totalTokens"])?,
        input_tokens: opt_count(value, "inputTokens")?,
        output_tokens: opt_count(value, "outputTokens")?,
        cached_read_tokens: opt_count(value, "cachedReadTokens")?,
        cached_write_tokens: opt_count(value, "cachedWriteTokens")?,
        thought_tokens: opt_count(value, "thoughtTokens")?,
    };
    ensure!(raw.input_tokens.is_none_or(|n|n<=raw.total_tokens)&&raw.output_tokens.is_none_or(|n|n<=raw.total_tokens),
        "Reported input/output exceeds total");
    Ok(raw)
}
fn tokens(value:&Value)->Result<TokenUsage>{
    let result=raw_tokens(value)?;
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

/// Strict v1 extension snapshot. Counts are current context occupancy and
/// mutually exclusive. In particular tools excludes MCP; conversation
/// excludes the separately counted system/tool/MCP tokens. A malformed
/// extension cannot erase a valid standard context total.
fn parse_context_breakdown(value: &Value, used: u64) -> Result<Option<ContextBreakdown>> {
    let Some(value) = value.get("_meta").and_then(|m|m.get(CONTEXT_BREAKDOWN_EXTENSION)) else {
        return Ok(None);
    };
    let obj = value.as_object().context("Invalid context breakdown")?;
    ensure!(
        value["version"].as_u64()==Some(1) && obj.keys().all(|k|matches!(
            k.as_str(), "version" | "tools" | "conversation" | "systemPrompt" | "mcp"
        )),
        "Unreviewed context breakdown version or field"
    );
    let tools=opt_count(value,"tools")?;
    let conversation=opt_count(value,"conversation")?;
    let system_prompt=opt_count(value,"systemPrompt")?;
    let mcp=opt_count(value,"mcp")?;
    let parts=[tools,conversation,system_prompt,mcp];
    if parts.iter().all(Option::is_none) {
        return Ok(None);
    }
    let known=parts.into_iter().flatten().try_fold(0u64, |sum,n|sum.checked_add(n))
        .context("Context breakdown overflow")?;
    let unclassified=used.checked_sub(known).context("Context breakdown exceeds used tokens")?;
    Ok(Some(ContextBreakdown{tools,conversation,system_prompt,mcp,unclassified}))
}

/// Standard ACP context usage only. Non-negotiated extensions are ignored.
pub fn parse_context_usage(value: &Value) -> Result<ContextUsage> {
    parse_context_usage_with_breakdown(value,false)
}
pub(crate) fn parse_context_usage_with_breakdown(value: &Value, negotiated:bool) -> Result<ContextUsage> {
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
    let breakdown=if negotiated {parse_context_breakdown(value,used).ok().flatten()}else{None};
    Ok(ContextUsage {
        used,
        size,
        breakdown,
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
    parse_turn_usage_for_provider(value,if gemini_0741{TurnUsageProvider::Gemini0741}else{TurnUsageProvider::Unknown})
}
pub(crate) fn parse_turn_usage_for_provider(value:&Value,provider:TurnUsageProvider)->Result<Option<TurnUsage>>{
    let source=match provider{TurnUsageProvider::Unknown=>TurnUsageSource::LegacyAcp,TurnUsageProvider::Gemini0741=>TurnUsageSource::Gemini0741,TurnUsageProvider::Codex2180=>TurnUsageSource::Codex2180};
    if let Some(usage)=value.get("usage").filter(|v|!v.is_null()){
        bounded_payload(usage)?;
        // Legacy response scope/semantics differ between providers. Preserve
        // raw valid integers rather than applying the modern inclusive
        // total equation to Codex's documented fresh-input response.
        let counts=raw_tokens(usage)?;
        return Ok(Some(TurnUsage{counts,source}));
    }
    // Exact managed Codex 2.18.0 sends this prompt total even for clients
    // opted in to per-call usage; never add the two.
    if provider==TurnUsageProvider::Codex2180{
        if let Some(v)=value.pointer("/_meta/quota/token_count").filter(|v|!v.is_null()){
            bounded_payload(v)?;
            let counts=TokenUsage{
                total_tokens:count(&v["totalTokens"])?,
                input_tokens:opt_count(v,"inputTokens")?,output_tokens:opt_count(v,"outputTokens")?,
                cached_read_tokens:opt_count(v,"cachedInputTokens")?,cached_write_tokens:opt_count(v,"cacheWriteInputTokens")?,
                thought_tokens:opt_count(v,"reasoningOutputTokens")?,
            };
            return Ok(Some(TurnUsage{counts,source}));
        }
    }
    // Only the exact reviewed managed Gemini 0.74.1 pin uses this fallback.
    // Despite the field name, these are tokens, not account quotas.
    if provider==TurnUsageProvider::Gemini0741{
        if let Some(v)=value.pointer("/_meta/quota/token_count").filter(|v|!v.is_null()){
            bounded_payload(v)?;
            let i=count(&v["input_tokens"])?;let o=count(&v["output_tokens"])?;
            let total=i.checked_add(o).filter(|n|*n<=MAX_INTEGER).context("Token overflow")?;
            return Ok(Some(TurnUsage{counts:TokenUsage{total_tokens:total,input_tokens:Some(i),
                output_tokens:Some(o),cached_read_tokens:None,cached_write_tokens:None,thought_tokens:None},source}));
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
    fn context_breakdown_is_negotiated_disjoint_optional_and_never_guessed() {
        let cap=json!({"_meta":{(CONTEXT_BREAKDOWN_EXTENSION):{"version":1}}});
        assert!(context_breakdown_advertised(&cap));
        assert!(!context_breakdown_advertised(&json!({"_meta":{(CONTEXT_BREAKDOWN_EXTENSION):{"version":2}}})));
        assert!(!context_breakdown_advertised(&json!({"_meta":{(CONTEXT_BREAKDOWN_EXTENSION):true}})));
        let mut value=json!({"sessionUpdate":"usage_update","used":100,"size":200,
            "cumulativeUsage":{"totalTokens":800},
            "_meta":{(CONTEXT_BREAKDOWN_EXTENSION):{"version":1,"tools":20,"conversation":40,"systemPrompt":null,"mcp":0}}});
        assert!(parse_context_usage(&value).unwrap().breakdown.is_none());
        let actual=parse_context_usage_with_breakdown(&value,true).unwrap();
        assert_eq!(actual.breakdown,Some(ContextBreakdown{
            tools:Some(20),conversation:Some(40),system_prompt:None,mcp:Some(0),unclassified:40
        }));
        assert!(matches!(actual.cumulative,CumulativeUsage::Reported(v) if v.total_tokens==800));
        for malformed in [
            json!({"version":1,"tools":101}),
            json!({"version":1,"tools":51,"conversation":50}),
            json!({"version":1,"tools":"20"}),
            json!({"version":1,"tools":-1}),
            json!({"version":1,"tools":1.5}),
            json!({"version":1,"tools":MAX_INTEGER+1}),
            json!({"version":2,"tools":20}),
            json!({"version":1,"tools":20,"unknownTokens":10}),
            json!({"version":1,"tools":null}),
            json!({"version":1}),
        ] {
            value["_meta"][CONTEXT_BREAKDOWN_EXTENSION]=malformed;
            let context=parse_context_usage_with_breakdown(&value,true).unwrap();
            assert_eq!((context.used,context.size),(100,200));
            assert!(context.breakdown.is_none());
        }
        value["_meta"]=json!({});
        assert!(parse_context_usage_with_breakdown(&value,true).unwrap().breakdown.is_none());
        // Explicit zero is a genuine report, not a missing category.
        value["used"]=json!(0);
        value["_meta"][CONTEXT_BREAKDOWN_EXTENSION]=json!({"version":1,"tools":0});
        assert_eq!(parse_context_usage_with_breakdown(&value,true).unwrap().breakdown.unwrap().unclassified,0);
    }
    #[test]
    fn canonical_token_counters_only_use_documented_semantics() {
        let call=parse_model_call_usage(&json!({"sessionUpdate":"token_usage","usage":{
            "totalTokens":50,"inputTokens":40,"outputTokens":10,"cachedReadTokens":30,"cachedWriteTokens":0,"thoughtTokens":4
        }})).unwrap();
        let incl=CanonicalTokens::inclusive(&call.counts);
        assert_eq!(incl,CanonicalTokens{read:Some(10),write:Some(10),read_cache:Some(30),write_cache:Some(0),input_total:Some(40)});
        assert_eq!(incl.cache_hit_percent(),Some(75.));
        let old=json!({"usage":{"totalTokens":50,"inputTokens":10,"outputTokens":10,"cachedReadTokens":30,"cachedWriteTokens":0,"thoughtTokens":4}});
        let codex=parse_turn_usage_for_provider(&old,TurnUsageProvider::Codex2180).unwrap().unwrap();
        assert_eq!(codex.counts.input_tokens,Some(10));
        assert_eq!(CanonicalTokens::from_turn(&codex),incl);
        let unverified=parse_turn_usage(&old,false).unwrap().unwrap();
        assert_eq!(unverified.counts.cached_read_tokens,Some(30));
        assert_eq!(CanonicalTokens::from_turn(&unverified),CanonicalTokens::default());
        let meta=json!({"_meta":{"quota":{"token_count":{"totalTokens":50,"inputTokens":10,"cachedInputTokens":30,"cacheWriteInputTokens":0,"outputTokens":10,"reasoningOutputTokens":4}}}});
        assert!(parse_turn_usage(&meta,false).unwrap().is_none());
        let actual=parse_turn_usage_for_provider(&meta,TurnUsageProvider::Codex2180).unwrap().unwrap();
        assert_eq!(CanonicalTokens::from_turn(&actual),incl);
        let gemini=parse_turn_usage_for_provider(&json!({"usage":{"totalTokens":50,"inputTokens":40,"outputTokens":10,"cachedReadTokens":30,"thoughtTokens":15}}),TurnUsageProvider::Gemini0741).unwrap().unwrap();
        let g=CanonicalTokens::from_turn(&gemini);
        assert_eq!(g.read,None);assert_eq!(g.write,Some(10));assert_eq!(g.read_cache,Some(30));assert_eq!(g.write_cache,None);
        assert_eq!(g.cache_hit_percent(),Some(75.));
        assert_eq!(gemini.counts.thought_tokens,Some(15)); // raw Gemini candidate/think values remain separate
        let mut aggregate=incl.clone();aggregate.add_observed(&g);
        assert_eq!(aggregate.read,None);assert_eq!(aggregate.write,Some(20));assert_eq!(aggregate.write_cache,None);
        assert_eq!(aggregate.input_total,Some(80));assert_eq!(aggregate.cache_hit_percent(),Some(75.));
        assert_eq!(format_token_count(1500),"1.50k");
        assert_eq!(format_token_count(600),"0.60k");
        assert_eq!(format_token_count(1),"1");
        assert_eq!(format_token_count(0),"0");
        assert_eq!(format_token_count(1_250_000),"1.25M");
        assert_eq!(format_token_count(999_995),"1.00M");
        assert_eq!(format_quota_percent(42.4),"42%");
        assert_eq!(format_decimal(12.2),"12.20");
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
