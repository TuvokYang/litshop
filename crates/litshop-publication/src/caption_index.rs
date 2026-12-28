//! Bounded local WebVTT/SubRip cue extraction. Index only supplied caption
//! text, with exact source cue ordinals/start/end; never extract or invent
//! speech, execute markup, read URLs, or guess a media attachment relation.
use super::*;

pub const MAX_CAPTION_SOURCE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_CAPTION_CUES: u32 = 100_000;
const MAX_CUE_TEXT: usize = 1024 * 1024;
const MAX_CUE_ID: usize = 1024;
const MAX_TIMELINE_MS: u64 = 365 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CaptionFormat {
    WebVtt,
    Srt,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CaptionCue {
    /// 1-based sequence in the supplied source, not a PDF page and not
    /// the optional source cue identifier.
    pub cue: u32,
    pub id: Option<String>,
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CaptionIndexExtraction {
    pub cues: Vec<CaptionCue>,
    pub consumed_bytes: usize,
    pub consumed_source_bytes: u64,
    pub total_cues: Option<u32>,
    pub next_cue: Option<u32>,
    pub complete: bool,
    pub status: DerivedParseStatus,
    pub warning: Option<String>,
}
impl CaptionIndexExtraction {
    fn result(status: DerivedParseStatus, next: Option<u32>, warning: Option<String>) -> Self {
        Self {
            cues: vec![],
            consumed_bytes: 0,
            consumed_source_bytes: 0,
            total_cues: None,
            next_cue: next,
            complete: status == DerivedParseStatus::Complete,
            status,
            warning,
        }
    }
    fn stop(
        mut self,
        status: DerivedParseStatus,
        next: Option<u32>,
        warning: impl Into<String>,
    ) -> Self {
        self.status = status;
        self.complete = false;
        self.next_cue = next;
        self.warning = Some(warning.into());
        self
    }
}
#[derive(Debug)]
struct UnsupportedCaption(&'static str);
impl std::fmt::Display for UnsupportedCaption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for UnsupportedCaption {}
fn unsupported_caption(reason: &'static str) -> anyhow::Error {
    UnsupportedCaption(reason).into()
}

fn decode_caption(bytes: &[u8]) -> Result<String> {
    if let Some((enc, n)) = Encoding::for_bom(bytes) {
        let (text, _, errors) = enc.decode(&bytes[n..]);
        ensure!(!errors, "invalid caption BOM encoding");
        return Ok(text.replace("\r\n", "\n").replace('\r', "\n"));
    }
    let text = std::str::from_utf8(bytes)
        .context("caption is not UTF-8 and has no supported Unicode BOM")?;
    Ok(text.replace("\r\n", "\n").replace('\r', "\n"))
}
fn digits(s: &str, exact: Option<usize>) -> Result<u64> {
    ensure!(
        !s.is_empty()
            && s.bytes().all(|b| b.is_ascii_digit())
            && exact.is_none_or(|n| s.len() == n),
        "invalid timestamp digits"
    );
    Ok(s.parse()?)
}
fn timestamp(s: &str, format: CaptionFormat) -> Result<u64> {
    let separator = if format == CaptionFormat::WebVtt {
        '.'
    } else {
        ','
    };
    let (clock, ms) = s
        .split_once(separator)
        .context("caption timestamp missing millisecond separator")?;
    let ms = digits(ms, Some(3))?;
    let fields = clock.split(':').collect::<Vec<_>>();
    let (h, m, sec) = match fields.as_slice() {
        [m, s] if format == CaptionFormat::WebVtt => (0, digits(m, Some(2))?, digits(s, Some(2))?),
        [h, m, s] if h.len() >= 2 => (digits(h, None)?, digits(m, Some(2))?, digits(s, Some(2))?),
        _ => anyhow::bail!("invalid caption timestamp clock fields"),
    };
    ensure!(m < 60 && sec < 60, "invalid caption minute/second");
    let total = h
        .checked_mul(3_600_000)
        .and_then(|n| n.checked_add(m * 60_000 + sec * 1000 + ms))
        .context("caption timestamp overflow")?;
    ensure!(
        total <= MAX_TIMELINE_MS,
        "caption timestamp exceeds supported timeline"
    );
    Ok(total)
}
fn timing(line: &str, format: CaptionFormat) -> Result<(u64, u64)> {
    let (from, tail) = line
        .split_once("-->")
        .context("caption timing arrow missing")?;
    ensure!(!tail.contains("-->"), "ambiguous caption timing line");
    let mut fields = tail.split_whitespace();
    let to = fields.next().context("caption end timestamp missing")?;
    if format == CaptionFormat::Srt {
        ensure!(
            fields.next().is_none(),
            "unsupported SubRip timing settings"
        );
    }
    let start = timestamp(from.trim(), format)?;
    let end = timestamp(to, format)?;
    ensure!(start < end, "caption end must follow start");
    Ok((start, end))
}
fn entity(s: &str) -> Result<char> {
    let c = match s {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "lrm" => '\u{200e}',
        "rlm" => '\u{200f}',
        _ if s.starts_with("#x") || s.starts_with("#X") => {
            char::from_u32(u32::from_str_radix(&s[2..], 16)?)
                .context("invalid caption character reference")?
        }
        _ if s.starts_with('#') => {
            char::from_u32(s[1..].parse()?).context("invalid caption character reference")?
        }
        _ => return Err(unsupported_caption("unsupported caption entity")),
    };
    ensure!(
        !c.is_control() || matches!(c, '\n' | '\r' | '\t'),
        "invalid control character in caption"
    );
    Ok(c)
}
fn tag_allowed(tag: &str, format: CaptionFormat, start: u64, end: u64) -> Result<Option<char>> {
    let lower = tag.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "b" | "/b" | "i" | "/i" | "u" | "/u" | "ruby" | "/ruby" | "/rt"
    ) {
        return Ok(None);
    }
    if lower == "rt" {
        return Ok(Some(' '));
    }
    if matches!(lower.as_str(), "br" | "br/" | "br /") {
        return Ok(Some('\n'));
    }
    if format == CaptionFormat::WebVtt {
        if lower == "c"
            || lower == "/c"
            || lower.strip_prefix("c.").is_some_and(|c| {
                !c.is_empty()
                    && c.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
            })
        {
            return Ok(None);
        }
        if lower == "/v" || lower == "/lang" {
            return Ok(None);
        }
        if (lower.starts_with("v ") || lower.starts_with("lang "))
            && !tag.chars().any(char::is_control)
        {
            return Ok(None);
        }
        if tag.as_bytes().first().is_some_and(u8::is_ascii_digit) {
            let value = timestamp(tag, format)?;
            ensure!(
                (start..=end).contains(&value),
                "inline VTT timestamp outside cue"
            );
            return Ok(None);
        }
    } else {
        if lower == "/font" {
            return Ok(None);
        }
        // Common inert SubRip color span, without executing arbitrary tag
        // attributes. Unknown style/HTML markup is unsupported.
        if let Some(value) = lower.strip_prefix("font color=") {
            let value = value.trim_matches(['"', '\'']);
            if !value.is_empty()
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'#')
            {
                return Ok(None);
            }
        }
    }
    Err(unsupported_caption(
        "unsupported caption markup tag (not indexed)",
    ))
}
fn cue_text(body: &[&str], format: CaptionFormat, start: u64, end: u64) -> Result<String> {
    let input = body.join("\n");
    ensure!(
        input.len() <= MAX_CUE_TEXT,
        "caption cue text exceeds limit"
    );
    let mut out = String::with_capacity(input.len());
    let mut at = 0;
    while at < input.len() {
        let rest = &input[at..];
        let c = rest.chars().next().unwrap();
        match c {
            '<' => {
                let close = rest.find('>').context("unterminated caption markup")?;
                ensure!((2..=1024).contains(&close), "caption markup length invalid");
                let tag = &rest[1..close];
                ensure!(
                    !tag.contains('<') && !tag.chars().any(char::is_control),
                    "invalid caption markup"
                );
                if let Some(c) = tag_allowed(tag, format, start, end)? {
                    out.push(c);
                }
                at += close + 1;
            }
            '&' => {
                if let Some(end) = rest.find(';').filter(|n| {
                    *n <= 32
                        && *n > 1
                        && rest[1..*n]
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'#')
                }) {
                    out.push(entity(&rest[1..end])?);
                    at += end + 1;
                } else {
                    out.push('&');
                    at += 1;
                }
            }
            _ => {
                ensure!(
                    !c.is_control() || matches!(c, '\n' | '\t'),
                    "invalid caption text control character"
                );
                out.push(c);
                at += c.len_utf8();
            }
        }
    }
    ensure!(out.len() <= MAX_CUE_TEXT, "caption cue text exceeds limit");
    Ok(out)
}
fn parse_cue(lines: &[&str], cue: u32, format: CaptionFormat) -> Result<CaptionCue> {
    ensure!(!lines.is_empty(), "empty caption cue");
    let (id, timing_line, body) = if lines[0].contains("-->") {
        (None, lines[0], &lines[1..])
    } else {
        ensure!(lines.len() >= 2, "caption cue timing missing");
        let id = lines[0].trim();
        ensure!(
            !id.is_empty() && id.len() <= MAX_CUE_ID && !id.chars().any(char::is_control),
            "invalid caption cue id"
        );
        if format == CaptionFormat::Srt {
            ensure!(
                id.bytes().all(|b| b.is_ascii_digit()),
                "invalid SubRip cue number"
            );
        }
        (Some(id.to_owned()), lines[1], &lines[2..])
    };
    let (start_ms, end_ms) = timing(timing_line, format)?;
    Ok(CaptionCue {
        cue,
        id,
        start_ms,
        end_ms,
        text: cue_text(body, format, start_ms, end_ms)?,
    })
}
// Blank lines may contain only whitespace. A VTT NOTE/STYLE/REGION
// block is inert metadata/control, never supplied caption body.
fn control_block(line: &str, format: CaptionFormat) -> bool {
    if format != CaptionFormat::WebVtt {
        return false;
    }
    line == "STYLE"
        || line == "REGION"
        || line == "NOTE"
        || line.starts_with("NOTE ")
        || line.starts_with("NOTE\t")
}
fn blocks(s: &str) -> impl Iterator<Item = Result<Vec<&str>>> {
    // Bound even metadata/control blocks before making a vector or joining
    // cue text. A source with millions of tiny lines cannot bypass the
    // per-block work/allocation budget.
    let mut lines = s.lines();
    let mut failed = false;
    std::iter::from_fn(move || {
        if failed {
            return None;
        }
        let first = lines.find(|l| !l.trim().is_empty())?;
        let mut block = vec![first];
        let mut bytes = first.len().saturating_add(1);
        if bytes > MAX_CUE_TEXT + 4096 {
            failed = true;
            return Some(Err(unsupported_caption(
                "caption block exceeds parser size limit",
            )));
        }
        for line in lines.by_ref() {
            if line.trim().is_empty() {
                break;
            }
            bytes = bytes.saturating_add(line.len()).saturating_add(1);
            if bytes > MAX_CUE_TEXT + 4096 || block.len() >= 16_384 {
                failed = true;
                return Some(Err(unsupported_caption(
                    "caption block exceeds parser line/size limit",
                )));
            }
            block.push(line);
        }
        Some(Ok(block))
    })
}
/// Parse only a caller-authorized explicit caption file. Complete means all
/// supported source cues have been visited in this parser scope, not that a
/// media recording has been transcribed. Source bytes are read at most once
/// within max_source_bytes; continuation revalidates prior cue syntax.
pub fn extract_caption_index(
    path: &Path,
    format: CaptionFormat,
    start_cue: Option<u32>,
    max_bytes: usize,
    max_source_bytes: u64,
    max_cues: u32,
) -> Result<CaptionIndexExtraction> {
    ensure!(
        max_bytes <= MAX_BOOK_TEXT
            && max_source_bytes <= MAX_INDEX_MARKUP_BYTES
            && max_cues <= MAX_CAPTION_CUES,
        "caption index budget exceeds limit"
    );
    let start = start_cue.unwrap_or(1);
    ensure!(
        start > 0 && start <= MAX_CAPTION_CUES + 1,
        "invalid caption continuation cue"
    );
    let file = File::open(path)?;
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "caption source is not a regular file");
    let size = meta.len();
    if size > MAX_CAPTION_SOURCE_BYTES {
        return Ok(CaptionIndexExtraction::result(
            DerivedParseStatus::Unsupported,
            None,
            Some("caption source exceeds parser size limit; no raw prefix indexed".into()),
        ));
    }
    if size > max_source_bytes {
        return Ok(CaptionIndexExtraction::result(
            DerivedParseStatus::BudgetExceeded,
            Some(start),
            Some("caption source exceeds remaining aggregate source work budget".into()),
        ));
    }
    let mut data = Vec::with_capacity(size as usize);
    file.take(size + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 == size,
        "caption source changed during bounded read"
    );
    let mut result = CaptionIndexExtraction::result(DerivedParseStatus::BudgetExceeded, None, None);
    result.consumed_source_bytes = size;
    let content = match decode_caption(&data) {
        Ok(c) => c,
        Err(e) => {
            return Ok(result.stop(
                DerivedParseStatus::Unsupported,
                None,
                format!("caption encoding unsupported: {e}"),
            ))
        }
    };
    if content
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    {
        return Ok(result.stop(
            DerivedParseStatus::Malformed,
            None,
            "caption contains invalid control characters",
        ));
    }
    // Header must be first (no leading blank data); nontrivial timestamp
    // mapping can change media time. Never claim exact absolute time when
    // an external segmented-stream mapping is required.
    let mut blocks = blocks(&content);
    if format == CaptionFormat::WebVtt {
        let header = match blocks.next() {
            Some(Ok(header)) => header,
            Some(Err(e)) => {
                return Ok(result.stop(DerivedParseStatus::Unsupported, None, e.to_string()))
            }
            None => {
                return Ok(result.stop(
                    DerivedParseStatus::Malformed,
                    None,
                    "missing WEBVTT header",
                ))
            }
        };
        if !content.starts_with("WEBVTT")
            || !(header[0] == "WEBVTT"
                || header[0].starts_with("WEBVTT ")
                || header[0].starts_with("WEBVTT\t"))
        {
            return Ok(result.stop(DerivedParseStatus::Malformed, None, "invalid WEBVTT header"));
        }
        if header.iter().skip(1).any(|l| {
            l.trim_start()
                .to_ascii_uppercase()
                .starts_with("X-TIMESTAMP-MAP")
        }) {
            return Ok(result.stop(
                DerivedParseStatus::Unsupported,
                None,
                "segmented WebVTT X-TIMESTAMP-MAP requires explicit media time mapping",
            ));
        }
        if header.iter().any(|l| l.contains("-->")) {
            return Ok(result.stop(
                DerivedParseStatus::Malformed,
                None,
                "WEBVTT header missing blank cue separator",
            ));
        }
    }
    let mut ordinal = 0u32;
    for block in blocks {
        let block = match block {
            Ok(block) => block,
            Err(e) => return Ok(result.stop(DerivedParseStatus::Unsupported, None, e.to_string())),
        };
        if control_block(block[0], format) {
            continue;
        }
        ordinal = ordinal
            .checked_add(1)
            .context("caption cue ordinal overflow")?;
        if ordinal > MAX_CAPTION_CUES {
            return Ok(result.stop(
                DerivedParseStatus::Unsupported,
                None,
                "caption cue count exceeds parser limit",
            ));
        }
        let cue = match parse_cue(&block, ordinal, format) {
            Ok(c) => c,
            Err(e) => {
                return Ok(result.stop(
                    if e.downcast_ref::<UnsupportedCaption>().is_some() {
                        DerivedParseStatus::Unsupported
                    } else {
                        DerivedParseStatus::Malformed
                    },
                    None,
                    format!("caption cue {ordinal} unsupported or malformed: {e}"),
                ));
            }
        };
        if ordinal < start {
            continue;
        }
        let cost = cue
            .text
            .len()
            .checked_add(cue.id.as_ref().map_or(0, String::len))
            .and_then(|n| n.checked_add(64))
            .context("caption cue cost overflow")?;
        let total = result
            .consumed_bytes
            .checked_add(cost)
            .context("caption text budget overflow")?;
        if total > max_bytes || result.cues.len() >= max_cues as usize {
            return Ok(result.stop(
                DerivedParseStatus::BudgetExceeded,
                Some(ordinal),
                "caption projection incomplete: aggregate text/cue budget exhausted",
            ));
        }
        result.cues.push(cue);
        result.consumed_bytes = total;
    }
    ensure!(
        start <= ordinal.saturating_add(1),
        "caption continuation outside source cues"
    );
    result.total_cues = Some(ordinal);
    result.complete = true;
    result.status = DerivedParseStatus::Complete;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vtt_exact_visible_cues_controls_timestamp_and_continuation() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("captions.vtt");
        let source="\u{feff}WEBVTT - supplied\r\nKind: captions\r\n\r\nNOTE hidden-note\r\nnot spoken\r\n\r\nSTYLE\r\n::cue { color: red; } secret-style\r\n\r\nREGION\r\nid:r\r\n\r\ncue-a\r\n00:01.125 --> 00:03.500 align:start\r\n<v Researcher><b>Alpha &amp; β</b><00:02.000> result\r\nline two\r\n\r\n01:02:03.004 --> 01:02:04.005\r\n<c.note>Second</c> <i>&lt;safe&gt;</i>\r\n";
        std::fs::write(&path, source).unwrap();
        let complete = extract_caption_index(
            &path,
            CaptionFormat::WebVtt,
            None,
            64 * 1024,
            64 * 1024,
            100,
        )
        .unwrap();
        assert!(complete.complete && complete.status == DerivedParseStatus::Complete);
        assert_eq!(complete.total_cues, Some(2));
        assert_eq!(
            complete.cues[0],
            CaptionCue {
                cue: 1,
                id: Some("cue-a".into()),
                start_ms: 1125,
                end_ms: 3500,
                text: "Alpha & β result\nline two".into()
            }
        );
        assert_eq!(
            complete.cues[1],
            CaptionCue {
                cue: 2,
                id: None,
                start_ms: 3_723_004,
                end_ms: 3_724_005,
                text: "Second <safe>".into()
            }
        );
        assert_eq!(complete.consumed_source_bytes, source.len() as u64);
        let first =
            extract_caption_index(&path, CaptionFormat::WebVtt, None, 64 * 1024, 64 * 1024, 1)
                .unwrap();
        assert!(
            !first.complete
                && first.status == DerivedParseStatus::BudgetExceeded
                && first.next_cue == Some(2)
        );
        let second = extract_caption_index(
            &path,
            CaptionFormat::WebVtt,
            first.next_cue,
            64 * 1024,
            64 * 1024,
            1,
        )
        .unwrap();
        assert!(second.complete && second.cues == complete.cues[1..]);
        assert!(extract_caption_index(
            &path,
            CaptionFormat::WebVtt,
            Some(4),
            64 * 1024,
            64 * 1024,
            1
        )
        .is_err());
        let no_budget =
            extract_caption_index(&path, CaptionFormat::WebVtt, None, 20, 64 * 1024, 100).unwrap();
        assert!(no_budget.cues.is_empty() && no_budget.next_cue == Some(1) && !no_budget.complete);
        let no_input =
            extract_caption_index(&path, CaptionFormat::WebVtt, None, 64 * 1024, 3, 100).unwrap();
        assert!(
            no_input.cues.is_empty()
                && no_input.consumed_source_bytes == 0
                && no_input.status == DerivedParseStatus::BudgetExceeded
        );
        assert_eq!(std::fs::read(&path).unwrap(), source.as_bytes());
    }
    #[test]
    fn srt_unicode_bom_supported_markup_and_malformed_are_explicit() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("captions.srt");
        let source="1\r\n00:00:00,001 --> 00:00:01,250\r\n<i>Café</i> <font color=\"#ff00ff\">结果</font><br>line\r\n\r\n2\r\n00:00:01,500 --> 00:00:02,000\r\nliteral & text";
        let mut bytes = vec![0xff, 0xfe];
        for unit in source.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        std::fs::write(&path, &bytes).unwrap();
        let parsed =
            extract_caption_index(&path, CaptionFormat::Srt, None, 64 * 1024, 64 * 1024, 100)
                .unwrap();
        assert!(parsed.complete);
        assert_eq!(
            parsed.cues[0],
            CaptionCue {
                cue: 1,
                id: Some("1".into()),
                start_ms: 1,
                end_ms: 1250,
                text: "Café 结果\nline".into()
            }
        );
        assert_eq!(parsed.cues[1].text, "literal & text");
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        // Previously valid complete cues are retained, but never index
        // hidden or unknown executable-style payload as transcript.
        std::fs::write(&path,"1\n00:00:00,000 --> 00:00:01,000\nfirst cue\n\n2\n00:00:01,500 --> 00:00:02,000\n<script>hidden secret</script>").unwrap();
        let bad = extract_caption_index(&path, CaptionFormat::Srt, None, 64 * 1024, 64 * 1024, 100)
            .unwrap();
        assert!(!bad.complete && bad.status == DerivedParseStatus::Unsupported);
        assert_eq!(bad.cues.len(), 1);
        assert_eq!(bad.cues[0].text, "first cue");
        std::fs::write(&path, "1\n00:00:60,001 --> 00:00:01,250\nbad time").unwrap();
        let malformed =
            extract_caption_index(&path, CaptionFormat::Srt, None, 64 * 1024, 64 * 1024, 100)
                .unwrap();
        assert!(malformed.cues.is_empty() && malformed.status == DerivedParseStatus::Malformed);
        std::fs::write(&path,"WEBVTT\nX-TIMESTAMP-MAP=LOCAL:00:00:00.000,MPEGTS:90000\n\n00:00.000 --> 00:01.000\nno mapped time").unwrap();
        let mapping = extract_caption_index(
            &path,
            CaptionFormat::WebVtt,
            None,
            64 * 1024,
            64 * 1024,
            100,
        )
        .unwrap();
        assert!(mapping.cues.is_empty() && mapping.status == DerivedParseStatus::Unsupported);
    }
}
