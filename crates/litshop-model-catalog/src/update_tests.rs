use super::*;
use crate::{PriceMeter, ReadTokenBasis, SCHEMA_VERSION};
use serde_json::{json, Value};

fn meta(version: u64) -> CatalogMeta {
    CatalogMeta {
        schema_version: SCHEMA_VERSION,
        catalog_version: version,
        generated_at_ms: version,
        source_url: None,
    }
}

fn model(suffix: &str) -> Model {
    Model {
        id: format!("model-{suffix}"),
        vendor: "Synthetic".into(),
        name: format!("Fixture {suffix}"),
        family: None,
        context_window: Some(8192),
        max_input: Some(4096),
        max_output: Some(1024),
        description: None,
        capabilities: json!({"text_input":true}),
        parameters: json!({}),
        source_url: None,
    }
}

fn provider(suffix: &str) -> Provider {
    Provider {
        id: format!("provider-{suffix}"),
        name: format!("Fixture {suffix}"),
        base_url: None,
        protocol: "openai".into(),
        currency: Some("USD".into()),
        timezone: None,
        read_basis: Some(ReadTokenBasis::Fresh),
        source_url: None,
    }
}

fn offer(suffix: &str) -> Offer {
    Offer {
        provider_id: format!("provider-{suffix}"),
        api_model_id: format!("api-{suffix}"),
        model_id: format!("model-{suffix}"),
        context_override: None,
        input_override: None,
        output_override: None,
        capabilities: json!({}),
        parameters: json!({}),
        source_url: None,
    }
}

fn price(suffix: &str) -> Price {
    Price {
        id: format!("price-{suffix}"),
        provider_id: format!("provider-{suffix}"),
        api_model_id: format!("api-{suffix}"),
        meter: PriceMeter::Input,
        rate_micros_per_million_tokens: Some(1000),
        context_min_tokens: None,
        context_max_tokens_exclusive: None,
        time_start_minute: None,
        time_end_minute: None,
        weekday_mask: None,
        source_url: Some("https://example.invalid/fixture".into()),
    }
}

fn fixture(version: u64) -> CatalogDocument {
    CatalogDocument {
        meta: meta(version),
        models: vec![model("a"), model("b")],
        providers: vec![provider("a"), provider("b")],
        offers: vec![offer("a"), offer("b")],
        prices: vec![price("a"), price("b")],
    }
}

fn full(previous: Option<u64>, document: CatalogDocument) -> CatalogUpdate {
    CatalogUpdate {
        format_version: UPDATE_FORMAT_VERSION,
        expected_previous_version: previous,
        content: CatalogUpdateContent::Snapshot { document },
    }
}

fn changes(base: &CatalogDocument, target_version: u64) -> Result<CatalogPatch> {
    Ok(CatalogPatch {
        meta: meta(target_version),
        expected_base_sha256: catalog_base_sha256(base)?,
        models: vec![],
        providers: vec![],
        offers: vec![],
        prices: vec![],
    })
}

fn delta(previous: Option<u64>, patch: CatalogPatch) -> CatalogUpdate {
    CatalogUpdate {
        format_version: UPDATE_FORMAT_VERSION,
        expected_previous_version: previous,
        content: CatalogUpdateContent::Patch { patch },
    }
}

fn pin(bytes: &[u8]) -> ReviewedCatalogDigest {
    let hex: String = Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
    ReviewedCatalogDigest::from_reviewed_sha256(&hex).unwrap()
}

fn prepare_bytes(bytes: &[u8], db: &Catalog) -> Result<PreparedCatalogUpdate> {
    PreparedCatalogUpdate::from_reviewed_reader(bytes, pin(bytes), db)
}

fn prepare(update: &CatalogUpdate, db: &Catalog) -> Result<PreparedCatalogUpdate> {
    prepare_bytes(&serde_json::to_vec(update)?, db)
}

#[test]
fn reviewed_snapshot_bootstrap_preview_commit_and_stale_rejection() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("catalog.db");
    let profile = root.path().join("user-profile.db");
    std::fs::write(&profile, b"separate synthetic owner profile")?;
    let mut db = Catalog::open(&path)?;
    let original = fixture(1);
    let candidate = prepare(&full(None, original.clone()), &db)?;
    assert_eq!(db.meta()?, None, "preparing must not write a catalog");
    assert_eq!(candidate.document(), &original);
    let exact_digest = candidate.artifact_sha256();
    let receipt = candidate.apply(&mut db)?;
    assert_eq!(receipt.meta.catalog_version, 1);
    assert_eq!(receipt.previous_version, None);
    assert_eq!(receipt.artifact_sha256, exact_digest);
    assert_eq!((receipt.models, receipt.providers, receipt.offers, receipt.prices), (2, 2, 2, 2));
    assert_eq!(db.snapshot()?, Some(original.clone()));

    let mut next = fixture(2);
    next.models[0].description = Some("Updated description".into());
    next.prices[1].rate_micros_per_million_tokens = Some(6000);
    let prepared = prepare(&full(Some(1), next.clone()), &db)?;
    assert_eq!(db.snapshot()?, Some(original));
    assert_eq!(prepared.apply(&mut db)?.meta.catalog_version, 2);
    assert_eq!(db.snapshot()?, Some(next.clone()));
    assert!(prepare(&full(Some(1), next.clone()), &db).is_err());
    assert!(prepare(&full(None, fixture(3)), &db).is_err());
    assert!(prepare(&full(Some(2), fixture(1)), &db).is_err());
    assert_eq!(db.snapshot()?, Some(next));
    assert_eq!(std::fs::read(&profile)?, b"separate synthetic owner profile");
    Ok(())
}

