//! Device-local host policies, independent of ACP/provider model limits.
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ContextBudget(pub Option<NonZeroU32>);

/// A definite, pre-dispatch admission denial. The reported occupancy is
/// optional provider telemetry; the pending size is a host byte estimate,
/// not a tokenizer result. Native presentation must keep those distinct.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct ContextBudgetExceeded {
    pub pending_bytes:u64,pub reported_used:Option<u64>,pub effective_limit:u64,
}
impl std::fmt::Display for ContextBudgetExceeded {
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{
        write!(f,"Host context budget exceeded: pending text estimate {} (UTF-8 bytes), last reported usage {}, limit {}. Shorten the prompt or change the profile budget.",
            self.pending_bytes,self.reported_used.map_or_else(||"unknown".into(),|u|u.to_string()),self.effective_limit)
    }
}
impl std::error::Error for ContextBudgetExceeded {}
impl ContextBudget {
    pub fn parse(text: &str) -> Result<Self> {
        let s = text.trim();
        if s.is_empty() {
            return Ok(Self::default());
        }
        let (digits, scale) = match s.as_bytes().last() {
            Some(b'k' | b'K') => (&s[..s.len() - 1], 1_000),
            Some(b'm' | b'M') => (&s[..s.len() - 1], 1_000_000),
            _ => (s, 1),
        };
        ensure!(
            !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()),
            "Enter a positive integer, optionally followed by k or M"
        );
        Ok(Self(Some(
            digits
                .parse::<u32>()?
                .checked_mul(scale)
                .and_then(NonZeroU32::new)
                .context("Context budget out of range")?,
        )))
    }
    pub fn display(self) -> String {
        self.0
            .map(|n| {
                let v = n.get();
                if v % 1_000_000 == 0 {
                    format!("{}M", v / 1_000_000)
                } else if v % 1_000 == 0 {
                    format!("{}k", v / 1_000)
                } else {
                    v.to_string()
                }
            })
            .unwrap_or_default()
    }
    /// This is a host-side *admission estimate* for text sent by the host,
    /// not a tokenizer, provider setting, or a limit on autonomous child work.
    /// Use UTF-8 byte count as a conservative estimate for the pending text
    /// (not bytes/4, which undercounts non-Latin prompts). Add the provider's
    /// last reported occupancy only when known. Do not rewrite the prompt.
    pub fn admit(self, reported: Option<(u64, u64)>, pending_bytes: usize) -> Result<()> {
        let Some(owner) = self.0 else { return Ok(()) };
        let cap = u64::from(owner.get());
        let (used, limit) = reported.map_or((0, cap), |(used, size)| {
            (used, if size == 0 { cap } else { cap.min(size) })
        });
        let estimate = u64::try_from(pending_bytes).unwrap_or(u64::MAX);
        if estimate>limit.saturating_sub(used){
            return Err(ContextBudgetExceeded{pending_bytes:estimate,reported_used:reported.map(|(used,_)|used),effective_limit:limit}.into());
        }
        Ok(())
    }
}

