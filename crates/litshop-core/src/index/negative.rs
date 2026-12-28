//! A monotone, exact global folded-byte gram *negative certificate*.
//! An absent necessary byte gram proves that literal instr() cannot match.
//! This is not a search backend; positive membership always falls back.
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

const FORMAT_FULL: i64 = 1;
const FORMAT_LITE: i64 = 2;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Capability {
    Full,
    Lite,
}
impl Capability {
    fn from_format(format: i64) -> Option<Self> {
        match format {
            FORMAT_FULL => Some(Self::Full),
            FORMAT_LITE => Some(Self::Lite),
            _ => None,
        }
    }
    fn format(self) -> i64 {
        match self {
            Self::Full => FORMAT_FULL,
            Self::Lite => FORMAT_LITE,
        }
    }
    fn blocks(self) -> usize {
        match self {
            Self::Full => BLOCKS,
            Self::Lite => 2,
        }
    }
    fn bytes(self) -> usize {
        match self {
            Self::Full => TOTAL,
            Self::Lite => SMALL + LARGE,
        }
    }
    fn width(self) -> usize {
        match self {
            Self::Full => 3,
            Self::Lite => 2,
        }
    }
}
const BLOCKS: usize = 258;
const SMALL: usize = 32;
const LARGE: usize = 8192;
const TOTAL: usize = SMALL + LARGE * (BLOCKS - 1);
static CHECKS: AtomicU64 = AtomicU64::new(0);
static PROOFS: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
thread_local! {
    // None = no override. Some(None) explicitly disables the certificate.
    static TEST_SETTING: std::cell::Cell<Option<Option<Capability>>> = const {std::cell::Cell::new(None)};
    static TEST_LAZY: std::cell::Cell<bool> = const {std::cell::Cell::new(false)};
    static TEST_COUNTS: std::cell::Cell<(u64, u64)> = const {std::cell::Cell::new((0, 0))};
}
#[cfg(test)]
fn test_counters() -> (u64, u64) {
    TEST_COUNTS.with(|v| v.get())
}
#[cfg(test)]
fn with_test_capability<T>(mode: Option<Capability>, f: impl FnOnce() -> T) -> T {
    struct Reset(Option<Option<Capability>>);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_SETTING.with(|v| v.set(self.0));
        }
    }
    let old = TEST_SETTING.with(|v| v.replace(Some(mode)));
    let _reset = Reset(old);
    f()
}
#[cfg(test)]
pub(super) fn with_test_setting<T>(on: bool, f: impl FnOnce() -> T) -> T {
    with_test_capability(on.then_some(Capability::Full), f)
}
fn requested() -> Option<Capability> {
    #[cfg(test)]
    if let Some(value) = TEST_SETTING.with(|s| s.get()) {
        return value;
    }
    match std::env::var("LIT_INDEX_NEGATIVE").as_deref() {
        Ok("1") => Some(Capability::Full),
        Ok("lite" | "lazy-lite") => Some(Capability::Lite),
        _ => None,
    }
}
// Lazy mode is intentionally opt-in. Ordinary opens do not force the rebuild;
// callers request an explicit maintenance step after write-heavy activity.
fn lazy_requested() -> bool {
    #[cfg(test)]
    if TEST_SETTING.with(|s| s.get()).is_some() {
        return TEST_LAZY.with(|s| s.get());
    }
    std::env::var("LIT_INDEX_NEGATIVE").as_deref() == Ok("lazy-lite")
}
pub(super) fn counters() -> (u64, u64) {
    (
        CHECKS.load(Ordering::Relaxed),
        PROOFS.load(Ordering::Relaxed),
    )
}

fn block_extent(block: usize) -> (usize, usize) {
    if block == 0 {
        (0, SMALL)
    } else {
        (SMALL + (block - 1) * LARGE, LARGE)
    }
}
fn block_digest(cap: Capability, block: usize, bits: &[u8]) -> [u8; 32] {
    let mut sha = Sha256::new();
    // Keep format1 bytes/digests compatible with existing full certificates.
    // Lite uses an independent domain, so a state/format mismatch cannot
    // reinterpret short blocks of another capability.
    sha.update(match cap {
        Capability::Full => b"LIT-FOLDED-NEGATIVE-1",
        Capability::Lite => b"LIT-FOLDED-NEGATIVE-2",
    });
    sha.update((block as u32).to_le_bytes());
    sha.update(bits);
    sha.finalize().into()
}
#[derive(Clone)]
struct Bitmap {
    cap: Capability,
    bits: Vec<u8>,
}
impl Default for Bitmap {
    fn default() -> Self {
        Self::new(Capability::Full)
    }
}
impl Bitmap {
    fn new(cap: Capability) -> Self {
        Self {
            cap,
            bits: vec![0; cap.bytes()],
        }
    }
    fn add(&mut self, folded: &str) {
        let b = folded.as_bytes();
        if b.is_empty() {
            return;
        }
        for (i, &first) in b.iter().enumerate() {
            let a = first as usize;
            self.bits[a >> 3] |= 1 << (a & 7);
            if let Some(&second) = b.get(i + 1) {
                let ab = (a << 8) | second as usize;
                self.bits[SMALL + (ab >> 3)] |= 1 << (ab & 7);
                if let Some(&third) = b.get(i + 2).filter(|_| self.cap == Capability::Full) {
                    let low = ((second as usize) << 8) | third as usize;
                    let block = 2 + a;
                    let start = SMALL + (block - 1) * LARGE;
                    self.bits[start + (low >> 3)] |= 1 << (low & 7);
                }
            }
        }
    }
    fn block(&self, block: usize) -> &[u8] {
        let (start, len) = block_extent(block);
        &self.bits[start..start + len]
    }
}
// Incremental updates accumulate only actual byte positions touched by new
// text. A sparse list stays small for title/metadata edits; a repeated or
// large text switches that one block to the original exact bitmap form.
// Full/empty rebuilds retain the dense sequential collector.
const SPARSE_LIMIT: usize = 1024;
enum DeltaBlock {
    Sparse(Vec<u16>),
    Dense(Vec<u8>),
}
impl DeltaBlock {
    fn add(&mut self, block: usize, bit: u16) {
        if let Self::Sparse(bits) = self {
            bits.push(bit);
            let cutoff = SPARSE_LIMIT.min(block_extent(block).1 / 2);
            if bits.len() < cutoff {
                return;
            }
            let mut dense = vec![0; block_extent(block).1];
            for &bit in bits.iter() {
                let bit = bit as usize;
                dense[bit >> 3] |= 1 << (bit & 7);
            }
            *self = Self::Dense(dense);
            return;
        }
        if let Self::Dense(bits) = self {
            let bit = bit as usize;
            bits[bit >> 3] |= 1 << (bit & 7);
        }
    }
    fn merge_into(self, old: &mut [u8]) -> bool {
        let mut changed = false;
        match self {
            Self::Sparse(mut bits) => {
                bits.sort_unstable();
                bits.dedup();
                for bit in bits {
                    let bit = bit as usize;
                    let dst = &mut old[bit >> 3];
                    let next = *dst | (1 << (bit & 7));
                    changed |= next != *dst;
                    *dst = next;
                }
            }
            Self::Dense(bits) => {
                for (dst, src) in old.iter_mut().zip(bits) {
                    let next = *dst | src;
                    changed |= next != *dst;
                    *dst = next;
                }
            }
        }
        changed
    }
}
struct Delta {
    cap: Capability,
    blocks: Vec<Option<DeltaBlock>>,
    touched: Vec<usize>,
}
impl Default for Delta {
    fn default() -> Self {
        Self::new(Capability::Full)
    }
}
impl Delta {
    fn new(cap: Capability) -> Self {
        Self {
            cap,
            blocks: (0..cap.blocks()).map(|_| None).collect(),
            touched: Vec::new(),
        }
    }
    fn bit(&mut self, block: usize, bit: u16) {
        if self.blocks[block].is_none() {
            self.blocks[block] = Some(DeltaBlock::Sparse(Vec::new()));
            self.touched.push(block);
        }
        self.blocks[block].as_mut().unwrap().add(block, bit);
    }

