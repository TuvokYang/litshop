//! Opt-in live public registry probes. No user data, full text or retries.
//! These are independent known bibliographic IDs; never part of default tests.
use anyhow::{bail, ensure, Result};
use litshop_capture::{
    import_records, parse_identifier_response, resolve_identifier, Identifier, IdentifierKind,
    IdentifierProvider, Record,
};
use litshop_core::Library;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

fn known() -> [(Identifier, IdentifierProvider, &'static str, &'static str); 5] {
    [
        (
            Identifier {
                kind: IdentifierKind::Doi,
                value: "10.1038/nature12373".into(),
            },
            IdentifierProvider::Crossref,
            "Crossref",
            "crossref",
        ),
        (
            Identifier {
                kind: IdentifierKind::Doi,
                value: "10.14454/qdd3-ps68".into(),
            },
            IdentifierProvider::Datacite,
            "DataCite",
            "datacite",
        ),
        (
            Identifier {
                kind: IdentifierKind::Pmid,
                value: "31452104".into(),
            },
            IdentifierProvider::Pubmed,
            "PubMed",
            "pubmed",
        ),
        (
            Identifier {
                kind: IdentifierKind::Isbn,
                value: "9780306406157".into(),
            },
            IdentifierProvider::OpenLibrary,
            "Open Library",
            "openlibrary",
        ),
        (
            Identifier {
                kind: IdentifierKind::Arxiv,
                value: "1706.03762".into(),
            },
            IdentifierProvider::Arxiv,
            "arXiv",
            "arxiv",
        ),
    ]
}
fn validate(record: Record, request: &Identifier, provider: &str, dir: &Path) -> Result<Value> {
    let mut lib = Library::open(dir)?;
    let ids = import_records(&mut lib, vec![record])?;
    ensure!(ids.len() == 1, "expected one library record");
    lib.verify_unit(&ids[0])?;
    let m = lib.load(&ids[0])?.metadata;
    let extra = &m.extra;
    ensure!(
        extra.get("identifier_source").map(String::as_str) == Some(provider),
        "returned provider mismatch"
    );
    ensure!(
        extra.get("identifier_requested") == Some(&request.value),
        "requested identifier mismatch"
    );
    let requested = request.value.as_str();
    match request.kind {
        IdentifierKind::Doi => ensure!(m.doi.as_deref() == Some(requested), "DOI mismatch"),
        IdentifierKind::Pmid => ensure!(
            extra.get("PMID").map(String::as_str) == Some(requested),
            "PMID mismatch"
        ),
        IdentifierKind::Isbn => ensure!(
            extra.get("ISBN").map(String::as_str) == Some(requested),
            "ISBN mismatch"
        ),
        IdentifierKind::Arxiv => ensure!(
            extra.get("arXiv").is_some_and(
                |actual| actual == requested || actual.starts_with(&format!("{requested}v"))
            ),
            "arXiv mismatch"
        ),
    }
    Ok(
        json!({"provider":provider,"id":request.value,"status":"verified","response_sha256":extra.get("identifier_response_sha256"),"authors_count":m.creators.len(),"abstract_present":m.abstract_text.is_some(),"native_integrity_verified":true}),
    )
}
#[test]
#[ignore = "explicit public metadata-only network probe"]
fn actual_public_registry_native_api() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut failures = 0;
    for (request, _, provider, key) in known() {
        match resolve_identifier(&request)
            .and_then(|r| validate(r, &request, provider, &tmp.path().join(key)))
        {
            Ok(proof) => println!("{proof}"),
            Err(error) => {
                // Only fixed public registry URLs/known probe identifiers may occur here.
                // No metadata payloads or environment/proxy credentials are printed.
                let detail = format!("{error:#}");
                let lower = detail.to_ascii_lowercase();
                let reason = if lower.contains("certificate")
                    || lower.contains("unknownissuer")
                    || lower.contains("tls")
                {
                    "TLS/certificate verification error"
                } else if lower.contains("timeout") || lower.contains("timed out") {
                    "timeout"
                } else if ["403", "429", "502", "503"]
                    .iter()
                    .any(|x| lower.contains(x))
                {
                    "HTTP service rejection"
                } else {
                    "native request or verification failure"
                };
                println!(
                    "{}",
                    json!({"provider":provider,"id":request.value,"status":"unverified","reason":reason})
                );
                failures += 1;
            }
        }
    }
    ensure!(
        failures == 0,
        "{failures} actual public native lookups unverified; no security override used"
    );
    Ok(())
}
#[test]
#[ignore = "explicit independently downloaded public provider response directory"]
fn actual_public_registry_responses_native_api() -> Result<()> {
    let input = std::env::var_os("LIT_PUBLIC_RESPONSE_DIR")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| anyhow::anyhow!("set LIT_PUBLIC_RESPONSE_DIR"))?;
    let tmp = tempfile::tempdir()?;
    let mut verified = 0;
    for (request, format, provider, key) in known() {
        let path = input.join(format!("{key}.response"));
        if !path.is_file() {
            println!(
                "{}",
                json!({"provider":provider,"id":request.value,"status":"response unavailable"})
            );
            continue;
        }
        ensure!(
            fs::metadata(&path)?.len() <= 16 * 1024 * 1024,
            "fixture too large"
        );
        let raw = fs::read(&path)?;
        let sha = hex::encode(Sha256::digest(&raw));
        let record = parse_identifier_response(&request, format, &raw)?;
        let mut proof = validate(record, &request, provider, &tmp.path().join(key))?;
        ensure!(proof["response_sha256"] == sha, "response hash mismatch");
        ensure!(fs::read(&path)? == raw, "source changed");
        proof["source_unchanged"] = json!(true);
        proof["actual_network_in_this_test"] = json!(false);
        println!("{proof}");
        verified += 1;
    }
    if verified == 0 {
        bail!("no explicit public provider responses supplied");
    }
    Ok(())
}