#[test]
fn typed_patch_updates_all_four_tables_and_keeps_unmodified_rows() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut db = Catalog::open(root.path().join("catalog.db"))?;
    let base = fixture(1);
    prepare(&full(None, base.clone()), &db)?.apply(&mut db)?;
    let mut patch = changes(&base, 2)?;
    let mut new_b = base.models[1].clone();
    new_b.description = Some("Revised B".into());
    patch.models = vec![
        RowChange::Delete { key: "model-a".into() },
        RowChange::Upsert { row: new_b.clone() },
        RowChange::Upsert { row: model("c") },
    ];
    patch.providers = vec![
        RowChange::Delete { key: "provider-a".into() },
        RowChange::Upsert { row: provider("c") },
    ];
    patch.offers = vec![
        RowChange::Delete { key: OfferKey { provider_id: "provider-a".into(), api_model_id: "api-a".into() } },
        RowChange::Upsert { row: offer("c") },
    ];
    let mut new_price_b = price("b");
    new_price_b.rate_micros_per_million_tokens = Some(2500);
    patch.prices = vec![
        RowChange::Delete { key: "price-a".into() },
        RowChange::Upsert { row: new_price_b.clone() },
        RowChange::Upsert { row: price("c") },
    ];
    let prepared = prepare(&delta(Some(1), patch), &db)?;
    let expected = CatalogDocument {
        meta: meta(2),
        models: vec![new_b, model("c")],
        providers: vec![provider("b"), provider("c")],
        offers: vec![offer("b"), offer("c")],
        prices: vec![new_price_b, price("c")],
    };
    assert_eq!(prepared.document(), &expected);
    assert_eq!(db.snapshot()?, Some(base));
    prepared.apply(&mut db)?;
    assert_eq!(db.snapshot()?, Some(expected));
    Ok(())
}

#[test]
fn two_prepared_writers_and_wrong_exact_base_cannot_overwrite() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("catalog.db");
    let mut left = Catalog::open(&path)?;
    let original = fixture(1);
    prepare(&full(None, original.clone()), &left)?.apply(&mut left)?;
    let mut right = Catalog::open(&path)?;
    let mut first = changes(&original, 2)?;
    first.models.push(RowChange::Upsert { row: model("winner") });
    let prepared_left = prepare(&delta(Some(1), first), &left)?;
    let prepared_right = prepare(&full(Some(1), fixture(3)), &right)?;

    let mut other = Catalog::open(root.path().join("other.db"))?;
    let mut different = original.clone();
    different.models[0].description = Some("Different same-version base".into());
    prepare(&full(None, different.clone()), &other)?.apply(&mut other)?;
    assert!(prepare(&delta(Some(1), changes(&original, 2)?), &other).is_err());
    let alien_patch = prepare(&delta(Some(1), changes(&original, 2)?), &left)?;
    assert!(alien_patch.apply(&mut other).is_err());
    assert_eq!(other.snapshot()?, Some(different));

    let expected = prepared_left.document().clone();
    prepared_left.apply(&mut left)?;
    assert!(prepared_right.apply(&mut right).is_err());
    assert_eq!(right.snapshot()?, Some(expected));
    Ok(())
}

#[test]
fn duplicate_dangling_and_ambiguous_patch_never_touch_current_rows() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut db = Catalog::open(root.path().join("catalog.db"))?;
    let base = fixture(1);
    assert!(prepare(&delta(None, changes(&base, 2)?), &db).is_err());
    prepare(&full(None, base.clone()), &db)?.apply(&mut db)?;
    let mut duplicate = changes(&base, 2)?;
    duplicate.models = vec![
        RowChange::Upsert { row: model("a") },
        RowChange::Delete { key: "model-a".into() },
    ];
    assert!(prepare(&delta(Some(1), duplicate), &db).is_err());
    let mut dangling = changes(&base, 2)?;
    dangling.providers.push(RowChange::Delete { key: "provider-a".into() });
    assert!(prepare(&delta(Some(1), dangling), &db).is_err());
    let mut missing = changes(&base, 2)?;
    missing.prices.push(RowChange::Delete { key: "missing".into() });
    assert!(prepare(&delta(Some(1), missing), &db).is_err());
    let mut overlap = changes(&base, 2)?;
    let mut same_tariff = price("a");
    same_tariff.id = "price-overlap".into();
    overlap.prices.push(RowChange::Upsert { row: same_tariff });
    assert!(prepare(&delta(Some(1), overlap), &db).is_err());
    let mut duplicate_full = fixture(2);
    duplicate_full.offers.push(duplicate_full.offers[0].clone());
    assert!(prepare(&full(Some(1), duplicate_full), &db).is_err());
    assert_eq!(db.snapshot()?, Some(base));
    Ok(())
}