    /// Prior bytes must be actual pre-delete folded bytes read in this
    /// transaction under the same ready certificate. Any window wholly inside
    /// an equal prefix or equal suffix is already covered by the old cert.
    /// All windows crossing edits/join boundaries (including any deletion
    /// that joins prefix to suffix) are accumulated. Byte, not char, offsets.
    fn add(&mut self, folded: &str, prior: Option<&str>) {
        let b = folded.as_bytes();
        let (prefix, suffix) = if let Some(prior) = prior {
            let p = prior.as_bytes();
            if p == b {
                return;
            }
            let prefix = p.iter().zip(b).take_while(|(a, b)| a == b).count();
            let suffix = p[prefix..]
                .iter()
                .rev()
                .zip(b[prefix..].iter().rev())
                .take_while(|(a, b)| a == b)
                .count();
            (prefix, suffix)
        } else {
            (0, 0)
        };
        let suffix_start = b.len() - suffix;
        for i in prefix.saturating_sub(self.cap.width() - 1)..suffix_start {
            let a = b[i] as usize;
            if i + 1 > prefix {
                self.bit(0, a as u16);
            }
            if let Some(&second) = b.get(i + 1).filter(|_| i + 2 > prefix) {
                let ab = (a << 8) | second as usize;
                self.bit(1, ab as u16);
            }
            if let (Some(&second), Some(&third)) = (
                b.get(i + 1),
                b.get(i + 2)
                    .filter(|_| self.cap == Capability::Full && i + 3 > prefix),
            ) {
                let low = ((second as usize) << 8) | third as usize;
                self.bit(2 + a, low as u16);
            }
        }
    }
}

