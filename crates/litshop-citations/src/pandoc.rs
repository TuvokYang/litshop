//! Explicit local citeproc adapter; no shell, remote style or auto-download.
use super::*;
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
const MAX_INPUT: usize = 16 * 1024 * 1024;
const MAX_OUTPUT: usize = 32 * 1024 * 1024;
const MAX_STDERR: usize = 64 * 1024;
fn run(exe: &Path, dir: &Path, args: &[&str], input: Vec<u8>) -> Result<Vec<u8>> {
    ensure!(
        input.len() <= MAX_INPUT,
        "local citeproc input exceeds 16 MiB"
    );
    let mut cmd = Command::new(exe);
    cmd.current_dir(dir)
        .env_clear()
        .env("HOME", dir)
        .env("USERPROFILE", dir)
        .env("XDG_DATA_HOME", dir)
        .env("TMPDIR", dir)
        .env("TMP", dir)
        .env("TEMP", dir)
        .env("LANG", "C.UTF-8")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW; piped citeproc
        for key in ["SystemRoot", "WINDIR"] {
            if let Some(v) = std::env::var_os(key) {
                cmd.env(key, v);
            }
        }
    }
    let mut child = cmd
        .spawn()
        .context("cannot start explicitly configured local Pandoc")?;
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let writer = thread::spawn(move || stdin.write_all(&input));
    let reader = thread::spawn(move || {
        let mut out = Vec::new();
        stdout.take((MAX_OUTPUT + 1) as u64).read_to_end(&mut out)?;
        Ok::<_, std::io::Error>(out)
    });
    let diagnostics = thread::spawn(move || {
        let mut out = Vec::new();
        stderr.take((MAX_STDERR + 1) as u64).read_to_end(&mut out)?;
        Ok::<_, std::io::Error>(out)
    });
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if start.elapsed() > Duration::from_secs(30) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("local citeproc exceeded 30 second timeout");
        }
        thread::sleep(Duration::from_millis(10));
    };
    while !(writer.is_finished() && reader.is_finished() && diagnostics.is_finished()) {
        ensure!(
            start.elapsed() <= Duration::from_secs(30),
            "local citeproc pipe drain timed out"
        );
        thread::sleep(Duration::from_millis(10));
    }
    let input_result = writer
        .join()
        .map_err(|_| anyhow!("local citeproc input worker failed"))?;
    let out = reader
        .join()
        .map_err(|_| anyhow!("local citeproc output worker failed"))??;
    let stderr = diagnostics
        .join()
        .map_err(|_| anyhow!("local citeproc diagnostic worker failed"))??;
    ensure!(
        out.len() <= MAX_OUTPUT && stderr.len() <= MAX_STDERR,
        "local citeproc output exceeded bounds"
    );
    // No private bibliography text or local paths in public diagnostics.
    ensure!(
        status.success(),
        "local citeproc exited unsuccessfully ({status})"
    );
    ensure!(
        stderr.iter().all(u8::is_ascii_whitespace),
        "local citeproc returned diagnostics; output not accepted"
    );
    input_result?;
    Ok(out)
}
fn array(v: &Value) -> Result<&Vec<Value>> {
    v.as_array()
        .ok_or_else(|| anyhow!("unexpected local citeproc AST structure"))
}
fn node<'a>(v: &'a Value, tag: &str) -> Result<&'a Value> {
    ensure!(
        v["t"] == tag,
        "unexpected local citeproc AST node (expected {tag})"
    );
    Ok(&v["c"])
}
fn text_inline(t: &str) -> Value {
    json!({"t":"Str","c":t})
}
fn space() -> Value {
    json!({"t":"Space"})
}
fn citation(id: &str, suffix: Vec<Value>, prose: bool) -> Value {
    json!({"citationId":id,"citationPrefix":[],"citationSuffix":suffix,"citationMode":{"t":if prose{"AuthorInText"}else{"NormalCitation"}},"citationNoteNum":0,"citationHash":0})
}
fn numeric_page_locator(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.split(',').all(|part| {
            let mut range = part.trim().split('-');
            let digits =
                |v: &str| !v.trim().is_empty() && v.trim().bytes().all(|b| b.is_ascii_digit());
            range.next().is_some_and(digits)
                && range.next().is_none_or(digits)
                && range.next().is_none()
        })
}
fn cite_ast(items: Vec<Value>) -> Value {
    json!({"t":"Cite","c":[items,[]]})
}
fn append_inline(out: &mut FormattedText, v: &Value, depth: usize) -> Result<()> {
    ensure!(depth <= 64, "local citeproc AST nesting exceeds limit");
    match v["t"].as_str().unwrap_or("") {
        "Str" => {
            let s = v["c"]
                .as_str()
                .ok_or_else(|| anyhow!("invalid local citeproc string"))?;
            out.plain.push_str(s);
            out.html.push_str(&escape_html(s));
        }
        "Space" | "SoftBreak" => {
            out.plain.push(' ');
            out.html.push(' ');
        }
        "LineBreak" => {
            out.plain.push('\n');
            out.html.push('\n');
        }
        "Emph" | "Strong" | "Underline" | "Superscript" | "Subscript" | "SmallCaps" => {
            let (open, close) = match v["t"].as_str().unwrap() {
                "Emph" => ("<i>", "</i>"),
                "Strong" => ("<b>", "</b>"),
                "Underline" => ("<u>", "</u>"),
                "Superscript" => ("<sup>", "</sup>"),
                "Subscript" => ("<sub>", "</sub>"),
                _ => ("<span style=\"font-variant:small-caps\">", "</span>"),
            };
            out.html.push_str(open);
            for child in array(&v["c"])? {
                append_inline(out, child, depth + 1)?;
            }
            out.html.push_str(close);
        }
        "Link" => {
            let c = array(&v["c"])?;
            ensure!(c.len() == 3, "unexpected citeproc link");
            for child in array(&c[1])? {
                append_inline(out, child, depth + 1)?;
            }
        }
        "Span" => {
            let c = array(&v["c"])?;
            ensure!(c.len() == 2, "unexpected citeproc span");
            let attr = array(&c[0])?;
            ensure!(
                attr.len() == 3 && array(&attr[2])?.is_empty(),
                "unsupported citeproc span formatting"
            );
            let classes = array(&attr[1])?;
            ensure!(
                classes.iter().all(|x| matches!(
                    x.as_str(),
                    Some("csl-left-margin" | "csl-right-inline" | "csl-block")
                )),
                "unsupported citeproc span class"
            );
            if classes.iter().any(|x| x == "csl-right-inline")
                && !out.plain.is_empty()
                && !out.plain.ends_with(char::is_whitespace)
            {
                out.plain.push(' ');
                out.html.push(' ');
            }
            for child in array(&c[1])? {
                append_inline(out, child, depth + 1)?;
            }
        }
        _ => bail!("unsupported local citeproc inline formatting"),
    }
    ensure!(
        out.plain.len() <= MAX_OUTPUT && out.html.len() <= MAX_OUTPUT,
        "rendered citation exceeds bound"
    );
    Ok(())
}
fn formatted(inlines: &Value) -> Result<FormattedText> {
    let mut out = FormattedText {
        plain: String::new(),
        html: String::new(),
    };
    for child in array(inlines)? {
        append_inline(&mut out, child, 0)?;
    }
    Ok(out)
}
fn div(v: &Value) -> Result<(&str, &Vec<Value>)> {
    let c = array(node(v, "Div")?)?;
    ensure!(c.len() == 2, "invalid local citeproc div");
    let attr = array(&c[0])?;
    ensure!(attr.len() == 3, "invalid local citeproc div attribute");
    Ok((
        attr[0]
            .as_str()
            .ok_or_else(|| anyhow!("local citeproc div ID missing"))?,
        array(&c[1])?,
    ))
}
fn paragraph(blocks: &[Value]) -> Result<&Value> {
    ensure!(
        blocks.len() == 1,
        "unsupported local citeproc block structure"
    );
    node(&blocks[0], "Para")
}
/// Explicit local citation service. The caller selects a trusted installed
/// executable independently of document data; native render remains default.
pub fn render_with_pandoc(
    library: &impl CitationSource,
    request: &CitationRequest,
    executable: &Path,
) -> Result<CitationOutput> {
    ensure!(
        executable.is_absolute() && executable.is_file(),
        "configure an absolute trusted local Pandoc executable"
    );
    let exe = executable.canonicalize()?;
    let ids = validate_request(request)?;
    ensure!(
        request.locale_xml.is_empty(),
        "local citeproc adapter does not support separate custom locale XML"
    );
    let mut style = style(request)?;
    ensure!(
        style.settings.class == citationberg::StyleClass::InText,
        "local citeproc adapter supports in-text styles only"
    );
    if let Some(l) = &request.locale {
        ensure!(
            !l.is_empty()
                && l.len() <= 64
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "invalid locale code"
        );
        style.default_locale = Some(LocaleCode(l.clone()));
    }
    let locale = style
        .default_locale
        .as_ref()
        .map(|l| l.0.as_str())
        .unwrap_or("en-US")
        .to_owned();
    let english = locale == "en" || locale.starts_with("en-");
    if ids.is_empty() {
        // Live office adapters refresh once after unlinking the last
        // citation. Clear managed bibliography, do not launch a processor
        // for an empty document or return an erroneous partial unlink.
        return Ok(output(request, &style, vec![], vec![], BTreeMap::new()));
    }
    let mut source_bytes = 0usize;
    let mut refs = Vec::new();
    let mut revisions = BTreeMap::new();
    for id in ids {
        let m = library
            .load_unit(id)
            .with_context(|| format!("referenced unit {id} missing"))?;
        revisions.insert(id.to_owned(), m.revision);
        let mut csl = unit_to_csl(&m);
        prepare_citable_dates(&mut csl, id)?;
        ensure!(csl["id"] == id, "native unit identity mismatch");
        source_bytes = source_bytes.saturating_add(serde_json::to_vec(&csl)?.len());
        ensure!(
            source_bytes <= MAX_INPUT,
            "local citeproc reference source exceeds 16 MiB"
        );
        refs.push(csl);
    }
    let mut cited = BTreeSet::new();
    let mut blocks = Vec::new();
    for (index, cluster) in request.clusters.iter().enumerate() {
        ensure!(
            cluster.note_number.is_none(),
            "local citeproc adapter does not support note numbering"
        );
        let mut cites = Vec::new();
        for item in &cluster.items {
            cited.insert(item.unit_id.as_str());
            let prose = match item.purpose.as_deref() {
                None | Some("normal") => false,
                Some("prose") => true,
                _ => bail!("local citeproc supports normal/prose citation purposes"),
            };
            let suffix = if let Some(l) = &item.locator {
                ensure!(
                    english
                        && matches!(item.label.as_deref(), None | Some("page"))
                        && numeric_page_locator(l),
                    "local citeproc supports English numeric page locators only"
                );
                vec![
                    text_inline(","),
                    space(),
                    text_inline("p."),
                    space(),
                    text_inline(l),
                ]
            } else {
                vec![]
            };
            cites.push(citation(&item.unit_id, suffix, prose));
        }
        let block = json!({"t":"Div","c":[[format!("lit-cite-{index}"),[],[]],[{"t":"Para","c":[cite_ast(cites)]}]]});
        source_bytes = source_bytes.saturating_add(serde_json::to_vec(&block)?.len());
        ensure!(
            source_bytes <= MAX_INPUT,
            "local citeproc document source exceeds 16 MiB"
        );
        blocks.push(block);
    }
    let mut meta = json!({"lang":{"t":"MetaString","c":locale}});
    let nocites = request
        .bibliography_only
        .iter()
        .filter(|id| cited.insert(id.as_str()))
        .map(|id| citation(id, vec![], false))
        .collect::<Vec<_>>();
    if !nocites.is_empty() {
        meta["nocite"] = json!({"t":"MetaInlines","c":[cite_ast(nocites)]});
    }
    let dir =
        tempfile::tempdir().context("cannot create isolated local citeproc working directory")?;
    let probe = run(
        &exe,
        dir.path(),
        &["--sandbox", "--data-dir=.", "-f", "markdown", "-t", "json"],
        vec![],
    )?;
    let probe: Value = serde_json::from_slice(&probe)?;
    let api = array(&probe["pandoc-api-version"])?;
    ensure!(
        api.len() >= 2 && api[0] == 1 && matches!(api[1].as_u64(), Some(22 | 23)),
        "unsupported installed Pandoc JSON AST version"
    );
    let xml = Style::Independent(style.clone())
        .to_xml()
        .map_err(|_| anyhow!("cannot serialize validated local CSL style"))?;
    ensure!(xml.len() <= 4 * 1024 * 1024, "resolved CSL exceeds bound");
    let refs_bytes = serde_json::to_vec(&refs)?;
    let input = serde_json::to_vec(&json!({"pandoc-api-version":api,"meta":meta,"blocks":blocks}))?;
    ensure!(
        refs_bytes.len().saturating_add(input.len()) <= MAX_INPUT,
        "local citeproc source exceeds 16 MiB"
    );
    fs::write(dir.path().join("style.csl"), xml)?;
    fs::write(dir.path().join("references.json"), refs_bytes)?;
    let bytes = run(
        &exe,
        dir.path(),
        &[
            "--sandbox",
            "--data-dir=.",
            "--citeproc",
            "--csl=style.csl",
            "--bibliography=references.json",
            "-f",
            "json",
            "-t",
            "json",
        ],
        input,
    )?;
    let value: Value =
        serde_json::from_slice(&bytes).context("invalid local citeproc JSON output")?;
    ensure!(
        value["pandoc-api-version"] == probe["pandoc-api-version"],
        "local citeproc AST version changed"
    );
    let blocks = array(&value["blocks"])?;
    let mut clusters = Vec::new();
    for (index, cluster) in request.clusters.iter().enumerate() {
        let block = blocks
            .get(index)
            .ok_or_else(|| anyhow!("missing local citeproc cluster"))?;
        let (id, content) = div(block)?;
        ensure!(
            id == format!("lit-cite-{index}"),
            "local citeproc cluster identity/order mismatch"
        );
        let para = array(paragraph(content)?)?;
        ensure!(para.len() == 1, "unexpected local citeproc cluster content");
        let cite = array(node(&para[0], "Cite")?)?;
        ensure!(cite.len() == 2, "invalid local citeproc citation");
        let actual_ids = array(&cite[0])?
            .iter()
            .map(|v| v["citationId"].as_str())
            .collect::<Vec<_>>();
        ensure!(
            actual_ids
                == cluster
                    .items
                    .iter()
                    .map(|i| Some(i.unit_id.as_str()))
                    .collect::<Vec<_>>(),
            "local citeproc citation item identity/order mismatch"
        );
        let mut text = formatted(&cite[1])?;
        text.plain = format!("{}{}{}", cluster.prefix, text.plain, cluster.suffix);
        text.html = format!(
            "{}{}{}",
            escape_html(&cluster.prefix),
            text.html,
            escape_html(&cluster.suffix)
        );
        clusters.push(ClusterOutput {
            id: cluster.id.clone(),
            note_number: None,
            text,
        });
    }
    let mut bibliography = Vec::new();
    let mut seen = BTreeSet::new();
    if style.bibliography.is_some() && !revisions.is_empty() {
        ensure!(
            blocks.len() == clusters.len() + 1,
            "unexpected local citeproc bibliography count"
        );
        let (id, entries) = div(&blocks[clusters.len()])?;
        ensure!(id == "refs", "local citeproc bibliography ID missing");
        for entry in entries {
            let (id, content) = div(entry)?;
            let id = id
                .strip_prefix("ref-")
                .ok_or_else(|| anyhow!("invalid local citeproc bibliography ID"))?;
            ensure!(
                revisions.contains_key(id) && seen.insert(id),
                "duplicate or foreign local citeproc bibliography ID"
            );
            bibliography.push(BibliographyEntry {
                unit_id: id.to_owned(),
                text: formatted(paragraph(content)?)?,
            });
        }
        ensure!(
            seen.len() == revisions.len(),
            "missing local citeproc bibliography entries"
        );
    } else {
        ensure!(
            blocks.len() == clusters.len(),
            "unexpected local citeproc bibliography output"
        );
    }
    Ok(output(request, &style, clusters, bibliography, revisions))
}
fn output(
    request: &CitationRequest,
    style: &IndependentStyle,
    clusters: Vec<ClusterOutput>,
    bibliography: Vec<BibliographyEntry>,
    unit_revisions: BTreeMap<String, u64>,
) -> CitationOutput {
    let (hanging_indent, line_spacing, entry_spacing) = style
        .bibliography
        .as_ref()
        .map(|b| (b.hanging_indent, b.line_spacing.get(), b.entry_spacing))
        .unwrap_or((false, 1, 0));
    let empty = clusters.is_empty() && bibliography.is_empty() && unit_revisions.is_empty();
    CitationOutput {
        api_version: API_VERSION,
        document_id: request.document_id.clone(),
        document_revision: request.document_revision,
        style: if request.style_xml.is_some() {
            "custom-csl".into()
        } else if request.style.trim().is_empty() {
            "apa".into()
        } else {
            request.style.clone()
        },
        locale: request.locale.clone(),
        clusters,
        bibliography,
        hanging_indent,
        line_spacing,
        entry_spacing,
        warnings: vec![if empty {
            "Empty document: configured local Pandoc citation backend; no processor invocation needed.".into()
        } else {
            "Rendered using explicitly selected local Pandoc citeproc adapter; output may differ from native Hayagriva.".into()
        }],
        unit_revisions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn output_accepts_safe_markup_refuses_raw_nodes() -> Result<()> {
        for valid in ["42", "12-15", "12, 15-18"] {
            assert!(numeric_page_locator(valid));
        }
        for invalid in ["", "---", "42-", "12,,15", "1-2-3", "section 2"] {
            assert!(!numeric_page_locator(invalid));
        }
        let formatted_text = formatted(
            &json!([{"t":"Str","c":"<unsafe>"},{"t":"Space"},{"t":"Emph","c":[{"t":"Str","c":"text"}]}]),
        )?;
        assert_eq!(formatted_text.plain, "<unsafe> text");
        assert_eq!(formatted_text.html, "&lt;unsafe&gt; <i>text</i>");
        assert!(
            formatted(&json!([{"t":"RawInline","c":["html","<script>bad</script>"]}])).is_err()
        );
        assert!(formatted(&json!([{"t":"Span","c":[["",[],[["style","display:none"]]],[{"t":"Str","c":"hidden"}]]}])).is_err());
        Ok(())
    }
}
