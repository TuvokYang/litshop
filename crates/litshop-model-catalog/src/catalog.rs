use crate::types::*;
use anyhow::{ensure,Context,Result};
use rusqlite::{params,Connection,OpenFlags,OptionalExtension,Row,Transaction,TransactionBehavior,types::Type};
use serde_json::Value;
use std::{collections::BTreeSet,path::Path,time::Duration};

/// Combined candidate and tariff-row budget for one expanded reference view.
pub const MAX_REFERENCE_ROWS:usize=64;
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct CatalogReferenceOffer {
    pub provider:Provider,pub offer:Offer,pub prices:Vec<Price>,pub prices_truncated:bool,
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct CatalogReferencePage {
    pub catalog_version:u64,pub model:Option<Model>,pub ambiguous:bool,pub truncated:bool,
    pub offers:Vec<CatalogReferenceOffer>,
}

const APPLICATION_ID:i32=0x4c4d4331; // LMC1: never adopt a foreign SQLite DB.
const TABLES:&[&str]=&["catalog_meta","models","offers","prices","providers"];
const MODEL_COLUMNS:&str="id,vendor,name,family,context_window,max_input,max_output,description,capabilities_json,parameters_json,source_url";
const PROVIDER_COLUMNS:&str="id,name,base_url,protocol,currency,timezone,read_basis,source_url";
const OFFER_COLUMNS:&str="provider_id,api_model_id,model_id,context_override,input_override,output_override,capabilities_json,parameters_json,source_url";
const PRICE_COLUMNS:&str="id,provider_id,api_model_id,meter,rate_micros_per_million_tokens,context_min_tokens,context_max_tokens_exclusive,time_start_minute,time_end_minute,weekday_mask,source_url";
const SCHEMA:&str=r#"
CREATE TABLE catalog_meta (
    id INTEGER PRIMARY KEY CHECK(id=1),
    schema_version INTEGER NOT NULL CHECK(schema_version=1),
    catalog_version INTEGER NOT NULL CHECK(catalog_version>0),
    generated_at_ms INTEGER NOT NULL CHECK(generated_at_ms>0),
    source_url TEXT
) STRICT;
CREATE TABLE models (
    id TEXT PRIMARY KEY NOT NULL,
    vendor TEXT NOT NULL,
    name TEXT NOT NULL,
    family TEXT,
    context_window INTEGER CHECK(context_window>0),
    max_input INTEGER CHECK(max_input>0),
    max_output INTEGER CHECK(max_output>0),
    description TEXT,
    capabilities_json TEXT NOT NULL CHECK(json_valid(capabilities_json) AND json_type(capabilities_json)='object'),
    parameters_json TEXT NOT NULL CHECK(json_valid(parameters_json) AND json_type(parameters_json)='object'),
    source_url TEXT
) STRICT;
CREATE TABLE providers (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    base_url TEXT,
    protocol TEXT NOT NULL,
    currency TEXT,
    timezone TEXT,
    read_basis TEXT CHECK(read_basis IN ('fresh','inclusive')),
    source_url TEXT
) STRICT;
CREATE TABLE offers (
    provider_id TEXT NOT NULL REFERENCES providers(id),
    api_model_id TEXT NOT NULL COLLATE BINARY,
    model_id TEXT NOT NULL REFERENCES models(id),
    context_override INTEGER CHECK(context_override>0),
    input_override INTEGER CHECK(input_override>0),
    output_override INTEGER CHECK(output_override>0),
    capabilities_json TEXT NOT NULL CHECK(json_valid(capabilities_json) AND json_type(capabilities_json)='object'),
    parameters_json TEXT NOT NULL CHECK(json_valid(parameters_json) AND json_type(parameters_json)='object'),
    source_url TEXT,
    PRIMARY KEY(provider_id,api_model_id)
) STRICT;
CREATE INDEX offers_model_id ON offers(model_id);
CREATE INDEX offers_api_model_id ON offers(api_model_id);
CREATE TABLE prices (
    id TEXT PRIMARY KEY NOT NULL,
    provider_id TEXT NOT NULL,
    api_model_id TEXT NOT NULL,
    meter TEXT NOT NULL CHECK(meter IN ('input','output','cache_read','cache_write')),
    rate_micros_per_million_tokens INTEGER CHECK(rate_micros_per_million_tokens>=0),
    context_min_tokens INTEGER CHECK(context_min_tokens>=0),
    context_max_tokens_exclusive INTEGER CHECK(context_max_tokens_exclusive>0),
    time_start_minute INTEGER CHECK(time_start_minute>=0 AND time_start_minute<1440),
    time_end_minute INTEGER CHECK(time_end_minute>=0 AND time_end_minute<=1440),
    weekday_mask INTEGER CHECK(weekday_mask>0 AND weekday_mask<=127),
    source_url TEXT,
    FOREIGN KEY(provider_id,api_model_id) REFERENCES offers(provider_id,api_model_id),
    CHECK(context_max_tokens_exclusive IS NULL OR context_max_tokens_exclusive>COALESCE(context_min_tokens,0)),
    CHECK((time_start_minute IS NULL AND time_end_minute IS NULL) OR
          (time_start_minute IS NOT NULL AND time_end_minute IS NOT NULL AND time_start_minute<>time_end_minute))
) STRICT;
CREATE INDEX prices_offer_meter ON prices(provider_id,api_model_id,meter);
"#;

pub struct Catalog {
    conn:Connection,
    writable:bool,
}
fn table_names(conn:&Connection)->Result<BTreeSet<String>>{
    let mut s=conn.prepare("SELECT name FROM sqlite_master WHERE type='table' AND substr(name,1,7)<>'sqlite_'")?;
    let names=s.query_map([],|r|r.get::<_,String>(0))?.collect::<std::result::Result<BTreeSet<_>,_>>()?;
    Ok(names)
}
fn identify(conn:&Connection)->Result<()>{
    let application:i32=conn.pragma_query_value(None,"application_id",|row|row.get(0))?;
    let version:u32=conn.pragma_query_value(None,"user_version",|row|row.get(0))?;
    ensure!(application==APPLICATION_ID&&version==SCHEMA_VERSION,"Foreign or unsupported model catalog database");
    ensure!(table_names(conn)?==TABLES.iter().map(|s|s.to_string()).collect::<BTreeSet<_>>(),"Model catalog table set differs");
    let unexpected:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type IN ('view','trigger'))",[],|r|r.get(0))?;
    ensure!(!unexpected,"Model catalog contains an unexpected view or trigger");
    // Ensure the declared schema can actually be queried. Never silently
    // re-create a missing/different table in an existing device database.
    for (table,columns) in [("models",MODEL_COLUMNS),("providers",PROVIDER_COLUMNS),("offers",OFFER_COLUMNS),("prices",PRICE_COLUMNS)]{
        conn.prepare(&format!("SELECT {columns} FROM {table} LIMIT 0"))?;
    }
    conn.prepare("SELECT schema_version,catalog_version,generated_at_ms,source_url FROM catalog_meta WHERE id=1")?;
    Ok(())
}
fn setup(conn:&Connection)->Result<()>{
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.pragma_update(None,"foreign_keys","ON")?;
    conn.pragma_update(None,"trusted_schema","OFF")?;
    Ok(())
}
fn meta(conn:&Connection)->Result<Option<CatalogMeta>>{
    let value=conn.query_row("SELECT schema_version,catalog_version,generated_at_ms,source_url FROM catalog_meta WHERE id=1",[],|r|{
        Ok(CatalogMeta{schema_version:r.get(0)?,catalog_version:r.get(1)?,generated_at_ms:r.get(2)?,source_url:r.get(3)?})
    }).optional()?;
    if let Some(m)=&value{m.validate()?}
    Ok(value)
}
fn ensure_empty_rows(conn:&Connection)->Result<()>{
    for table in ["models","providers","offers","prices"]{
        let any:bool=conn.query_row(&format!("SELECT EXISTS(SELECT 1 FROM {table} LIMIT 1)"),[],|r|r.get(0))?;
        ensure!(!any,"Catalog has rows without committed metadata; refusing to initialize");
    }
    Ok(())
}
fn json(row:&Row,index:usize)->rusqlite::Result<Value>{
    let source:String=row.get(index)?;
    serde_json::from_str(&source).map_err(|err|rusqlite::Error::FromSqlConversionFailure(index,Type::Text,Box::new(err)))
}
fn enum_failure(index:usize)->rusqlite::Error{
    rusqlite::Error::FromSqlConversionFailure(index,Type::Text,Box::new(std::io::Error::other("Invalid catalog enum value")))
}
fn model_row(r:&Row)->rusqlite::Result<Model>{
    Ok(Model{id:r.get(0)?,vendor:r.get(1)?,name:r.get(2)?,family:r.get(3)?,context_window:r.get(4)?,
        max_input:r.get(5)?,max_output:r.get(6)?,description:r.get(7)?,capabilities:json(r,8)?,
        parameters:json(r,9)?,source_url:r.get(10)?})
}
fn provider_row(r:&Row)->rusqlite::Result<Provider>{
    let read_basis=r.get::<_,Option<String>>(6)?.map(|s|ReadTokenBasis::parse(&s).map_err(|_|enum_failure(6))).transpose()?;
    Ok(Provider{id:r.get(0)?,name:r.get(1)?,base_url:r.get(2)?,protocol:r.get(3)?,
        currency:r.get(4)?,timezone:r.get(5)?,read_basis,source_url:r.get(7)?})
}
fn offer_row(r:&Row)->rusqlite::Result<Offer>{
    Ok(Offer{provider_id:r.get(0)?,api_model_id:r.get(1)?,model_id:r.get(2)?,
        context_override:r.get(3)?,input_override:r.get(4)?,output_override:r.get(5)?,
        capabilities:json(r,6)?,parameters:json(r,7)?,source_url:r.get(8)?})
}
fn price_row(r:&Row)->rusqlite::Result<Price>{
    let meter=PriceMeter::parse(&r.get::<_,String>(3)?).map_err(|_|enum_failure(3))?;
    Ok(Price{id:r.get(0)?,provider_id:r.get(1)?,api_model_id:r.get(2)?,meter,
        rate_micros_per_million_tokens:r.get(4)?,context_min_tokens:r.get(5)?,context_max_tokens_exclusive:r.get(6)?,
        time_start_minute:r.get(7)?,time_end_minute:r.get(8)?,weekday_mask:r.get(9)?,source_url:r.get(10)?})
}
fn bounded_rows<T,P,F>(conn:&Connection,sql:&str,p:P,limit:usize,map:F)->Result<Vec<T>>
where P:rusqlite::Params,F:FnMut(&Row)->rusqlite::Result<T>{
    let mut stmt=conn.prepare(sql)?;
    let mut output=Vec::new();
    // Stop on the first row beyond the bound; a corrupted external database
    // must not cause an unbounded in-memory result.
    for row in stmt.query_map(p,map)?{
        ensure!(output.len()<limit,"Catalog query exceeds row limit");
        output.push(row?);
    }
    Ok(output)
}
fn models(conn:&Connection)->Result<Vec<Model>>{
    bounded_rows(conn,&format!("SELECT {MODEL_COLUMNS} FROM models ORDER BY id LIMIT {}",MAX_MODELS+1),[],MAX_MODELS,model_row)
}
fn providers(conn:&Connection)->Result<Vec<Provider>>{
    bounded_rows(conn,&format!("SELECT {PROVIDER_COLUMNS} FROM providers ORDER BY id LIMIT {}",MAX_PROVIDERS+1),[],MAX_PROVIDERS,provider_row)
}
fn offers(conn:&Connection)->Result<Vec<Offer>>{
    bounded_rows(conn,&format!("SELECT {OFFER_COLUMNS} FROM offers ORDER BY provider_id,api_model_id LIMIT {}",MAX_OFFERS+1),[],MAX_OFFERS,offer_row)
}
fn prices(conn:&Connection)->Result<Vec<Price>>{
    bounded_rows(conn,&format!("SELECT {PRICE_COLUMNS} FROM prices ORDER BY id LIMIT {}",MAX_PRICES+1),[],MAX_PRICES,price_row)
}
fn exact_model(conn:&Connection,id:&str)->Result<Option<Model>>{
    let value=conn.query_row(&format!("SELECT {MODEL_COLUMNS} FROM models WHERE id=?1 COLLATE BINARY"),params![id],model_row).optional()?;
    if let Some(m)=&value{m.validate()?}Ok(value)
}