#[test]
fn exact_artifact_pin_schema_and_nested_json_admission() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Catalog::open(root.path().join("catalog.db"))?;
    let update = full(None, fixture(1));
    let bytes = serde_json::to_vec(&update)?;
    let mut tampered = bytes.clone();
    tampered.push(b' ');
    assert!(PreparedCatalogUpdate::from_reviewed_reader(tampered.as_slice(), pin(&bytes), &db).is_err());
    assert!(ReviewedCatalogDigest::from_reviewed_sha256(&"A".repeat(64)).is_err());
    assert!(ReviewedCatalogDigest::from_reviewed_sha256("1234").is_err());
    let mut value: Value = serde_json::to_value(&update)?;
    value.as_object_mut().unwrap().remove("expected_previous_version");
    assert!(prepare_bytes(&serde_json::to_vec(&value)?, &db).is_err());
    let mut value = serde_json::to_value(&update)?;
    value["format_version"] = json!(UPDATE_FORMAT_VERSION + 1);
    assert!(prepare_bytes(&serde_json::to_vec(&value)?, &db).is_err());
    let mut value = serde_json::to_value(&update)?;
    value["content"]["document"]["meta"]["schema_version"] = json!(SCHEMA_VERSION + 1);
    assert!(prepare_bytes(&serde_json::to_vec(&value)?, &db).is_err());
    let mut value = serde_json::to_value(&update)?;
    value["user_profiles"] = json!([]);
    assert!(prepare_bytes(&serde_json::to_vec(&value)?, &db).is_err());
    let duplicate = String::from_utf8(bytes.clone())?.replace(
        "\"text_input\":true",
        "\"text_input\":true,\"text_input\":false",
    );
    assert_ne!(duplicate.as_bytes(), bytes.as_slice());
    assert!(prepare_bytes(duplicate.as_bytes(), &db).is_err());
    let duplicate_escaped = duplicate.replace("\"text_input\":false", "\"text\\u005finput\":false");
    assert!(prepare_bytes(duplicate_escaped.as_bytes(), &db).is_err());
    let oversized = std::io::repeat(b'x').take((MAX_UPDATE_BYTES + 100) as u64);
    let result = PreparedCatalogUpdate::from_reviewed_reader(oversized, pin(&bytes), &db);
    assert!(matches!(result, Err(error) if error.to_string().contains("size limit")));
    assert_eq!(db.meta()?, None);
    Ok(())
}

#[test]
fn canonical_patch_base_is_order_independent_and_field_sensitive() -> Result<()> {
    let mut base = fixture(1);
    base.models[0].parameters = serde_json::from_str(r#"{"a":{"x":1,"y":2},"b":3}"#)?;
    let mut reordered = base.clone();
    reordered.models[0].parameters = serde_json::from_str(r#"{"b":3,"a":{"y":2,"x":1}}"#)?;
    reordered.models.reverse();
    reordered.providers.reverse();
    reordered.offers.reverse();
    reordered.prices.reverse();
    assert_eq!(catalog_base_sha256(&base)?, catalog_base_sha256(&reordered)?);
    reordered.prices[0].rate_micros_per_million_tokens = Some(1001);
    assert_ne!(catalog_base_sha256(&base)?, catalog_base_sha256(&reordered)?);
    Ok(())
}

#[test]
fn sqlite_failure_after_earlier_inserts_rolls_back_all_tables_and_meta() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("catalog.db");
    let mut db = Catalog::open(&path)?;
    let original = fixture(1);
    prepare(&full(None, original.clone()), &db)?.apply(&mut db)?;
    // An actual second SQLite connection, used *only in this temporary fault
    // fixture*, forces a failure at the price insert, after the prior table
    // deletes/inserts. This exercises the real writer, not a simulated store.
    let fault = rusqlite::Connection::open(&path)?;
    fault.execute_batch(
        "CREATE TRIGGER fixture_abort_price BEFORE INSERT ON prices
         WHEN NEW.id='price-b' BEGIN SELECT RAISE(ABORT,'fixture injected price failure'); END;"
    )?;
    let mut candidate = fixture(2);
    candidate.models[0].name = "Changed model".into();
    candidate.providers[0].name = "Changed provider".into();
    candidate.offers[0].api_model_id = "changed-api".into();
    candidate.prices[0].api_model_id = "changed-api".into();
    let prepared = prepare(&full(Some(1), candidate.clone()), &db)?;
    let result = prepared.apply(&mut db);
    assert!(matches!(result, Err(error) if format!("{error:#}").contains("fixture injected price failure")));
    assert_eq!(db.snapshot()?, Some(original.clone()));
    fault.execute_batch("DROP TRIGGER fixture_abort_price")?;
    drop(fault);
    let reader = Catalog::open_existing(&path)?;
    assert_eq!(reader.snapshot()?, Some(original));
    prepare(&full(Some(1), candidate.clone()), &db)?.apply(&mut db)?;
    assert_eq!(reader.snapshot()?, Some(candidate));
    Ok(())
}
