//! Local desktop typed metadata and exact global keyset ordering.
use super::*;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DesktopSortField {
    Title,
    Creator,
    Year,
    ItemType,
    AttachmentStatus,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DesktopSortDirection {
    Ascending,
    Descending,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct DesktopSort {
    pub field: DesktopSortField,
    pub direction: DesktopSortDirection,
}
impl Default for DesktopSort {
    fn default() -> Self {
        Self {
            field: DesktopSortField::Title,
            direction: DesktopSortDirection::Ascending,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DesktopCursor {
    pub generation: String,
    pub sort: DesktopSort,
    pub collection: Option<String>,
    pub scope_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub unclassified: bool,
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    pub tags: Vec<String>,
    pub missing: bool,
    pub key: String,
    pub id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DesktopItemRow {
    pub id: String,
    pub title: String,
    pub revision: u64,
    pub creators: Vec<String>,
    pub date: Option<String>,
    pub year: Option<i32>,
    pub publication: Option<String>,
    pub item_type: Option<String>,
    pub attachment_count: usize,
    pub note_count: usize,
    pub annotation_count: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DesktopItemPage {
    pub items: Vec<DesktopItemRow>,
    pub next: Option<DesktopCursor>,
}
#[derive(Debug)]
pub(super) struct Prepared {
    row: DesktopItemRow,
    sha: String,
    title_key: String,
    creator_key: Option<String>,
    year_key: Option<String>,
    type_key: Option<String>,
    attachment_key: String,
}
impl Prepared {
    pub(super) fn bytes(&self) -> usize {
        self.row
            .title
            .len()
            .saturating_add(
                self.row
                    .creators
                    .iter()
                    .map(|s| s.len() + 24)
                    .sum::<usize>(),
            )
            .saturating_add(self.row.date.as_ref().map_or(0, String::len))
            .saturating_add(self.row.publication.as_ref().map_or(0, String::len))
            .saturating_add(self.row.item_type.as_ref().map_or(0, String::len))
            .saturating_add(self.title_key.len())
            .saturating_add(self.creator_key.as_ref().map_or(0, String::len))
            .saturating_add(self.type_key.as_ref().map_or(0, String::len))
            .saturating_add(512)
    }
}
fn is_false(value: &bool) -> bool { !*value }

/// A virtual scope only. Imported legacy labels and dangling collection IDs
/// have no row in the collection tree, so those documents remain discoverable.
fn live_collection_keys(root: &Path) -> Result<(u64, String)> {
    let org = LibraryReader::open(root)?.organization()?;
    let live = org.collections.iter().filter(|c| !c.deleted)
        .map(|c| collection_membership_key(&c.id)).collect::<Result<Vec<_>>>()?;
    Ok((org.revision, serde_json::to_string(&live)?))
}

fn unclassified_predicate(sql: &mut String, args: &mut Vec<SqlValue>, column: &str, live_keys: Option<&str>) {
    if let Some(keys) = live_keys {
        // Probe by unit first; even thousands of collections do not cause
        // thousands of index seeks per unfiled document. SQLite materializes
        // the uncorrelated IN set once for the whole statement.
        sql.push_str(&format!(" AND NOT EXISTS(SELECT 1 FROM public_metadata_membership cm WHERE cm.unit_id={column} AND +cm.raw_key IN (SELECT value FROM json_each(?)))"));
        args.push(SqlValue::Text(keys.to_owned()));
    }
}

fn known_year(raw: &str) -> Option<i32> {
    let b = raw.trim().as_bytes();
    if !matches!(b.len(), 4 | 7 | 10) || !b[..4].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let year = std::str::from_utf8(&b[..4]).ok()?.parse::<i32>().ok()?;
    if year == 0 {
        return None;
    }
    if b.len() > 4 {
        if b[4] != b'-' || !b[5..7].iter().all(u8::is_ascii_digit) {
            return None;
        }
        let month = std::str::from_utf8(&b[5..7]).ok()?.parse::<u32>().ok()?;
        if !(1..=12).contains(&month) {
            return None;
        }
        if b.len() == 10 {
            if b[7] != b'-' || !b[8..10].iter().all(u8::is_ascii_digit) {
                return None;
            }
            let day = std::str::from_utf8(&b[8..10]).ok()?.parse::<u32>().ok()?;
            let max = match month {
                4 | 6 | 9 | 11 => 30,
                2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
                2 => 28,
                _ => 31,
            };
            if !(1..=max).contains(&day) {
                return None;
            }
        }
    }
    Some(year)
}
fn key(s: &str) -> String {
    s.trim().to_lowercase()
}
pub(super) fn prepare(m: &UnitManifest, sha: &str) -> Option<Prepared> {
    if m.deleted {
        return None;
    }
    let year = m.metadata.date.as_deref().and_then(known_year);
    Some(Prepared {
        row: DesktopItemRow {
            id: m.id.clone(),
            title: m.title.clone(),
            revision: m.revision,
            creators: m.metadata.creators.clone(),
            date: m.metadata.date.clone(),
            year,
            publication: m.metadata.publication.clone(),
            item_type: m.metadata.item_type.clone(),
            attachment_count: m.attachments.len(),
            note_count: m.notes.len(),
            annotation_count: m.annotations.len(),
        },
        sha: sha.into(),
        title_key: key(&m.title),
        creator_key: m
            .metadata
            .creators
            .iter()
            .find(|s| !s.trim().is_empty())
            .map(|s| key(s)),
        year_key: year.map(|y| format!("{y:04}")),
        type_key: m
            .metadata
            .item_type
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(key),
        attachment_key: if m.attachments.is_empty() { "0" } else { "1" }.into(),
    })
}
pub(super) fn install(db: &Connection) -> Result<()> {
    db.execute_batch("
        DROP TABLE IF EXISTS desktop_items;
        CREATE TABLE desktop_items(unit_id TEXT PRIMARY KEY,revision INTEGER NOT NULL,manifest_sha256 TEXT NOT NULL,
          title_key TEXT COLLATE BINARY NOT NULL,creator_missing INTEGER NOT NULL,creator_key TEXT COLLATE BINARY NOT NULL,
          year_missing INTEGER NOT NULL,year_key TEXT COLLATE BINARY NOT NULL,type_missing INTEGER NOT NULL,type_key TEXT COLLATE BINARY NOT NULL,
          attachment_key TEXT COLLATE BINARY NOT NULL,row_json TEXT NOT NULL);
        CREATE INDEX desktop_title_order ON desktop_items(title_key,unit_id);
        CREATE INDEX desktop_creator_order ON desktop_items(creator_missing,creator_key,unit_id);
        CREATE INDEX desktop_year_order ON desktop_items(year_missing,year_key,unit_id);
        CREATE INDEX desktop_type_order ON desktop_items(type_missing,type_key,unit_id);
        CREATE INDEX desktop_attachment_order ON desktop_items(attachment_key,unit_id);
    ")?;
    // Shared transactional public seal observes mutations of exact local
    // sort data as well. Desktop data never enters public search fields.
    for (event, old, new) in [
        ("INSERT", false, true),
        ("DELETE", true, false),
        ("UPDATE", true, true),
    ] {
        let touch = |side: &str| {
            format!("INSERT INTO public_metadata_touched SELECT {side}.unit_id WHERE (SELECT tracking FROM public_metadata_state WHERE singleton=1)=1 AND NOT EXISTS(SELECT 1 FROM public_metadata_touched WHERE unit_id={side}.unit_id);")
        };
        db.execute_batch(&format!("CREATE TRIGGER desktop_items_{} AFTER {event} ON desktop_items BEGIN UPDATE public_metadata_state SET ready=0,attempted_generation='' WHERE singleton=1 AND (ready!=0 OR attempted_generation!='');{}{} END;",event.to_ascii_lowercase(),if old{touch("OLD")}else{String::new()},if new{touch("NEW")}else{String::new()}))?;
    }
    Ok(())
}
pub(super) fn schema_ok(db: &Connection) -> Result<bool> {
    let n:u64=db.query_row("SELECT count(*) FROM sqlite_master WHERE (type='table' AND name='desktop_items') OR (type='index' AND name IN ('desktop_title_order','desktop_creator_order','desktop_year_order','desktop_type_order','desktop_attachment_order')) OR (type='trigger' AND name IN ('desktop_items_insert','desktop_items_update','desktop_items_delete'))",[],|r|r.get(0))?;
    Ok(n == 9)
}
pub(super) fn write(db: &Connection, p: Option<&Prepared>, id: &str) -> Result<()> {
    let Some(p) = p else {
        return delete(db, id);
    };
    ensure!(p.row.id == id, "desktop row identity differs");
    cached_execute(db,"INSERT INTO desktop_items(unit_id,revision,manifest_sha256,title_key,creator_missing,creator_key,year_missing,year_key,type_missing,type_key,attachment_key,row_json) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12) ON CONFLICT(unit_id) DO UPDATE SET revision=excluded.revision,manifest_sha256=excluded.manifest_sha256,title_key=excluded.title_key,creator_missing=excluded.creator_missing,creator_key=excluded.creator_key,year_missing=excluded.year_missing,year_key=excluded.year_key,type_missing=excluded.type_missing,type_key=excluded.type_key,attachment_key=excluded.attachment_key,row_json=excluded.row_json WHERE desktop_items.revision!=excluded.revision OR desktop_items.manifest_sha256!=excluded.manifest_sha256 OR desktop_items.row_json!=excluded.row_json OR desktop_items.title_key!=excluded.title_key OR desktop_items.creator_missing!=excluded.creator_missing OR desktop_items.creator_key!=excluded.creator_key OR desktop_items.year_missing!=excluded.year_missing OR desktop_items.year_key!=excluded.year_key OR desktop_items.type_missing!=excluded.type_missing OR desktop_items.type_key!=excluded.type_key OR desktop_items.attachment_key!=excluded.attachment_key",params![id,p.row.revision,p.sha,p.title_key,p.creator_key.is_none(),p.creator_key.as_deref().unwrap_or(""),p.year_key.is_none(),p.year_key.as_deref().unwrap_or(""),p.type_key.is_none(),p.type_key.as_deref().unwrap_or(""),p.attachment_key,serde_json::to_string(&p.row)?])?;
    Ok(())
}
pub(super) fn delete(db: &Connection, id: &str) -> Result<()> {
    cached_execute(db, "DELETE FROM desktop_items WHERE unit_id=?1", [id])?;
    Ok(())
}
pub(super) fn verify_row(db: &Connection, m: &UnitManifest, sha: &str) -> Result<()> {
    let p = prepare(m, sha).context("expected active desktop row")?;
    let actual: (String,u64,String,String,bool,String,bool,String,bool,String,String)=db.query_row("SELECT row_json,revision,manifest_sha256,title_key,creator_missing,creator_key,year_missing,year_key,type_missing,type_key,attachment_key FROM desktop_items WHERE unit_id=?1",[&m.id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?,r.get(8)?,r.get(9)?,r.get(10)?)))?;
    ensure!(
        serde_json::from_str::<DesktopItemRow>(&actual.0)? == p.row
            && actual.1 == m.revision
            && actual.2 == sha
            && actual.3 == p.title_key
            && actual.4 == p.creator_key.is_none()
            && actual.5 == p.creator_key.unwrap_or_default()
            && actual.6 == p.year_key.is_none()
            && actual.7 == p.year_key.unwrap_or_default()
            && actual.8 == p.type_key.is_none()
            && actual.9 == p.type_key.unwrap_or_default()
            && actual.10 == p.attachment_key,
        "desktop sort row differs from native manifest"
    );
    Ok(())
}
// Small collections are cheaper to enumerate in their exact membership
// primary-key order and then sort the bounded rows. Large collections keep
// the existing global order-index traversal. The capped probe and the page
// queries run in the same SQLite read snapshot as the verified projection.
#[cfg(test)]
thread_local! {
    static TEST_MEDIUM_COLLECTION: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}
fn medium_collection_override() -> Option<bool> {
    #[cfg(test)]
    if let Some(mode) = TEST_MEDIUM_COLLECTION.with(|v| v.get()) {
        return Some(mode);
    }
    match std::env::var_os("LIT_DESKTOP_MEDIUM_COLLECTION").as_deref() {
        Some(v) if v == std::ffi::OsStr::new("1") => Some(true),
        Some(v) if v == std::ffi::OsStr::new("0") => Some(false),
        _ => None,
    }
}
/// Return (selective membership route, deferred JSON lookup). Keep legacy
/// selection for already-small scopes and for small libraries; expand only
/// for the measured low-density workload. Both probes stop at 65/257
/// membership rows and never COUNT or scan an entire collection.
fn collection_route(
    db: &Connection,
    membership_key: Option<&str>,
    limit: usize,
    unit_count: usize,
) -> Result<(bool,bool)> {
    if membership_key.is_none() {
        return Ok((false,false));
    }
    if let Some(medium) = medium_collection_override() {
        let sparse = sparse_collection_page_mode(db,membership_key,limit,medium)?;
        return Ok((sparse,sparse&&medium));
    }
    adaptive_collection_route(db,membership_key,limit,unit_count)
}
fn adaptive_collection_route(
    db: &Connection,
    membership_key: Option<&str>,
    limit: usize,
    unit_count: usize,
) -> Result<(bool,bool)> {
    if sparse_collection_page_mode(db,membership_key,limit,false)? {
        return Ok((true,false));
    }
    // Generation's count is already read in the same sealed snapshot.
    // A threshold of 4096 against a maximum 256-member probe limits
    // automatic expansion to at most 1/16 of total native units, with
    // 64..256 rows/page. This is a performance hint only; query predicates
    // and cursor validation remain the same on either route.
    if membership_key.is_some() && unit_count >= 4096 && (64..=256).contains(&limit)
        && sparse_collection_page_mode(db,membership_key,limit,true)? {
        return Ok((true,true));
    }
    Ok((false,false))
}
fn sparse_collection_page_mode(
    db: &Connection, membership_key: Option<&str>, limit: usize, medium: bool,
) -> Result<bool> {
    let Some(key)=membership_key else { return Ok(false); };
    // Optional bounded medium collection selection; no full COUNT scan.
    let cap = if medium { limit.saturating_mul(4).clamp(8,256) } else { limit.clamp(8,64) };
    Ok(db.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM public_metadata_membership WHERE raw_key=?1 LIMIT 1 OFFSET ?2)",
        params![key, cap as u64],
        |r| r.get(0),
    )?)
}

/// Canonical exact AND tags, never a semicolon-delimited display string.
fn normalized_tags(tags:&[String])->Result<Vec<String>> {
    ensure!(tags.len()<=64,"too many tag filters");
    let tags=tags.iter().map(|s|fold(s)).collect::<BTreeSet<_>>();
    ensure!(tags.iter().all(|s|!s.is_empty()&&s.len()<=1024),"invalid tag filter");
    Ok(tags.into_iter().collect())
}
fn tag_predicates(sql:&mut String,args:&mut Vec<SqlValue>,column:&str,tags:&[String]) {
    for tag in tags {
        sql.push_str(&format!(" AND EXISTS(SELECT 1 FROM facets t WHERE t.kind='tag' AND t.folded=? AND t.unit_id={column})"));
        args.push(SqlValue::Text(tag.clone()));
    }
}
fn page_group_query(
    missing: &str,
    key: &str,
    idx: &str,
    order: &str,
    cmp: &str,
    group: usize,
    after: Option<&DesktopCursor>,
    membership_key: Option<&str>,
    tags:&[String],
    live_keys: Option<&str>,
    sparse: bool,
    deferred: bool,
    remaining: usize,
) -> (String, Vec<SqlValue>) {
    let projection = format!("SELECT d.row_json,d.{key},d.unit_id,d.revision");
    let mut args = Vec::new();
    let mut sql = if let Some(c) = membership_key.filter(|_| sparse) {
        // PK(raw_key,unit_id) proves uniqueness. CROSS JOIN fixes the
        // selective membership->desktop PK lookup loop order.
        args.push(SqlValue::Text(c.into()));
        // Limit the exact membership-sorted keyset BEFORE fetching typed JSON.
        // Both loops live inside one sealed SQLite read snapshot. The outer
        // ORDER BY repeats the same key/id comparison, never input scan order.
        if deferred {
            format!("WITH selected AS MATERIALIZED (SELECT d.unit_id FROM public_metadata_membership cm CROSS JOIN desktop_items d ON d.unit_id=cm.unit_id WHERE cm.raw_key=? AND {missing}=?")
        } else {
            format!("{projection} FROM public_metadata_membership cm CROSS JOIN desktop_items d ON d.unit_id=cm.unit_id WHERE cm.raw_key=? AND {missing}=?")
        }
    } else {
        format!("{projection} FROM desktop_items d INDEXED BY {idx} WHERE {missing}=?")
    };
    args.push(SqlValue::Integer(group as i64));
    if let Some(c) = after.filter(|c| c.missing == (group == 1)) {
        sql.push_str(&format!(" AND (d.{key},d.unit_id){cmp}(?,?)"));
        args.extend([SqlValue::Text(c.key.clone()), SqlValue::Text(c.id.clone())]);
    }
    if let Some(c) = membership_key.filter(|_| !sparse) {
        sql.push_str(" AND EXISTS(SELECT 1 FROM public_metadata_membership cm WHERE cm.unit_id=d.unit_id AND cm.raw_key=?)");
        args.push(SqlValue::Text(c.into()));
    }
    unclassified_predicate(&mut sql, &mut args, "d.unit_id", live_keys);
    tag_predicates(&mut sql,&mut args,"d.unit_id",tags);
    sql.push_str(&format!(" ORDER BY d.{key} {order},d.unit_id {order} LIMIT ?"));
    if sparse && deferred && membership_key.is_some() {
        sql.push_str(&format!(") {projection} FROM selected s CROSS JOIN desktop_items d ON d.unit_id=s.unit_id ORDER BY d.{key} {order},d.unit_id {order}"));
    }
    args.push(SqlValue::Integer(remaining as i64));
    (sql, args)
}

fn page(
    db: &Connection,
    root: &Path,
    sort: DesktopSort,
    collection: Option<&str>,
    tags:&[String],
    unclassified: bool,
    after: Option<&DesktopCursor>,
    limit: usize,
) -> Result<DesktopItemPage> {
    ensure!((1..=1000).contains(&limit), "desktop page limit 1..1000");
    ensure!(
        collection
            .is_none_or(|s| !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control)),
        "invalid desktop collection scope"
    );
    let tags=normalized_tags(tags)?;
    with_search_snapshot(db, |db| {
        let g = generation(db)?;
        ensure!(
            !g.dirty && public_metadata::ready(db)?,
            "desktop projection unavailable"
        );
        let mark = read_marker(root)?;
        ensure!(
            mark.format == 1
                && mark.generation == g.generation
                && mark.units_identity == stat_identity(&root.join("units"), true)?,
            "desktop projection marker differs"
        );
        ensure!(!unclassified || collection.is_none(), "ambiguous desktop scope");
        let live = if unclassified { Some(live_collection_keys(root)?) } else { None };
        let live_keys = live.as_ref().map(|(_, keys)| keys.as_str());
        let (scope_revision, membership_key) = if let Some(id) = collection {
            validate_id(id)?;
            let org = LibraryReader::open(root)?.organization()?;
            ensure!(
                org.collections.iter().any(|c| c.id == id && !c.deleted),
                "desktop collection unavailable"
            );
            (Some(org.revision), Some(collection_membership_key(id)?))
        } else {
            (live.as_ref().map(|(rev, _)| *rev), None)
        };
        if let Some(c) = after {
            validate_id(&c.id)?;
            ensure!(
                c.generation == g.generation
                    && c.sort == sort && c.unclassified == unclassified
                    && c.collection.as_deref() == collection
                    && c.scope_revision == scope_revision && c.tags==tags,
                "desktop cursor stale; reload table"
            );
            ensure!(
                c.key.len() <= MAX_JSON_BYTES as usize,
                "desktop cursor key oversized"
            );
        }
        let (missing, key, idx) = match sort.field {
            DesktopSortField::Title => ("0", "title_key", "desktop_title_order"),
            DesktopSortField::Creator => {
                ("creator_missing", "creator_key", "desktop_creator_order")
            }
            DesktopSortField::Year => ("year_missing", "year_key", "desktop_year_order"),
            DesktopSortField::ItemType => ("type_missing", "type_key", "desktop_type_order"),
            DesktopSortField::AttachmentStatus => {
                ("0", "attachment_key", "desktop_attachment_order")
            }
        };
        let (order, cmp) = match sort.direction {
            DesktopSortDirection::Ascending => ("ASC", ">"),
            DesktopSortDirection::Descending => ("DESC", "<"),
        };
        if let Some(c) = after {
            let mut sql=format!("SELECT {missing},{key} FROM desktop_items WHERE unit_id=?1 AND (?2 IS NULL OR EXISTS(SELECT 1 FROM public_metadata_membership cm WHERE cm.unit_id=desktop_items.unit_id AND cm.raw_key=?2))");
            let mut args=vec![SqlValue::Text(c.id.clone()),membership_key.as_ref().map_or(SqlValue::Null,|s|SqlValue::Text(s.clone()))];
            unclassified_predicate(&mut sql, &mut args, "desktop_items.unit_id", live_keys);
            tag_predicates(&mut sql,&mut args,"desktop_items.unit_id",&tags);
            let actual: Option<(bool, String)> = db
                .query_row(&sql, params_from_iter(args), |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()?;
            ensure!(
                actual == Some((c.missing, c.key.clone())),
                "desktop cursor position differs"
            );
        }
        let (sparse,deferred) = collection_route(db, membership_key.as_deref(), limit, g.unit_count)?;
        let mut rows = Vec::<(DesktopItemRow, bool, String)>::new();
        let mut decoded_bytes = 0usize;
        let start = after.is_some_and(|c| c.missing) as usize;
        for group in start..=1 {
            if missing == "0" && group == 1 {
                break;
            }
            let (sql, args) = page_group_query(
                missing, key, idx, order, cmp, group, after,
                membership_key.as_deref(), &tags, live_keys, sparse, deferred, limit + 1 - rows.len(),
            );
            let mut q = db.prepare_cached(&sql)?;
            let mut result = q.query(params_from_iter(args))?;
            while let Some(r) = result.next()? {
                let raw = r.get_ref(0)?.as_str()?;
                decoded_bytes = decoded_bytes
                    .checked_add(raw.len())
                    .context("desktop page byte count overflow")?;
                ensure!(
                    decoded_bytes <= 64 * 1024 * 1024,
                    "desktop page byte budget exceeded; request smaller page"
                );
                let row: DesktopItemRow = serde_json::from_str(raw)?;
                ensure!(
                    row.id == r.get::<_, String>(2)? && row.revision == r.get::<_, u64>(3)?,
                    "desktop row identity differs"
                );
                rows.push((row, group == 1, r.get(1)?));
            }
            if rows.len() > limit {
                break;
            }
        }
        let has_more = rows.len() > limit;
        rows.truncate(limit);
        let next = if has_more {
            rows.last().map(|(r, m, k)| DesktopCursor {
                generation: g.generation.clone(),
                sort,
                collection: collection.map(str::to_string),
                scope_revision,
                unclassified,
                tags:tags.clone(),
                missing: *m,
                key: k.clone(),
                id: r.id.clone(),
            })
        } else {
            None
        };
        if let Some(rev) = scope_revision {
            ensure!(
                LibraryReader::open(root)?.organization()?.revision == rev,
                "desktop collection scope changed during page"
            );
        }
        Ok(DesktopItemPage {
            items: rows.into_iter().map(|(r, _, _)| r).collect(),
            next,
        })
    })
}
impl LibraryReader {
    /// Local desktop-only typed global order. No raw-field MCP integration.
    pub fn desktop_page(
        &self,
        sort: DesktopSort,
        collection: Option<&str>,
        after: Option<&DesktopCursor>,
        limit: usize,
    ) -> Result<DesktopItemPage> {
        let db = read_only_db(&self.root)?;
        page(&db, &self.root, sort, collection, &[], false, after, limit)
    }
    pub fn desktop_page_tagged(&self,sort:DesktopSort,collection:Option<&str>,tags:&[String],after:Option<&DesktopCursor>,limit:usize)->Result<DesktopItemPage>{
        let db=read_only_db(&self.root)?;
        page(&db,&self.root,sort,collection,tags,false,after,limit)
    }
}
impl Library {
    pub fn desktop_page(
        &self,
        sort: DesktopSort,
        collection: Option<&str>,
        after: Option<&DesktopCursor>,
        limit: usize,
    ) -> Result<DesktopItemPage> {
        page(&self.db, &self.root, sort, collection, &[], false, after, limit)
    }
    pub fn desktop_page_tagged(&self,sort:DesktopSort,collection:Option<&str>,tags:&[String],after:Option<&DesktopCursor>,limit:usize)->Result<DesktopItemPage>{
        page(&self.db,&self.root,sort,collection,tags,false,after,limit)
    }
}

/// Documents with no active, reachable collection. Never creates or modifies
/// memberships; a page, its count, and its cursor use the same definition.
/// Count sparse classified libraries by subtracting distinct live member IDs.
/// The probe reads at most 1025 matching membership rows; dense libraries
/// retain the existing unit-index anti-join, avoiding a large DISTINCT sort.
fn unclassified_count_query(db: &Connection, keys: &str) -> Result<u64> {
    let sparse: bool = db.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM json_each(?1) live CROSS JOIN public_metadata_membership cm ON cm.raw_key=live.value LIMIT 1 OFFSET 1024)",
        [keys], |r| r.get(0),
    )?;
    if sparse {
        let total: u64 = db.query_row("SELECT count(*) FROM desktop_items", [], |r| r.get(0))?;
        let filed: u64 = db.query_row(
            "SELECT count(DISTINCT cm.unit_id) FROM json_each(?1) live CROSS JOIN public_metadata_membership cm ON cm.raw_key=live.value CROSS JOIN desktop_items d ON d.unit_id=cm.unit_id",
            [keys], |r| r.get(0),
        )?;
        return total.checked_sub(filed).context("unclassified count exceeds desktop scope");
    }
    let mut sql = "SELECT count(*) FROM desktop_items d WHERE 1=1".to_owned();
    let mut args = Vec::new();
    unclassified_predicate(&mut sql, &mut args, "d.unit_id", Some(keys));
    Ok(db.query_row(&sql, params_from_iter(args), |r| r.get(0))?)
}

fn unclassified_count(db: &Connection, root: &Path) -> Result<u64> {
    with_search_snapshot(db, |db| {
        tag_scope_snapshot(db, root, None)?;
        let (revision, keys) = live_collection_keys(root)?;
        let count = unclassified_count_query(db, &keys)?;
        ensure!(LibraryReader::open(root)?.organization()?.revision == revision, "unclassified scope changed");
        Ok(count)
    })
}
impl LibraryReader {
    /// A native collection-tree header uses one indexed read transaction for
    /// the complete live unit count and unclassified count. The private
    /// generation is a fence, not a UI identifier. No unit manifest scan or
    /// fallback list materialization is performed.
    pub fn desktop_collection_tree_snapshot(&self) -> Result<(String, LibraryOrganization, u64, u64)> {
        let db=read_only_db(&self.root)?;
        with_search_snapshot(&db, |db| {
            let (generation,_,_)=tag_scope_snapshot(db,&self.root,None)?;
            let org=self.organization()?;
            let live=org.collections.iter().filter(|c|!c.deleted)
                .map(|c|collection_membership_key(&c.id)).collect::<Result<Vec<_>>>()?;
            let keys=serde_json::to_string(&live)?;
            let total:u64=db.query_row("SELECT count(*) FROM desktop_items",[],|r|r.get(0))?;
            let unclassified=unclassified_count_query(db,&keys)?;
            ensure!(unclassified<=total&&self.organization()?.revision==org.revision,"collection tree changed during count");
            Ok((generation,org,total,unclassified))
        })
    }
    /// Validate a held tree before issuing another page or member selection.
    /// No count recomputation or reading of all document records.
    pub fn desktop_collection_tree_stamp(&self) -> Result<(String,u64)> {
        let db=read_only_db(&self.root)?;
        with_search_snapshot(&db,|db|{
            let (generation,_,_)=tag_scope_snapshot(db,&self.root,None)?;
            Ok((generation,self.organization()?.revision))
        })
    }
}
impl LibraryReader {
    pub fn desktop_unclassified_page(&self, sort: DesktopSort, after: Option<&DesktopCursor>, limit: usize) -> Result<DesktopItemPage> {
        page(&read_only_db(&self.root)?, &self.root, sort, None, &[], true, after, limit)
    }
    pub fn desktop_unclassified_count(&self) -> Result<u64> {
        unclassified_count(&read_only_db(&self.root)?, &self.root)
    }
}
impl Library {
    pub fn desktop_unclassified_page(&self, sort: DesktopSort, after: Option<&DesktopCursor>, limit: usize) -> Result<DesktopItemPage> {
        page(&self.db, &self.root, sort, None, &[], true, after, limit)
    }
    pub fn desktop_unclassified_count(&self) -> Result<u64> {
        unclassified_count(&self.db, &self.root)
    }
}

/// Tag counts are from exact distinct live literature units in the bound
/// scope. A selected search viewport may pass its explicit hit IDs; an empty
/// list really means no hits, never an unrestricted library.
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
pub struct TagFacetCursor {pub generation:String,pub scope_sha256:String,pub after:String}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
pub struct TagFacetPage {pub values:Vec<FacetValue>,pub next:Option<TagFacetCursor>,pub matching_units:u64}
fn tag_scope_snapshot(db:&Connection,root:&Path,collection:Option<&str>)->Result<(String,Option<u64>,Option<String>)>{
    let g=generation(db)?;
    ensure!(!g.dirty&&public_metadata::ready(db)?,"tag projection unavailable");
    let mark=read_marker(root)?;
    ensure!(mark.format==1 && mark.generation==g.generation && mark.units_identity==stat_identity(&root.join("units"),true)?,"tag projection marker differs");
    let (revision,key)=if let Some(id)=collection{
        validate_id(id)?;
        let org=LibraryReader::open(root)?.organization()?;
        ensure!(org.collections.iter().any(|c| c.id==id&&!c.deleted),"tag collection unavailable");
        (Some(org.revision),Some(collection_membership_key(id)?))
    }else{(None,None)};
    Ok((g.generation,revision,key))
}
fn tag_scope_units(key:Option<&str>,tags:&[String],ids:Option<&[String]>)->(String,Vec<SqlValue>){
    let(mut sql,mut args)=if let Some(first)=tags.first(){
        ("SELECT d.unit_id FROM (SELECT DISTINCT unit_id FROM facets WHERE kind='tag' AND folded=?) t CROSS JOIN desktop_items d ON d.unit_id=t.unit_id WHERE 1=1".to_owned(),vec![SqlValue::Text(first.clone())])
    }else{
        ("SELECT d.unit_id FROM desktop_items d WHERE 1=1".to_owned(),Vec::new())
    };
    if let Some(key)=key{
        sql.push_str(" AND EXISTS(SELECT 1 FROM public_metadata_membership cm WHERE cm.unit_id=d.unit_id AND cm.raw_key=?)");
        args.push(SqlValue::Text(key.into()));
    }
    tag_predicates(&mut sql,&mut args,"d.unit_id",tags.get(1..).unwrap_or(&[]));
    if let Some(ids)=ids{
        sql.push_str(" AND d.unit_id IN (SELECT value FROM json_each(?))");
        args.push(SqlValue::Text(serde_json::to_string(ids).expect("string array")));
    }
    (sql,args)
}
fn tag_scope_count(db:&Connection,root:&Path,collection:Option<&str>,tags:&[String])->Result<u64>{
    let tags=normalized_tags(tags)?;
    with_search_snapshot(db,|db|{
        let (_,revision,key)=tag_scope_snapshot(db,root,collection)?;
        let (scope,args)=tag_scope_units(key.as_deref(),&tags,None);
        let count=db.query_row(&format!("SELECT count(*) FROM ({scope})"),params_from_iter(args),|r|r.get(0))?;
        if let Some(rev)=revision{ensure!(LibraryReader::open(root)?.organization()?.revision==rev,"tag collection scope changed");}
        Ok(count)
    })
}
fn tag_facets_page(db:&Connection,root:&Path,collection:Option<&str>,tags:&[String],unit_ids:Option<&[String]>,lookup:&str,after:Option<&TagFacetCursor>,limit:usize)->Result<TagFacetPage>{
    ensure!((1..=200).contains(&limit),"tag page limit 1..200");
    let tags=normalized_tags(tags)?;
    let lookup=fold(lookup);
    ensure!(lookup.len()<=1024,"tag lookup too long");
    let ids=unit_ids.map(|ids|->Result<Vec<String>>{
        ensure!(ids.len()<=500,"tag search viewport too large");
        for id in ids{validate_id(id)?;}
        Ok(ids.iter().cloned().collect::<BTreeSet<_>>().into_iter().collect())
    }).transpose()?;
    with_search_snapshot(db,|db|{
        let (generation,revision,key)=tag_scope_snapshot(db,root,collection)?;
        let scope_sha256=format!("{:x}",Sha256::digest(serde_json::to_vec(&(collection,revision,&tags,&ids,&lookup))?));
        if let Some(c)=after{ensure!(c.generation==generation&&c.scope_sha256==scope_sha256&&c.after.len()<=1024,"tag facet cursor stale; reload");}
        let (scope,mut args)=tag_scope_units(key.as_deref(),&tags,ids.as_deref());
        let matching_units=db.query_row(&format!("SELECT count(*) FROM ({scope})"),params_from_iter(args.clone()),|r|r.get(0))?;
        let mut sql=format!("SELECT min(f.value),count(DISTINCT f.unit_id),f.folded FROM ({scope}) scoped JOIN facets f ON f.unit_id=scoped.unit_id WHERE f.kind='tag'");
        if !lookup.is_empty(){sql.push_str(" AND instr(f.folded,?)>0");args.push(SqlValue::Text(lookup.clone()));}
        if let Some(c)=after{sql.push_str(" AND f.folded>?");args.push(SqlValue::Text(c.after.clone()));}
        sql.push_str(" GROUP BY f.folded ORDER BY f.folded LIMIT ?");
        args.push(SqlValue::Integer((limit+1)as i64));
        let mut stmt=db.prepare_cached(&sql)?;
        let mut rows=stmt.query(params_from_iter(args))?;
        let mut values=Vec::new();
        let mut last=None;
        let mut bytes=0usize;
        while let Some(r)=rows.next()?{
            if values.len()==limit{
                let next=last.map(|after|TagFacetCursor{generation:generation.clone(),scope_sha256:scope_sha256.clone(),after});
                if let Some(rev)=revision{ensure!(LibraryReader::open(root)?.organization()?.revision==rev,"tag collection scope changed");}
                return Ok(TagFacetPage{values,next,matching_units});
            }
            let value:String=r.get(0)?;
            let folded:String=r.get(2)?;
            bytes=bytes.saturating_add(value.len()+folded.len());
            ensure!(bytes<=1024*1024,"tag page byte budget exceeded");
            last=Some(folded);
            values.push(FacetValue{value,count:r.get(1)?});
        }
        if let Some(rev)=revision{ensure!(LibraryReader::open(root)?.organization()?.revision==rev,"tag collection scope changed");}
        Ok(TagFacetPage{values,next:None,matching_units})
    })
}
impl LibraryReader {
    pub fn tag_facets_page(&self,collection:Option<&str>,tags:&[String],unit_ids:Option<&[String]>,lookup:&str,after:Option<&TagFacetCursor>,limit:usize)->Result<TagFacetPage>{
        let db=read_only_db(&self.root)?;
        tag_facets_page(&db,&self.root,collection,tags,unit_ids,lookup,after,limit)
    }
}
impl Library {
    pub fn desktop_tagged_count(&self,collection:Option<&str>,tags:&[String])->Result<u64>{
        tag_scope_count(&self.db,&self.root,collection,tags)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    // Deterministic SQLite work diagnostic, not an end-to-end timing. The
    // native authority/recovery oracle below exercises the actual page API.

    #[test]
    fn sparse_collection_page_uses_bounded_membership_primary_key_route() -> Result<()> {
        use rusqlite::StatementStatus;
        let db = open_db(Path::new(":memory:"))?;
        let tx = db.unchecked_transaction()?;
        for n in 0..8192 {
            let id = format!("00000000-0000-4000-8000-{n:012x}");
            let title_key = format!("title {n:06}");
            let creator_key = (n % 17).to_string();
            let year_key = (1900 + n % 100).to_string();
            let type_key = (n % 5).to_string();
            tx.execute(
                "INSERT INTO desktop_items(unit_id,revision,manifest_sha256,title_key,creator_missing,creator_key,year_missing,year_key,type_missing,type_key,attachment_key,row_json)
                 VALUES(?1,1,'sha',?2,?3,?4,?5,?6,?7,?8,?9,'{}')",
                params![id,title_key,n%8==0,creator_key,n%5==0,year_key,n%3==0,type_key,(n%2).to_string()],
            )?;
            tx.execute("INSERT INTO public_metadata_membership VALUES('dense',?1)", [&id])?;
            if n % 160 == 2 {
                tx.execute("INSERT INTO public_metadata_membership VALUES('sparse',?1)", [&id])?;
            }
            if n % 40 == 3 {
                tx.execute("INSERT INTO public_metadata_membership VALUES('medium',?1)", [&id])?;
            }
        }
        tx.commit()?;
        assert!(sparse_collection_page_mode(&db, Some("sparse"), 101,false)?);
        assert!(sparse_collection_page_mode(&db, Some("empty"), 101,false)?);
        assert!(!sparse_collection_page_mode(&db, Some("dense"), 101,false)?);
        assert!(!sparse_collection_page_mode(&db, None, 101,false)?);
        assert!(!sparse_collection_page_mode(&db,Some("medium"),100,false)?);
        assert!(sparse_collection_page_mode(&db,Some("medium"),100,true)?);
        assert!(!sparse_collection_page_mode(&db,Some("dense"),100,true)?);
        assert_eq!(adaptive_collection_route(&db,Some("medium"),64,8192)?,(true,true));
        assert_eq!(adaptive_collection_route(&db,Some("medium"),64,4095)?,(false,false));
        assert_eq!(adaptive_collection_route(&db,Some("medium"),32,8192)?,(false,false));
        assert_eq!(adaptive_collection_route(&db,Some("dense"),64,8192)?,(false,false));
        assert_eq!(adaptive_collection_route(&db,Some("sparse"),64,8192)?,(true,false));
        assert_eq!(adaptive_collection_route(&db,Some("empty"),64,8192)?,(true,false));
        assert_eq!(adaptive_collection_route(&db,None,64,8192)?,(false,false));
        for (field,key,idx) in [("0","title_key","desktop_title_order"),("creator_missing","creator_key","desktop_creator_order"),("year_missing","year_key","desktop_year_order"),("type_missing","type_key","desktop_type_order"),("0","attachment_key","desktop_attachment_order")]{
            for (order,cmp) in [("ASC",">"),("DESC","<")]{
                for group in 0..=1{
                    if field=="0"&&group==1{continue}
                    let read=|sparse|->Result<_>{
                        let (sql,args)=page_group_query(field,key,idx,order,cmp,group,None,Some("medium"),&[],None,sparse,true,101);
                        let mut stmt=db.prepare(&sql)?;
                        let rows=stmt.query_map(params_from_iter(args),|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,u64>(3)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
                        Ok((rows,stmt.get_status(StatementStatus::VmStep)))
                    };
                    let (global,g)=read(false)?;let (selective,l)=read(true)?;assert_eq!(global,selective);
                    if key=="title_key"&&order=="ASC"{eprintln!("desktop_medium_sql_probe rows=8192 global_steps={g} membership_steps={l}");assert!(g>l);}
                }
            }
        }
        let read = |missing, key, idx, order, cmp, group, after: Option<&DesktopCursor>, sparse, remaining| -> Result<_> {
            let (sql, args) = page_group_query(missing,key,idx,order,cmp,group,after,Some("sparse"),&[],None,sparse,true,remaining);
            let mut stmt = db.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(args), |r| Ok((
                r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,u64>(3)?
            )))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok((rows, stmt.get_status(StatementStatus::VmStep)))
        };
        for (missing,key,idx) in [
            ("0","title_key","desktop_title_order"),
            ("creator_missing","creator_key","desktop_creator_order"),
            ("year_missing","year_key","desktop_year_order"),
            ("type_missing","type_key","desktop_type_order"),
            ("0","attachment_key","desktop_attachment_order"),
        ] {
            for (order,cmp) in [("ASC",">"),("DESC","<")] {
                for group in 0..=1 {
                    if missing=="0" && group==1 { continue; }
                    let (old,old_steps)=read(missing,key,idx,order,cmp,group,None,false,101)?;
                    let (new,new_steps)=read(missing,key,idx,order,cmp,group,None,true,101)?;
                    assert_eq!(old,new);
                    if key=="title_key" && order=="ASC" {
                        eprintln!("desktop_sparse_sql_probe items=8192 old_steps={old_steps} membership_steps={new_steps}");
                        assert!(old_steps > new_steps * 10);
                    }
                    if let Some(row)=old.first() {
                        let cursor=DesktopCursor{
                            generation:String::new(),sort:DesktopSort::default(),collection:None,
                            scope_revision:None,unclassified:false,tags:vec![],missing:group==1,key:row.1.clone(),id:row.2.clone(),
                        };
                        assert_eq!(
                            read(missing,key,idx,order,cmp,group,Some(&cursor),false,7)?.0,
                            read(missing,key,idx,order,cmp,group,Some(&cursor),true,7)?.0,
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn desktop_collection_tree_counts_use_live_canonical_distinct_membership()->Result<()>{
        let td=tempfile::tempdir()?;let root=td.path().join("lib");let mut lib=Library::open(&root)?;
        let reader=LibraryReader::open(&root)?;
        let (_,org,total,unclassified)=reader.desktop_collection_tree_snapshot()?;
        assert_eq!((org.revision,total,unclassified),(0,0,0));
        let first=lib.create_collection(lib.organization()?.revision,"First",None)?;
        let second=lib.create_collection(lib.organization()?.revision,"Second",Some(&first))?;
        let a=collection_membership_key(&first)?;let b=collection_membership_key(&second)?;
        lib.create_with_metadata("Multiple",Metadata{collections:vec![a,b.clone()],..Default::default()})?;
        lib.create_with_metadata("Only second",Metadata{collections:vec![b],..Default::default()})?;
        let loose=lib.create("Loose")?;
        lib.create_with_metadata("Imported legacy",Metadata{collections:vec!["legacy".into()],..Default::default()})?;
        let (generation,org,total,unclassified)=reader.desktop_collection_tree_snapshot()?;
        assert_eq!((total,unclassified),(4,2));assert_eq!(reader.desktop_collection_tree_stamp()?,(generation.clone(),org.revision));
        lib.set_collection_membership(&loose,lib.load(&loose)?.revision,&first,true)?;
        let after=reader.desktop_collection_tree_snapshot()?;
        assert_eq!((after.2,after.3),(4,1));assert_ne!(after.0,generation);
        lib.delete_collection(lib.organization()?.revision,&second)?;
        let after=reader.desktop_collection_tree_snapshot()?;
        assert_eq!((after.2,after.3),(4,2));assert!(after.1.collections.iter().any(|c|c.id==second&&c.deleted));
        Ok(())
    }

    #[test]
    fn unclassified_counts_real_memberships_and_cursors_cannot_cross_scopes() -> Result<()> {
        let td = tempfile::tempdir()?;
        let root = td.path().join("lib");
        let mut lib = Library::open(&root)?;
        let a = lib.create_collection(lib.organization()?.revision, "A", None)?;
        let b = lib.create_collection(lib.organization()?.revision, "B", None)?;
        let ka = collection_membership_key(&a)?;
        let kb = collection_membership_key(&b)?;
        let add = |lib: &mut Library, title: &str, collections: Vec<String>| {
            lib.create_with_metadata(title, Metadata { collections, ..Default::default() })
        };
        let first = add(&mut lib, "01", vec![])?;
        let second = add(&mut lib, "02", vec!["legacy-label".into()])?;
        let both = add(&mut lib, "03", vec![ka, kb.clone()])?;
        let one = add(&mut lib, "04", vec![kb])?;
        let reader = LibraryReader::open(&root)?;
        let sort = DesktopSort::default();
        assert_eq!(lib.summary_count()?, 4);
        assert_eq!(reader.desktop_unclassified_count()?, 2);
        let p = lib.desktop_unclassified_page(sort, None, 1)?;
        assert_eq!(p.items[0].id, first);
        let cursor = p.next.expect("second unclassified item");
        assert!(cursor.unclassified);
        let tail = reader.desktop_unclassified_page(sort, Some(&cursor), 1)?;
        assert_eq!(tail.items[0].id, second);
        assert!(tail.next.is_none());
        assert!(lib.desktop_page(sort, None, Some(&cursor), 1).is_err());
        assert!(lib.desktop_page(sort, Some(&a), Some(&cursor), 1).is_err());
        let global = lib.desktop_page(sort, None, None, 1)?.next.unwrap();
        let classified = lib.desktop_page(sort, Some(&b), None, 1)?.next.unwrap();
        assert!(reader.desktop_unclassified_page(sort, Some(&global), 1).is_err());
        assert!(reader.desktop_unclassified_page(sort, Some(&classified), 1).is_err());
        lib.delete_collection(lib.organization()?.revision, &b)?;
        assert!(reader.desktop_unclassified_page(sort, Some(&cursor), 1).is_err());
        assert_eq!(reader.desktop_unclassified_count()?, 3);
        let ids: Vec<_> = reader.desktop_unclassified_page(sort, None, 100)?.items.into_iter().map(|r|r.id).collect();
        assert_eq!(ids, vec![first, second, one]);
        assert!(!ids.contains(&both)); // Still has a live path through A.
        assert_eq!(lib.summary_count()?, 4);
        Ok(())
    }

    #[test]
    fn unclassified_sparse_and_dense_count_use_exact_distinct_membership() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch("CREATE TABLE desktop_items(unit_id TEXT PRIMARY KEY);
            CREATE TABLE public_metadata_membership(raw_key TEXT,unit_id TEXT,PRIMARY KEY(raw_key,unit_id)) WITHOUT ROWID;
            CREATE INDEX public_metadata_membership_by_unit ON public_metadata_membership(unit_id,raw_key);")?;
        let tx = db.unchecked_transaction()?;
        for n in 0..2048 {
            let id = n.to_string();
            tx.execute("INSERT INTO desktop_items VALUES(?1)", [&id])?;
            if n < 45 {
                tx.execute("INSERT INTO public_metadata_membership VALUES('A',?1)", [&id])?;
                tx.execute("INSERT INTO public_metadata_membership VALUES('B',?1)", [&id])?;
            }
            tx.execute("INSERT INTO public_metadata_membership VALUES('deleted',?1)", [&id])?;
        }
        tx.commit()?;
        // Two real memberships for each of the same 45 units, legacy and
        // deleted memberships ignored. Empty set includes every unit.
        assert_eq!(unclassified_count_query(&db, "[\"A\",\"B\"]")?, 2003);
        assert_eq!(unclassified_count_query(&db, "[]")?, 2048);
        db.execute("INSERT INTO public_metadata_membership SELECT 'C',unit_id FROM desktop_items", [])?;
        assert_eq!(unclassified_count_query(&db, "[\"A\",\"B\",\"C\"]")?, 0);
        assert_eq!(unclassified_count_query(&db, "[\"A\",\"B\"]")?, 2003);
        Ok(())
    }

    #[test]
    fn thousand_unfiled_native_units_survive_all_pages_and_reopen() -> Result<()> {
        // Real canonical units and native index, not mock rows or invented counts.
        let td = tempfile::tempdir()?;
        let root = td.path().join("lib");
        let mut lib = Library::open(&root)?;
        let a = lib.create_collection(lib.organization()?.revision, "First", None)?;
        let b = lib.create_collection(lib.organization()?.revision, "Second", None)?;
        let ka = collection_membership_key(&a)?;
        let kb = collection_membership_key(&b)?;
        let mut all = BTreeSet::new();
        let mut loose = BTreeSet::new();
        for n in 0..1045 {
            let collections = match n {
                0..=2 => vec![ka.clone(), kb.clone()],
                3..=44 => vec![ka.clone()],
                _ => vec![],
            };
            // Include tied titles; keyset traversal must use canonical unit ID too.
            let id = lib.create_with_metadata(&format!("Paper {:04}", n / 2), Metadata {collections, ..Default::default()})?;
            assert!(all.insert(id.clone()));
            if n >= 45 { assert!(loose.insert(id)); }
        }
        drop(lib);
        let reader = LibraryReader::open(&root)?;
        assert_eq!(reader.summary_count()?, 1045);
        assert_eq!(reader.desktop_unclassified_count()?, 1000);
        let sort = DesktopSort::default();
        for (unclassified, expected) in [(false, &all), (true, &loose)] {
            let mut actual = BTreeSet::new();
            let mut cursor = None;
            let mut pages = 0;
            loop {
                let page = if unclassified {
                    reader.desktop_unclassified_page(sort, cursor.as_ref(), 64)?
                } else {
                    reader.desktop_page(sort, None, cursor.as_ref(), 64)?
                };
                pages += 1;
                assert!(!page.items.is_empty());
                for row in page.items { assert!(actual.insert(row.id), "replayed native unit"); }
                cursor = page.next;
                if cursor.is_none() { break; }
                assert!(pages < 18, "cursor did not finish");
            }
            assert_eq!(pages, if unclassified {16} else {17});
            assert_eq!(&actual, expected);
        }
        Ok(())
    }

    #[test]
    fn scoped_tag_facets_exact_and_counts_cursor_binding()->Result<()> {
        let td=tempfile::tempdir()?;
        let root=td.path().join("lib");
        let mut lib=Library::open(&root)?;
        let cid=lib.create_collection(lib.organization()?.revision,"Scope",None)?;
        let key=collection_membership_key(&cid)?;
        let mut ids=Vec::new();
        for(title,tags,in_scope) in [
            ("A",vec!["Alpha","Beta","beta","a;literal"],true),
            ("B",vec!["alpha","Beta"],true),
            ("C",vec!["Alpha","Gamma"],true),
            ("D",vec!["Alpha","Beta","Outside"],false),
        ]{
            ids.push(lib.create_with_metadata(title,Metadata{tags:tags.into_iter().map(str::to_owned).collect(),collections:if in_scope{vec![key.clone()]}else{vec![]},..Default::default()})?);
        }
        let chosen=vec!["ALPHA".into(),"beta".into(),"Beta".into()];
        assert_eq!(lib.desktop_tagged_count(Some(&cid),&chosen)?,2);
        let page=lib.desktop_page_tagged(Default::default(),Some(&cid),&chosen,None,1)?;
        assert_eq!(page.items[0].id,ids[0]);
        let cursor=page.next.unwrap();
        assert_eq!(cursor.tags,vec!["alpha","beta"]);
        assert!(lib.desktop_page_tagged(Default::default(),Some(&cid),&["alpha".into()],Some(&cursor),1).is_err());
        assert!(lib.desktop_page(Default::default(),Some(&cid),Some(&cursor),1).is_err());
        let second=lib.desktop_page_tagged(Default::default(),Some(&cid),&chosen,Some(&cursor),1)?;
        assert_eq!(second.items[0].id,ids[1]);assert!(second.next.is_none());
        // Filter before every sort/pagination limit; compare all native
        // ascending/descending orders against the unfiltered exact order.
        for collection in [None,Some(cid.as_str())]{
            let expected_ids=if collection.is_some(){vec![ids[0].clone(),ids[1].clone()]}else{vec![ids[0].clone(),ids[1].clone(),ids[3].clone()]};
            assert_eq!(lib.desktop_tagged_count(collection,&chosen)?,expected_ids.len() as u64);
            for field in [DesktopSortField::Title,DesktopSortField::Creator,DesktopSortField::Year,DesktopSortField::ItemType,DesktopSortField::AttachmentStatus]{
                for direction in [DesktopSortDirection::Ascending,DesktopSortDirection::Descending]{
                    let sort=DesktopSort{field,direction};
                    let expected=lib.desktop_page(sort,collection,None,20)?.items.into_iter().filter(|r|expected_ids.contains(&r.id)).map(|r|r.id).collect::<Vec<_>>();
                    let mut cursor=None;let mut actual=Vec::new();
                    loop{
                        let page=lib.desktop_page_tagged(sort,collection,&chosen,cursor.as_ref(),1)?;
                        actual.extend(page.items.into_iter().map(|r|r.id));
                        cursor=page.next;
                        if cursor.is_none(){break;}
                        assert!(actual.len()<expected_ids.len(),"cursor repeated or inconsistent");
                    }
                    assert_eq!(actual,expected);
                }
            }
        }
        let reader=LibraryReader::open(&root)?;
        let f=reader.tag_facets_page(Some(&cid),&chosen,None,"",None,1)?;
        assert_eq!(f.matching_units,2);assert_eq!(f.values[0].value,"a;literal");
        let cur=f.next.unwrap();
        let f=reader.tag_facets_page(Some(&cid),&chosen,None,"",Some(&cur),20)?;
        assert_eq!(f.values.iter().map(|v|(fold(&v.value),v.count)).collect::<Vec<_>>(),[("alpha".into(),2),("beta".into(),2)]);
        assert!(reader.tag_facets_page(Some(&cid),&chosen,None,"beta",Some(&cur),10).is_err());
        let exact=reader.tag_facets_page(None,&[],Some(&ids[..1]),"BETA",None,20)?;
        assert_eq!(exact.matching_units,1);assert_eq!(exact.values.len(),1);assert_eq!(exact.values[0].count,1);
        let empty=reader.tag_facets_page(None,&[],Some(&[]),"",None,20)?;
        assert_eq!(empty.matching_units,0);assert!(empty.values.is_empty());
        lib.set_metadata(&ids[0],Metadata{tags:vec!["Alpha".into()],collections:vec![key],..Default::default()})?;
        assert!(reader.tag_facets_page(Some(&cid),&chosen,None,"",Some(&cur),10).is_err());
        assert!(lib.desktop_page_tagged(Default::default(),Some(&cid),&chosen,Some(&cursor),1).is_err());
        Ok(())
    }

    #[test]
    fn exact_global_desktop_order_cursor_scope_and_only_units_recovery() -> Result<()> {
        let td = tempfile::tempdir()?;
        let mut lib = Library::open(td.path().join("origin"))?;
        let scope_id = lib.create_collection(lib.organization()?.revision, "scope", None)?;
        let scope_key = collection_membership_key(&scope_id)?;
        let samples = [
            (
                "中文",
                vec!["", "张三", "A"],
                Some("2020-02-29"),
                Some("article"),
                true,
            ),
            ("é", vec!["É", "a"], Some("2021-02-29"), None, true),
            ("A", vec!["z", "A"], Some("1998"), Some("book"), true),
            ("B", vec!["Z", "b"], Some("1998-12"), Some("book"), false),
            ("C", vec![], None, Some("article"), true),
            ("D", vec!["Ä"], Some("2022-13"), Some(""), true),
            ("E", vec!["ä"], Some("2022-01-01"), Some("Book"), true),
        ];
        let mut ids = vec![];
        for (title, creators, date, kind, scope) in samples {
            let id = lib.create_with_metadata(
                title,
                Metadata {
                    creators: creators.into_iter().map(str::to_string).collect(),
                    date: date.map(str::to_string),
                    item_type: kind.map(str::to_string),
                    collections: if scope {
                        vec![scope_key.clone()]
                    } else {
                        vec!["other".into()]
                    },
                    ..Default::default()
                },
            )?;
            ids.push(id);
        }
        let attachment = td.path().join("attachment.txt");
        fs::write(&attachment, "native text")?;
        lib.add_attachment(&ids[0], &attachment)?;
        let checked = |lib: &Library,
                       sort: DesktopSort,
                       collection: Option<&str>|
         -> Result<Vec<DesktopItemRow>> {
            let mut expected = lib
                .list()?
                .iter()
                .map(|x| lib.load(&x.id))
                .collect::<Result<Vec<_>>>()?;
            if let Some(c) = collection {
                expected.retain(|m| {
                    m.metadata
                        .collections
                        .iter()
                        .any(|x| x == &collection_membership_key(c).unwrap())
                });
            }
            let to_key = |m: &UnitManifest| -> Option<String> {
                match sort.field {
                    DesktopSortField::Title => Some(m.title.trim().to_lowercase()),
                    DesktopSortField::Creator => m
                        .metadata
                        .creators
                        .iter()
                        .find(|x| !x.trim().is_empty())
                        .map(|x| x.trim().to_lowercase()),
                    DesktopSortField::Year => match m.metadata.date.as_deref() {
                        Some("2020-02-29") => Some("2020".into()),
                        Some("1998" | "1998-12") => Some("1998".into()),
                        Some("2022-01-01") => Some("2022".into()),
                        _ => None,
                    },
                    DesktopSortField::ItemType => m
                        .metadata
                        .item_type
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| s.trim().to_lowercase()),
                    DesktopSortField::AttachmentStatus => {
                        Some(if m.attachments.is_empty() { "0" } else { "1" }.into())
                    }
                }
            };
            expected.sort_by(|a, b| {
                let (ka, kb) = (to_key(a), to_key(b));
                ka.is_none().cmp(&kb.is_none()).then_with(|| {
                    let order = ka.cmp(&kb).then(a.id.cmp(&b.id));
                    if sort.direction == DesktopSortDirection::Ascending {
                        order
                    } else {
                        order.reverse()
                    }
                })
            });
            let mut got = vec![];
            let mut cursor = None;
            loop {
                let p = lib.desktop_page(sort, collection, cursor.as_ref(), 2)?;
                got.extend(p.items);
                let Some(c) = p.next else {
                    break;
                };
                cursor = Some(c);
            }
            assert_eq!(
                got.iter().map(|r| r.id.clone()).collect::<Vec<_>>(),
                expected.iter().map(|m| m.id.clone()).collect::<Vec<_>>()
            );
            for (r, m) in got.iter().zip(expected) {
                assert_eq!(
                    (
                        r.title.clone(),
                        r.creators.clone(),
                        r.date.clone(),
                        r.attachment_count
                    ),
                    (
                        m.title,
                        m.metadata.creators,
                        m.metadata.date,
                        m.attachments.len()
                    )
                );
            }
            Ok(got)
        };
        for field in [
            DesktopSortField::Title,
            DesktopSortField::Creator,
            DesktopSortField::Year,
            DesktopSortField::ItemType,
            DesktopSortField::AttachmentStatus,
        ] {
            for direction in [
                DesktopSortDirection::Ascending,
                DesktopSortDirection::Descending,
            ] {
                for scope in [None, Some(scope_id.as_str())] {
                    checked(&lib, DesktopSort { field, direction }, scope)?;
                }
            }
        }
        let first = lib.desktop_page(
            DesktopSort {
                field: DesktopSortField::Creator,
                direction: DesktopSortDirection::Ascending,
            },
            Some(scope_id.as_str()),
            None,
            2,
        )?;
        let cursor = first.next.unwrap();
        lib.set_metadata(
            &ids[3],
            Metadata {
                creators: vec!["new".into()],
                collections: vec![scope_key.clone()],
                ..Default::default()
            },
        )?;
        assert!(lib
            .desktop_page(cursor.sort, Some(scope_id.as_str()), Some(&cursor), 2)
            .is_err());
        let before_rename = lib
            .desktop_page(cursor.sort, Some(&scope_id), None, 2)?
            .next
            .unwrap();
        lib.rename_collection(lib.organization()?.revision, &scope_id, "renamed scope")?;
        assert!(lib
            .desktop_page(cursor.sort, Some(&scope_id), Some(&before_rename), 2)
            .is_err());
        checked(&lib, cursor.sort, Some(&scope_id))?;
        assert!(lib
            .desktop_page(cursor.sort, Some(&Uuid::new_v4().to_string()), None, 2)
            .is_err());
        lib.delete_collection(lib.organization()?.revision, &scope_id)?;
        assert!(lib
            .desktop_page(cursor.sort, Some(&scope_id), None, 2)
            .is_err());
        lib.restore_collection(lib.organization()?.revision, &scope_id)?;
        lib.delete(&ids[2])?;
        checked(&lib, cursor.sort, Some(scope_id.as_str()))?;
        lib.verify_index()?;
        lib.db.execute(
            "UPDATE desktop_items SET creator_key='forged' WHERE unit_id=?1",
            [&ids[0]],
        )?;
        assert!(lib.desktop_page(cursor.sort, None, None, 2).is_err());
        assert!(lib.verify_index().is_err());
        lib.refresh_projection(true)?;
        lib.verify_index()?;
        let fresh = td.path().join("recovered");
        fs::create_dir_all(fresh.join("units"))?;
        for id in lib.list_unit_ids()? {
            let archive = td.path().join(format!("{id}.lit"));
            lib.export_lit(&id, &archive)?;
            // Import into separate native source first, then discard its
            // disposable SQLite to prove unit-only reconstruction.
            let mut imported = Library::open(&fresh)?;
            imported.import_lit(&archive)?;
        }
        fs::remove_file(fresh.join("library.sqlite"))?;
        for name in [
            "library.sqlite-wal",
            "library.sqlite-shm",
            "index-projection.json",
        ] {
            let _ = fs::remove_file(fresh.join(name));
        }
        let recovered = Library::open(&fresh)?;
        let original = checked(&lib, cursor.sort, None)?;
        assert_eq!(checked(&recovered, cursor.sort, None)?, original);
        recovered.verify_index()?;
        Ok(())
    }
}
