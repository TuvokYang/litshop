//! Separate disposable visible-metadata projection for restricted integrations.
//! Never index raw Metadata JSON or arbitrary extra fields here. Whole local
//! app search remains unchanged. Every returned candidate is independently
//! checked against the exact authoritative current manifest and public fields.
use super::*;

const MAX_PUBLIC_BYTES: usize = 64 * 1024 * 1024;
const MAX_SCOPE_JSON: usize = 8 * 1024 * 1024;
// For small approved snapshots, probe the exact native IDs rather than
// traversing unrelated global gram postings. Duplicate IDs cannot duplicate
// results; the existing scope, literal and authoritative checks remain.
const SMALL_APPROVED_LIMIT: usize = 128;
const MAX_GRAMS_PER_UNIT: usize = 65_536;
fn credential_url_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let k = lower.strip_prefix("data-").unwrap_or(&lower);
    k.starts_with("x-amz-")
        || k.starts_with("x-goog-")
        || matches!(
            k,
            "access_token"
                | "refresh_token"
                | "id_token"
                | "token"
                | "sessionid"
                | "session_id"
                | "session"
                | "sid"
                | "auth"
                | "authorization"
                | "password"
                | "secret"
                | "api_key"
                | "api-key"
                | "apikey"
                | "signature"
                | "sig"
                | "oauth_verifier"
                | "oauth_token"
                | "csrf-token"
                | "csrf_token"
                | "xsrf-token"
                | "xsrf_token"
                | "auth-token"
        )
}
/// Shared MCP visible URL rule. No userinfo, local paths or known decoded
/// credential query/fragment parameter names; arbitrary extra is excluded
/// from this projection entirely.
pub fn public_item_url(raw: &str) -> bool {
    if raw.len() > 8192 || raw.chars().any(char::is_control) {
        return false;
    }
    let Ok(u) = url::Url::parse(raw) else {
        return false;
    };
    matches!(u.scheme(), "http" | "https")
        && u.host().is_some()
        && u.username().is_empty()
        && u.password().is_none()
        && !u.query_pairs().any(|(k, _)| credential_url_name(&k))
        && !u.fragment().is_some_and(|fragment| {
            url::form_urlencoded::parse(fragment.as_bytes()).any(|(k, _)| credential_url_name(&k))
        })
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct CollectionField {
    raw: String,
    folded: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Payload {
    fields: String,
    collections: String,
    digest: String,
}
fn digest(fields: &str, collections: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"lit-public-metadata-v1\0");
    h.update((fields.len() as u64).to_le_bytes());
    h.update(fields.as_bytes());
    h.update((collections.len() as u64).to_le_bytes());
    h.update(collections.as_bytes());
    hex::encode(h.finalize())
}
impl Payload {
    pub(super) fn from_manifest(m: &UnitManifest) -> Result<Self> {
        let meta = &m.metadata;
        let mut fields = vec![m.title.as_str()];
        fields.extend(meta.creators.iter().map(String::as_str));
        fields.extend(meta.tags.iter().map(String::as_str));
        fields.extend(
            [
                meta.doi.as_deref(),
                meta.date.as_deref(),
                meta.publication.as_deref(),
                meta.item_type.as_deref(),
                meta.url.as_deref().filter(|u| public_item_url(u)),
                meta.abstract_text.as_deref(),
            ]
            .into_iter()
            .flatten(),
        );
        let fields = serde_json::to_string(
            &fields
                .into_iter()
                .map(str::to_lowercase)
                .collect::<Vec<_>>(),
        )?;
        let collections = serde_json::to_string(
            &meta
                .collections
                .iter()
                .map(|c| CollectionField {
                    raw: c.clone(),
                    folded: c.to_lowercase(),
                })
                .collect::<Vec<_>>(),
        )?;
        ensure!(
            fields.len().saturating_add(collections.len()) <= MAX_PUBLIC_BYTES,
            "public metadata projection exceeds budget"
        );
        let digest = digest(&fields, &collections);
        Ok(Self {
            fields,
            collections,
            digest,
        })
    }
    pub(super) fn bytes(&self) -> usize {
        self.fields.len() + self.collections.len() + self.digest.len()
    }
    fn matches(&self, terms: &[String], allowed: Option<&BTreeSet<String>>) -> Result<bool> {
        let fields: Vec<String> = serde_json::from_str(&self.fields)?;
        let collections: Vec<CollectionField> = serde_json::from_str(&self.collections)?;
        Ok(terms.iter().all(|t| {
            fields.iter().any(|f| f.contains(t))
                || collections.iter().any(|f| {
                    allowed.is_none_or(|keys| keys.contains(&f.raw)) && f.folded.contains(t)
                })
        }))
    }
}
/// Deterministic necessary byte trigrams, decoded per individual visible
/// field (never across a field boundary). An oversized set is represented
/// by an explicit fallback row, so this index can never lose a candidate.
fn gram(bytes: &[u8]) -> u32 {
    ((bytes[0] as u32) << 16) | ((bytes[1] as u32) << 8) | (bytes[2] as u32)
}
impl Payload {
    fn grams(&self) -> Result<Option<Vec<u32>>> {
        let fields: Vec<String> = serde_json::from_str(&self.fields)?;
        let collections: Vec<CollectionField> = serde_json::from_str(&self.collections)?;
        Ok(grams_from_fields(&fields, &collections))
    }
}
fn grams_from_fields(fields: &[String], collections: &[CollectionField]) -> Option<Vec<u32>> {
    let mut grams = std::collections::HashSet::<u32>::new();
    for f in fields
        .iter()
        .map(String::as_str)
        .chain(collections.iter().map(|c| c.folded.as_str()))
    {
        for w in f.as_bytes().windows(3) {
            grams.insert(gram(w));
            if grams.len() > MAX_GRAMS_PER_UNIT {
                return None;
            }
        }
    }
    let mut grams = grams.into_iter().collect::<Vec<_>>();
    grams.sort_unstable();
    Some(grams)
}
pub(super) fn install_schema(db: &Connection, new_empty: bool) -> Result<()> {
    // This is entirely disposable. Reset only the public projection on a
    // schema migration/repair; source receipts and ordinary FTS stay intact.
    db.execute_batch("
        DROP TRIGGER IF EXISTS public_items_insert;DROP TRIGGER IF EXISTS public_items_update;DROP TRIGGER IF EXISTS public_items_delete;
        DROP TRIGGER IF EXISTS public_projection_insert;DROP TRIGGER IF EXISTS public_projection_update;DROP TRIGGER IF EXISTS public_projection_delete;
        DROP TABLE IF EXISTS public_metadata_membership;DROP TABLE IF EXISTS public_metadata_grams;DROP TABLE IF EXISTS public_metadata_gram_fallback;
        DROP TABLE IF EXISTS desktop_items;DROP TABLE IF EXISTS public_metadata_items;DROP TABLE IF EXISTS public_metadata_touched;DROP TABLE IF EXISTS public_metadata_state;
        CREATE TABLE public_metadata_state(singleton INTEGER PRIMARY KEY CHECK(singleton=1),ready INTEGER NOT NULL CHECK(ready IN(0,1)),attempted_generation TEXT NOT NULL,tracking INTEGER NOT NULL CHECK(tracking IN(0,1)),invalid INTEGER NOT NULL CHECK(invalid IN(0,1)),schema_cookie INTEGER NOT NULL);
        INSERT INTO public_metadata_state VALUES(1,0,'',0,0,0);
        CREATE TABLE public_metadata_touched(unit_id TEXT PRIMARY KEY) WITHOUT ROWID;
        CREATE TABLE public_metadata_items(unit_id TEXT PRIMARY KEY,revision INTEGER NOT NULL,manifest_sha256 TEXT NOT NULL,fields_json TEXT NOT NULL,collections_json TEXT NOT NULL,payload_sha256 TEXT NOT NULL);
        CREATE TABLE public_metadata_grams(gram INTEGER NOT NULL CHECK(gram>=0 AND gram<=16777215),unit_rowid INTEGER NOT NULL,PRIMARY KEY(gram,unit_rowid)) WITHOUT ROWID;
        CREATE INDEX public_metadata_grams_by_rowid ON public_metadata_grams(unit_rowid);
        CREATE TABLE public_metadata_gram_fallback(unit_rowid INTEGER PRIMARY KEY) WITHOUT ROWID;
        CREATE TABLE public_metadata_membership(raw_key TEXT COLLATE BINARY NOT NULL,unit_id TEXT COLLATE BINARY NOT NULL,PRIMARY KEY(raw_key,unit_id)) WITHOUT ROWID;
        CREATE INDEX public_metadata_membership_by_unit ON public_metadata_membership(unit_id,raw_key);
    ")?;
    // All authoritative item-projection mutations are tracked before seal
    // publication. External mutations invalidate readiness immediately.
    let invalidate="UPDATE public_metadata_state SET ready=0,attempted_generation='' WHERE singleton=1 AND (ready!=0 OR attempted_generation!='');";
    for (prefix,table,key,update_cols,changed) in [
        ("public_metadata","public_metadata_items","unit_id","unit_id,revision,manifest_sha256,fields_json,collections_json,payload_sha256","OLD.unit_id!=NEW.unit_id OR OLD.revision!=NEW.revision OR OLD.manifest_sha256!=NEW.manifest_sha256 OR OLD.fields_json!=NEW.fields_json OR OLD.collections_json!=NEW.collections_json OR OLD.payload_sha256!=NEW.payload_sha256"),
        ("public_items","items","id","id,title,revision","OLD.id!=NEW.id OR OLD.title!=NEW.title OR OLD.revision!=NEW.revision"),
        ("public_projection","unit_projection","id","id,revision,manifest_sha256","OLD.id!=NEW.id OR OLD.revision!=NEW.revision OR OLD.manifest_sha256!=NEW.manifest_sha256"),
        ("public_membership","public_metadata_membership","unit_id","unit_id,raw_key","OLD.unit_id!=NEW.unit_id OR OLD.raw_key!=NEW.raw_key"),
    ] {
        let touch_old=format!("INSERT INTO public_metadata_touched SELECT OLD.{key} WHERE (SELECT tracking FROM public_metadata_state WHERE singleton=1)=1 AND NOT EXISTS(SELECT 1 FROM public_metadata_touched WHERE unit_id=OLD.{key});");
        let touch_new=format!("INSERT INTO public_metadata_touched SELECT NEW.{key} WHERE (SELECT tracking FROM public_metadata_state WHERE singleton=1)=1 AND NOT EXISTS(SELECT 1 FROM public_metadata_touched WHERE unit_id=NEW.{key});");
        db.execute_batch(&format!("CREATE TRIGGER {prefix}_insert AFTER INSERT ON {table} BEGIN {invalidate}{touch_new} END;
            CREATE TRIGGER {prefix}_delete AFTER DELETE ON {table} BEGIN {invalidate}{touch_old} END;
            CREATE TRIGGER {prefix}_update AFTER UPDATE OF {update_cols} ON {table} WHEN {changed} BEGIN {invalidate}{touch_old}{touch_new} END;"))?;
    }
    for (prefix, table) in [
        ("public_gram", "public_metadata_grams"),
        ("public_fallback", "public_metadata_gram_fallback"),
    ] {
        for event in ["INSERT", "UPDATE", "DELETE"] {
            db.execute_batch(&format!("CREATE TRIGGER {prefix}_{} AFTER {event} ON {table} WHEN (SELECT ready!=0 OR attempted_generation!='' FROM public_metadata_state WHERE singleton=1) BEGIN {invalidate} END;",event.to_ascii_lowercase()))?;
        }
    }
    desktop::install(db)?;
    set_ready(db, new_empty)?;
    Ok(())
}
/// Missing optional schema objects invalidate the proof; repair only the
/// public projection and rederive from authority.
pub(super) fn ensure_schema(db: &Connection) -> Result<()> {
    let n:u64=db.query_row("SELECT count(*) FROM sqlite_master WHERE (type='table' AND name IN('public_metadata_state','public_metadata_items','public_metadata_touched','public_metadata_grams','public_metadata_gram_fallback','public_metadata_membership')) OR (type='index' AND name IN('public_metadata_grams_by_rowid','public_metadata_membership_by_unit')) OR (type='trigger' AND name IN('public_metadata_insert','public_metadata_update','public_metadata_delete','public_items_insert','public_items_update','public_items_delete','public_projection_insert','public_projection_update','public_projection_delete','public_gram_insert','public_gram_update','public_gram_delete','public_fallback_insert','public_fallback_update','public_fallback_delete','public_membership_insert','public_membership_update','public_membership_delete'))",[],|r|r.get(0))?;
    if n != 26 || !desktop::schema_ok(db)? {
        let tx = db.unchecked_transaction()?;
        install_schema(&tx, false)?;
        tx.commit()?;
    }
    Ok(())
}
fn schema_cookie(db: &Connection) -> Result<i64> {
    Ok(db.query_row("PRAGMA schema_version", [], |r| r.get(0))?)
}
pub(super) fn ready(db: &Connection) -> Result<bool> {
    let (v,cookie):(bool,i64)=db.query_row("SELECT ready=1 AND tracking=0 AND invalid=0,schema_cookie FROM public_metadata_state WHERE singleton=1",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
    Ok(v && cookie == schema_cookie(db)?)
}
fn set_ready(db: &Connection, v: bool) -> Result<()> {
    db.execute("UPDATE public_metadata_state SET ready=?1,tracking=0,invalid=0,schema_cookie=?2 WHERE singleton=1",params![v,schema_cookie(db)?])?;
    Ok(())
}
/// Begin/finish live inside the primary projection transaction. Only
/// previously certified unchanged rows plus exact touched closure can
/// advance readiness; a force rebuild/verified backfill establishes base.
pub(super) struct Mutation {
    prior_ready: bool,
    force: bool,
}
pub(super) fn begin(db: &Connection, force: bool) -> Result<Mutation> {
    let prior_ready = ready(db)?;
    db.execute("DELETE FROM public_metadata_touched", [])?;
    db.execute("UPDATE public_metadata_state SET ready=0,tracking=1,invalid=0,attempted_generation='' WHERE singleton=1",[])?;
    Ok(Mutation { prior_ready, force })
}
pub(super) fn finish(db: &Connection, m: Mutation) -> Result<()> {
    let invalid: bool = db.query_row(
        "SELECT invalid OR tracking!=1 FROM public_metadata_state WHERE singleton=1",
        [],
        |r| r.get(0),
    )?;
    let can = (m.prior_ready || m.force) && !invalid;
    if can {
        if m.force {
            closure(db)?;
        } else {
            let mismatch:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM public_metadata_touched t LEFT JOIN items i ON i.id=t.unit_id LEFT JOIN public_metadata_items p ON p.unit_id=t.unit_id LEFT JOIN unit_projection u ON u.id=t.unit_id LEFT JOIN desktop_items d ON d.unit_id=t.unit_id WHERE (i.id IS NULL AND (p.unit_id IS NOT NULL OR d.unit_id IS NOT NULL)) OR (i.id IS NOT NULL AND (p.unit_id IS NULL OR u.id IS NULL OR d.unit_id IS NULL OR p.revision!=i.revision OR p.revision!=u.revision OR p.manifest_sha256!=u.manifest_sha256 OR d.revision!=u.revision OR d.manifest_sha256!=u.manifest_sha256)))",[],|r|r.get(0))?;
            ensure!(!mismatch, "touched public metadata closure differs");
            membership_closure(db, true)?;
        }
    }
    db.execute("DELETE FROM public_metadata_touched", [])?;
    set_ready(db, can)
}
fn delete_postings(db: &Connection, rowid: i64) -> Result<()> {
    cached_execute(
        db,
        "DELETE FROM public_metadata_grams WHERE unit_rowid=?1",
        [rowid],
    )?;
    cached_execute(
        db,
        "DELETE FROM public_metadata_gram_fallback WHERE unit_rowid=?1",
        [rowid],
    )?;
    Ok(())
}
fn insert_postings(db: &Connection, rowid: i64, p: &Payload) -> Result<()> {
    let Some(grams) = p.grams()? else {
        cached_execute(
            db,
            "INSERT INTO public_metadata_gram_fallback(unit_rowid) VALUES(?1)",
            [rowid],
        )?;
        return Ok(());
    };
    for chunk in grams.chunks(128) {
        let sql = format!(
            "INSERT INTO public_metadata_grams(gram,unit_rowid) VALUES {}",
            vec!["(?,?)"; chunk.len()].join(",")
        );
        let mut args = Vec::<SqlValue>::with_capacity(chunk.len() * 2);
        for &g in chunk {
            args.push(SqlValue::Integer(g as i64));
            args.push(SqlValue::Integer(rowid));
        }
        ensure!(
            cached_execute(db, &sql, params_from_iter(args))? == chunk.len(),
            "public gram insertion count mismatch"
        );
    }
    Ok(())
}
fn insert_raw(db: &Connection, id: &str, rev: u64, manifest_sha: &str, p: &Payload) -> Result<()> {
    let prior: Option<(i64, String, String)> = db
        .query_row(
            "SELECT rowid,payload_sha256,collections_json FROM public_metadata_items WHERE unit_id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    cached_execute(db,"INSERT INTO public_metadata_items(unit_id,revision,manifest_sha256,fields_json,collections_json,payload_sha256) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(unit_id) DO UPDATE SET revision=excluded.revision,manifest_sha256=excluded.manifest_sha256,fields_json=excluded.fields_json,collections_json=excluded.collections_json,payload_sha256=excluded.payload_sha256",params![id,rev,manifest_sha,p.fields,p.collections,p.digest])?;
    let rowid: i64 = db.query_row(
        "SELECT rowid FROM public_metadata_items WHERE unit_id=?1",
        [id],
        |r| r.get(0),
    )?;
    if prior
        .as_ref()
        .is_none_or(|(old, d, _)| *old != rowid || d != &p.digest)
    {
        if let Some((old, _, _)) = &prior {
            delete_postings(db, *old)?;
        }
        insert_postings(db, rowid, p)?;
    }
    if prior
        .as_ref()
        .is_none_or(|(_, _, cols)| cols != &p.collections)
    {
        replace_membership(db, id, p)?;
    }
    Ok(())
}
// Opt-in: bounded new-only public batch; all rows and postings remain in
// the same projection transaction, with exact returned UUID/rowid mapping.
const PUBLIC_BATCH_UNITS: usize = 64;
const PUBLIC_BATCH_BYTES: usize = 4 * 1024 * 1024;
struct PendingPublic {
    id: String,
    rev: u64,
    sha: String,
    p: Payload,
    grams: Option<Vec<u32>>,
    keys: Vec<String>,
}
#[derive(Default)]
pub(super) struct NewPublicBatch {
    rows: Vec<PendingPublic>,
    bytes: usize,
}
impl NewPublicBatch {
    pub(super) fn push(
        &mut self,
        db: &Connection,
        id: &str,
        rev: u64,
        sha: &str,
        p: Option<&Payload>,
    ) -> Result<()> {
        if !std::env::var("LIT_INDEX_PUBLIC_BATCH").is_ok_and(|v| v == "1")
            || std::env::var("LIT_INDEX_PUBLIC_NEW").is_ok_and(|v| v == "0")
            || p.is_none()
        {
            self.flush(db)?;
            return write_new(db, id, rev, sha, p);
        }
        let p = p.unwrap();
        // Large visible payloads keep existing bounded per-unit path.
        if p.bytes() > PUBLIC_BATCH_BYTES {
            self.flush(db)?;
            return write_new(db, id, rev, sha, Some(p));
        }
        let fields: Vec<String> = serde_json::from_str(&p.fields)?;
        let collections: Vec<CollectionField> = serde_json::from_str(&p.collections)?;
        let grams = grams_from_fields(&fields, &collections);
        let keys = collections
            .into_iter()
            .map(|c| c.raw)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let bytes = p
            .bytes()
            .saturating_add(grams.as_ref().map_or(0, |v| v.len().saturating_mul(24)))
            .saturating_add(keys.iter().map(|k| k.len() + 64).sum::<usize>())
            .saturating_add(id.len() + sha.len() + 256);
        if self.rows.len() >= PUBLIC_BATCH_UNITS
            || self.bytes.saturating_add(bytes) > PUBLIC_BATCH_BYTES
        {
            self.flush(db)?;
        }
        if bytes > PUBLIC_BATCH_BYTES {
            return write_new(db, id, rev, sha, Some(p));
        }
        self.rows.push(PendingPublic {
            id: id.into(),
            rev,
            sha: sha.into(),
            p: p.clone(),
            grams,
            keys,
        });
        self.bytes += bytes;
        Ok(())
    }
    pub(super) fn flush(&mut self, db: &Connection) -> Result<()> {
        if self.rows.is_empty() {
            return Ok(());
        }
        let pending = std::mem::take(&mut self.rows);
        self.bytes = 0;
        let mut expected = BTreeSet::new();
        let mut args = Vec::<SqlValue>::new();
        for r in &pending {
            ensure!(
                expected.insert(r.id.clone()),
                "duplicate new public batch ID"
            );
            args.extend([
                SqlValue::Text(r.id.clone()),
                SqlValue::Integer(i64::try_from(r.rev)?),
                SqlValue::Text(r.sha.clone()),
                SqlValue::Text(r.p.fields.clone()),
                SqlValue::Text(r.p.collections.clone()),
                SqlValue::Text(r.p.digest.clone()),
            ]);
        }
        let sql=format!("INSERT INTO public_metadata_items(unit_id,revision,manifest_sha256,fields_json,collections_json,payload_sha256) VALUES {} RETURNING unit_id,rowid",vec!["(?,?,?,?,?,?)";pending.len()].join(","));
        let mut q = db.prepare_cached(&sql)?;
        let actual = q
            .query_map(params_from_iter(args), |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(q);
        let mut mapping = BTreeMap::new();
        let mut rowids = BTreeSet::new();
        for (id, rowid) in actual {
            ensure!(
                expected.remove(&id) && rowids.insert(rowid) && mapping.insert(id, rowid).is_none(),
                "new public batch RETURNING identity differs"
            );
        }
        ensure!(
            expected.is_empty() && mapping.len() == pending.len(),
            "new public batch RETURNING count differs"
        );
        let pairs = mapping
            .iter()
            .flat_map(|(id, rowid)| [SqlValue::Text(id.clone()), SqlValue::Integer(*rowid)])
            .collect::<Vec<_>>();
        let orphan_sql=format!("WITH n(id,ri) AS (VALUES {}) SELECT EXISTS(SELECT 1 FROM n CROSS JOIN public_metadata_grams g ON g.unit_rowid=n.ri) OR EXISTS(SELECT 1 FROM n CROSS JOIN public_metadata_gram_fallback f ON f.unit_rowid=n.ri) OR EXISTS(SELECT 1 FROM n CROSS JOIN public_metadata_membership m ON m.unit_id=n.id)",vec!["(?,?)";pending.len()].join(","));
        let orphan: bool = db
            .prepare_cached(&orphan_sql)?
            .query_row(params_from_iter(pairs), |r| r.get(0))?;
        ensure!(!orphan, "new public batch has orphan postings");
        let mut grams = Vec::<(u32, i64)>::new();
        let mut fallback = Vec::<i64>::new();
        let mut membership = Vec::<(String, String)>::new();
        for r in pending {
            let ri = mapping[&r.id];
            if let Some(gs) = r.grams {
                grams.extend(gs.into_iter().map(|g| (g, ri)));
            } else {
                fallback.push(ri);
            }
            membership.extend(r.keys.into_iter().map(|key| (key, r.id.clone())));
        }
        grams.sort_unstable();
        membership.sort_unstable();
        for chunk in grams.chunks(256) {
            let sql = format!(
                "INSERT INTO public_metadata_grams(gram,unit_rowid) VALUES {}",
                vec!["(?,?)"; chunk.len()].join(",")
            );
            let args = chunk
                .iter()
                .flat_map(|(g, ri)| [SqlValue::Integer(*g as i64), SqlValue::Integer(*ri)])
                .collect::<Vec<_>>();
            ensure!(
                cached_execute(db, &sql, params_from_iter(args))? == chunk.len(),
                "public batch gram count differs"
            );
        }
        for chunk in fallback.chunks(256) {
            let sql = format!(
                "INSERT INTO public_metadata_gram_fallback(unit_rowid) VALUES {}",
                vec!["(?)"; chunk.len()].join(",")
            );
            ensure!(
                cached_execute(db, &sql, params_from_iter(chunk.iter()))? == chunk.len(),
                "public batch fallback count differs"
            );
        }
        for chunk in membership.chunks(256) {
            let sql = format!(
                "INSERT INTO public_metadata_membership(raw_key,unit_id) VALUES {}",
                vec!["(?,?)"; chunk.len()].join(",")
            );
            let args = chunk.iter().flat_map(|(key, id)| [key, id]);
            ensure!(
                cached_execute(db, &sql, params_from_iter(args))? == chunk.len(),
                "public batch membership count differs"
            );
        }
        Ok(())
    }
}
/// Newly projected rows only. A plain INSERT returns its actual rowid;
/// neither preexisting ID nor orphan postings can become a new authority.
/// Replacements retain the existing exact UPSERT path.
pub(super) fn write_new(
    db: &Connection,
    id: &str,
    rev: u64,
    manifest_sha: &str,
    p: Option<&Payload>,
) -> Result<()> {
    if std::env::var("LIT_INDEX_PUBLIC_NEW").is_ok_and(|v| v == "0") {
        return write(db, id, rev, manifest_sha, p);
    }
    let Some(p) = p else {
        let exists:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM public_metadata_items WHERE unit_id=?1) OR EXISTS(SELECT 1 FROM public_metadata_membership WHERE unit_id=?1)",[id],|r|r.get(0))?;
        ensure!(!exists, "new public ID already projected");
        db.execute(
            "UPDATE public_metadata_state SET invalid=1,ready=0 WHERE singleton=1",
            [],
        )?;
        return Ok(());
    };
    let rowid:i64=db.prepare_cached("INSERT INTO public_metadata_items(unit_id,revision,manifest_sha256,fields_json,collections_json,payload_sha256) VALUES(?1,?2,?3,?4,?5,?6) RETURNING rowid")?
        .query_row(params![id,rev,manifest_sha,p.fields,p.collections,p.digest],|r|r.get(0))?;
    let orphan:bool=db.prepare_cached("SELECT EXISTS(SELECT 1 FROM public_metadata_grams WHERE unit_rowid=?1) OR EXISTS(SELECT 1 FROM public_metadata_gram_fallback WHERE unit_rowid=?1) OR EXISTS(SELECT 1 FROM public_metadata_membership WHERE unit_id=?2)")?
        .query_row(params![rowid,id],|r|r.get(0))?;
    ensure!(
        !orphan,
        "new public row has orphan postings; reconcile derived index"
    );
    insert_postings(db, rowid, p)?;
    insert_membership(db, id, p)?;
    Ok(())
}
pub(super) fn write(
    db: &Connection,
    id: &str,
    rev: u64,
    manifest_sha: &str,
    p: Option<&Payload>,
) -> Result<()> {
    if let Some(p) = p {
        insert_raw(db, id, rev, manifest_sha, p)?;
    } else {
        delete(db, id)?;
        db.execute(
            "UPDATE public_metadata_state SET invalid=1,ready=0 WHERE singleton=1",
            [],
        )?;
    }
    Ok(())
}
pub(super) fn delete(db: &Connection, id: &str) -> Result<()> {
    let rowid: Option<i64> = db
        .query_row(
            "SELECT rowid FROM public_metadata_items WHERE unit_id=?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(rowid) = rowid {
        delete_postings(db, rowid)?;
    }
    cached_execute(
        db,
        "DELETE FROM public_metadata_membership WHERE unit_id=?1",
        [id],
    )?;
    cached_execute(
        db,
        "DELETE FROM public_metadata_items WHERE unit_id=?1",
        [id],
    )?;
    Ok(())
}
pub(super) fn clear(db: &Connection) -> Result<()> {
    db.execute_batch("DELETE FROM desktop_items;DELETE FROM public_metadata_membership;DELETE FROM public_metadata_grams;DELETE FROM public_metadata_gram_fallback;DELETE FROM public_metadata_items;")?;
    Ok(())
}
/// Exact distinct raw membership keys, never case-folded facets or rowids.
fn replace_membership(db: &Connection, id: &str, p: &Payload) -> Result<()> {
    cached_execute(
        db,
        "DELETE FROM public_metadata_membership WHERE unit_id=?1",
        [id],
    )?;
    insert_membership(db, id, p)
}
fn insert_membership(db: &Connection, id: &str, p: &Payload) -> Result<()> {
    let fields: Vec<CollectionField> = serde_json::from_str(&p.collections)?;
    let keys = fields
        .iter()
        .map(|c| c.raw.as_str())
        .collect::<BTreeSet<_>>();
    let mut q =
        db.prepare_cached("INSERT INTO public_metadata_membership(raw_key,unit_id) VALUES(?1,?2)")?;
    for key in keys {
        ensure!(
            q.execute(params![key, id])? == 1,
            "public membership insertion mismatch"
        );
    }
    Ok(())
}
/// Both directions of the exact JSON ↔ raw-key posting relation. Touched
/// transactions check only their affected IDs, including removed/orphan
/// postings; full backfill and explicit verify check the entire relation.
fn membership_closure(db: &Connection, touched: bool) -> Result<()> {
    let (expected, actual) = if touched {
        ("public_metadata_touched t CROSS JOIN public_metadata_items p ON p.unit_id=t.unit_id",
         "public_metadata_touched t CROSS JOIN public_metadata_membership x ON x.unit_id=t.unit_id")
    } else {
        ("public_metadata_items p", "public_metadata_membership x")
    };
    let sql=format!("SELECT EXISTS(SELECT 1 FROM {expected} CROSS JOIN json_each(p.collections_json) c WHERE NOT EXISTS(SELECT 1 FROM public_metadata_membership x WHERE x.unit_id=p.unit_id AND x.raw_key=json_extract(c.value,'$.raw') COLLATE BINARY)) OR EXISTS(SELECT 1 FROM {actual} WHERE NOT EXISTS(SELECT 1 FROM public_metadata_items p CROSS JOIN json_each(p.collections_json) c WHERE p.unit_id=x.unit_id AND json_extract(c.value,'$.raw') COLLATE BINARY=x.raw_key))");
    let mismatch: bool = db.query_row(&sql, [], |r| r.get(0))?;
    ensure!(!mismatch, "public membership posting closure differs");
    Ok(())
}
fn closure(db: &Connection) -> Result<()> {
    let mismatch:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM items i LEFT JOIN public_metadata_items p ON p.unit_id=i.id LEFT JOIN unit_projection u ON u.id=i.id LEFT JOIN desktop_items d ON d.unit_id=i.id WHERE p.unit_id IS NULL OR u.id IS NULL OR d.unit_id IS NULL OR p.revision!=i.revision OR p.revision!=u.revision OR p.manifest_sha256!=u.manifest_sha256 OR d.revision!=u.revision OR d.manifest_sha256!=u.manifest_sha256) OR EXISTS(SELECT 1 FROM public_metadata_items p LEFT JOIN items i ON p.unit_id=i.id WHERE i.id IS NULL) OR EXISTS(SELECT 1 FROM desktop_items d LEFT JOIN items i ON d.unit_id=i.id WHERE i.id IS NULL)",[],|r|r.get(0))?;
    ensure!(!mismatch, "public metadata projection closure differs");
    membership_closure(db, false)?;
    Ok(())
}
/// Additive one-time exact backfill, without changing active old search
/// docs, source coverage, task cursors or their rowids. Failure rolls back
/// only this disposable index and leaves restricted query unavailable.
pub(super) fn ensure_ready(db: &Connection, root: &Path) -> Result<()> {
    if ready(db)? {
        return Ok(());
    }
    let g = generation(db)?;
    ensure!(
        !g.dirty,
        "cannot backfill public metadata while projection dirty"
    );
    let attempted: String = db.query_row(
        "SELECT attempted_generation FROM public_metadata_state WHERE singleton=1",
        [],
        |r| r.get(0),
    )?;
    ensure!(
        attempted != g.generation,
        "public metadata backfill unavailable for current projection generation"
    );
    let result = (|| -> Result<()> {
        let tx = db.unchecked_transaction()?;
        let mut q=tx.prepare("SELECT i.id,i.title,i.revision,u.manifest_sha256 FROM items i JOIN unit_projection u ON u.id=i.id ORDER BY i.id")?;
        let rows = q
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, u64>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(q);
        clear(&tx)?;
        for (id, title, rev, sha) in rows {
            let (m, actual) = load_current_digest(root, &id, None)?;
            ensure!(
                !m.deleted && m.title == title && m.revision == rev && actual == sha,
                "public metadata backfill encountered stale native projection"
            );
            let p = Payload::from_manifest(&m)?;
            insert_raw(&tx, &id, rev, &sha, &p)?;
            desktop::write(&tx, desktop::prepare(&m, &sha).as_ref(), &id)?;
        }
        closure(&tx)?;
        tx.execute("DELETE FROM public_metadata_touched", [])?;
        set_ready(&tx, true)?;
        tx.commit()?;
        Ok(())
    })();
    if result.is_err() {
        db.execute(
            "UPDATE public_metadata_state SET ready=0,tracking=0,invalid=0,attempted_generation=?1 WHERE singleton=1",
            [g.generation],
        )?;
    }
    result
}
fn stored(db: &Connection, id: &str) -> Result<(u64, String, Payload)> {
    let (rev,sha,fields,collections,d):(u64,String,Option<String>,Option<String>,String)=db.prepare_cached("SELECT revision,manifest_sha256,CASE WHEN length(CAST(fields_json AS BLOB))+length(CAST(collections_json AS BLOB))<=?2 THEN fields_json END,CASE WHEN length(CAST(fields_json AS BLOB))+length(CAST(collections_json AS BLOB))<=?2 THEN collections_json END,payload_sha256 FROM public_metadata_items WHERE unit_id=?1")?.query_row(params![id,MAX_PUBLIC_BYTES as u64],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?;
    let fields = fields.context("public metadata payload exceeds budget")?;
    let collections = collections.context("public metadata collection payload exceeds budget")?;
    ensure!(
        fields.len().saturating_add(collections.len()) <= MAX_PUBLIC_BYTES
            && digest(&fields, &collections) == d,
        "public metadata payload checksum mismatch"
    );
    Ok((
        rev,
        sha,
        Payload {
            fields,
            collections,
            digest: d,
        },
    ))
}
/// A saturated cardinality estimate is only a planner hint: selected gram
/// remains a necessary condition regardless of estimate or posting frequency.
const GRAM_COUNT_CAP: u64 = 513;
fn choose_necessary_gram(db: &Connection, terms: &[String]) -> Result<Option<(u32, u64)>> {
    // Select up to 12 deterministic necessary trigrams. Even one is
    // sufficient to restrict candidates without losing any literal hit.
    // Count via the gram-first PK; choose rarest and short-circuit absence.
    let mut candidates = BTreeSet::new();
    for term in terms {
        let b = term.as_bytes();
        if b.len() < 3 {
            continue;
        }
        let n = b.len() - 3;
        for at in [0, n / 3, (n * 2) / 3, n] {
            candidates.insert(gram(&b[at..at + 3]));
            if candidates.len() >= 12 {
                break;
            }
        }
        if candidates.len() >= 12 {
            break;
        }
    }
    let mut best = None;
    let mut q = db.prepare_cached(
        "SELECT count(*) FROM (SELECT 1 FROM public_metadata_grams WHERE gram=?1 LIMIT ?2)",
    )?;
    for g in candidates {
        let count: u64 = q.query_row(params![g, GRAM_COUNT_CAP], |r| r.get(0))?;
        if best.is_none_or(|(_, old)| count < old) {
            best = Some((g, count));
        }
        if count == 0 {
            break;
        }
    }
    Ok(best)
}
pub(super) fn search(
    db: &Connection,
    root: &Path,
    text: &str,
    after: Option<&ListCursor>,
    limit: usize,
    allowed: Option<&[String]>,
    approved: Option<&[String]>,
) -> Result<ItemPage> {
    Ok(search_with_witness(db,root,text,after,limit,allowed,approved,false)?.0)
}

pub(super) fn search_with_witness(
    db: &Connection,
    root: &Path,
    text: &str,
    after: Option<&ListCursor>,
    limit: usize,
    allowed: Option<&[String]>,
    approved: Option<&[String]>,
    collect_witness: bool,
) -> Result<(ItemPage,BTreeMap<String,CurrentManifestWitness>)> {
    search_with_witness_mode(db,root,text,after,limit,allowed,approved,collect_witness,
        collect_witness && scoped_reader::initial_public_parallel_enabled())
}

pub(super) fn search_with_witness_mode(
    db: &Connection, root: &Path, text: &str, after: Option<&ListCursor>,
    limit: usize, allowed: Option<&[String]>, approved: Option<&[String]>,
    collect_witness: bool, parallel: bool,
) -> Result<(ItemPage,BTreeMap<String,CurrentManifestWitness>)> {
    ensure!(
        (1..=1000).contains(&limit),
        "public metadata page limit must be 1..1000"
    );
    let terms = query_terms(text)?
        .into_iter()
        .map(|s| s.to_lowercase())
        .collect::<Vec<_>>();
    ensure!(!terms.is_empty(), "empty visible metadata query");
    if let Some(c) = after {
        validate_id(&c.id)?;
    }
    let allowed_set = allowed.map(|v| v.iter().cloned().collect::<BTreeSet<_>>());
    let approved_set = approved.map(|v| v.iter().cloned().collect::<BTreeSet<_>>());
    if let Some(ids) = approved {
        for id in ids {
            validate_id(id)?;
        }
    }
    let allowed_json = allowed.map(serde_json::to_string).transpose()?;
    let approved_json = approved.map(serde_json::to_string).transpose()?;
    ensure!(
        allowed_json
            .as_ref()
            .is_none_or(|s| s.len() <= MAX_SCOPE_JSON)
            && approved_json
                .as_ref()
                .is_none_or(|s| s.len() <= MAX_SCOPE_JSON),
        "public metadata scope exceeds query limit"
    );
    with_search_snapshot(db, |db| {
        ensure!(
            !generation(db)?.dirty && ready(db)?,
            "public metadata projection unavailable; reconcile or use safe authoritative scan"
        );
        // Transactional seal proves full closure without an O(n) query
        // each time. Gram candidates are a necessary condition only; exact
        // field predicates and current authoritative proof remain mandatory.
        let selected = choose_necessary_gram(db, &terms)?;
        // A zero necessary posting plus an exactly empty fallback table
        // cannot produce a candidate. Check both under the same sealed
        // snapshot; never infer absence from an estimate alone or ignore
        // oversized/fallback rows. This avoids constructing, parsing and
        // executing the entire dynamic candidate query on proven misses.
        if selected.is_some_and(|(_,count)|count==0) {
            let fallback:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM public_metadata_gram_fallback)",[],|r|r.get(0))?;
            if !fallback {
                return Ok((page_result(Vec::new(),limit),BTreeMap::new()));
            }
        }
        // A selective/absent gram remains the cheaper route. The bounded
        // count is a routing hint only, not a new completeness check.
        let small_approved = approved.is_some_and(|ids| {
            ids.len() <= SMALL_APPROVED_LIMIT
                && selected.is_some_and(|(_, count)| count > ids.len().max(1) as u64)
        });
        let mut sql="WITH permitted_collections(value) AS (SELECT value FROM json_each(?)), approved_units(value) AS (SELECT value FROM json_each(?))".to_string();
        let mut args = vec![
            allowed_json
                .clone()
                .map(SqlValue::Text)
                .unwrap_or(SqlValue::Null),
            approved_json
                .clone()
                .map(SqlValue::Text)
                .unwrap_or(SqlValue::Null),
        ];
        if small_approved {
            // DISTINCT preserves IN semantics when callers supply repeated
            // IDs. CROSS JOIN fixes the bounded approved-ID probe order;
            // skipping the gram filter only widens conservative candidates,
            // not matches. Exact per-field terms and current live membership
            // below still determine the returned rows.
            sql.push_str(" SELECT i.id,i.title,i.revision FROM (SELECT DISTINCT value FROM approved_units) a CROSS JOIN items i ON i.id=a.value CROSS JOIN public_metadata_items p ON p.unit_id=i.id AND p.revision=i.revision WHERE 1=1");
        } else if let Some((g, count)) = selected.filter(|(_, count)| {
            *count == GRAM_COUNT_CAP && allowed.is_none() && approved.is_none()
        }) {
            // Dense whole-library postings: avoid materializing/sorting every
            // posting before LIMIT. Traverse exact native title keyset order
            // and probe the selected gram/fallback via its primary key. Exact
            // field and authority predicates below still run. Restricted
            // queries keep the selective posting route regardless of count.
            let _ = count;
            sql.push_str(" SELECT i.id,i.title,i.revision FROM items i INDEXED BY items_title_order CROSS JOIN public_metadata_items p ON p.unit_id=i.id AND p.revision=i.revision WHERE (EXISTS(SELECT 1 FROM public_metadata_grams g WHERE g.gram=? AND g.unit_rowid=p.rowid) OR EXISTS(SELECT 1 FROM public_metadata_gram_fallback f WHERE f.unit_rowid=p.rowid))");
            args.push(SqlValue::Integer(g as i64));
        } else if let Some((g, _)) = selected {
            // SQLite may otherwise choose the title-order items scan before the
            // selective postings, evaluating every JSON predicate. CROSS JOIN
            // fixes loop order; identical ON predicates retain exact semantics.
            sql.push_str(", candidates(unit_rowid) AS (SELECT unit_rowid FROM public_metadata_grams WHERE gram=? UNION SELECT unit_rowid FROM public_metadata_gram_fallback) SELECT i.id,i.title,i.revision FROM candidates c CROSS JOIN public_metadata_items p ON p.rowid=c.unit_rowid CROSS JOIN items i ON i.id=p.unit_id AND i.revision=p.revision WHERE 1=1");
            args.push(SqlValue::Integer(g as i64));
        } else {
            sql.push_str(" SELECT i.id,i.title,i.revision FROM items i JOIN public_metadata_items p ON p.unit_id=i.id AND p.revision=i.revision WHERE 1=1");
        }
        if approved.is_some() {
            if !small_approved {
                sql.push_str(" AND i.id IN (SELECT value FROM approved_units)");
            }
            if allowed.is_some() {
                sql.push_str(" AND EXISTS(SELECT 1 FROM public_metadata_membership cm WHERE cm.unit_id=p.unit_id AND cm.raw_key IN (SELECT value FROM permitted_collections))");
            }
        }
        for term in &terms {
            sql.push_str(" AND (EXISTS(SELECT 1 FROM json_each(p.fields_json) f WHERE instr(f.value,?)>0) OR EXISTS(SELECT 1 FROM json_each(p.collections_json) c WHERE instr(json_extract(c.value,'$.folded'),?)>0 AND (?=1 OR EXISTS(SELECT 1 FROM permitted_collections s WHERE s.value=json_extract(c.value,'$.raw')))))");
            args.push(SqlValue::Text(term.clone()));
            args.push(SqlValue::Text(term.clone()));
            args.push(SqlValue::Integer(i64::from(allowed.is_none())));
        }
        if let Some(c) = after {
            sql.push_str(" AND (i.title COLLATE NOCASE,i.id)>(?,?)");
            args.push(SqlValue::Text(c.title.clone()));
            args.push(SqlValue::Text(c.id.clone()));
        }
        sql.push_str(" ORDER BY i.title COLLATE NOCASE,i.id LIMIT ?");
        args.push(SqlValue::Integer((limit + 1) as i64));
        let mut q = db.prepare(&sql)?;
        let items = q
            .query_map(params_from_iter(args), |r| {
                Ok(ItemSummary {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    revision: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(q);
        let mut witnesses = BTreeMap::new();
        // Bind all collected proofs to one observed root. The subsequent
        // root recheck and individual physical guards forbid substitution
        // during the bounded batch; there is no cross-request stat cache.
        let root_identity=if collect_witness && items.iter().any(|i|i.revision==1){Some(stat_identity(root,true)?)}else{None};
        let mut witness_bytes=0usize;
        for item in &items {
            ensure!(
                approved_set
                    .as_ref()
                    .is_none_or(|ids| ids.contains(&item.id)),
                "public candidate outside approved IDs"
            );
            validate_id(&item.id)?;
        }
        let proofs=if collect_witness && parallel {
            scoped_reader::initial_public_batch(db,root,&items,
                if approved.is_some(){allowed_set.as_ref()}else{None})?
        }else{items.iter().map(|_|None).collect()};
        for (item,proof) in items.iter().zip(proofs) {
            let unit=root.join("units").join(&item.id);
            let (m,sha,guard)=if collect_witness && item.revision==1 {
                let verified=match proof {Some(p)=>Some(p),None=>unit_pack::try_initial_metadata(&unit,&item.id)?};
                if let Some(p)=verified {
                    (p.manifest,p.digest,Some((p.guard,p.manifest_bytes)))
                } else { let (m,sha)=load_current_digest(root,&item.id,None)?;(m,sha,None) }
            } else { let (m,sha)=load_current_digest(root,&item.id,None)?;(m,sha,None) };
            let (rev, stored_sha, p) = stored(db, &item.id)?;
            ensure!(
                !m.deleted
                    && m.title == item.title
                    && m.revision == item.revision
                    && rev == m.revision
                    && stored_sha == sha
                    && p == Payload::from_manifest(&m)?
                    && p.matches(&terms, allowed_set.as_ref())?,
                "public metadata candidate failed exact authoritative recheck"
            );
            if approved.is_some()
                && allowed_set
                    .as_ref()
                    .is_some_and(|keys| !m.metadata.collections.iter().any(|c| keys.contains(c)))
            {
                bail!("public metadata candidate outside current live collection scope");
            }
            if let Some((guard,bytes))=guard {
                witness_bytes=witness_bytes.checked_add(bytes).context("witness byte overflow")?;
                ensure!(witness_bytes<=MAX_PUBLIC_BYTES,"witness page byte limit exceeded");
                let witness=CurrentManifestWitness::new(root,root_identity.as_deref().context("missing witness root")?,&m,sha,bytes,guard,allowed_set.as_ref(),approved_set.as_ref())?;
                witnesses.insert(item.id.clone(),witness);
            }
        }
        // Even the sentinel row is verified before deriving the next cursor.
        for witness in witnesses.values(){witness.check_guard()?;}
        let page=page_result(items,limit);
        witnesses.retain(|id,_|page.items.iter().any(|item|&item.id==id));
        if let Some(identity)=root_identity{ensure!(stat_identity(root,true)?==identity,"metadata witness root changed during search");}
        Ok((page,witnesses))
    })
}
/// Pure exact proof for same-revision PDF append projection. It must not
/// edit the public item/gram representation when its metadata is unchanged.
pub(super) fn can_retain_exact_unit(
    db: &Connection,
    m: &UnitManifest,
    manifest_sha: &str,
) -> Result<bool> {
    if !ready(db)? || m.deleted {
        return Ok(false);
    }
    let Ok((rev, sha, p)) = stored(db, &m.id) else {
        return Ok(false);
    };
    Ok(rev == m.revision && sha == manifest_sha && p == Payload::from_manifest(m)?)
}
pub(super) fn verify(db: &Connection, root: &Path) -> Result<()> {
    ensure!(ready(db)?, "public metadata projection unavailable");
    closure(db)?;
    let orphan:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM public_metadata_grams g LEFT JOIN public_metadata_items p ON p.rowid=g.unit_rowid WHERE p.rowid IS NULL) OR EXISTS(SELECT 1 FROM public_metadata_gram_fallback g LEFT JOIN public_metadata_items p ON p.rowid=g.unit_rowid WHERE p.rowid IS NULL)",[],|r|r.get(0))?;
    ensure!(!orphan, "orphan public gram postings");
    let mut s = db.prepare("SELECT i.id,i.title,i.revision FROM items i ORDER BY i.id")?;
    let mut rows = s.query([])?;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let title: String = row.get(1)?;
        let revision: u64 = row.get(2)?;
        let (m, sha) = load_current_digest(root, &id, None)?;
        desktop::verify_row(db, &m, &sha)?;
        let (rev, stored_sha, p) = stored(db, &id)?;
        ensure!(
            !m.deleted
                && m.title == title
                && m.revision == revision
                && rev == revision
                && stored_sha == sha
                && p == Payload::from_manifest(&m)?,
            "public metadata authoritative proof mismatch"
        );
        let rowid: i64 = db.query_row(
            "SELECT rowid FROM public_metadata_items WHERE unit_id=?1",
            [&id],
            |r| r.get(0),
        )?;
        let fallback: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM public_metadata_gram_fallback WHERE unit_rowid=?1)",
            [rowid],
            |r| r.get(0),
        )?;
        let mut gs = db.prepare_cached(
            "SELECT gram FROM public_metadata_grams WHERE unit_rowid=?1 ORDER BY gram",
        )?;
        let actual = gs
            .query_map([rowid], |r| r.get::<_, u32>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        match p.grams()? {
            Some(expected) => ensure!(
                !fallback && actual == expected,
                "public gram postings differ from exact visible fields"
            ),
            None => ensure!(
                fallback && actual.is_empty(),
                "public gram fallback proof mismatch"
            ),
        };
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    mod pdf_fixture {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/support/reuse_pdf.rs"
        ));
    }
    #[test]
    fn paired_public_and_source_pages_keep_independent_cursors_scope_and_seal() -> Result<()> {
        let td=tempfile::tempdir()?;
        let root=td.path().join("lib");
        let mut lib=Library::open(&root)?;
        let scope=vec!["approved-key".to_owned()];
        let meta=Metadata{collections:scope.clone(),..Default::default()};
        let a=lib.create_with_metadata("A pairedneedle title",meta.clone())?;
        let b=lib.create_with_metadata("B pairedneedle title",meta.clone())?;
        let c=lib.create_with_metadata("C source title",meta)?;
        lib.add_note(&c,"pairedneedle source only")?;
        let outside=lib.create("D pairedneedle outside")?;
        lib.add_note(&outside,"pairedneedle hidden source")?;
        let ids=vec![a.clone(),b.clone(),c.clone(),outside.clone()];
        let r=LibraryReader::open(&root)?;
        for (keys,approved) in [(None,None),(Some(scope.as_slice()),Some(ids.as_slice()))] {
            for query in ["pairedneedle","extremelyrareabsentneedle","pair"] {
                let (first,first_witnesses)=r.search_page_visible_metadata_scoped_with_witness(query,None,1,keys,approved)?;
                let first_source=r.search_page_non_metadata_scoped(query,None,1,approved,keys)?;
                let ((pair_first,proofs),pair_source)=r.search_paired_metadata_source_pages_with_witness(query,None,None,1,keys,approved)?;
                assert_eq!(pair_first,first);
                assert_eq!(pair_source?,first_source);
                assert_eq!(proofs.keys().collect::<Vec<_>>(),first_witnesses.keys().collect::<Vec<_>>());
                for p in proofs.values(){p.check_guard()?;}
                let (expected,expected_proofs)=r.search_page_visible_metadata_scoped_with_witness(query,first.next.as_ref(),1,keys,approved)?;
                let expected_source=r.search_page_non_metadata_scoped(query,first_source.next.as_ref(),1,approved,keys)?;
                let ((paired,proofs),source)=r.search_paired_metadata_source_pages_with_witness(query,first.next.as_ref(),first_source.next.as_ref(),1,keys,approved)?;
                assert_eq!(paired,expected);
                assert_eq!(source?,expected_source);
                assert_eq!(proofs.keys().collect::<Vec<_>>(),expected_proofs.keys().collect::<Vec<_>>());
            }
        }
        // An absent necessary gram is never an excuse to bypass projection
        // readiness or invalid cursor/scope input.
        let invalid=ListCursor{title:"invalid".into(),id:"not-a-native-id".into()};
        assert!(r.search_paired_metadata_source_pages_with_witness("veryabsent",Some(&invalid),None,1,None,None).is_err());
        let (_,source)=r.search_paired_metadata_source_pages_with_witness("veryabsent",None,Some(&invalid),1,None,None)?;
        assert!(source.is_err());
        lib.db.execute("UPDATE public_metadata_items SET fields_json='[]' WHERE unit_id=?",[&a])?;
        assert!(r.search_paired_metadata_source_pages_with_witness("veryabsent",None,None,1,None,None).is_err());
        Ok(())
    }
    #[test]
    fn visible_projection_exact_fields_scoped_collections_url_and_tamper_fail_closed() -> Result<()>
    {
        let td = tempfile::tempdir()?;
        let root = td.path().join("lib");
        let mut lib = Library::open(&root)?;
        let id = lib.create("Alpha title")?;
        let mut meta = Metadata {
            creators: vec!["İstanbul researcher".into()],
            tags: vec!["Beta".into()],
            collections: vec!["scope-visible-key".into(), "scope-private-key".into()],
            doi: Some("10.1/publicdoi".into()),
            abstract_text: Some("摘要 visibleabstract".into()),
            url: Some("https://example.test/article?%61ccess_token=secretauthvalue".into()),
            ..Default::default()
        };
        meta.extra
            .insert("opaque-credential".into(), "hiddenextratoken".into());
        meta.extra
            .insert("lit.compat.relations".into(), "hiddenrelationtoken".into());
        lib.set_metadata(&id, meta.clone())?;
        let second = lib.create("Second visible title")?;
        lib.set_metadata(
            &second,
            Metadata {
                url: Some("https://example.test/article?key=publicurlword".into()),
                tags: vec!["Beta".into()],
                ..Default::default()
            },
        )?;
        let r = LibraryReader::open(&root)?;
        let hits = |query: &str, keys: Option<&[String]>| -> Result<Vec<String>> {
            Ok(r.search_page_visible_metadata(query, None, 10, keys)?
                .items
                .into_iter()
                .map(|x| x.id)
                .collect())
        };
        let allowed = vec!["scope-visible-key".to_owned()];
        let no_keys = Vec::<String>::new();
        assert_eq!(hits("alpha beta", None)?, vec![id.clone()]);
        assert!(hits("alphabeta", None)?.is_empty());
        assert_eq!(hits("i\u{307}stanbul 摘要", None)?, vec![id.clone()]);
        assert_eq!(hits("scope-visible-key", Some(&allowed))?, vec![id.clone()]);
        assert!(hits("scope-private-key", Some(&allowed))?.is_empty());
        assert!(hits("alpha scope-private-key", Some(&allowed))?.is_empty());
        assert!(hits("scope-visible-key", Some(&no_keys))?.is_empty());
        assert_eq!(hits("scope-private-key", None)?, vec![id.clone()]);
        for hidden in ["secretauthvalue", "hiddenextratoken", "hiddenrelationtoken"] {
            assert!(
                !lib.search(hidden)?.is_empty(),
                "native raw search remains capable"
            );
            assert!(hits(hidden, None)?.is_empty(), "hidden metadata exposed");
        }
        assert_eq!(hits("publicurlword", None)?, vec![second.clone()]);
        for unsafe_url in [
            "file:///secret",
            "https://name:password@example.test/",
            "https://example.test/?data-token=x",
            "https://example.test/#%61ccess_token=secret",
            "https://example.test/?X-Amz-Signature=opaque",
        ] {
            assert!(!public_item_url(unsafe_url), "{unsafe_url}");
        }
        assert!(public_item_url("https://example.test/paper?key=public"));
        let first = r.search_page_visible_metadata("beta", None, 1, None)?;
        assert_eq!(first.items[0].id, id);
        let next = r.search_page_visible_metadata("beta", first.next.as_ref(), 1, None)?;
        assert_eq!(next.items[0].id, second);
        assert!(next.next.is_none());
        // Actual direct derived row tampering invalidates readiness even on
        // a non-hit. Writer rebuilds from authoritative exact metadata only.
        lib.db.execute(
            "UPDATE public_metadata_items SET fields_json='[\"forgedsecret\"]' WHERE unit_id=?1",
            [&id],
        )?;
        assert!(hits("nothing", None).is_err());
        drop(lib);
        let mut lib = Library::open(&root)?;
        assert!(hits("forgedsecret", None)?.is_empty());
        assert_eq!(hits("Alpha Beta", None)?, vec![id.clone()]);
        lib.verify_index()?;
        // Even tampering with the readiness/checksum receipt cannot release
        // a forged candidate: exact authoritative recomputation rejects it.
        let (_, _, p) = stored(&lib.db, &id)?;
        let fake = "[\"alpha forgedsecret\"]";
        lib.db.execute(
            "UPDATE public_metadata_items SET fields_json=?1,payload_sha256=?2 WHERE unit_id=?3",
            params![fake, digest(fake, &p.collections), id],
        )?;
        lib.db
            .execute("UPDATE public_metadata_state SET ready=1", [])?;
        assert!(
            hits("alpha", None).is_err(),
            "forged candidate matching pre-existing gram must fail authoritative proof"
        );
        assert!(lib.verify_index().is_err());
        // Explicit safe local rebuild repairs the optional derived index.
        lib.refresh_projection(true)?;
        lib.verify_index()?;
        meta.tags = vec!["new-visible-tag".into()];
        meta.url = Some("https://example.test/#token=secretfragment".into());
        lib.set_metadata(&id, meta)?;
        assert!(hits("secretfragment", None)?.is_empty());
        assert_eq!(hits("new-visible-tag", None)?, vec![id.clone()]);
        lib.delete(&id)?;
        assert!(hits("new-visible-tag", None)?.is_empty());
        lib.verify_index()?;
        Ok(())
    }

    #[test]
    fn v10_public_metadata_additive_backfill_preserves_semantic_and_pdf_progress() -> Result<()> {
        let td = tempfile::tempdir()?;
        let root = td.path().join("lib");
        let mut lib = Library::open(&root)?;
        let id = lib.create_with_metadata(
            "public migration witness",
            Metadata {
                collections: vec!["Migration membership".into()],
                ..Default::default()
            },
        )?;
        let pad = td.path().join("pad.txt");
        fs::write(&pad, vec![b' '; 4 * 1024 * 1024])?;
        let html = td.path().join("source.html");
        fs::write(
            &html,
            "<html><body><h1 id='a'>semantic first</h1><p id='b'>semantic tail</p></body></html>",
        )?;
        let pdf = td.path().join("source.pdf");
        let texts = pdf_fixture::write_text_pdf(&pdf, 2, 2)?;
        for p in [&pad, &html, &pdf] {
            lib.add_attachment(&id, p)?;
        }
        lib.refresh_projection(true)?;
        let sem = lib.pending_semantic_indexes()?.pop().unwrap();
        let sem = lib.advance_semantic_index(&sem, 4096, 1)?.next.unwrap();
        let a = lib
            .load(&id)?
            .attachments
            .into_iter()
            .find(|a| a.file_name == "source.pdf")
            .unwrap();
        let options = PdfIndexOptions {
            reader: "fixture-native".into(),
            ocr: None,
        };
        let pdf = lib
            .start_pdf_index(&id, &a.id, a.version, 2, options)?
            .unwrap();
        let pdf = lib
            .advance_pdf_index(
                &pdf,
                &[PdfPageReceipt {
                    page: 1,
                    text: texts[0].clone(),
                    kind: PdfPageReceiptKind::NativeText,
                    extractor: "fixture-native".into(),
                }],
            )?
            .next
            .unwrap();
        assert_eq!(
            lib.pending_semantic_indexes()?,
            vec![sem.clone()],
            "PDF projection must retain unrelated semantic progress"
        );
        let rows = |l: &Library| -> Result<Vec<(String, i64)>> {
            let mut q=l.db.prepare("SELECT kind,rowid FROM search_docs WHERE unit_id=?1 AND kind IN('html_section','pdf_page') ORDER BY kind,rowid")?;
            let rs = q.query_map([&id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rs.collect::<rusqlite::Result<Vec<_>>>()?)
        };
        let prior = rows(&lib)?;
        let manifest = lib.load(&id)?;
        drop(lib);
        let db = Connection::open(root.join("library.sqlite"))?;
        db.execute_batch("DROP TABLE public_metadata_items;DROP TABLE public_metadata_state;PRAGMA user_version=10;")?;
        drop(db);
        let mut lib = Library::open(&root)?;
        assert!(
            lib.last_index_refresh().fast_path,
            "additive public backfill must not reset fulltext"
        );
        assert_eq!(lib.load(&id)?, manifest);
        assert_eq!(rows(&lib)?, prior);
        assert_eq!(lib.pending_semantic_indexes()?, vec![sem.clone()]);
        assert_eq!(lib.pending_pdf_indexes()?, vec![pdf.clone()]);
        // Exact v12 schema lacked only the new membership relation. The
        // disposable public backfill must retain previous source progress.
        drop(lib);
        let db = Connection::open(root.join("library.sqlite"))?;
        db.execute_batch("DROP TABLE public_metadata_membership;PRAGMA user_version=12;")?;
        drop(db);
        let mut lib = Library::open(&root)?;
        assert_eq!(lib.load(&id)?, manifest);
        assert_eq!(rows(&lib)?, prior);
        assert_eq!(lib.pending_semantic_indexes()?, vec![sem.clone()]);
        assert_eq!(lib.pending_pdf_indexes()?, vec![pdf.clone()]);
        // Schema13 had no desktop projection. Migration only rederives
        // public/desktop metadata, preserving exact native source receipts.
        drop(lib);
        let db = Connection::open(root.join("library.sqlite"))?;
        db.execute_batch("DROP TABLE desktop_items;PRAGMA user_version=13;")?;
        drop(db);
        let mut lib = Library::open(&root)?;
        assert_eq!(lib.load(&id)?, manifest);
        assert_eq!(rows(&lib)?, prior);
        assert_eq!(lib.pending_semantic_indexes()?, vec![sem.clone()]);
        assert_eq!(lib.pending_pdf_indexes()?, vec![pdf.clone()]);
        assert_eq!(
            lib.desktop_page(DesktopSort::default(), None, None, 10)?
                .items[0]
                .id,
            id
        );
        let r = LibraryReader::open(&root)?;
        assert_eq!(
            r.collection_approval_ids(&BTreeSet::from(["Migration membership".into()]), 10)?,
            BTreeSet::from([id.clone()])
        );
        assert_eq!(
            r.search_page_visible_metadata("public migration", None, 10, None)?
                .items[0]
                .id,
            id
        );
        assert!(lib.advance_semantic_index(&sem, 4096, 10)?.next.is_none());
        assert!(lib
            .advance_pdf_index(
                &pdf,
                &[PdfPageReceipt {
                    page: 2,
                    text: texts[1].clone(),
                    kind: PdfPageReceiptKind::NativeText,
                    extractor: "fixture-native".into()
                }]
            )?
            .next
            .is_none());
        assert!(lib.index_status()?.source_coverage_complete);
        lib.verify_index()?;
        lib.verify_unit(&id)?;
        Ok(())
    }
    #[test]
    fn dense_gram_title_keyset_preserves_scope_and_exact_public_fields() -> Result<()> {
        let td = tempfile::tempdir()?;
        let root = td.path().join("library");
        let mut lib = Library::open(&root)?;
        let mut allowed = Vec::new();
        // More than the saturated count threshold, title ties and mixed
        // Unicode, repeated tokens, scoped collection movement and a hidden
        // extra-field-only near match. Exact expected order comes from the
        // authority rather than the candidate index.
        for n in 0..530 {
            let title = if n % 3 == 0 {
                "共同 Café repeated".to_owned()
            } else {
                format!("共同 Café repeated {:04}", n % 23)
            };
            let mut metadata = Metadata {
                collections: vec![if n % 4 == 0 { "live" } else { "other" }.into()],
                ..Default::default()
            };
            metadata
                .extra
                .insert("private_source".into(), "hiddenonlyneedle".into());
            let id = lib.create_with_metadata(&title, metadata)?;
            if n % 4 == 0 {
                allowed.push(id);
            }
        }
        let mut private = Metadata::default();
        private.extra.insert(
            "raw_private".into(),
            "共同 Café repeated hiddenonlyneedle".into(),
        );
        let hidden = lib.create_with_metadata("unrelated title", private)?;
        let reader = LibraryReader::open(&root)?;
        let db = read_only_db(&root)?;
        let terms = vec!["共同".into(), "café".into(), "repeated".into()];
        assert_eq!(
            choose_necessary_gram(&db, &terms)?.unwrap().1,
            GRAM_COUNT_CAP
        );
        let source = include_str!("public_metadata.rs");
        let broad_clause=source.split_once("sql.push_str(\" SELECT i.id,i.title,i.revision FROM items i INDEXED BY items_title_order").context("production broad SQL absent")?.1.split_once("\");").context("production broad SQL terminator absent")?.0;
        let explain=format!("EXPLAIN QUERY PLAN SELECT i.id,i.title,i.revision FROM items i INDEXED BY items_title_order{broad_clause} ORDER BY i.title COLLATE NOCASE,i.id LIMIT 101");
        let mut stmt = db.prepare(&explain)?;
        let plan = stmt
            .query_map([gram(b"rep")], |r| r.get::<_, String>(3))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        assert!(
            plan.iter().any(|p| p.contains("items_title_order"))
                && !plan.iter().any(|p| p.contains("TEMP B-TREE FOR ORDER BY")),
            "dense route must stream title order: {plan:?}"
        );
        let all = lib.list()?;
        let expected = all
            .iter()
            .filter(|i| i.id != hidden)
            .map(|i| i.id.clone())
            .collect::<Vec<_>>();
        for scoped in [false, true] {
            let keys = vec!["live".into()];
            let mut after = None;
            let mut got = Vec::new();
            loop {
                let page = reader.search_page_visible_metadata_scoped(
                    "共同 CAFÉ repeated",
                    after.as_ref(),
                    31,
                    scoped.then_some(keys.as_slice()),
                    scoped.then_some(allowed.as_slice()),
                )?;
                got.extend(page.items.into_iter().map(|r| r.id));
                let Some(next) = page.next else { break };
                after = Some(next);
            }
            let expect = expected
                .iter()
                .filter(|id| !scoped || allowed.contains(id))
                .cloned()
                .collect::<Vec<_>>();
            assert_eq!(got, expect);
        }
        assert!(reader
            .search_page_visible_metadata("hiddenonlyneedle", None, 100, None)?
            .items
            .is_empty());
        Ok(())
    }
    #[test]
    fn small_approved_id_route_exact_order_dedup_and_live_membership() -> Result<()> {
        let td = tempfile::tempdir()?;
        let root = td.path().join("library");
        let mut lib = Library::open(&root)?;
        let mut permitted = Vec::new();
        let mut approved = Vec::new();
        for n in 0..12 {
            let title = if n % 3 == 0 { "Café common" } else { "café common Ω" };
            let metadata = Metadata {
                collections: vec![if n % 2 == 0 { "live" } else { "private" }.into()],
                ..Default::default()
            };
            let id = lib.create_with_metadata(title, metadata)?;
            if n < 6 {
                approved.push(id.clone());
                if n % 2 == 0 {
                    permitted.push(id);
                }
            }
        }
        // A duplicate approval must not duplicate either a candidate
        // or cursor; stale IDs and moved-out membership remain excluded.
        approved.push(approved[0].clone());
        approved.push(Uuid::new_v4().to_string());
        let expected = lib.list()?.into_iter()
            .filter(|i| permitted.contains(&i.id))
            .map(|i| i.id)
            .collect::<Vec<_>>();
        let reader = LibraryReader::open(&root)?;
        let keys = vec!["live".to_string()];
        for query in ["a", "CAFÉ", "café common", "common live"] {
            let mut cursor = None;
            let mut got = Vec::new();
            loop {
                let page = reader.search_page_visible_metadata_scoped(
                    query, cursor.as_ref(), 2, Some(&keys), Some(&approved))?;
                got.extend(page.items.into_iter().map(|i| i.id));
                let Some(next) = page.next else { break };
                cursor = Some(next);
            }
            assert_eq!(got, expected, "{query}");
        }
        for query in ["private", "missingneedle"] {
            assert!(reader.search_page_visible_metadata_scoped(
                query, None, 2, Some(&keys), Some(&approved))?.items.is_empty());
        }
        assert!(reader.search_page_visible_metadata_scoped(
            "common", None, 2, Some(&keys), Some(&[]))?.items.is_empty());
        // An identical approved set with duplicates crossing the route
        // threshold must give exactly the same results.
        let many = approved.iter().cloned().cycle().take(SMALL_APPROVED_LIMIT + 1).collect::<Vec<_>>();
        let large = reader.search_page_visible_metadata_scoped(
            "common", None, 100, Some(&keys), Some(&many))?;
        assert_eq!(large.items.into_iter().map(|i| i.id).collect::<Vec<_>>(), expected);
        Ok(())
    }
    #[test]
    fn exact_public_grams_unicode_scope_seal_rollback_and_schema_mutations() -> Result<()> {
        let td = tempfile::tempdir()?;
        let root = td.path().join("library");
        let mut lib = Library::open(&root)?;
        let cases = [
            ("rare α", "İstanbul", "live"),
            ("研究中文", "CAFÉ", "live"),
            ("punctuation a.b!?", "ß case", "removed"),
            ("xy short", "visible", "live"),
            ("AΣ context", "κόσμος", "other"),
            ("one", "two", "other"),
        ];
        let mut ids = vec![];
        for (i, (title, creator, col)) in cases.iter().enumerate() {
            let id = lib.create_with_metadata(
                title,
                Metadata {
                    creators: vec![creator.to_string()],
                    collections: vec![col.to_string()],
                    tags: vec![format!("group{i}")],
                    ..Default::default()
                },
            )?;
            ids.push(id);
        }
        // Inspect the exact production candidate FROM clause, not a parallel
        // implementation that could accidentally pass after a planner regression.
        let source = include_str!("public_metadata.rs");
        let candidate_clause = source
            .split_once("sql.push_str(\", candidates(unit_rowid)")
            .context("production candidate SQL absent")?
            .1
            .split_once("\");")
            .context("production candidate SQL terminator absent")?
            .0;
        let explain = format!(
            "EXPLAIN QUERY PLAN WITH permitted_collections(value) AS (SELECT value FROM json_each(?)), approved_units(value) AS (SELECT value FROM json_each(?)), candidates(unit_rowid){candidate_clause} AND (EXISTS(SELECT 1 FROM json_each(p.fields_json) f WHERE instr(f.value,?)>0) OR EXISTS(SELECT 1 FROM json_each(p.collections_json) c WHERE instr(json_extract(c.value,'$.folded'),?)>0 AND (?=1 OR EXISTS(SELECT 1 FROM permitted_collections s WHERE s.value=json_extract(c.value,'$.raw'))))) ORDER BY i.title COLLATE NOCASE,i.id LIMIT ?"
        );
        let mut stmt = lib.db.prepare(&explain)?;
        let plan = stmt
            .query_map(
                params![
                    Option::<String>::None,
                    Option::<String>::None,
                    gram(b"rar"),
                    "rare",
                    "rare",
                    1,
                    101
                ],
                |r| r.get::<_, String>(3),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        assert!(
            plan.iter()
                .any(|p| p.starts_with("SCAN c") && !p.contains("VIRTUAL TABLE"))
                && plan
                    .iter()
                    .any(|p| p.starts_with("SEARCH p USING INTEGER PRIMARY KEY"))
                && plan.iter().any(|p| p.starts_with("SEARCH i USING INDEX"))
                && !plan.iter().any(|p| p.starts_with("SCAN i")),
            "necessary candidate join must precede items scan: {plan:?}"
        );
        drop(stmt);
        let r = LibraryReader::open(&root)?;
        let all = lib.list()?;
        let terms = [
            "rare",
            "α",
            "i\u{307}stanbul",
            "中文",
            "研",
            "café",
            "a.b!?",
            "ß",
            "xy",
            "σ",
            "ς",
            "rare istanbul",
            "one two",
            "live group0",
            "notpresent",
            "a",
        ];
        for q in terms {
            let lowered = query_terms(q)?
                .into_iter()
                .map(|s| s.to_lowercase())
                .collect::<Vec<_>>();
            for scoped in [false, true] {
                let keys = vec!["live".to_string()];
                let allowed = scoped.then(|| keys.iter().cloned().collect::<BTreeSet<_>>());
                let approved = scoped.then(|| {
                    vec![
                        ids[0].clone(),
                        ids[1].clone(),
                        ids[2].clone(),
                        ids[3].clone(),
                    ]
                });
                let expected = all
                    .iter()
                    .filter_map(|i| {
                        let m = lib.load(&i.id).unwrap();
                        if approved.as_ref().is_some_and(|ids| !ids.contains(&i.id)) {
                            return None;
                        }
                        if scoped && !m.metadata.collections.iter().any(|c| keys.contains(c)) {
                            return None;
                        }
                        Payload::from_manifest(&m)
                            .unwrap()
                            .matches(&lowered, allowed.as_ref())
                            .unwrap()
                            .then(|| i.id.clone())
                    })
                    .collect::<Vec<_>>();
                let mut got = vec![];
                let mut after = None;
                loop {
                    let page = r.search_page_visible_metadata_scoped(
                        q,
                        after.as_ref(),
                        2,
                        scoped.then_some(keys.as_slice()),
                        approved.as_deref(),
                    )?;
                    got.extend(page.items.into_iter().map(|i| i.id));
                    let Some(next) = page.next else { break };
                    after = Some(next);
                }
                assert_eq!(got, expected, "query {q:?} scoped={scoped}");
            }
        }
        lib.verify_index()?;
        {
            let tx = lib.db.unchecked_transaction()?;
            let seal = begin(&tx, false)?;
            delete(&tx, &ids[0])?;
            drop(seal);
            drop(tx);
        }
        assert_eq!(
            r.search_page_visible_metadata("rare", None, 10, None)?
                .items[0]
                .id,
            ids[0]
        );
        let rowid: i64 = lib.db.query_row(
            "SELECT rowid FROM public_metadata_items WHERE unit_id=?1",
            [&ids[0]],
            |r| r.get(0),
        )?;
        lib.db.execute(
            "DELETE FROM public_metadata_grams WHERE unit_rowid=?1 AND gram=?2",
            params![rowid, gram(b"rar")],
        )?;
        assert!(r
            .search_page_visible_metadata("rare", None, 10, None)
            .is_err());
        assert!(lib.verify_index().is_err());
        drop(lib);
        let mut lib = Library::open(&root)?;
        assert_eq!(
            r.search_page_visible_metadata("rare", None, 10, None)?
                .items[0]
                .id,
            ids[0]
        );
        lib.verify_index()?;
        lib.db
            .execute("UPDATE items SET title='stale' WHERE id=?1", [&ids[0]])?;
        assert!(r
            .search_page_visible_metadata("rare", None, 10, None)
            .is_err());
        lib.db
            .execute("UPDATE items SET title='rare α' WHERE id=?1", [&ids[0]])?;
        drop(lib);
        let mut lib = Library::open(&root)?;
        assert_eq!(
            r.search_page_visible_metadata("rare", None, 10, None)?
                .items[0]
                .id,
            ids[0]
        );
        lib.db.execute_batch("DROP TRIGGER public_gram_delete;")?;
        assert!(r
            .search_page_visible_metadata("rare", None, 10, None)
            .is_err());
        drop(lib);
        let mut lib = Library::open(&root)?;
        assert_eq!(
            r.search_page_visible_metadata("rare", None, 10, None)?
                .items[0]
                .id,
            ids[0]
        );
        let prior: i64 = lib.db.query_row(
            "SELECT rowid FROM public_metadata_items WHERE unit_id=?1",
            [&ids[0]],
            |r| r.get(0),
        )?;
        lib.add_note(&ids[0], "unchanged visible fields")?;
        let now: i64 = lib.db.query_row(
            "SELECT rowid FROM public_metadata_items WHERE unit_id=?1",
            [&ids[0]],
            |r| r.get(0),
        )?;
        assert_eq!(prior, now);
        lib.verify_index()?;
        let heads = lib.list()?;
        drop(lib);
        let db = Connection::open(root.join("library.sqlite"))?;
        db.execute_batch("PRAGMA user_version=11;")?;
        drop(db);
        let lib = Library::open(&root)?;
        assert_eq!(lib.list()?, heads);
        assert!(lib.last_index_refresh().fast_path);
        assert_eq!(
            r.search_page_visible_metadata("rare", None, 10, None)?
                .items[0]
                .id,
            ids[0]
        );
        lib.verify_index()?;
        Ok(())
    }
    #[test]
    fn exact_raw_membership_posts_touched_seal_and_consent() -> Result<()> {
        let td = tempfile::tempdir()?;
        let root = td.path().join("library");
        let mut lib = Library::open(&root)?;
        let first = lib.create_with_metadata(
            "research α",
            Metadata {
                collections: vec!["Case".into(), "Case".into(), "中文".into(), "é".into()],
                ..Default::default()
            },
        )?;
        let second = lib.create_with_metadata(
            "research β",
            Metadata {
                collections: vec!["case".into(), "e\u{301}".into()],
                ..Default::default()
            },
        )?;
        let outsider = lib.create_with_metadata(
            "research γ",
            Metadata {
                collections: vec!["Case".into()],
                ..Default::default()
            },
        )?;
        let reader = LibraryReader::open(&root)?;
        assert_eq!(
            reader.collection_approval_ids(&BTreeSet::from(["Case".into(), "中文".into()]), 10)?,
            BTreeSet::from([first.clone(), outsider.clone()])
        );
        assert_eq!(
            reader
                .collection_approval_ids(&BTreeSet::from(["case".into(), "e\u{301}".into()]), 10)?,
            BTreeSet::from([second.clone()])
        );
        assert_eq!(
            reader.collection_approval_ids(&BTreeSet::from(["é".into()]), 10)?,
            BTreeSet::from([first.clone()])
        );
        let posts = |db: &Connection, id: &str| -> Result<Vec<String>> {
            let mut q = db.prepare(
                "SELECT raw_key FROM public_metadata_membership WHERE unit_id=?1 ORDER BY raw_key",
            )?;
            let keys = q
                .query_map([id], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(keys)
        };
        let original = posts(&lib.db, &first)?;
        assert_eq!(original.len(), 3);
        lib.add_note(&first, "unchanged membership")?;
        assert_eq!(posts(&lib.db, &first)?, original);
        let keys = vec!["Case".into()];
        let approved = vec![first.clone(), second.clone()];
        let hits = || {
            reader.search_page_visible_metadata_scoped(
                "research",
                None,
                100,
                Some(&keys),
                Some(&approved),
            )
        };
        assert_eq!(
            hits()?.items.into_iter().map(|x| x.id).collect::<Vec<_>>(),
            vec![first.clone()]
        );
        // Authorized transaction must prove both missing and extra postings,
        // including orphan IDs, before resealing. Rollback leaves old seal.
        for insert in [false, true] {
            let tx = lib.db.unchecked_transaction()?;
            let seal = begin(&tx, false)?;
            if insert {
                tx.execute(
                    "INSERT INTO public_metadata_membership(raw_key,unit_id) VALUES('Case',?1)",
                    [Uuid::new_v4().to_string()],
                )?;
            } else {
                tx.execute(
                    "DELETE FROM public_metadata_membership WHERE unit_id=?1 AND raw_key='Case'",
                    [&first],
                )?;
            }
            assert!(finish(&tx, seal).is_err());
            drop(tx);
            assert!(ready(&lib.db)?);
            assert_eq!(hits()?.items.len(), 1);
        }
        lib.db.execute(
            "DELETE FROM public_metadata_membership WHERE unit_id=?1 AND raw_key='Case'",
            [&first],
        )?;
        assert!(!ready(&lib.db)?);
        assert!(hits().is_err());
        assert!(reader
            .collection_approval_ids(&BTreeSet::from(["Case".into()]), 10)
            .is_err());
        assert!(lib.verify_index().is_err());
        drop(lib);
        let mut lib = Library::open(&root)?;
        assert_eq!(posts(&lib.db, &first)?, original);
        lib.db.execute(
            "INSERT INTO public_metadata_membership(raw_key,unit_id) VALUES('Case',?1)",
            [&second],
        )?;
        assert!(hits().is_err());
        lib.refresh_projection(true)?;
        assert_eq!(hits()?.items.len(), 1);
        lib.db
            .execute_batch("DROP TRIGGER public_membership_delete;")?;
        assert!(hits().is_err());
        drop(lib);
        let mut lib = Library::open(&root)?;
        assert_eq!(hits()?.items.len(), 1);
        // Real moved/deleted/arrived cases; new IDs never inherit old grants.
        lib.set_metadata(
            &first,
            Metadata {
                collections: vec!["Moved".into()],
                ..Default::default()
            },
        )?;
        assert!(hits()?.items.is_empty());
        assert_eq!(posts(&lib.db, &first)?, vec!["Moved".to_string()]);
        lib.delete(&second)?;
        assert!(posts(&lib.db, &second)?.is_empty());
        assert_eq!(
            reader.collection_approval_ids(&BTreeSet::from(["Case".into()]), 10)?,
            BTreeSet::from([outsider.clone()])
        );
        lib.verify_index()?;
        Ok(())
    }
    #[test]
    fn new_public_insert_refuses_existing_id_or_orphan_posting() -> Result<()> {
        if std::env::var("LIT_INDEX_PUBLIC_NEW").is_ok_and(|v| v == "0") {
            return Ok(());
        }
        let td = tempfile::tempdir()?;
        let mut lib = Library::open(td.path())?;
        let id = lib.create_with_metadata(
            "first public unit",
            Metadata {
                collections: vec!["Case".into()],
                ..Default::default()
            },
        )?;
        let m = lib.load(&id)?;
        let p = Payload::from_manifest(&m)?;
        let tx = lib.db.unchecked_transaction()?;
        let _seal = begin(&tx, false)?;
        assert!(write_new(&tx, &id, m.revision, &"a".repeat(64), Some(&p)).is_err());
        drop(tx);
        let tx = lib.db.unchecked_transaction()?;
        let _seal = begin(&tx, false)?;
        let rowid: i64 = tx.query_row(
            "SELECT coalesce(max(rowid),0)+1 FROM public_metadata_items",
            [],
            |r| r.get(0),
        )?;
        tx.execute(
            "INSERT INTO public_metadata_gram_fallback(unit_rowid) VALUES(?1)",
            [rowid],
        )?;
        let other = Uuid::new_v4().to_string();
        assert!(write_new(&tx, &other, 1, &"b".repeat(64), Some(&p)).is_err());
        drop(tx);
        lib.verify_index()?;
        lib.rebuild_index()?;
        lib.verify_index()?;
        Ok(())
    }
    #[test]
    fn opt_in_public_batch_exact_bounded_rows_and_orphan_rollback() -> Result<()> {
        if !std::env::var("LIT_INDEX_PUBLIC_BATCH").is_ok_and(|v| v == "1")
            || std::env::var("LIT_INDEX_PUBLIC_NEW").is_ok_and(|v| v == "0")
        {
            return Ok(());
        }
        let td = tempfile::tempdir()?;
        let mut lib = Library::open(td.path())?;
        let records = (0..64)
            .map(|i| crate::MetadataBatchRecord {
                title: format!("Batch public 研究 {i:03}"),
                metadata: Metadata {
                    collections: vec![if i % 2 == 0 {
                        "Case".into()
                    } else {
                        "case".into()
                    }],
                    tags: vec!["i\u{307}stanbul".into()],
                    ..Default::default()
                },
            })
            .collect::<Vec<_>>();
        let op = crate::new_metadata_batch_operation_id();
        let receipt = lib.ingest_metadata_batch(&op, &records)?;
        let keys = vec!["Case".to_string()];
        let approved = receipt
            .entries
            .iter()
            .map(|e| e.unit_id.clone())
            .collect::<Vec<_>>();
        let reader = LibraryReader::open(lib.root())?;
        let hits = reader.search_page_visible_metadata_scoped(
            "研究 istanbul",
            None,
            100,
            Some(&keys),
            Some(&approved),
        )?;
        // Exact Unicode combining dot must not turn into ASCII i.
        assert!(hits.items.is_empty());
        let hits = reader.search_page_visible_metadata_scoped(
            "研究 i\u{307}stanbul",
            None,
            100,
            Some(&keys),
            Some(&approved),
        )?;
        assert_eq!(hits.items.len(), 32);
        lib.verify_index()?;
        let m = lib.load(&approved[0])?;
        let p = Payload::from_manifest(&m)?;
        let tx = lib.db.unchecked_transaction()?;
        let _seal = begin(&tx, false)?;
        let mut q = NewPublicBatch::default();
        q.push(&tx, &approved[0], 1, &"a".repeat(64), Some(&p))?;
        assert_eq!(q.rows.len(), 1);
        assert!(q.flush(&tx).is_err());
        drop(tx);
        let tx = lib.db.unchecked_transaction()?;
        let _seal = begin(&tx, false)?;
        let next: i64 = tx.query_row(
            "SELECT COALESCE(max(rowid),0)+1 FROM public_metadata_items",
            [],
            |r| r.get(0),
        )?;
        tx.execute(
            "INSERT INTO public_metadata_gram_fallback(unit_rowid) VALUES(?1)",
            [next],
        )?;
        let mut q = NewPublicBatch::default();
        q.push(
            &tx,
            &Uuid::new_v4().to_string(),
            1,
            &"b".repeat(64),
            Some(&p),
        )?;
        assert!(q.flush(&tx).is_err());
        drop(tx);
        lib.verify_index()?;
        lib.rebuild_index()?;
        lib.verify_index()?;
        assert_eq!(
            reader
                .search_page_visible_metadata_scoped(
                    "研究 i\u{307}stanbul",
                    None,
                    100,
                    Some(&keys),
                    Some(&approved)
                )?
                .items
                .len(),
            32
        );
        Ok(())
    }
}