pub(crate) const CUSTOMIZATIONS:&str="--include-default-customizations";
pub(crate) fn append_host_customizations_policy(args:&mut Vec<String>)->Result<()> {
    ensure!(!args.iter().any(|a|a=="--"),"Cannot place the host isolation policy after an argument terminator");
    let mut values=args.iter().filter(|arg|arg.split('=').next()==Some(CUSTOMIZATIONS));
    let setting=format!("{CUSTOMIZATIONS}=false");
    match values.next(){
        Some(v)=>ensure!(v==&setting && values.next().is_none(),"Conflicting host research customizations policy"),
        None=>args.push(setting),
    }
    Ok(())
}
/// Options for the Google Antigravity ACP subcommand; never emit a new
/// workspace, assurance bypass, MCP bridge, credential, or terminal login.
/// https://antigravity.google/docs/ide/extensions/acp/#flags
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgyOptions {
    pub agent: String,
    pub isolate_sessions: bool,
    pub sandbox: bool,
    pub disable_telemetry: bool,
}
impl AgyOptions {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
    pub fn flags(&self) -> Vec<&'static str> {
        [
            (self.isolate_sessions, "--process-per-session"),
            (self.sandbox, "--sandbox"),
            (self.disable_telemetry, "--disable-telemetry"),
            (!self.agent.is_empty(), "--agent"),
        ]
        .into_iter()
        .filter_map(|(set, arg)| set.then_some(arg))
        .collect()
    }
    pub fn append(&self, args: &mut Vec<String>) -> Result<()> {
        if self.is_default() {
            return Ok(());
        }
        ensure!(
            args.first().is_some_and(|v| v == "acp"),
            "AGY options require the acp subcommand"
        );
        ensure!(
            !args.iter().any(|arg| arg == "--"),
            "Cannot place AGY runtime options after an argument terminator"
        );
        ensure!(
            self.agent.len() <= 128
                && (self.agent.is_empty() || self.agent.as_bytes()[0].is_ascii_alphanumeric())
                && self
                    .agent
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')),
            "Invalid AGY agent identifier"
        );
        for flag in self.flags() {
            let mut existing = args.iter().filter(|a| a.split('=').next() == Some(flag));
            if let Some(prior) = existing.next() {
                // The managed base pins --process-per-session. Respect it; never cancel it.
                ensure!(
                    prior == flag && existing.next().is_none() && flag == "--process-per-session",
                    "Conflicting AGY argument: {flag}"
                );
            } else {
                args.push(flag.to_owned());
                if flag == "--agent" {
                    args.push(self.agent.clone());
                }
            }
        }
        Ok(())
    }
    pub fn check_help(&self, help: &str) -> Result<()> { self.check_help_with_isolation(help,false) }
    pub(crate) fn check_help_with_isolation(&self, help:&str,host_isolation:bool)->Result<()> {
        // Only switch declarations, never descriptions or similarly named flags.
        let flags = help
            .lines()
            .filter(|l| l.trim_start().starts_with('-'))
            .flat_map(|l| {
                l.trim_start()
                    .split_ascii_whitespace()
                    .take(2)
                    .map(|part| part.trim_end_matches(',').split('=').next().unwrap_or(""))
            })
            .collect::<std::collections::BTreeSet<_>>();
        for key in self.flags().into_iter().chain(host_isolation.then_some(CUSTOMIZATIONS)) {
            ensure!(
                flags.contains(key),
                "Installed AGY does not advertise {key}"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_budget_and_admission() {
        for value in ["120001", "128k", "256K", "1M", ""] {
            let b = ContextBudget::parse(value).unwrap();
            assert_eq!(ContextBudget::parse(&b.display()).unwrap(), b);
        }
        for value in ["0", "1.5M", "-1", "+1", "9999999M", "١٢k"] {
            assert!(ContextBudget::parse(value).is_err());
        }
        let b = ContextBudget::parse("128k").unwrap();
        assert!(b.admit(Some((20_000, 30_000)), 10_000).is_ok());
        assert!(b.admit(Some((20_000, 30_000)), 10_001).is_err());
        assert!(b.admit(None, 128_001).is_err());
        assert!(b.admit(Some((140_000, 160_000)), 1).is_err());
        assert!(ContextBudget::default().admit(None, usize::MAX).is_ok());
    }
    #[test]
    fn agy_exact_switches_only() {
        let o = AgyOptions {
            isolate_sessions: true,
            sandbox: true,
            disable_telemetry: true,
            agent: "paper-review".into(),
        };
        let mut args = vec!["acp".into(), "--process-per-session".into()];
        o.append(&mut args).unwrap();
        assert_eq!(
            args,
            [
                "acp",
                "--process-per-session",
                "--sandbox",
                "--disable-telemetry",
                "--agent",
                "paper-review"
            ]
        );
        assert!(o
            .check_help(
                "  --process-per-session\n --sandbox\n --disable-telemetry\n -a, --agent NAME"
            )
            .is_ok());
        assert!(o.check_help(" --process-per-session\n --sandbox-extra\n words --sandbox\n --disable-telemetry\n --agent NAME").is_err());
        assert!(o
            .append(&mut vec!["acp".into(), "--sandbox=false".into()])
            .is_err());
        let mut terminated = vec!["acp".into(), "--".into(), "positional".into()];
        let original = terminated.clone();
        assert!(o.append(&mut terminated).is_err());
        assert_eq!(terminated, original, "Rejected options must not change arguments");
        let mut bad = o;
        bad.agent = "--other".into();
        assert!(bad.append(&mut vec!["acp".into()]).is_err());
    }
}