/// Bounded immutable view of actual rows before replacement. Never derived
/// from a manifest or caller-provided digest, never reused outside one writer.
/// If capture fails or exceeds the bound, use full observation instead.
const PRIOR_FOLDED_BYTES: usize = 8 * 1024 * 1024;
const PRIOR_FOLDED_ROWS: usize = 100_000;
pub(super) struct PriorFolded {
    rows: BTreeMap<String, BTreeMap<String, String>>,
}
impl PriorFolded {
    fn capture(db: &Connection, unit: &str) -> Result<Option<Self>> {
        let mut rows = BTreeMap::<String, BTreeMap<String, String>>::new();
        let mut stmt =
            db.prepare_cached("SELECT kind,source_id,folded FROM search_docs WHERE unit_id=?1")?;
        let mut result = stmt.query([unit])?;
        let mut bytes = 0usize;
        let mut count = 0usize;
        while let Some(row) = result.next()? {
            let kind = row.get_ref(0)?.as_str()?;
            let source = row.get_ref(1)?.as_str()?;
            let text = row.get_ref(2)?.as_str()?;
            count = count.saturating_add(1);
            bytes = bytes
                .saturating_add(kind.len())
                .saturating_add(source.len())
                .saturating_add(text.len());
            if bytes > PRIOR_FOLDED_BYTES || count > PRIOR_FOLDED_ROWS {
                return Ok(None);
            }
            rows.entry(kind.into())
                .or_default()
                .insert(source.into(), text.into());
        }
        Ok(Some(Self { rows }))
    }
    fn capture_rows(db: &Connection, unit: &str, ids: &[i64]) -> Result<Option<Self>> {
        if ids.len() > PRIOR_FOLDED_ROWS {
            return Ok(None);
        }
        let mut rows = BTreeMap::<String, BTreeMap<String, String>>::new();
        let mut bytes = 0usize;
        let mut stmt = db.prepare_cached(
            "SELECT kind,source_id,folded FROM search_docs WHERE unit_id=?1 AND rowid=?2",
        )?;
        for id in ids {
            let mut result = stmt.query(params![unit, id])?;
            let Some(row) = result.next()? else {
                return Ok(None);
            };
            let kind = row.get_ref(0)?.as_str()?;
            let source = row.get_ref(1)?.as_str()?;
            let text = row.get_ref(2)?.as_str()?;
            bytes = bytes
                .saturating_add(kind.len())
                .saturating_add(source.len())
                .saturating_add(text.len());
            if bytes > PRIOR_FOLDED_BYTES {
                return Ok(None);
            }
            rows.entry(kind.into())
                .or_default()
                .insert(source.into(), text.into());
        }
        Ok(Some(Self { rows }))
    }
    fn get(&self, kind: &str, source: &str) -> Option<&str> {
        self.rows.get(kind)?.get(source).map(String::as_str)
    }
}
#[derive(Debug)]
struct State {
    format: i64,
    generation: String,
    ready: bool,
    tracking: bool,
    changes: u64,
}
fn state(db: &Connection) -> Result<State> {
    Ok(db.query_row(
        "SELECT format,generation,ready,tracking,changes FROM search_negative_state WHERE singleton=1",
        [],
        |r| Ok(State{format:r.get(0)?,generation:r.get(1)?,ready:r.get(2)?,tracking:r.get(3)?,changes:r.get(4)?}),
    )?)
}
/// Trigger invalidation is an independent safety net for an accidental future
/// write path. Accumulator coverage is checked against trigger-observed rows
/// before a new ready generation can be published.
pub(super) fn install_schema(db: &Connection) -> Result<()> {
    db.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS search_negative_state(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            format INTEGER NOT NULL, generation TEXT NOT NULL,
            ready INTEGER NOT NULL CHECK(ready IN(0,1)),
            tracking INTEGER NOT NULL CHECK(tracking IN(0,1)),
            changes INTEGER NOT NULL CHECK(changes>=0)
        );
        INSERT OR IGNORE INTO search_negative_state VALUES(1,1,'',0,0,0);
        CREATE TABLE IF NOT EXISTS search_negative_blocks(
            block INTEGER PRIMARY KEY CHECK(block>=0 AND block<258),
            bits BLOB NOT NULL,
            digest BLOB NOT NULL CHECK(length(digest)=32),
            CHECK((block=0 AND length(bits)=32) OR (block>0 AND length(bits)=8192))
        );
        CREATE TRIGGER IF NOT EXISTS search_negative_insert AFTER INSERT ON search_docs
        WHEN (SELECT ready OR tracking FROM search_negative_state WHERE singleton=1)
        BEGIN UPDATE search_negative_state SET ready=0,changes=changes+1 WHERE singleton=1; END;
        CREATE TRIGGER IF NOT EXISTS search_negative_update AFTER UPDATE OF folded ON search_docs
        WHEN (SELECT ready OR tracking FROM search_negative_state WHERE singleton=1)
        BEGIN UPDATE search_negative_state SET ready=0,changes=changes+1 WHERE singleton=1; END;
    ",
    )?;
    Ok(())
}
pub(super) fn drop_schema(db: &Connection) -> Result<()> {
    db.execute_batch(
        "
        DROP TRIGGER IF EXISTS search_negative_insert;
        DROP TRIGGER IF EXISTS search_negative_update;
        DROP TABLE IF EXISTS search_negative_blocks;
        DROP TABLE IF EXISTS search_negative_state;
    ",
    )?;
    Ok(())
}
/// A missing optional certificate object cannot be treated as a zero bitset.
/// Repair its derived schema only, never the main source projection.
pub(super) fn ensure_schema_on_open(db: &Connection) -> Result<()> {
    let count:i64=db.query_row("SELECT count(*) FROM sqlite_schema WHERE (type='table' AND name IN('search_negative_state','search_negative_blocks')) OR (type='trigger' AND name IN('search_negative_insert','search_negative_update'))",[],|r|r.get(0))?;
    if count != 4
        || !state(db).is_ok_and(|s| Capability::from_format(s.format).is_some() && !s.tracking)
    {
        let tx = db.unchecked_transaction()?;
        drop_schema(&tx)?;
        install_schema(&tx)?;
        tx.commit()?;
    }
    Ok(())
}
fn set_not_ready(db: &Connection) -> Result<()> {
    db.execute("UPDATE search_negative_state SET ready=0,tracking=0,changes=0 WHERE singleton=1 AND (ready!=0 OR tracking!=0 OR changes!=0)",[])?;
    Ok(())
}
fn checked_block(db: &Connection, cap: Capability, block: usize) -> Result<Option<Vec<u8>>> {
    if block >= cap.blocks() {
        return Ok(None);
    }
    let row: Option<(Vec<u8>, Vec<u8>)> = db
        .prepare_cached("SELECT bits,digest FROM search_negative_blocks WHERE block=?1")?
        .query_row([block as i64], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let Some((bits, digest)) = row else {
        return Ok(None);
    };
    if bits.len() != block_extent(block).1 || digest.as_slice() != block_digest(cap, block, &bits) {
        return Ok(None);
    }
    Ok(Some(bits))
}
fn store_block(db: &Connection, cap: Capability, block: usize, bits: &[u8]) -> Result<()> {
    ensure!(
        block < cap.blocks() && bits.len() == block_extent(block).1,
        "invalid certificate capability/block"
    );
    let digest = block_digest(cap, block, bits);
    db.prepare_cached("INSERT INTO search_negative_blocks(block,bits,digest) VALUES(?1,?2,?3) ON CONFLICT(block) DO UPDATE SET bits=excluded.bits,digest=excluded.digest")?
      .execute(params![block as i64,bits,digest.as_slice()])?;
    Ok(())
}
fn collect_projection(db: &Connection, cap: Capability) -> Result<Bitmap> {
    let mut bitmap = Bitmap::new(cap);
    let mut stmt = db.prepare("SELECT folded FROM search_docs")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let folded = row.get_ref(0)?.as_str()?;
        bitmap.add(folded);
    }
    Ok(bitmap)
}
fn publish_complete(db: &Connection, bitmap: &Bitmap) -> Result<()> {
    // Remove previous capability's blocks before publishing the replacement.
    // This transaction is also where ready state changes; readers never see
    // a partial capability, even on switch, rollback, or crash.
    db.execute("DELETE FROM search_negative_blocks", [])?;
    for block in 0..bitmap.cap.blocks() {
        store_block(db, bitmap.cap, block, bitmap.block(block))?;
    }
    Ok(())
}
fn publish_merge(db: &Connection, mut delta: Delta) -> Result<bool> {
    // One prepared lookup and borrowed SQLite BLOBs for all touched blocks.
    // For sparse updates that add no bit (the common mature-library case),
    // verify the exact persisted checksum but don't clone an 8KiB block,
    // allocate its digest, or sort/dedup the delta merely to discover no-op.
    // The read cursor is dropped before any UPDATE of the same table.
    let mut read =
        db.prepare_cached("SELECT bits,digest FROM search_negative_blocks WHERE block=?1")?;
    for block in delta.touched {
        let updates = delta.blocks[block].take().expect("touched delta block");
        let changed = {
            let mut rows = read.query([block as i64])?;
            let Some(row) = rows.next()? else {
                return Ok(false);
            };
            let (Ok(bits), Ok(digest)) = (row.get_ref(0)?.as_blob(), row.get_ref(1)?.as_blob())
            else {
                return Ok(false);
            };
            if bits.len() != block_extent(block).1 || digest != block_digest(delta.cap, block, bits)
            {
                return Ok(false);
            }
            if let DeltaBlock::Sparse(positions) = &updates {
                if positions.iter().all(|&bit| {
                    let bit = bit as usize;
                    bits[bit >> 3] & (1 << (bit & 7)) != 0
                }) {
                    None
                } else {
                    let mut merged = bits.to_vec();
                    if updates.merge_into(&mut merged) {
                        Some(merged)
                    } else {
                        None
                    }
                }
            } else {
                let mut merged = bits.to_vec();
                if updates.merge_into(&mut merged) {
                    Some(merged)
                } else {
                    None
                }
            }
        };
        if let Some(bits) = changed {
            store_block(db, delta.cap, block, &bits)?;
        }
    }
    Ok(true)
}
fn set_ready(db: &Connection, cap: Capability, generation: &str) -> Result<()> {
    let changed=db.execute(
        "UPDATE search_negative_state SET format=?1,generation=?2,ready=1,tracking=0,changes=0 WHERE singleton=1",
        params![cap.format(),generation]
    )?;
    ensure!(changed == 1, "missing negative certificate state");
    Ok(())
}
/// Build an additive v5 -> v6 certificate from existing folded rows, preserving
/// the existing FTS/projection/clean marker. A dirty generation is reconciled by
/// the normal writer; never grant a negative proof for it.
pub(super) fn build_on_open(db: &Connection) -> Result<()> {
    if lazy_requested() {
        return Ok(());
    }
    refresh_if_complete(db)?;
    Ok(())
}
/// Refresh only from the exact committed SQLite snapshot. A dirty or partial
/// source projection never receives a certificate. The transaction pins all
/// folded rows and generation; a following write invalidates readiness.
fn refresh_if_complete(db: &Connection) -> Result<bool> {
    let Some(cap) = requested() else {
        return Ok(false);
    };
    let tx = db.unchecked_transaction()?;
    let g = super::generation(&tx)?;
    let complete = !g.dirty && g.pending == 0 && !super::source_coverage::incomplete_expected(&tx)?;
    if complete {
        let s = state(&tx)?;
        if !(s.format == cap.format() && s.ready && !s.tracking && s.generation == g.generation) {
            let bitmap = collect_projection(&tx, cap)?;
            publish_complete(&tx, &bitmap)?;
            set_ready(&tx, cap, &g.generation)?;
        }
    }
    tx.commit()?;
    Ok(complete)
}
impl Library {
    /// Explicitly rebuild the optional negative certificate from committed rows.
    /// This never changes native units, and returns false for disabled/partial
    /// projections. It is useful after a write burst in experimental lazy mode.
    pub fn refresh_negative_certificate(&mut self) -> Result<bool> {
        refresh_if_complete(&self.db)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Disabled,
    Deferred,
    Incremental,
    Empty,
    Rebuild,
}
pub(super) struct Writer {
    mode: Mode,
    cap: Option<Capability>,
    bitmap: Option<Bitmap>,
    delta: Option<Delta>,
    seen: u64,
}
impl Default for Writer {
    fn default() -> Self {
        Self {
            mode: Mode::Disabled,
            cap: None,
            bitmap: None,
            delta: None,
            seen: 0,
        }
    }
}
impl Writer {
    /// Called within every projection transaction, after any force-clear.
    pub(super) fn begin(db: &Connection, defer: bool) -> Result<Self> {
        if lazy_requested() {
            // Invalidate in the write transaction but never make a write wait
            // for a full projection scan. Readers either see the old committed
            // generation or the new invalidated state, never a stale proof.
            if set_not_ready(db).is_err() {
                drop_schema(db)?;
                install_schema(db)?;
            }
            return Ok(Self::default());
        }
        let Some(cap) = requested() else {
            return Ok(Self::default());
        };
        let s = match state(db) {
            Ok(s) if Capability::from_format(s.format).is_some() => s,
            _ => {
                drop_schema(db)?;
                install_schema(db)?;
                state(db)?
            }
        };
        if defer {
            // A pending projection cannot use a negative proof anyway.
            // Publish no ready generation; the final batch scans actual rows
            // once if necessary, never assuming the deferred rows were seen.
            set_not_ready(db)?;
            return Ok(Self {
                mode: Mode::Deferred,
                cap: Some(cap),
                ..Self::default()
            });
        }
        let g = super::generation(db)?;
        let mode =
            if s.format == cap.format() && s.ready && !s.tracking && s.generation == g.generation {
                Mode::Incremental
            } else if !db.query_row("SELECT EXISTS(SELECT 1 FROM search_docs)", [], |r| {
                r.get::<_, bool>(0)
            })? {
                Mode::Empty
            } else {
                Mode::Rebuild
            };
        db.execute(
            "UPDATE search_negative_state SET ready=0,tracking=1,changes=0 WHERE singleton=1",
            [],
        )?;
        Ok(Self {
            mode,
            cap: Some(cap),
            bitmap: (mode == Mode::Empty).then(|| Bitmap::new(cap)),
            delta: (mode == Mode::Incremental).then(|| Delta::new(cap)),
            seen: 0,
        })
    }
    /// Capture only when the existing generation is proven ready. The
    /// caller must use it before deleting these rows, in the same transaction.
    pub(super) fn capture_prior(&self, db: &Connection, unit: &str) -> Option<PriorFolded> {
        if self.mode != Mode::Incremental {
            return None;
        }
        PriorFolded::capture(db, unit).ok().flatten()
    }
    pub(super) fn capture_prior_rows(
        &self,
        db: &Connection,
        unit: &str,
        ids: &[i64],
    ) -> Option<PriorFolded> {
        if self.mode != Mode::Incremental {
            return None;
        }
        PriorFolded::capture_rows(db, unit, ids).ok().flatten()
    }
    /// Actual folded bytes inserted into search_docs, including pending metadata.
    pub(super) fn observe(&mut self, folded: &str) {
        self.observe_delta(folded, None)
    }
    pub(super) fn observe_replacement(
        &mut self,
        folded: &str,
        prior: Option<&PriorFolded>,
        kind: &str,
        source: &str,
    ) {
        self.observe_delta(folded, prior.and_then(|p| p.get(kind, source)))
    }
    fn observe_delta(&mut self, folded: &str, prior: Option<&str>) {
        if matches!(self.mode, Mode::Disabled | Mode::Deferred) {
            return;
        }
        self.seen = self.seen.saturating_add(1);
        if let Some(bitmap) = &mut self.bitmap {
            bitmap.add(folded);
        }
        if let Some(delta) = &mut self.delta {
            delta.add(folded, prior);
        }
    }
    /// Publication shares the same SQLite transaction as search_docs and
    /// index_generation. Unknown mutation coverage forces a full folded scan,
    /// never merely advancing a possibly incomplete certificate.
    pub(super) fn finish(self, db: &Connection, generation: &str, pending: usize) -> Result<()> {
        if self.mode == Mode::Disabled
            || pending > 0
            || super::source_coverage::incomplete_expected(db)?
        {
            if set_not_ready(db).is_err() {
                drop_schema(db)?;
                install_schema(db)?;
            }
            return Ok(());
        }
        let cap = self
            .cap
            .ok_or_else(|| anyhow!("missing writer certificate capability"))?;
        let s = state(db)?;
        let mut completed = false;
        if (s.format == cap.format() || self.mode == Mode::Empty)
            && s.tracking
            && s.changes == self.seen
        {
            completed = match self.mode {
                Mode::Incremental => match self.delta {
                    Some(delta) => publish_merge(db, delta)?,
                    None => false,
                },
                Mode::Empty => match self.bitmap {
                    Some(bitmap) => {
                        publish_complete(db, &bitmap)?;
                        true
                    }
                    None => false,
                },
                _ => false,
            };
        }
        if !completed {
            let bitmap = collect_projection(db, cap)?;
            publish_complete(db, &bitmap)?;
        }
        set_ready(db, cap, generation)
    }
}

/// The caller pins one SQLite read snapshot across mode probes, this function,
/// and the original literal query. Error/missing block/mismatch => no proof.
pub(super) fn proves_absent(db: &Connection, g: &Generation, terms: &[String]) -> bool {
    let Some(cap) = requested() else {
        return false;
    };
    if g.dirty || g.pending != 0 || !g.warnings.is_empty() || terms.is_empty() {
        return false;
    }
    if !super::source_coverage::incomplete_expected(db).is_ok_and(|incomplete| !incomplete) {
        return false;
    }
    let Ok(s) = state(db) else { return false };
    if s.format != cap.format() || !s.ready || s.tracking || s.generation != g.generation {
        return false;
    }
    CHECKS.fetch_add(1, Ordering::Relaxed);
    #[cfg(test)]
    TEST_COUNTS.with(|v| {
        let (checks, proofs) = v.get();
        v.set((checks + 1, proofs));
    });
    let mut blocks = BTreeMap::<usize, Vec<u8>>::new();
    let mut absent = |block: usize, bit: usize| -> Result<bool> {
        if !blocks.contains_key(&block) {
            let data = checked_block(db, cap, block)?
                .ok_or_else(|| anyhow!("missing/invalid negative certificate block"))?;
            blocks.insert(block, data);
        }
        Ok(blocks[&block][bit >> 3] & (1 << (bit & 7)) == 0)
    };
    let result = (|| -> Result<bool> {
        for term in terms {
            let folded = term.to_lowercase();
            let bytes = folded.as_bytes();
            match bytes {
                [] => {}
                [a] => {
                    if absent(0, *a as usize)? {
                        return Ok(true);
                    }
                }
                [a, b] => {
                    if absent(1, ((*a as usize) << 8) | *b as usize)? {
                        return Ok(true);
                    }
                }
                _ if cap == Capability::Lite => {
                    // Every adjacent byte bigram of a literal substring must
                    // occur in the same folded row and therefore in the global
                    // union. This is a necessary condition, NOT a match.
                    // Short-mode never reads a missing/noncovered trigram.
                    for w in bytes.windows(2) {
                        if absent(1, ((w[0] as usize) << 8) | w[1] as usize)? {
                            return Ok(true);
                        }
                    }
                }
                _ => {
                    // Keep full capability's exact UTF-8 trigram proof.
                    for w in bytes.windows(3) {
                        if absent(2 + w[0] as usize, ((w[1] as usize) << 8) | w[2] as usize)? {
                            return Ok(true);
                        }
                    }
                }
            }
        }
        Ok(false)
    })()
    .unwrap_or(false);
    if result {
        PROOFS.fetch_add(1, Ordering::Relaxed);
        #[cfg(test)]
        TEST_COUNTS.with(|v| {
            let (checks, proofs) = v.get();
            v.set((checks, proofs + 1));
        });
    }
    result
}
pub(super) fn verify(db: &Connection) -> Result<()> {
    let s = state(db)?;
    if !s.ready {
        return Ok(());
    }
    ensure!(
        !super::source_coverage::incomplete_expected(db)?,
        "ready negative certificate with incomplete expected source coverage"
    );
    let cap = Capability::from_format(s.format)
        .ok_or_else(|| anyhow!("unknown negative certificate format"))?;
    let g = super::generation(db)?;
    ensure!(
        !s.tracking && s.generation == g.generation,
        "negative certificate generation mismatch"
    );
    let count: usize = db.query_row("SELECT count(*) FROM search_negative_blocks", [], |r| {
        r.get(0)
    })?;
    ensure!(
        count == cap.blocks(),
        "negative certificate capability/block count mismatch"
    );
    let actual = collect_projection(db, cap)?;
    for block in 0..cap.blocks() {
        let stored = checked_block(db, cap, block)?
            .ok_or_else(|| anyhow!("negative certificate block {block} invalid"))?;
        ensure!(
            actual
                .block(block)
                .iter()
                .zip(stored)
                .all(|(a, b)| (*a & !b) == 0),
            "negative certificate missing folded gram in block {block}"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{
        bounded_search, choose_rows, query_terms, read_only_db, search_hits, search_items,
        search_rows, with_search_snapshot,
    };
    use super::*;
    use tempfile::tempdir;

    fn setting<T>(on: bool, f: impl FnOnce() -> T) -> T {
        with_test_setting(on, f)
    }
    fn lite<T>(f: impl FnOnce() -> T) -> T {
        with_test_capability(Some(Capability::Lite), f)
    }
    fn each_capability(f: impl Fn(Capability) -> Result<()>) -> Result<()> {
        for cap in [Capability::Full, Capability::Lite] {
            with_test_capability(Some(cap), || f(cap))?;
        }
        Ok(())
    }
    fn outcome<T: std::fmt::Debug + PartialEq>(a: Result<T>, b: Result<T>) {
        match (a, b) {
            (Ok(a), Ok(b)) => assert_eq!(a, b),
            (Err(a), Err(b)) => assert_eq!(format!("{a:#}"), format!("{b:#}")),
            (a, b) => panic!("different query outcomes: {a:?} vs {b:?}"),
        }
    }
    /// Compare every byte of the union against the original dense collector.
    /// This tests exact sparse/dense conversion, shared byte prefixes/suffixes,
    /// isolated and crossing windows (including deletion joining unchanged
    /// regions), and that no extra or missing bits are introduced.
    fn check_delta(old: &str, new: &str) {
        for cap in [Capability::Full, Capability::Lite] {
            let mut previous = Bitmap::new(cap);
            previous.add(old);
            let mut expected = previous.clone();
            expected.add(new);
            let mut delta = Delta::new(cap);
            delta.add(new, Some(old));
            for block in delta.touched {
                let (start, len) = block_extent(block);
                delta.blocks[block]
                    .take()
                    .unwrap()
                    .merge_into(&mut previous.bits[start..start + len]);
            }
            assert_eq!(
                previous.bits, expected.bits,
                "byte-window delta diverged for {cap:?}"
            );
        }
    }

    #[test]
    fn exact_sparse_delta_dense_conversion_and_edit_boundaries() {
        for (old, new) in [
            ("", ""),
            ("", "a"),
            ("a", ""),
            ("abXcd", "abcd"),
            ("abc", "abXc"),
            ("abc", "abc"),
            ("abcdef", "abc"),
            ("abcdef", "def"),
            ("aXb", "ab"),
            ("abc🧪x中文", "abc🦄x中文"),
            ("KİΣ\0中文", "kİΣ\0中文"),
            ("中文语言", "中语言"),
        ] {
            check_delta(old, new);
        }
        // Force individual blocks to convert from sparse to dense and cover
        // duplicate-heavy text and code points with shared UTF-8 byte prefix.
        let old = "prefix köz 中文🧪 suffix".repeat(512);
        let new = format!("{}{}", old, "a\0中文🦄abc!".repeat(2048));
        check_delta(&old, &new);

        let alphabet = [
            'a', 'z', 'İ', 'K', 'Σ', '中', '研', '🦄', '🧪', '\0', '!', '-',
        ];
        let mut seed = 0x5a5a6eae98c12345u64;
        let mut next = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            seed
        };
        for _ in 0..64 {
            let mut chars = Vec::new();
            for _ in 0..(next() % 48) {
                chars.push(alphabet[(next() as usize) % alphabet.len()]);
            }
            let before: String = chars.iter().collect();
            let at = (next() as usize) % (chars.len() + 1);
            let cut = ((next() % 10) as usize).min(chars.len() - at);
            let replacement = (0..(next() % 10))
                .map(|_| alphabet[(next() as usize) % alphabet.len()])
                .collect::<Vec<_>>();
            chars.splice(at..at + cut, replacement);
            let after: String = chars.iter().collect();
            check_delta(&before.to_lowercase(), &after.to_lowercase());
        }
    }

    #[test]
    fn native_replacement_delta_exact_queries_recovery_and_identical_rows() -> Result<()> {
        each_capability(|cap| -> Result<()> {
            let td = tempdir()?;
            let root = td.path().join("lib");
            let mut lib = Library::open(&root)?;
            let id = lib.create("original abXcd 字符")?;
            lib.add_note(&id, "same long body 中文🧪 repeated".repeat(300).as_str())?;
            lib.add_note(&id, "leftXright marker")?;
            let note = lib
                .load(&id)?
                .notes
                .iter()
                .find(|n| n.text.contains("leftXright"))
                .unwrap()
                .id
                .clone();
            lib.set_title(&id, "original abcd 字符")?;
            lib.update_note(&id, &note, "leftright marker 🦄")?;
            lib.add_note(&id, "same long body 中文🧪 repeated".repeat(300).as_str())?;
            for query in [
                "abcd",
                "abxcd",
                "leftright",
                "leftxright",
                "🦄",
                "🧪",
                "中文",
                "absentzz",
            ] {
                outcome(
                    setting(false, || lib.search_page(query, None, 10)),
                    with_test_capability(Some(cap), || lib.search_page(query, None, 10)),
                );
            }
            assert!(lib.search("abcd")?.iter().any(|i| i.id == id));
            assert!(lib.search("leftright")?.iter().any(|i| i.id == id));
            assert!(lib.search("🦄")?.iter().any(|i| i.id == id));
            lib.verify_index()?;
            lib.verify_unit(&id)?;
            let archive = td.path().join("roundtrip.lit");
            lib.export_lit(&id, &archive)?;
            let mut imported = Library::open(td.path().join("imported"))?;
            let restored = imported.import_lit(&archive)?;
            assert_eq!(restored, id);
            assert!(imported.search("leftright")?.iter().any(|i| i.id == id));
            imported.verify_unit(&id)?;
            imported.verify_index()?;
            imported.rebuild_index()?;
            imported.verify_index()?;
            drop(imported);
            drop(lib);
            fs::remove_file(root.join("library.sqlite"))?;
            let mut lib = Library::open_metadata_ready(&root)?;
            while lib.index_status()?.pending > 0 {
                lib.complete_index_step(1)?;
            }
            assert!(lib.search("leftright")?.iter().any(|i| i.id == id));
            lib.verify_index()?;
            Ok(())
        })
    }

    #[test]
    fn lazy_lite_write_invalidates_reopen_defers_and_explicit_refresh_is_exact() -> Result<()> {
        lite(|| -> Result<()> {
            struct Reset;
            impl Drop for Reset {
                fn drop(&mut self) {
                    TEST_LAZY.with(|v| v.set(false));
                }
            }
            TEST_LAZY.with(|v| v.set(true));
            let _reset = Reset;
            let td = tempdir()?;
            let root = td.path();
            let mut lib = Library::open(root)?;
            let id = lib.create("lazy baseline")?;
            assert!(!state(&lib.db)?.ready);
            assert!(lib.refresh_negative_certificate()?);
            let before = lib.load(&id)?;
            lib.verify_index()?;
            let g = super::super::generation(&lib.db)?;
            assert!(proves_absent(&lib.db, &g, &["🦄".into()]));
            lib.add_note(&id, "new 🦄 needle")?;
            assert!(!state(&lib.db)?.ready);
            let g = super::super::generation(&lib.db)?;
            assert!(!proves_absent(&lib.db, &g, &["🦄".into()]));
            assert!(lib.search("🦄")?.iter().any(|i| i.id == id));
            let written = lib.load(&id)?;
            assert!(written.revision > before.revision);
            drop(lib);
            let mut lib = Library::open(root)?;
            assert!(!state(&lib.db)?.ready, "ordinary reopen must not rebuild");
            assert!(lib.search("🦄")?.iter().any(|i| i.id == id));
            assert!(lib.refresh_negative_certificate()?);
            assert!(state(&lib.db)?.ready);
            assert_eq!(
                lib.load(&id)?,
                written,
                "derived refresh cannot change authority"
            );
            let g = super::super::generation(&lib.db)?;
            assert!(proves_absent(&lib.db, &g, &["🧪".into()]));
            assert!(!proves_absent(&lib.db, &g, &["🦄".into()]));
            lib.verify_index()?;
            lib.verify_unit(&id)?;
            drop(lib);
            fs::remove_file(root.join("library.sqlite"))?;
            let mut lib = Library::open_metadata_ready(root)?;
            assert_eq!(lib.index_status()?.pending, 1);
            assert!(!lib.refresh_negative_certificate()?);
            assert!(!state(&lib.db)?.ready);
            lib.complete_index_step(1)?;
            assert!(!state(&lib.db)?.ready);
            assert!(lib.refresh_negative_certificate()?);
            assert!(lib.search("🦄")?.iter().any(|i| i.id == id));
            lib.verify_index()?;
            Ok(())
        })
    }

    #[test]
    fn pending_generation_defers_certificate_until_final_actual_rows() -> Result<()> {
        each_capability(|_cap| -> Result<()> {
            let td = tempdir()?;
            let root = td.path();
            let mut lib = Library::open(root)?;
            for n in 0..3 {
                let id = lib.create(&format!("pending example {n}"))?;
                lib.add_note(&id, &format!("unique note for later completion {n} 🧪"))?;
            }
            drop(lib);
            fs::remove_file(root.join("library.sqlite"))?;
            let mut lib = Library::open_metadata_ready(root)?;
            assert_eq!(lib.index_status()?.pending, 3);
            let db = read_only_db(root)?;
            assert!(!state(&db)?.ready);
            let block_count: i64 =
                db.query_row("SELECT count(*) FROM search_negative_blocks", [], |r| {
                    r.get(0)
                })?;
            assert_eq!(block_count, 0);
            drop(db);
            lib.complete_index_step(1)?;
            assert_eq!(lib.index_status()?.pending, 2);
            let db = read_only_db(root)?;
            assert!(!state(&db)?.ready);
            assert_eq!(
                db.query_row("SELECT count(*) FROM search_negative_blocks", [], |r| r
                    .get::<_, i64>(0))?,
                0
            );
            drop(db);
            // Reopen still pending and prove the optional build-on-open path
            // does not accidentally publish or spend work on incomplete data.
            drop(lib);
            let mut lib = Library::open_metadata_ready(root)?;
            let db = read_only_db(root)?;
            assert!(!state(&db)?.ready);
            assert_eq!(
                db.query_row("SELECT count(*) FROM search_negative_blocks", [], |r| r
                    .get::<_, i64>(0))?,
                0
            );
            let pending = {
                let mut stmt =
                    db.prepare("SELECT id FROM unit_projection WHERE complete=0 ORDER BY id")?;
                let ids = stmt
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                ids
            };
            drop(db);
            assert_eq!(pending.len(), 2);
            lib.set_title(&pending[0], "first pending edited")?;
            assert_eq!(lib.index_status()?.pending, 1);
            let db = read_only_db(root)?;
            assert!(!state(&db)?.ready);
            drop(db);
            // The last ordinary authoring edit can also complete the index.
            lib.set_title(&pending[1], "last pending edited 🦄")?;
            assert_eq!(lib.index_status()?.pending, 0);
            let db = read_only_db(root)?;
            let g = super::super::generation(&db)?;
            assert!(state(&db)?.ready);
            assert_eq!(state(&db)?.generation, g.generation);
            assert!(proves_absent(&db, &g, &["zzzzxqneverpresent".into()]));
            drop(db);
            assert!(lib.search("🦄")?.iter().any(|i| i.id == pending[1]));
            lib.verify_index()?;
            Ok(())
        })
    }

    #[test]
    fn exact_differential_unicode_cjk_punctuation_short_multiterm_facets_and_pages() -> Result<()> {
        each_capability(|cap| -> Result<()> {
            let t = tempdir()?;
            let mut lib = Library::open(t.path())?;
            let a = lib.create_with_metadata(
                "alpha token",
                Metadata {
                    tags: vec!["Tag α".into()],
                    collections: vec!["Research/中文".into()],
                    creators: vec!["İstanbul".into()],
                    ..Default::default()
                },
            )?;
            lib.add_note(
                &a,
                "İX Kelvin ΟΣ ΟΣΑ 中文文献研究 日文かな 한글 🧪emoji a-b/c_d !? \0 embedded",
            )?;
            lib.add_note(&a, "two terms share one row")?;
            let b = lib.create("alphabeta substring")?;
            lib.add_note(
                &b,
                "a separate word alpha suffix; mixed-case TREE and punctuation ++",
            )?;
            let c = lib.create("other item")?;
            lib.add_note(&c, "split firstterm")?;
            lib.add_note(&c, "split secondterm")?;
            // Deterministic randomized Unicode coverage; including scalar
            // expansion, contextual sigma, combining marks and supplementary chars.
            let alphabet = [
                'a', 'Z', 'İ', 'K', 'Σ', 'Ο', '\u{0307}', '中', '研', 'か', '글', '🧪', '\0', '!',
                '-', ' ', '\u{2003}',
            ];
            let mut seed = 0x9e3779b97f4a7c15u64;
            let mut random_docs = vec![];
            for n in 0..24 {
                let mut text = String::new();
                for _ in 0..96 {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                    text.push(alphabet[(seed >> 32) as usize % alphabet.len()]);
                }
                lib.add_note(&c, &format!("random{n} {text}"))?;
                random_docs.push(text);
            }
            lib.verify_index()?;
            let mut queries = vec![
                "alpha",
                "alph",
                "a",
                "zz",
                "中文",
                "文献研",
                "日文",
                "한글",
                "İX",
                "i\u{0307}x",
                "kelvin",
                "K",
                "ος",
                "οσα",
                "Σ",
                "🧪",
                "!",
                "++",
                "a-b/c_d",
                "\0",
                "firstterm secondterm",
                "two row",
                "TREE",
                "xqznonexistent🦄",
                "notfoundnotfound",
                "",
                "AND",
                "\"quote\"",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
            for text in &random_docs {
                let folded = text.to_lowercase();
                let chars = folded.chars().collect::<Vec<_>>();
                for start in [0, 3, 7, 13, 19, 31] {
                    for count in 1..=4 {
                        let term: String = chars.iter().skip(start).take(count).collect();
                        if !term.trim().is_empty() {
                            queries.push(term);
                        }
                    }
                }
            }
            let db = read_only_db(t.path())?;
            let g = super::super::generation(&db)?;
            assert!(state(&db)?.ready);
            let before = test_counters();
            for text in &queries {
                // Actual normal entry points, same projected corpus and exact
                // result DTOs. Error semantics also preserved (e.g. FTS NUL).
                outcome(
                    setting(false, || lib.search(text)),
                    with_test_capability(Some(cap), || lib.search(text)),
                );
                let q = SearchQuery {
                    text: text.clone(),
                    ..Default::default()
                };
                outcome(
                    setting(false, || lib.search_advanced(&q)),
                    with_test_capability(Some(cap), || lib.search_advanced(&q)),
                );
                outcome(
                    setting(false, || lib.search_page(text, None, 2)),
                    with_test_capability(Some(cap), || lib.search_page(text, None, 2)),
                );
                if let Ok(terms) = query_terms(text) {
                    if proves_absent(&db, &g, &terms) {
                        assert!(
                            search_rows(&db, &q, &terms, None, None, false, None)?.is_empty(),
                            "false negative {text:?}"
                        );
                    }
                }
            }
            assert!(
                test_counters().1 > before.1,
                "fixture must exercise actual no-hit skips"
            );
            let facet = SearchQuery {
                text: "中文".into(),
                tags: vec!["tag α".into()],
                collections: vec!["Research/中文".into()],
                creators: vec!["İstanbul".into()],
                kinds: vec![SearchKind::Note],
                ..Default::default()
            };
            outcome(
                setting(false, || lib.search_advanced(&facet)),
                with_test_capability(Some(cap), || lib.search_advanced(&facet)),
            );
            let bad = SearchQuery {
                text: "never-found-🦄".into(),
                tags: vec![" ".into()],
                ..Default::default()
            };
            outcome(
                setting(false, || lib.search_advanced(&bad)),
                with_test_capability(Some(cap), || lib.search_advanced(&bad)),
            );
            let too_many = SearchQuery {
                text: "never-found-🦄".into(),
                tags: vec!["x".into(); 65],
                ..Default::default()
            };
            outcome(
                setting(false, || lib.search_advanced(&too_many)),
                with_test_capability(Some(cap), || lib.search_advanced(&too_many)),
            );
            let bad_cursor = ListCursor {
                title: "x".into(),
                id: "not-a-uuid".into(),
            };
            outcome(
                setting(false, || {
                    lib.search_page("never-found-🦄", Some(&bad_cursor), 1)
                }),
                with_test_capability(Some(cap), || {
                    lib.search_page("never-found-🦄", Some(&bad_cursor), 1)
                }),
            );
            // Global mode must not change when a later cursor is exhausted.
            let mut cursor = None;
            loop {
                let old = setting(false, || lib.search_page("alpha", cursor.as_ref(), 1))?;
                let new = with_test_capability(Some(cap), || {
                    lib.search_page("alpha", cursor.as_ref(), 1)
                })?;
                assert_eq!(old, new);
                cursor = old.next;
                if cursor.is_none() {
                    break;
                }
            }
            Ok(())
        })
    }

    #[test]
    fn additive_v5_migration_pending_completion_deletion_and_rollback() -> Result<()> {
        each_capability(|_cap| -> Result<()> {
            let t = tempdir()?;
            let root = t.path();
            let mut lib = Library::open(root)?;
            let a = lib.create("metadata word")?;
            lib.add_note(&a, "fulltext 新研究 needle")?;
            let b = lib.create("second metadata")?;
            let expected = lib.search("needle")?;
            drop(lib);
            // Recreate exactly the previous schema's derived projection state:
            // remove only additive objects and set v5. Clean marker stays valid.
            let db = Connection::open(root.join("library.sqlite"))?;
            let old_generation = super::super::generation(&db)?.generation;
            drop_schema(&db)?;
            db.execute_batch("PRAGMA user_version=5;")?;
            drop(db);
            let reader = LibraryReader::open(root)?;
            assert_eq!(reader.search("needle")?, expected);
            let mut lib = Library::open(root)?;
            assert!(
                lib.last_index_refresh().fast_path,
                "migration must preserve base projection"
            );
            let db = read_only_db(root)?;
            assert_eq!(super::super::generation(&db)?.generation, old_generation);
            assert_eq!(state(&db)?.generation, old_generation);
            drop(db);
            assert_eq!(lib.search("needle")?, expected);
            lib.delete(&b)?;
            lib.verify_index()?;
            lib.restore_revision(&b, 1)?;
            lib.verify_index()?;
            lib.rebuild_index()?;
            lib.verify_index()?;
            drop(lib);
            // Missing derived DB: real metadata-ready reader, no false complete claim.
            fs::remove_file(root.join("library.sqlite"))?;
            let mut lib = Library::open_metadata_ready(root)?;
            assert!(lib.index_status()?.pending > 0);
            let before = test_counters();
            assert!(lib.search("absent🦄")?.is_empty());
            assert_eq!(test_counters(), before);
            assert!(lib.search("needle")?.is_empty());
            while lib.index_status()?.pending > 0 {
                lib.complete_index_step(1)?;
            }
            assert_eq!(lib.search("needle")?, expected);
            lib.verify_index()?;
            // Explicit aborted derived transaction cannot publish its new bits
            // and generation, and an untracked SQL folded update invalidates.
            let db = Connection::open(root.join("library.sqlite"))?;
            let g = super::super::generation(&db)?;
            {
                let tx = db.unchecked_transaction()?;
                let mut writer = Writer::begin(&tx, false)?;
                writer.observe("aborted");
                writer.finish(&tx, "aborted-generation", 0)?;
                tx.execute(
                    "UPDATE index_generation SET generation='aborted-generation' WHERE singleton=1",
                    [],
                )?;
                // dropped => rollback
            }
            assert_eq!(state(&db)?.generation, g.generation);
            db.execute("UPDATE search_docs SET folded=folded||' untracked🦄' WHERE unit_id=?1 AND kind='metadata'",[&a])?;
            assert!(!state(&db)?.ready);
            assert!(!proves_absent(&db, &g, &["untracked🦄".into()]));
            drop(db);
            // A real edit recovers the optional certificate from actual folded rows.
            lib.set_title(&a, "updated metadata")?;
            lib.verify_index()?;
            assert!(lib.search("updated metadata")?.iter().any(|x| x.id == a));
            Ok(())
        })
    }

    #[test]
    fn corrupt_missing_blocks_fail_open_to_oracle_and_verify_subset() -> Result<()> {
        each_capability(|cap| -> Result<()> {
            let t = tempdir()?;
            let lib_root = t.path();
            let mut lib = Library::open(lib_root)?;
            lib.create("alpha source")?;
            lib.verify_index()?;
            let db = Connection::open(lib_root.join("library.sqlite"))?;
            let g = super::super::generation(&db)?;
            db.execute("DELETE FROM search_negative_blocks WHERE block=0", [])?;
            assert!(!proves_absent(&db, &g, &["z".into()]));
            outcome(
                setting(false, || lib.search("z")),
                with_test_capability(Some(cap), || lib.search("z")),
            );
            assert!(lib.verify_index().is_err());
            drop(db);
            lib.rebuild_index()?;
            lib.verify_index()?;
            let db = Connection::open(lib_root.join("library.sqlite"))?;
            let g = super::super::generation(&db)?;
            db.execute(
                "UPDATE search_negative_blocks SET digest=zeroblob(32) WHERE block=0",
                [],
            )?;
            assert!(!proves_absent(&db, &g, &["z".into()]));
            assert!(lib.verify_index().is_err());
            // Simulate a maintenance bug producing a checksum-consistent
            // missing bit. Explicit verify must detect the missing subset.
            let zero = vec![0u8; SMALL];
            store_block(&db, cap, 0, &zero)?;
            assert!(lib.verify_index().is_err());
            drop(db);
            lib.rebuild_index()?;
            lib.verify_index()?;
            Ok(())
        })
    }

    #[test]
    fn exact_lite_capability_switch_saturation_domain_and_unknown_format() -> Result<()> {
        let td = tempdir()?;
        let root = td.path();
        let (id, generation_after_seed) = setting(true, || -> Result<_> {
            let mut lib = Library::open(root)?;
            let id = lib.create("one ordinary source")?;
            lib.add_note(&id, "abx evidence 中文")?;
            lib.add_note(&id, "ybc results 🧪")?;
            lib.verify_index()?;
            let db = read_only_db(root)?;
            let g = super::super::generation(&db)?;
            assert_eq!(state(&db)?.format, FORMAT_FULL);
            assert_eq!(
                db.query_row("SELECT count(*) FROM search_negative_blocks", [], |r| r
                    .get::<_, i64>(0))?,
                BLOCKS as i64
            );
            // Both short grams occur but no exact abc trigram occurs.
            assert!(proves_absent(&db, &g, &["abc".into()]));
            let q = SearchQuery {
                text: "abc".into(),
                ..Default::default()
            };
            assert!(search_rows(&db, &q, &["abc".into()], None, None, false, None)?.is_empty());
            Ok((id, g.generation))
        })?;

        lite(|| -> Result<()> {
            let mut lib = Library::open(root)?;
            assert!(
                lib.last_index_refresh().fast_path,
                "capability switch must not rebuild authority or full-text projection"
            );
            let db = Connection::open(root.join("library.sqlite"))?;
            let g = super::super::generation(&db)?;
            assert_eq!(g.generation, generation_after_seed);
            assert_eq!(state(&db)?.format, FORMAT_LITE);
            let (blocks, bytes): (i64, i64) = db.query_row(
                "SELECT count(*),sum(length(bits)) FROM search_negative_blocks",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            assert_eq!((blocks, bytes), (2, 8224));
            assert!(proves_absent(&db, &g, &["zzzzbenchnotpresent".into()]));
            assert!(
                !proves_absent(&db, &g, &["abc".into()]),
                "lite positive constituent bigrams must fall back, not claim absence"
            );
            assert!(lib.search("abc")?.is_empty());
            assert_eq!(lib.search("abx")?[0].id, id);
            outcome(
                setting(false, || lib.search_page("zzzzbenchnotpresent", None, 10)),
                lite(|| lib.search_page("zzzzbenchnotpresent", None, 10)),
            );
            // Full/legacy reader rejects a lite state and cannot use missing
            // trigrams as zeros. Same actual query falls back.
            assert!(!setting(true, || proves_absent(
                &db,
                &g,
                &["zzzzbenchnotpresent".into()]
            )));
            outcome(
                setting(false, || lib.search("abx")),
                setting(true, || lib.search("abx")),
            );
            // A malformed format switch without a proper rebuild cannot
            // reinterpret domain-separated block digests.
            db.execute(
                "UPDATE search_negative_state SET format=1 WHERE singleton=1",
                [],
            )?;
            assert!(!setting(true, || proves_absent(&db, &g, &["zz".into()])));
            assert!(lib.verify_index().is_err());
            db.execute(
                "UPDATE search_negative_state SET format=2 WHERE singleton=1",
                [],
            )?;
            lib.verify_index()?;
            // Missing required bigram row fails open. A genuine ordinary edit
            // touching that block triggers the exact folded-scan repair.
            db.execute("DELETE FROM search_negative_blocks WHERE block=1", [])?;
            assert!(!proves_absent(&db, &g, &["zz".into()]));
            assert!(lib.verify_index().is_err());
            drop(db);
            lib.set_title(&id, "changed xy novel phrase")?;
            lib.verify_index()?;
            let db = read_only_db(root)?;
            assert_eq!(state(&db)?.format, FORMAT_LITE);
            assert_eq!(
                db.query_row("SELECT count(*) FROM search_negative_blocks", [], |r| r
                    .get::<_, i64>(0))?,
                2
            );
            drop(db);
            // Same live writer changing requested capability must rebuild
            // exactly from actual folded rows, not OR incompatible prefixes.
            setting(true, || -> Result<()> {
                lib.add_note(&id, "full mode native edit")?;
                lib.verify_index()?;
                let db = read_only_db(root)?;
                let g = super::super::generation(&db)?;
                assert_eq!(state(&db)?.format, FORMAT_FULL);
                assert_eq!(
                    db.query_row("SELECT count(*) FROM search_negative_blocks", [], |r| r
                        .get::<_, i64>(0))?,
                    BLOCKS as i64
                );
                assert!(!lite(|| proves_absent(&db, &g, &["zz".into()])));
                Ok(())
            })?;
            lib.add_note(&id, "lite mode native edit")?;
            lib.verify_index()?;
            let exact = lib.search("full mode native edit")?;
            let db = Connection::open(root.join("library.sqlite"))?;
            assert_eq!(state(&db)?.format, FORMAT_LITE);
            db.execute(
                "UPDATE search_negative_state SET format=999 WHERE singleton=1",
                [],
            )?;
            let g = super::super::generation(&db)?;
            assert!(!proves_absent(&db, &g, &["zz".into()]));
            assert!(lib.verify_index().is_err());
            assert_eq!(lib.search("full mode native edit")?, exact);
            drop(db);
            drop(lib);
            // Unknown optional format is repaired on writable open only.
            let lib = Library::open(root)?;
            assert!(lib.last_index_refresh().fast_path);
            assert_eq!(lib.search("full mode native edit")?, exact);
            lib.verify_index()?;
            let db = read_only_db(root)?;
            assert_eq!(state(&db)?.format, FORMAT_LITE);
            assert_eq!(
                db.query_row("SELECT count(*) FROM search_negative_blocks", [], |r| r
                    .get::<_, i64>(0))?,
                2
            );
            Ok(())
        })?;
        // A writable switch back to v19-compatible full format reconstructs
        // the previously unrepresented exact trigrams, from actual rows.
        setting(true, || -> Result<()> {
            let lib = Library::open(root)?;
            assert!(lib.last_index_refresh().fast_path);
            assert_eq!(lib.search("lite mode native edit")?[0].id, id);
            lib.verify_index()?;
            let db = read_only_db(root)?;
            assert_eq!(state(&db)?.format, FORMAT_FULL);
            assert_eq!(
                db.query_row("SELECT count(*) FROM search_negative_blocks", [], |r| r
                    .get::<_, i64>(0))?,
                BLOCKS as i64
            );
            Ok(())
        })
    }

    #[test]
    fn wal_reader_proof_is_bound_to_same_snapshot_as_mode_and_literal() -> Result<()> {
        each_capability(|_cap| -> Result<()> {
            let t = tempdir()?;
            let mut writer = Library::open(t.path())?;
            let id = writer.create("original")?;
            let reader = read_only_db(t.path())?;
            with_search_snapshot(&reader, |snapshot| -> Result<()> {
                let g = super::super::generation(snapshot)?;
                assert!(proves_absent(snapshot, &g, &["🦄newphrase".into()]));
                writer.add_note(&id, "🦄newphrase")?;
                // Old WAL reader snapshot cannot observe the new generation.
                assert_eq!(super::super::generation(snapshot)?.generation, g.generation);
                assert!(choose_rows(
                    snapshot,
                    &SearchQuery {
                        text: "🦄newphrase".into(),
                        ..Default::default()
                    },
                    None,
                    true
                )?
                .is_empty());
                Ok(())
            })?;
            assert_eq!(search_items(&reader, "🦄newphrase")?[0].id, id);
            assert_eq!(
                bounded_search(&reader, "🦄newphrase", None, 1)?.items[0].id,
                id
            );
            assert_eq!(
                search_hits(
                    &reader,
                    &SearchQuery {
                        text: "🦄newphrase".into(),
                        ..Default::default()
                    }
                )?[0]
                    .item_id,
                id
            );
            writer.verify_index()?;
            Ok(())
        })
    }
}
