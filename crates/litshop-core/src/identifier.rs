//! Pure bibliographic identifier normalization. This does not mutate any
//! stored metadata; callers retain original/invalid source values as needed.
//! Canonical DOI comparison is ASCII case-insensitive, and ISBN-10 converts to
//! its checksum-equivalent ISBN-13 so edition deduplication is consistent.
fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    s.get(..prefix.len())
        .filter(|x| x.eq_ignore_ascii_case(prefix))
        .map(|_| &s[prefix.len()..])
}
fn decode_percent(s: &str) -> Option<String> {
    let mut out = Vec::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let x = *b.get(i + 1)?;
            let y = *b.get(i + 2)?;
            let a = (x as char).to_digit(16)?;
            let c = (y as char).to_digit(16)?;
            out.push((a * 16 + c) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}
/// Validate DOI syntax and normalize official DOI URI/prefix spellings. A DOI
/// suffix may legally contain punctuation; never strip a trailing period or
/// semicolon from an otherwise well-formed bare DOI merely by guessing.
pub fn normalize_doi(raw: &str) -> Option<String> {
    let mut value = raw.trim();
    if value.starts_with('<') && value.ends_with('>') {
        value = value[1..value.len() - 1].trim();
    }
    if let Some(v) = strip_prefix_ci(value, "doi:").or_else(|| strip_prefix_ci(value, "urn:doi:")) {
        value = v.trim();
    }
    let mut decoded = None;
    for prefix in [
        "https://doi.org/",
        "http://doi.org/",
        "https://dx.doi.org/",
        "http://dx.doi.org/",
    ] {
        if let Some(v) = strip_prefix_ci(value, prefix) {
            let path = v.split(['?', '#']).next()?;
            decoded = Some(decode_percent(path)?);
            break;
        }
    }
    if let Some(v) = decoded.as_deref() {
        value = v;
    }
    let (prefix, suffix) = value.split_once('/')?;
    let registrant = prefix.strip_prefix("10.")?;
    if registrant.len() < 4
        || registrant.len() > 32
        || !registrant.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        || registrant.split('.').any(|p| p.is_empty())
        || suffix.is_empty()
        || value.len() > 1024
        || value.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    Some(value.to_ascii_lowercase())
}
fn isbn13_check(digits: &[u8]) -> u8 {
    let sum: u32 = digits
        .iter()
        .enumerate()
        .map(|(i, b)| (b - b'0') as u32 * if i % 2 == 0 { 1 } else { 3 })
        .sum();
    b'0' + ((10 - sum % 10) % 10) as u8
}
/// Normalize a valid ISBN-10/ISBN-13 to checksum-verified canonical ISBN-13.
/// Hyphens (including common Unicode dash forms) and whitespace are ignored,
/// but arbitrary prose, mixed identifiers or invalid check digits are rejected.
pub fn normalize_isbn(raw: &str) -> Option<String> {
    let mut value = raw.trim();
    for prefix in [
        "urn:isbn:",
        "ISBN-13:",
        "ISBN-10:",
        "ISBN13:",
        "ISBN10:",
        "ISBN:",
        "ISBN-13 ",
        "ISBN-10 ",
        "ISBN ",
    ] {
        if let Some(v) = strip_prefix_ci(value, prefix) {
            value = v.trim();
            break;
        }
    }
    let mut bytes = vec![];
    for c in value.chars() {
        if c.is_whitespace()
            || matches!(
                c,
                '-' | '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2212}'
            )
        {
            continue;
        }
        if c.is_ascii_digit() {
            bytes.push(c as u8);
        } else if matches!(c, 'x' | 'X') {
            bytes.push(b'X');
        } else {
            return None;
        }
    }
    match bytes.len() {
        10 => {
            let mut sum = 0u32;
            for (i, b) in bytes.iter().enumerate() {
                let d = if i == 9 && *b == b'X' {
                    10
                } else if b.is_ascii_digit() {
                    (b - b'0') as u32
                } else {
                    return None;
                };
                sum += d * (10 - i as u32);
            }
            if sum % 11 != 0 {
                return None;
            }
            let mut full = b"978".to_vec();
            full.extend(&bytes[..9]);
            full.push(isbn13_check(&full));
            String::from_utf8(full).ok()
        }
        13 => {
            if !bytes.iter().all(u8::is_ascii_digit)
                || !(bytes.starts_with(b"978") || bytes.starts_with(b"979"))
                || isbn13_check(&bytes[..12]) != bytes[12]
            {
                return None;
            }
            String::from_utf8(bytes).ok()
        }
        _ => None,
    }
}
/// Canonical PMID; accepts bare decimal identifier or official PubMed URL.
pub fn normalize_pmid(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    for prefix in [
        "PMID:",
        "https://pubmed.ncbi.nlm.nih.gov/",
        "http://pubmed.ncbi.nlm.nih.gov/",
    ] {
        if let Some(v) = strip_prefix_ci(s, prefix) {
            s = v.trim();
            break;
        }
    }
    s = s.trim_end_matches('/');
    if s.is_empty() || s.len() > 12 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = s.parse::<u64>().ok()?;
    (n > 0).then(|| n.to_string())
}
/// Canonical arXiv identifier, retaining explicit version suffix. Supports
/// modern YYMM.sequence and legacy subject/YYMMNNN ID forms and known URLs.
pub fn normalize_arxiv(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    for prefix in [
        "arxiv:",
        "https://arxiv.org/abs/",
        "http://arxiv.org/abs/",
        "https://arxiv.org/pdf/",
        "http://arxiv.org/pdf/",
    ] {
        if let Some(v) = strip_prefix_ci(s, prefix) {
            s = v.trim();
            break;
        }
    }
    let s = s.strip_suffix(".pdf").unwrap_or(s);
    let (base, version) = if let Some((a, b)) = s.rsplit_once('v') {
        if !b.is_empty() && b.bytes().all(|x| x.is_ascii_digit()) {
            (a, Some(b))
        } else {
            (s, None)
        }
    } else {
        (s, None)
    };
    if version.is_some_and(|v| v.parse::<u32>().ok().is_none_or(|n| n == 0)) {
        return None;
    }
    let valid = if let Some((subject, num)) = base.split_once('/') {
        !subject.is_empty()
            && subject.len() <= 32
            && subject
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
            && num.len() == 7
            && num.bytes().all(|b| b.is_ascii_digit())
            && valid_yymm(&num[..4])
    } else if let Some((date, num)) = base.split_once('.') {
        date.len() == 4
            && valid_yymm(date)
            && (4..=5).contains(&num.len())
            && num.bytes().all(|b| b.is_ascii_digit())
    } else {
        false
    };
    if !valid {
        return None;
    }
    Some(s.to_owned())
}
fn valid_yymm(s: &str) -> bool {
    s.len() == 4
        && s.bytes().all(|b| b.is_ascii_digit())
        && s[2..]
            .parse::<u8>()
            .ok()
            .is_some_and(|m| (1..=12).contains(&m))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_identifiers() {
        assert_eq!(
            normalize_doi(" DOI: 10.1234/ABC ").as_deref(),
            Some("10.1234/abc")
        );
        assert_eq!(
            normalize_doi("https://DX.DOI.ORG/10.1000%2FTEST%28A%29?via=ref").as_deref(),
            Some("10.1000/test(a)")
        );
        assert_eq!(normalize_doi("10.1234/a.").as_deref(), Some("10.1234/a."));
        assert!(normalize_doi("10.123/x").is_none());
        assert!(normalize_doi("https://evil.example/10.1234/x").is_none());
        assert_eq!(
            normalize_isbn("ISBN-10: 0-306-40615-2").as_deref(),
            Some("9780306406157")
        );
        assert_eq!(
            normalize_isbn("978–0–306–40615–7").as_deref(),
            Some("9780306406157")
        );
        assert!(normalize_isbn("9780306406158").is_none());
        assert!(normalize_isbn("0000000000000").is_none());
        assert_eq!(
            normalize_pmid("https://pubmed.ncbi.nlm.nih.gov/000123/").as_deref(),
            Some("123")
        );
        assert_eq!(
            normalize_arxiv("arXiv:2401.01234v2").as_deref(),
            Some("2401.01234v2")
        );
        assert!(normalize_arxiv("foo").is_none());
        assert!(normalize_arxiv("2413.00123").is_none());
        assert_eq!(
            normalize_arxiv("hep-th/9901001").as_deref(),
            Some("hep-th/9901001")
        );
    }
}
