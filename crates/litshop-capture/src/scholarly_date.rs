//! Strict date projection for scholarly HTML/browser metadata. A recognized
//! component is not proof that a malformed or uncertain suffix is absent.
//! Keep the complete literal on unsupported/invalid input; never truncate it
//! to the first year or month.
use serde_json::{json, Value};

fn endpoint(raw: &str, sep: char) -> Option<Vec<u16>> {
    let parts: Vec<&str> = raw.split(sep).collect();
    if !(1..=3).contains(&parts.len())
        || parts[0].len() != 4
        || parts.iter().skip(1).any(|p| !(1..=2).contains(&p.len()))
        || parts
            .iter()
            .any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let date: Vec<u16> = parts
        .iter()
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    let y = date[0];
    if y == 0 {
        return None;
    }
    if let Some(&m) = date.get(1) {
        if !(1..=12).contains(&m) {
            return None;
        }
        if let Some(&d) = date.get(2) {
            let limit = match m {
                2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
                2 => 28,
                4 | 6 | 9 | 11 => 30,
                _ => 31,
            };
            if !(1..=limit).contains(&d) {
                return None;
            }
        }
    }
    Some(date)
}
fn clock_part(s: &str, max: u8) -> bool {
    s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit()) && s.parse::<u8>().is_ok_and(|n| n <= max)
}
fn time_valid(raw: &str) -> bool {
    // Date metadata with exact ISO calendar day may include a clock time. Do
    // not change the published calendar date by assuming a timezone. Verify
    // the entire clock and optional timezone, not just the date prefix.
    let zulu = raw.ends_with(['Z', 'z']);
    let raw = raw
        .strip_suffix('Z')
        .or_else(|| raw.strip_suffix('z'))
        .unwrap_or(raw);
    let time = if let Some(index) = raw.find(['+', '-']) {
        if zulu {
            return false;
        }
        let offset = &raw[index + 1..];
        let Some((h, m)) = offset.split_once(':') else {
            return false;
        };
        if !clock_part(h, 23) || !clock_part(m, 59) {
            return false;
        }
        &raw[..index]
    } else {
        raw
    };
    let parts = time.split(':').collect::<Vec<_>>();
    if !(2..=3).contains(&parts.len()) || !clock_part(parts[0], 23) || !clock_part(parts[1], 59) {
        return false;
    }
    if let Some(seconds) = parts.get(2) {
        if let Some((whole, fraction)) = seconds.split_once('.') {
            if !clock_part(whole, 59)
                || !(1..=9).contains(&fraction.len())
                || !fraction.bytes().all(|b| b.is_ascii_digit())
            {
                return false;
            }
        } else if !clock_part(seconds, 59) {
            return false;
        }
    }
    true
}
fn iso_calendar(raw: &str) -> Option<Vec<u16>> {
    if let Some((date, time)) = raw.split_once(['T', ' ']) {
        if date.len() != 10 || !time_valid(time) {
            return None;
        }
        let p = endpoint(date, '-')?;
        (p.len() == 3).then_some(p)
    } else {
        endpoint(raw, '-')
    }
}
fn ordered(a: &[u16], b: &[u16]) -> bool {
    // Only compare known components. Mixed precision within the same known
    // year/month is not a reason to invent a missing day or reject a range.
    a.iter()
        .zip(b)
        .find_map(|(a, b)| (a != b).then_some(a < b))
        .unwrap_or(true)
}
/// Standard CSL date-parts for every recognized exact day/month/year or closed
/// interval; single-date approximation is preserved as circa. Unsupported
/// dates (seasons, uncertain/ambiguous ranges, malformed days/clocks, etc.)
/// remain literal exactly as supplied.
pub(super) fn scholarly_date(raw: &str) -> Value {
    let s = raw.trim();
    if s.len() > 4096 {
        return json!({"literal":raw});
    }
    if let Some(p) = iso_calendar(s) {
        return json!({"date-parts":[p]});
    }
    // Common Highwire date spelling YYYY/MM/DD and YYYY/MM. Accept only
    // valid complete components; a second four-digit part is an interval.
    if s.contains('/') {
        if let Some(p) = endpoint(s, '/') {
            return json!({"date-parts":[p]});
        }
        if let Some((a, b)) = s.split_once('/') {
            if let (Some(a), Some(b)) = (endpoint(a, '-'), endpoint(b, '-')) {
                if ordered(&a, &b) {
                    return json!({"date-parts":[a,b]});
                }
            }
        }
    }
    if let Some(base) = s.strip_suffix('~') {
        if let Some(p) = endpoint(base, '-').or_else(|| endpoint(base, '/')) {
            return json!({"date-parts":[p],"circa":true});
        }
    }
    json!({"literal":raw})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn calendar_dates_intervals_and_uncertainty_never_truncate() {
        for (s, expected) in [
            ("2024-02-29", json!({"date-parts":[[2024,2,29]]})),
            ("2024/2/29", json!({"date-parts":[[2024,2,29]]})),
            ("2022/2023", json!({"date-parts":[[2022],[2023]]})),
            (
                "2022-11/2023-02-03",
                json!({"date-parts":[[2022,11],[2023,2,3]]}),
            ),
            ("2022~", json!({"date-parts":[[2022]],"circa":true})),
            (
                "2024-02-29T15:09:08.123+08:00",
                json!({"date-parts":[[2024,2,29]]}),
            ),
            ("2024-02-29T15:09Z", json!({"date-parts":[[2024,2,29]]})),
        ] {
            assert_eq!(scholarly_date(s), expected, "{s}");
        }
        for s in [
            "2023-02-29",
            "2024-02-31",
            "2024-13",
            "2024-02-29T99:00Z",
            "2024-02-29T15:09:00+99:00",
            "2022?",
            "2022%",
            "2022/..",
            "2022–2023",
            "2024-02-29 garbage",
            "2022 Spring",
            "2023/2022",
            "2024/02-29",
            "2024-2-30",
            "0000",
        ] {
            assert_eq!(scholarly_date(s), json!({"literal":s}), "{s}");
        }
    }
}