impl Catalog{
    /// Explicit writable local catalog open. Initializes schema only for a
    /// truly empty SQLite database; never silently adopts unrelated data.
    pub fn open(path:impl AsRef<Path>)->Result<Self>{
        let path=path.as_ref();
        ensure!(!path.as_os_str().is_empty()&&path!=Path::new(":memory:"),"Catalog requires a durable local file path");
        let mut conn=Connection::open_with_flags(path,OpenFlags::SQLITE_OPEN_READ_WRITE|OpenFlags::SQLITE_OPEN_CREATE|OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
        setup(&conn)?;
        {
            let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let application:i32=tx.pragma_query_value(None,"application_id",|r|r.get(0))?;
            let version:u32=tx.pragma_query_value(None,"user_version",|r|r.get(0))?;
            let schema_empty:bool=tx.query_row("SELECT NOT EXISTS(SELECT 1 FROM sqlite_master WHERE substr(name,1,7)<>'sqlite_')",[],|r|r.get(0))?;
            if application==0&&version==0&&schema_empty{
                tx.execute_batch(SCHEMA)?;
                tx.pragma_update(None,"application_id",APPLICATION_ID)?;
                tx.pragma_update(None,"user_version",SCHEMA_VERSION)?;
            }
            identify(&tx)?;
            tx.commit()?;
        }
        let mode:String=conn.query_row("PRAGMA journal_mode=WAL",[],|r|r.get(0))?;
        ensure!(mode.eq_ignore_ascii_case("wal"),"Catalog durable journal mode unavailable");
        conn.pragma_update(None,"synchronous","FULL")?;
        Ok(Self{conn,writable:true})
    }
    /// Explicit device-local first-run bootstrap. The bundled official seed
    /// is loaded only for an empty catalog; existing (including newer remote)
    /// versions are not overwritten, migrated or silently downgraded.
    pub fn open_seeded(path:impl AsRef<Path>)->Result<Self>{
        let mut catalog=Self::open(path)?;
        if catalog.meta()?.is_none(){
            let bytes=include_bytes!("../data/catalog-v1.json");
            ensure!(bytes.len()<=MAX_CATALOG_BYTES,"Bundled model catalog exceeds byte limit");
            let document:CatalogDocument=serde_json::from_slice(bytes).context("Invalid bundled model catalog")?;
            catalog.initialize_if_empty(&document)?;
        }
        Ok(catalog)
    }
    /// Immutable bundled reference for an explicitly reviewed read-only host
    /// whose device catalog does not yet exist. No filesystem or network I/O;
    /// a caller must not use this to conceal a corrupt existing catalog.
    pub fn bundled_reference()->Result<Self>{
        let bytes=include_bytes!("../data/catalog-v1.json");
        ensure!(bytes.len()<=MAX_CATALOG_BYTES,"Bundled model catalog exceeds byte limit");
        let document:CatalogDocument=serde_json::from_slice(bytes).context("Invalid bundled model catalog")?;
        document.validate()?;
        let mut conn=Connection::open_in_memory()?;
        setup(&conn)?;
        {
            let tx=conn.transaction()?;
            tx.execute_batch(SCHEMA)?;
            tx.pragma_update(None,"application_id",APPLICATION_ID)?;
            tx.pragma_update(None,"user_version",SCHEMA_VERSION)?;
            identify(&tx)?;
            write_snapshot(&tx,&document)?;
            tx.commit()?;
        }
        conn.pragma_update(None,"query_only","ON")?;
        Ok(Self{conn,writable:false})
    }
    /// Read-only metadata lookup: does not create an absent catalog, initialize
    /// or migrate an existing DB, or configure a provider/network connection.
    pub fn open_existing(path:impl AsRef<Path>)->Result<Self>{
        let conn=Connection::open_with_flags(path.as_ref(),OpenFlags::SQLITE_OPEN_READ_ONLY|OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
        setup(&conn)?;identify(&conn)?;
        conn.pragma_update(None,"query_only","ON")?;
        Ok(Self{conn,writable:false})
    }
    pub fn meta(&self)->Result<Option<CatalogMeta>>{meta(&self.conn)}
    pub fn list_models(&self)->Result<Vec<Model>>{
        let tx=self.conn.unchecked_transaction()?;
        if meta(&tx)?.is_none(){ensure_empty_rows(&tx)?;tx.commit()?;return Ok(vec![])}
        let rows=models(&tx)?;
        for row in &rows{row.validate()?}
        tx.commit()?;Ok(rows)
    }
    pub fn list_providers(&self)->Result<Vec<Provider>>{
        let tx=self.conn.unchecked_transaction()?;
        if meta(&tx)?.is_none(){ensure_empty_rows(&tx)?;tx.commit()?;return Ok(vec![])}
        let rows=providers(&tx)?;
        for row in &rows{row.validate()?}
        tx.commit()?;Ok(rows)
    }
    pub fn list_offers(&self)->Result<Vec<Offer>>{
        let tx=self.conn.unchecked_transaction()?;
        if meta(&tx)?.is_none(){ensure_empty_rows(&tx)?;tx.commit()?;return Ok(vec![])}
        let rows=offers(&tx)?;
        for row in &rows{row.validate()?}
        tx.commit()?;Ok(rows)
    }
    pub fn offers_for_provider(&self,provider_id:&str)->Result<Vec<Offer>>{
        stable_id(provider_id)?;
        let tx=self.conn.unchecked_transaction()?;
        if meta(&tx)?.is_none(){ensure_empty_rows(&tx)?;tx.commit()?;return Ok(vec![])}
        let rows=bounded_rows(&tx,&format!("SELECT {OFFER_COLUMNS} FROM offers WHERE provider_id=?1 COLLATE BINARY ORDER BY api_model_id LIMIT {}",MAX_OFFERS+1),params![provider_id],MAX_OFFERS,offer_row)?;
        for row in &rows{row.validate()?}tx.commit()?;Ok(rows)
    }
    pub fn offers_for_model(&self,model_id:&str)->Result<Vec<Offer>>{
        stable_id(model_id)?;
        let tx=self.conn.unchecked_transaction()?;
        if meta(&tx)?.is_none(){ensure_empty_rows(&tx)?;tx.commit()?;return Ok(vec![])}
        let rows=bounded_rows(&tx,&format!("SELECT {OFFER_COLUMNS} FROM offers WHERE model_id=?1 COLLATE BINARY ORDER BY provider_id,api_model_id LIMIT {}",MAX_OFFERS+1),params![model_id],MAX_OFFERS,offer_row)?;
        for row in &rows{row.validate()?}tx.commit()?;Ok(rows)
    }
    /// Bounded ordinary metadata search; exact resolution below never uses
    /// this fuzzy presentation lookup. All SQL inputs remain bound values.
    pub fn search_models(&self,query:&str,limit:usize)->Result<Vec<Model>>{
        ensure!(query.len()<=128&&!query.chars().any(char::is_control)&&(1..=256).contains(&limit),"Invalid catalog query budget");
        let tx=self.conn.unchecked_transaction()?;
        if meta(&tx)?.is_none(){ensure_empty_rows(&tx)?;tx.commit()?;return Ok(vec![])}
        let rows=bounded_rows(&tx,&format!("SELECT {MODEL_COLUMNS} FROM models WHERE instr(lower(id),lower(?1))>0 OR instr(lower(name),lower(?1))>0 OR instr(lower(vendor),lower(?1))>0 ORDER BY name COLLATE NOCASE,id LIMIT ?2"),params![query,limit],limit,model_row)?;
        for row in &rows{row.validate()?}tx.commit()?;Ok(rows)
    }
    /// Exact reviewed provider identity + exact case-sensitive API model ID.
    /// The offer, intrinsic model, provider and tariffs come from the same
    /// SQLite read transaction, never mixed old/new snapshot revisions.
    pub fn resolve(&self,provider_id:&str,api_model_id:&str)->Result<Option<ModelOverview>>{
        stable_id(provider_id)?;exact_api_id(api_model_id)?;
        let tx=self.conn.unchecked_transaction()?;
        if meta(&tx)?.is_none(){ensure_empty_rows(&tx)?;tx.commit()?;return Ok(None)}
        let offer=tx.query_row(&format!("SELECT {OFFER_COLUMNS} FROM offers WHERE provider_id=?1 COLLATE BINARY AND api_model_id=?2 COLLATE BINARY"),
            params![provider_id,api_model_id],offer_row).optional()?;
        let Some(offer)=offer else{tx.commit()?;return Ok(None)};
        let model=exact_model(&tx,&offer.model_id)?.context("Catalog offer model missing")?;
        let provider=tx.query_row(&format!("SELECT {PROVIDER_COLUMNS} FROM providers WHERE id=?1 COLLATE BINARY"),params![provider_id],provider_row)?;
        let bound=MAX_PRICES_PER_METER*4;
        let prices=bounded_rows(&tx,&format!("SELECT {PRICE_COLUMNS} FROM prices WHERE provider_id=?1 COLLATE BINARY AND api_model_id=?2 COLLATE BINARY ORDER BY meter,id LIMIT {}",bound+1),params![provider_id,api_model_id],bound,price_row)?;
        let overview=ModelOverview{model,provider,offer,prices};overview.validate()?;
        tx.commit()?;Ok(Some(overview))
    }
    /// Unbound ACP public model names may disclose only intrinsic specs if
    /// they identify exactly one canonical model. Never collapse provider
    /// offers, price, currency or endpoint into an inferred deployment.
    pub fn resolve_unique_model(&self,api_model_id:&str)->Result<Option<Model>>{
        exact_api_id(api_model_id)?;
        let tx=self.conn.unchecked_transaction()?;
        if meta(&tx)?.is_none(){ensure_empty_rows(&tx)?;tx.commit()?;return Ok(None)}
        let ids=bounded_rows(&tx,"SELECT id FROM models WHERE id=?1 COLLATE BINARY UNION SELECT model_id FROM offers WHERE api_model_id=?1 COLLATE BINARY LIMIT 2",
            params![api_model_id],2,|r|r.get::<_,String>(0))?;
        let model=if ids.len()==1{exact_model(&tx,&ids[0])?}else{None};
        tx.commit()?;Ok(model)
    }
    /// Read-only candidate offers for the exact public API model selector.
    /// Distinct canonical matches are ambiguous, never provider guesses.
    /// One read transaction; all rendered rows are individually validated.
    /// A capped partial tariff list is for display only, never costing.
    pub fn reference_candidates(&self,api_model_id:&str,limit:usize)->Result<Option<CatalogReferencePage>>{
        exact_api_id(api_model_id)?;
        ensure!((1..=MAX_REFERENCE_ROWS).contains(&limit),"Invalid catalog reference row budget");
        let tx=self.conn.unchecked_transaction()?;
        let Some(meta)=meta(&tx)? else{ensure_empty_rows(&tx)?;tx.commit()?;return Ok(None)};
        let ids=bounded_rows(&tx,"SELECT id FROM models WHERE id=?1 COLLATE BINARY UNION SELECT model_id FROM offers WHERE api_model_id=?1 COLLATE BINARY LIMIT 2",
            params![api_model_id],2,|r|r.get::<_,String>(0))?;
        if ids.is_empty(){tx.commit()?;return Ok(None)}
        if ids.len()!=1{tx.commit()?;return Ok(Some(CatalogReferencePage{catalog_version:meta.catalog_version,model:None,ambiguous:true,truncated:false,offers:vec![]}))}
        let model=exact_model(&tx,&ids[0])?.context("Catalog model missing")?;
        let mut offers=bounded_rows(&tx,&format!("SELECT {OFFER_COLUMNS} FROM offers WHERE api_model_id=?1 COLLATE BINARY AND model_id=?2 COLLATE BINARY ORDER BY provider_id LIMIT ?3"),
            params![api_model_id,&model.id,(limit+1) as i64],limit+1,offer_row)?;
        let mut truncated=offers.len()>limit;offers.truncate(limit);
        // Reserve one row for each candidate before projecting any tariff.
        let mut remaining=limit-offers.len();let mut references=Vec::new();
        for offer in offers{
            let provider=tx.query_row(&format!("SELECT {PROVIDER_COLUMNS} FROM providers WHERE id=?1 COLLATE BINARY"),params![&offer.provider_id],provider_row)?;
            let (prices,more)=if remaining>0{
                // Validate the complete bounded exact offer tariff set before
                // keeping its visible prefix, including overlap validation.
                let bound=MAX_PRICES_PER_METER*4;
                let prices=bounded_rows(&tx,&format!("SELECT {PRICE_COLUMNS} FROM prices WHERE provider_id=?1 COLLATE BINARY AND api_model_id=?2 COLLATE BINARY ORDER BY meter,id LIMIT {}",bound+1),
                    params![&offer.provider_id,api_model_id],bound,price_row)?;
                let more=prices.len()>remaining;
                (prices,more)
            }else{
                let exists=tx.query_row("SELECT EXISTS(SELECT 1 FROM prices WHERE provider_id=?1 COLLATE BINARY AND api_model_id=?2 COLLATE BINARY)",params![&offer.provider_id,api_model_id],|r|r.get::<_,bool>(0))?;
                (vec![],exists)
            };
            let mut overview=ModelOverview{model:model.clone(),provider,offer,prices};overview.validate()?;
            overview.prices.truncate(remaining);remaining-=overview.prices.len();
            truncated|=more;
            references.push(CatalogReferenceOffer{provider:overview.provider,offer:overview.offer,prices:overview.prices,prices_truncated:more});
        }
        tx.commit()?;
        Ok(Some(CatalogReferencePage{catalog_version:meta.catalog_version,model:Some(model),ambiguous:false,truncated,offers:references}))
    }
    /// Complete typed committed image in deterministic identity order; no
    /// separate sidecar or partial DB generation is authoritative.
    pub fn snapshot(&self)->Result<Option<CatalogDocument>>{
        let tx=self.conn.unchecked_transaction()?;
        let Some(meta)=meta(&tx)? else{ensure_empty_rows(&tx)?;tx.commit()?;return Ok(None)};
        let document=CatalogDocument{meta,models:models(&tx)?,providers:providers(&tx)?,offers:offers(&tx)?,prices:prices(&tx)?};
        document.validate()?;tx.commit()?;Ok(Some(document))
    }
    /// Atomic compare-and-replace of one fully validated catalog snapshot.
    /// None expects an uninitialized catalog; Some(v) expects that exact
    /// committed version. No downgrade, repeat or partial row application.
    pub fn apply_snapshot(&mut self,expected_version:Option<u64>,document:&CatalogDocument)->Result<()>{
        ensure!(self.writable,"Catalog opened read-only");
        document.validate()?;
        let tx=self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current=meta(&tx)?.map(|m|m.catalog_version);
        ensure!(current==expected_version,"Catalog version changed; review the update again");
        ensure!(current.is_none_or(|v|document.meta.catalog_version>v),"Catalog update is not a newer source version");
        if current.is_none(){ensure_empty_rows(&tx)?;}
        write_snapshot(&tx,document)?;
        tx.commit()?;Ok(())
    }
    /// Explicit first-run seed installation. Once a committed version exists,
    /// even an older bundled seed never replaces or downgrades it.
    pub fn initialize_if_empty(&mut self,document:&CatalogDocument)->Result<bool>{
        ensure!(self.writable,"Catalog opened read-only");
        let tx=self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if meta(&tx)?.is_some(){tx.commit()?;return Ok(false)}
        ensure_empty_rows(&tx)?;
        document.validate()?;
        write_snapshot(&tx,document)?;
        tx.commit()?;Ok(true)
    }
}
fn write_snapshot(tx:&Transaction<'_>,d:&CatalogDocument)->Result<()>{
    tx.execute_batch("DELETE FROM prices; DELETE FROM offers; DELETE FROM providers; DELETE FROM models; DELETE FROM catalog_meta;")?;
    {
        let mut s=tx.prepare(&format!("INSERT INTO models({MODEL_COLUMNS}) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)"))?;
        for m in &d.models{
            s.execute(params![m.id,m.vendor,m.name,m.family,m.context_window,m.max_input,m.max_output,m.description,
                serde_json::to_string(&m.capabilities)?,serde_json::to_string(&m.parameters)?,m.source_url])?;
        }
    }
    {
        let mut s=tx.prepare(&format!("INSERT INTO providers({PROVIDER_COLUMNS}) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)"))?;
        for p in &d.providers{
            s.execute(params![p.id,p.name,p.base_url,p.protocol,p.currency,p.timezone,p.read_basis.map(ReadTokenBasis::as_str),p.source_url])?;
        }
    }
    {
        let mut s=tx.prepare(&format!("INSERT INTO offers({OFFER_COLUMNS}) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)"))?;
        for o in &d.offers{
            s.execute(params![o.provider_id,o.api_model_id,o.model_id,o.context_override,o.input_override,o.output_override,
                serde_json::to_string(&o.capabilities)?,serde_json::to_string(&o.parameters)?,o.source_url])?;
        }
    }
    {
        let mut s=tx.prepare(&format!("INSERT INTO prices({PRICE_COLUMNS}) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)"))?;
        for p in &d.prices{
            s.execute(params![p.id,p.provider_id,p.api_model_id,p.meter.as_str(),p.rate_micros_per_million_tokens,
                p.context_min_tokens,p.context_max_tokens_exclusive,p.time_start_minute,p.time_end_minute,p.weekday_mask,p.source_url])?;
        }
    }
    tx.execute("INSERT INTO catalog_meta(id,schema_version,catalog_version,generated_at_ms,source_url) VALUES(1,?1,?2,?3,?4)",
        params![d.meta.schema_version,d.meta.catalog_version,d.meta.generated_at_ms,d.meta.source_url])?;
    Ok(())
}

#[cfg(test)]
mod tests{
    #[test]
    fn exact_gemini_seed_separates_ordinary_and_long_decode_shared_context()->Result<()> {
        let catalog=Catalog::bundled_reference()?;
        for id in ["gemini-4-carbon","gemini-4-neon","gemini-helium"]{
            let actual=catalog.resolve("google",id)?.context("Exact Gemini seed missing")?;
            assert_eq!(actual.model.context_window,Some(1_048_576));assert_eq!(actual.model.max_output,Some(1_048_576));
            for limits in [reference_output_limits(&actual.model,None),reference_output_limits(&actual.model,Some(&actual.offer))]{
                assert_eq!(limits.ordinary,Some(65_536));assert_eq!(limits.long_decode,Some(LongDecodeOutputReference{
                    default_max_output_tokens:65_536,conditional_max_output_tokens:1_048_576,shared_context_tokens:Some(1_048_576)}));
            }
            let mut narrower=actual.offer.clone();narrower.output_override=Some(32_768);
            assert_eq!(reference_output_limits(&actual.model,Some(&narrower)),ReferenceOutputLimits{ordinary:Some(32_768),long_decode:None});
            let mut invalid=actual.model.clone();invalid.parameters.as_object_mut().unwrap().remove("default_max_output");
            assert_eq!(reference_output_limits(&invalid,None),ReferenceOutputLimits{ordinary:None,long_decode:None});
            let mut invalid=actual.model.clone();invalid.parameters["max_output_requires_long_decode"]=serde_json::json!("true");
            assert_eq!(reference_output_limits(&invalid,None),ReferenceOutputLimits{ordinary:None,long_decode:None});
            let mut incomplete=actual.model.clone();incomplete.parameters.as_object_mut().unwrap().remove("max_output_requires_long_decode");
            assert_eq!(reference_output_limits(&incomplete,None),ReferenceOutputLimits{ordinary:Some(65_536),long_decode:None});
            incomplete.parameters["max_output_requires_long_decode"]=serde_json::json!(false);
            assert_eq!(reference_output_limits(&incomplete,None),ReferenceOutputLimits{ordinary:Some(65_536),long_decode:None});
            incomplete.parameters["default_max_output"]=serde_json::json!("65536");
            assert_eq!(reference_output_limits(&incomplete,None),ReferenceOutputLimits{ordinary:None,long_decode:None});
            incomplete.parameters["default_max_output"]=serde_json::json!(2_000_000);
            assert_eq!(reference_output_limits(&incomplete,None),ReferenceOutputLimits{ordinary:None,long_decode:None});
        }
        let everyday=catalog.resolve("openai","gpt-6.3-astra")?.unwrap();
        assert_eq!(reference_output_limits(&everyday.model,Some(&everyday.offer)),ReferenceOutputLimits{ordinary:everyday.max_output(),long_decode:None});
        Ok(())
    }
    #[test]
    fn exact_reference_candidates_do_not_guess_or_exceed_combined_budget()->Result<()> {
        let td=tempfile::tempdir()?;let path=td.path().join("refs.sqlite3");
        let mut db=Catalog::open(&path)?;let initial=fixture(1);
        db.apply_snapshot(None,&initial)?;
        let full=db.reference_candidates("Vendor/Model-V1",MAX_REFERENCE_ROWS)?.unwrap();
        assert_eq!(full.model.as_ref().unwrap().id,"canonical-v1");assert_eq!(full.offers.len(),2);
        assert!(!full.ambiguous&&!full.truncated);assert_eq!(full.catalog_version,1);
        assert!(db.reference_candidates("vendor/model-v1",64)?.is_none());
        let tiny=db.reference_candidates("Vendor/Model-V1",1)?.unwrap();assert_eq!(tiny.offers.len(),1);assert!(tiny.truncated);assert!(tiny.offers[0].prices.is_empty());
        assert!(db.reference_candidates("Vendor/Model-V1",65).is_err());
        let mut next=fixture(2);let mut other=next.models[0].clone();other.id="other-canonical".into();next.models.push(other);next.offers[1].model_id="other-canonical".into();db.apply_snapshot(Some(1),&next)?;
        let ambiguous=db.reference_candidates("Vendor/Model-V1",64)?.unwrap();
        assert!(ambiguous.ambiguous&&ambiguous.model.is_none()&&ambiguous.offers.is_empty());
        Ok(())
    }
    #[test]
    fn bundled_reference_has_real_catalog_but_rejects_mutation()->Result<()> {
        let mut reference=Catalog::bundled_reference()?;
        let document=reference.snapshot()?.expect("bundled catalog");
        assert!(!document.models.is_empty()&&!document.offers.is_empty());
        assert!(reference.resolve(&document.offers[0].provider_id,&document.offers[0].api_model_id)?.is_some());
        let mut update=document.clone();update.meta.catalog_version+=1;
        assert!(reference.apply_snapshot(Some(document.meta.catalog_version),&update).is_err());
        assert_eq!(reference.snapshot()?.as_ref(),Some(&document));
        Ok(())
    }
    use super::*;
    use serde_json::json;
    fn fixture(version:u64)->CatalogDocument{
        let model=Model{id:"canonical-v1".into(),vendor:"Independent model vendor".into(),name:"Research Model".into(),family:Some("Research".into()),
            context_window:Some(128_000),max_input:None,max_output:Some(16_000),description:None,
            capabilities:json!({"text_input":true,"pdf_input":null}),parameters:json!({"temperature":null}),source_url:Some("https://vendor.example/models".into())};
        let provider=|id:&str,basis|Provider{id:id.into(),name:format!("{id} provider"),base_url:Some(format!("https://{id}.example/v1")),protocol:"openai_responses".into(),
            currency:Some("USD".into()),timezone:Some("UTC".into()),read_basis:Some(basis),source_url:Some(format!("https://{id}.example/docs"))};
        let offer=|id:&str,override_context|Offer{provider_id:id.into(),api_model_id:"Vendor/Model-V1".into(),model_id:model.id.clone(),
            context_override:override_context,input_override:None,output_override:None,
            capabilities:json!({"text_input":true}),parameters:json!({}),source_url:None};
        let price=|id:&str,meter,rate|Price{id:id.into(),provider_id:"alpha-api".into(),api_model_id:"Vendor/Model-V1".into(),meter,
            rate_micros_per_million_tokens:rate,context_min_tokens:None,context_max_tokens_exclusive:None,time_start_minute:None,time_end_minute:None,weekday_mask:None,
            source_url:Some("https://alpha-api.example/pricing".into())};
        CatalogDocument{meta:CatalogMeta{schema_version:1,catalog_version:version,generated_at_ms:1000+version,source_url:None},
            models:vec![model.clone()],providers:vec![provider("alpha-api",ReadTokenBasis::Inclusive),provider("zeta-api",ReadTokenBasis::Fresh)],
            offers:vec![offer("alpha-api",Some(96_000)),offer("zeta-api",None)],
            prices:vec![price("fresh-input",PriceMeter::Input,Some(123_456)),price("unknown-output",PriceMeter::Output,None),price("free-cache",PriceMeter::CacheRead,Some(0))]}
    }
    #[test]
    fn actual_catalog_exact_readonly_lookup_and_nullable_fixed_point()->Result<()>{
        let td=tempfile::tempdir()?;let path=td.path().join("model-catalog.sqlite3");
        assert!(Catalog::open_existing(&path).is_err());assert!(!path.exists());
        let mut writer=Catalog::open(&path)?;
        assert_eq!(writer.meta()?,None);assert!(writer.snapshot()?.is_none());
        let first=fixture(1);first.validate()?;
        assert!(writer.initialize_if_empty(&first)?);
        assert!(!writer.initialize_if_empty(&fixture(2))?);
        let mut reader=Catalog::open_existing(&path)?;
        assert_eq!(reader.meta()?.unwrap().catalog_version,1);
        assert!(reader.apply_snapshot(Some(1),&fixture(2)).is_err());
        let exact=reader.resolve("alpha-api","Vendor/Model-V1")?.unwrap();
        assert_eq!(exact.model.vendor,"Independent model vendor");
        assert_eq!(exact.provider.id,"alpha-api");
        assert_eq!(exact.context_window(),Some(96_000));assert_eq!(exact.max_input(),None);assert_eq!(exact.max_output(),Some(16_000));
        assert_eq!(exact.provider.read_basis,Some(ReadTokenBasis::Inclusive));
        assert_eq!(exact.prices.iter().find(|p|p.meter==PriceMeter::Input).unwrap().rate_micros_per_million_tokens,Some(123_456));
        assert_eq!(exact.prices.iter().find(|p|p.meter==PriceMeter::Output).unwrap().rate_micros_per_million_tokens,None);
        assert_eq!(exact.prices.iter().find(|p|p.meter==PriceMeter::CacheRead).unwrap().rate_micros_per_million_tokens,Some(0));
        let null_kind:String=reader.conn.query_row("SELECT typeof(rate_micros_per_million_tokens) FROM prices WHERE id='unknown-output'",[],|r|r.get(0))?;
        let zero_kind:String=reader.conn.query_row("SELECT typeof(rate_micros_per_million_tokens) FROM prices WHERE id='free-cache'",[],|r|r.get(0))?;
        assert_eq!(null_kind,"null");assert_eq!(zero_kind,"integer");
        assert!(reader.resolve("alpha-api","Vendor/model-v1")?.is_none());
        assert!(reader.resolve("canonical-v1","Vendor/Model-V1")?.is_none()); // vendor/model != provider
        assert_eq!(reader.resolve_unique_model("Vendor/Model-V1")?,Some(first.models[0].clone()));
        assert_eq!(reader.resolve_unique_model("canonical-v1")?,Some(first.models[0].clone()));
        assert_eq!(reader.offers_for_model("canonical-v1")?.len(),2);
        assert_eq!(reader.offers_for_provider("alpha-api")?.len(),1);
        assert_eq!(reader.search_models("research",10)?.len(),1);
        assert!(reader.search_models("' OR 1=1 --",10)?.is_empty());
        let mut second=fixture(2);let mut other=second.models[0].clone();
        other.id="other-canonical".into();other.vendor="Other vendor".into();second.models.push(other);
        second.offers[1].model_id="other-canonical".into();
        writer.apply_snapshot(Some(1),&second)?;
        assert_eq!(reader.meta()?.unwrap().catalog_version,2);
        assert!(reader.resolve_unique_model("Vendor/Model-V1")?.is_none());
        assert_eq!(reader.resolve("zeta-api","Vendor/Model-V1")?.unwrap().model.id,"other-canonical");
        assert_eq!(reader.resolve("alpha-api","Vendor/Model-V1")?.unwrap().model.id,"canonical-v1");
        drop(reader);drop(writer);
        assert_eq!(Catalog::open_existing(&path)?.snapshot()?.unwrap().meta.catalog_version,2);
        Ok(())
    }
    #[test]
    fn transaction_rejects_stale_downgrade_and_invalid_snapshot_without_mutation()->Result<()>{
        let td=tempfile::tempdir()?;let path=td.path().join("catalog.sqlite3");
        let mut a=Catalog::open(&path)?;let mut b=Catalog::open(&path)?;
        a.apply_snapshot(None,&fixture(1))?;
        let before=a.snapshot()?.unwrap();
        assert!(b.apply_snapshot(None,&fixture(2)).is_err());
        assert!(b.apply_snapshot(Some(1),&fixture(1)).is_err());
        let mut invalid=fixture(2);invalid.offers[0].model_id="missing".into();
        assert!(b.apply_snapshot(Some(1),&invalid).is_err());assert_eq!(a.snapshot()?,Some(before.clone()));
        invalid=fixture(2);invalid.prices.push(invalid.prices[0].clone());
        assert!(b.apply_snapshot(Some(1),&invalid).is_err());
        invalid=fixture(2);invalid.models[0].max_output=Some(200_000);
        assert!(b.apply_snapshot(Some(1),&invalid).is_err());
        invalid=fixture(2);invalid.providers[0].base_url=Some("https://user:password@example.invalid/v1".into());
        assert!(b.apply_snapshot(Some(1),&invalid).is_err());
        invalid=fixture(2);invalid.models[0].capabilities=json!({"text_input":"maybe"});
        assert!(b.apply_snapshot(Some(1),&invalid).is_err());
        invalid=fixture(2);invalid.offers[0].parameters=json!({"api_key":"fixture-must-not-persist"});
        assert!(b.apply_snapshot(Some(1),&invalid).is_err());
        assert_eq!(a.snapshot()?,Some(before));
        b.apply_snapshot(Some(1),&fixture(2))?;
        assert!(a.apply_snapshot(Some(1),&fixture(3)).is_err());
        assert_eq!(Catalog::open_existing(&path)?.meta()?.unwrap().catalog_version,2);
        Ok(())
    }
    #[test]
    fn tariff_dimensions_are_nonoverlapping_half_open_and_unknown_is_not_zero()->Result<()>{
        let mut d=fixture(1);
        let baseline=d.prices.remove(0);
        let rule=|id:&str,start,end,days,min,max,rate|Price{id:id.into(),time_start_minute:start,time_end_minute:end,
            weekday_mask:days,context_min_tokens:min,context_max_tokens_exclusive:max,rate_micros_per_million_tokens:rate,..baseline.clone()};
        // A Monday overnight range and a Tuesday overnight range do not
        // overlap because the mask describes the query's local weekday.
        d.prices.push(rule("overnight-mon",Some(1380),Some(60),Some(1),None,Some(100_000),Some(1)));
        d.prices.push(rule("overnight-tue",Some(1380),Some(60),Some(2),None,Some(100_000),None));
        d.prices.push(rule("mon-day",Some(60),Some(1380),Some(1),None,Some(100_000),Some(0)));
        d.prices.push(rule("mon-large",None,None,Some(1),Some(100_000),None,Some(2)));
        d.validate()?;
        d.prices.push(rule("ambiguous",Some(0),Some(30),Some(1),None,Some(50_000),None));
        assert!(d.validate().is_err());d.prices.pop();
        d.providers[0].timezone=None;assert!(d.validate().is_err());
        Ok(())
    }
    #[test]
    fn refuses_foreign_sqlite_and_symbolic_link_without_rewriting()->Result<()>{
        let td=tempfile::tempdir()?;let foreign=td.path().join("foreign.sqlite3");
        {let c=Connection::open(&foreign)?;c.execute_batch("CREATE TABLE sqlitex(value TEXT); INSERT INTO sqlitex VALUES('retain');")?;}
        assert!(Catalog::open(&foreign).is_err());
        let c=Connection::open(&foreign)?;
        assert_eq!(c.query_row("SELECT value FROM sqlitex",[],|r|r.get::<_,String>(0))?,"retain");
        assert_eq!(table_names(&c)?,BTreeSet::from(["sqlitex".into()]));drop(c);
        #[cfg(unix)]{
            let path=td.path().join("catalog.sqlite3");let mut c=Catalog::open(&path)?;c.apply_snapshot(None,&fixture(1))?;drop(c);
            let alias=td.path().join("alias.sqlite3");std::os::unix::fs::symlink(&path,&alias)?;
            assert!(Catalog::open_existing(&alias).is_err());
            assert!(Catalog::open(&alias).is_err());
            assert_eq!(Catalog::open_existing(&path)?.meta()?.unwrap().catalog_version,1);
        }
        Ok(())
    }
    #[test]
    fn actual_official_seed_bootstrap_never_overwrites_newer_catalog()->Result<()>{
        let td=tempfile::tempdir()?;let path=td.path().join("model-catalog.sqlite3");
        let mut first=Catalog::open_seeded(&path)?;
        let seeded=first.snapshot()?.context("Bundled catalog was not installed")?;
        seeded.validate()?;
        let included:CatalogDocument=serde_json::from_slice(include_bytes!("../data/catalog-v1.json"))?;
        assert_eq!(seeded.meta,included.meta);
        assert_eq!(seeded.models.len(),included.models.len());
        assert_eq!(seeded.providers.len(),included.providers.len());
        assert_eq!(seeded.offers.len(),included.offers.len());
        assert_eq!(seeded.prices.len(),included.prices.len());
        assert!(seeded.prices.iter().any(|p|p.rate_micros_per_million_tokens.is_none()));
        assert!(seeded.prices.iter().any(|p|p.rate_micros_per_million_tokens.is_some()));
        let offer=&seeded.offers[0];
        let resolved=first.resolve(&offer.provider_id,&offer.api_model_id)?.unwrap();
        assert_eq!(resolved.offer,*offer);
        let mut newer=seeded.clone();newer.meta.catalog_version+=1;
        first.apply_snapshot(Some(seeded.meta.catalog_version),&newer)?;
        drop(first);
        let reopened=Catalog::open_seeded(&path)?;
        assert_eq!(reopened.snapshot()?,Some(newer));
        println!("Official bundled catalog: {} models, {} providers, {} exact offers, {} tariff rows",
            seeded.models.len(),seeded.providers.len(),seeded.offers.len(),seeded.prices.len());
        Ok(())
    }

}
