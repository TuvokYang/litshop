//! Offline snapshot CSS resource boundary. This is a tokenizer/closure
//! sanitizer, not a CSS renderer. The same native boundary handles an
//! authenticated extension and direct hostile connector input. No URL is
//! fetched by this module; only exact declared portable resources are usable.
use cssparser::{serialize_string, Delimiter, ParseError, Parser, ToCss, Token};
use std::collections::BTreeMap;

const MAX_DEPTH: usize = 128;
const MAX_TOKENS: usize = 500_000;
const MAX_CSS: usize = 16 * 1024 * 1024;

/// MIME classification for already declared snapshot resources. The capture
/// transaction separately verifies every original path/MIME/decoded size.
pub(super) type Resources = BTreeMap<String, bool>; // true iff CSS

fn local_relative(
    raw: &str,
    stylesheet: &str,
    resources: &Resources,
    import: bool,
) -> Option<String> {
    if raw.is_empty()
        || raw.len() > 1024
        || raw.starts_with('/')
        || raw.contains(['\\', ':', '%', '#', '?'])
        || raw.chars().any(char::is_control)
    {
        return None;
    }
    let mut directory: Vec<&str> = stylesheet.split('/').collect();
    directory.pop()?;
    if directory.first().copied() != Some("resources") {
        return None;
    }
    let mut target = directory.clone();
    for part in raw.split('/') {
        match part {
            "" => return None,
            "." => {}
            ".." => {
                if target.len() <= 1 {
                    return None;
                }
                target.pop();
            }
            x => target.push(x),
        }
    }
    let canonical = target.join("/");
    if !canonical.starts_with("resources/")
        || super::safe_path(&canonical).is_err()
        || resources.get(&canonical).copied()? != import
    {
        return None;
    }
    let common = directory
        .iter()
        .zip(&target)
        .take_while(|(a, b)| a == b)
        .count();
    let mut relative = vec![".."; directory.len() - common];
    relative.extend(target.into_iter().skip(common));
    (!relative.is_empty()).then(|| relative.join("/"))
}
fn css_url(relative: &str) -> String {
    let mut out = String::from("url(");
    serialize_string(relative, &mut out).expect("String formatting cannot fail");
    out.push(')');
    out
}
struct Filter<'a> {
    stylesheet: &'a str,
    resources: &'a Resources,
    tokens: usize,
    omitted: usize,
}
impl Filter<'_> {
    fn url(&mut self, raw: &str, import: bool) -> Option<String> {
        let local = local_relative(raw, self.stylesheet, self.resources, import);
        if local.is_none() {
            self.omitted += 1;
        }
        local.map(|p| css_url(&p))
    }
    fn read_url<'i>(&mut self, p: &mut Parser<'i>) -> Result<String, ParseError<()>> {
        p.parse_nested_block(|p| {
            let raw = p.expect_string_cloned()?.to_string();
            p.expect_exhausted()?;
            Ok(raw)
        })
    }
    fn drain<'i>(p: &mut Parser<'i>) -> Result<(), ParseError<()>> {
        while p.next_including_whitespace_and_comments().is_ok() {}
        Ok(())
    }
    fn import<'i>(
        &mut self,
        p: &mut Parser<'i>,
        depth: usize,
    ) -> Result<Option<String>, ParseError<()>> {
        p.parse_until_after(Delimiter::Semicolon, |p| {
            let raw = match p.next()?.clone() {
                Token::QuotedString(s) | Token::UnquotedUrl(s) => s.to_string(),
                Token::Function(s) if s.eq_ignore_ascii_case("url") => self.read_url(p)?,
                _ => {
                    self.omitted += 1;
                    Self::drain(p)?;
                    return Ok(None);
                }
            };
            let Some(url) = self.url(&raw, true) else {
                Self::drain(p)?;
                return Ok(None);
            };
            let rest = self.block(p, depth + 1, false)?;
            Ok(Some(format!("@import {url}{rest};")))
        })
    }
    fn block<'i>(
        &mut self,
        p: &mut Parser<'i>,
        depth: usize,
        string_resources: bool,
    ) -> Result<String, ParseError<()>> {
        if depth > MAX_DEPTH {
            return Err(ParseError::custom(()));
        }
        let mut out = String::new();
        let mut previous = cssparser::TokenSerializationType::Nothing;
        while let Ok(token) = p.next_including_whitespace_and_comments().cloned() {
            self.tokens += 1;
            if self.tokens > MAX_TOKENS || token.is_parse_error() {
                return Err(ParseError::custom(()));
            }
            let ty = token.serialization_type();
            if previous.needs_separator_when_before(ty) {
                out.push_str("/**/");
            }
            previous = ty;
            match token {
                Token::Comment(_) => out.push_str("/**/"), // retain boundary, not raw comment
                Token::AtKeyword(ref s) if s.eq_ignore_ascii_case("import") => {
                    if let Some(rule) = self.import(p, depth)? {
                        out.push_str(&rule);
                    } else {
                        out.push_str("/**/");
                    }
                    previous = cssparser::TokenSerializationType::Nothing;
                }
                Token::AtKeyword(ref s)
                    if s.eq_ignore_ascii_case("charset") || s.eq_ignore_ascii_case("namespace") =>
                {
                    // Output encoding is UTF-8; do not let a source directive
                    // reinterpret sanitized URL tokens or retain remote namespace URL.
                    self.omitted += 1;
                    p.parse_until_after(Delimiter::Semicolon, Self::drain)?;
                    out.push_str("/**/");
                    previous = cssparser::TokenSerializationType::Nothing;
                }
                Token::UnquotedUrl(ref value) => {
                    out.push_str(self.url(value, false).as_deref().unwrap_or("none/**/"))
                }
                Token::QuotedString(ref value) if string_resources => {
                    out.push_str(self.url(value, false).as_deref().unwrap_or("none/**/"))
                }
                Token::Function(ref name) if name.eq_ignore_ascii_case("url") => {
                    let raw = self.read_url(p)?;
                    out.push_str(self.url(&raw, false).as_deref().unwrap_or("none/**/"));
                }
                Token::Function(ref name) if name.eq_ignore_ascii_case("expression") => {
                    self.omitted += 1;
                    p.parse_nested_block(Self::drain)?;
                    out.push_str("none/**/");
                }
                Token::Function(ref name)
                    if string_resources && name.eq_ignore_ascii_case("var") =>
                {
                    // A variable can resolve to a string URL that was not
                    // statically proven against the declared resource set.
                    self.omitted += 1;
                    p.parse_nested_block(Self::drain)?;
                    out.push_str("none/**/");
                }
                Token::Function(ref name) => {
                    // CSS image-set/image/src can resolve bare strings as URLs.
                    // Other strings are ordinary inert stylesheet text/labels.
                    let strings = ["image-set", "-webkit-image-set", "image", "src"]
                        .iter()
                        .any(|s| name.eq_ignore_ascii_case(s));
                    out.push_str(&token.to_css_string());
                    out.push_str(&p.parse_nested_block(|p| self.block(p, depth + 1, strings))?);
                    out.push(')');
                }
                Token::ParenthesisBlock | Token::SquareBracketBlock | Token::CurlyBracketBlock => {
                    let (open, close) = match token {
                        Token::ParenthesisBlock => ('(', ')'),
                        Token::SquareBracketBlock => ('[', ']'),
                        _ => ('{', '}'),
                    };
                    out.push(open);
                    out.push_str(&p.parse_nested_block(|p| self.block(p, depth + 1, false))?);
                    out.push(close);
                }
                _ => out.push_str(&token.to_css_string()),
            }
            if out.len() > MAX_CSS {
                return Err(ParseError::custom(()));
            }
        }
        Ok(out)
    }
}
/// Return a safe UTF-8 serialized stylesheet and a count of omitted remote,
/// unsupported or malformed resource references/directives. A malformed or
/// over-budget stylesheet is replaced by an inert comment, not raw CSS.
pub(super) fn sanitize(input: &[u8], stylesheet: &str, resources: &Resources) -> (Vec<u8>, usize) {
    let omitted = b"/* Unavailable or malformed snapshot CSS omitted. */".to_vec();
    if input.len() > MAX_CSS {
        return (omitted, 1);
    }
    let Ok(text) = std::str::from_utf8(input) else {
        return (omitted, 1);
    };
    let mut parser = Parser::new(text.trim_start_matches('\u{feff}'));
    let mut filter = Filter {
        stylesheet,
        resources,
        tokens: 0,
        omitted: 0,
    };
    match filter.block(&mut parser, 0, false) {
        Ok(value) => (value.into_bytes(), filter.omitted),
        Err(_) => (omitted, filter.omitted.saturating_add(1)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn css_only_exact_declared_local_resources_including_imports() {
        let resources = Resources::from([
            ("resources/style.css".into(), true),
            ("resources/nested/import.css".into(), true),
            ("resources/figure space.png".into(), false),
            ("resources/nested/font.woff2".into(), false),
        ]);
        let raw=br#"@import 'nested/import.css' screen;@import url('https://invalid.example/secret?token=HIDDEN');a{background:url('figure space.png');color:red}.evil{background:u\72l(https://invalid.example/evil);content:'ordinary label';background-image:image-set('https://invalid.example/external' 1x,url('figure space.png') 2x)} /* hidden url */"#;
        let (data, count) = sanitize(raw, "resources/style.css", &resources);
        let s = String::from_utf8(data).unwrap();
        assert!(count >= 3, "{count} {s}");
        assert!(s.contains("url(\"nested/import.css\")"), "{s}");
        assert!(s.contains("url(\"figure space.png\")"), "{s}");
        assert!(s.contains("ordinary label"));
        assert!(!s.contains("invalid.example") && !s.contains("HIDDEN"));
        let (nested,n)=sanitize(b"@font-face{src:url(font.woff2)}a{background:url(../figure\\ space.png)}b{background:url(../../secret.png)}","resources/nested/import.css",&resources);
        let s = String::from_utf8(nested).unwrap();
        assert_eq!(n, 1, "{s}");
        assert!(
            s.contains("font.woff2")
                && s.contains("../figure space.png")
                && !s.contains("secret.png")
        );
        let (malformed, n) = sanitize(
            b"x{background:url(\"https://bad.example/secret\" trailing)}",
            "resources/style.css",
            &resources,
        );
        assert!(n > 0);
        assert!(!String::from_utf8(malformed)
            .unwrap()
            .contains("bad.example"));
    }
}
