//! Durable, asynchronous bibliographic checking. The immutable literature
//! manifests are authority; this device-local DB is a derived result queue,
//! never a source of metadata edits or execution/network authorization.
use super::*;
use rusqlite::{OpenFlags,OptionalExtension,TransactionBehavior,params};
use std::sync::{Arc,atomic::{AtomicBool,AtomicU8,Ordering},mpsc};
use std::time::{Duration,Instant,SystemTime,UNIX_EPOCH};
const DB:&str="literature-validation.sqlite3";
const APP_ID:i64=0x4c565131; // LVQ1
const SCHEMA:i64=2;
mod research_lane;
pub use research_lane::*;
const LEASE_MS:i64=120_000;
const MAX_ATTEMPTS:u32=3;
const SCAN_BATCH:usize=16;
const MAX_HTML_EVIDENCE_BYTES:u64=2*1024*1024;
const MAX_REPORT_BYTES:usize=32*1024;
const MAX_METADATA_FIELD:usize=512;
const MAX_AUTHOR_BYTES:usize=2048;
const RUN_BATCH:usize=4;

#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum ValidationState{Pending,Running,Verified,Suspicious,Unverifiable}
impl ValidationState{
    fn wire(self)->&'static str{match self{Self::Pending=>"pending",Self::Running=>"running",Self::Verified=>"verified",Self::Suspicious=>"suspicious",Self::Unverifiable=>"unverifiable"}}
    fn parse(v:&str)->Result<Self>{Ok(match v{"pending"=>Self::Pending,"running"=>Self::Running,"verified"=>Self::Verified,"suspicious"=>Self::Suspicious,"unverifiable"=>Self::Unverifiable,_=>bail!("Invalid validation state")})}
}
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
pub struct ValidationKey{pub unit_id:String,pub revision:u64,pub manifest_sha256:String}
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize,Default)]
pub struct CitationFields{pub doi:Option<String>,pub title:Option<String>,pub authors:Vec<String>,pub year:Option<u16>,pub publication:Option<String>,pub url:Option<String>}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum CitationField{Doi,Title,Authors,Year,Publication,Url,AttachmentIntegrity}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum CheckResult{Match,Conflict,Missing,Malformed,NotChecked}
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
pub struct Finding{pub field:CitationField,pub result:CheckResult,pub evidence:usize}
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="snake_case")]
pub enum ValidationEvidence{
    LocalMetadata{fields:CitationFields},
    OriginalHtml{attachment_id:String,version:u64,sha256:String,fields:CitationFields},
    OriginalUnavailable{attachment_id:String,version:u64,sha256:String,reason:String},
    /// Recorded only from an independently authorized, trusted host adapter.
    /// A URL/DOI in local metadata is not such a source.
    Official{provider:String,url:String,receipt_sha256:String,retrieved_unix_ms:i64,fields:CitationFields},
}
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
pub struct ValidationReport{
    pub state:ValidationState,pub reason:String,pub evidence:Vec<ValidationEvidence>,pub findings:Vec<Finding>,
}
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
pub struct ValidationStatus{pub key:ValidationKey,pub state:ValidationState,pub attempts:u32,pub updated_unix_ms:Option<i64>,pub report:Option<ValidationReport>}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum ValidationWorkerState{Starting,Active,Unavailable,Stopped,Paused}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct CitationQuery{pub key:ValidationKey,pub fields:CitationFields}
/// Host-only connector seam. The caller, NOT this queue or the model, is
/// responsible for binding an approved verifier, exact network route and
/// official receipt. No network implementation is installed by default.
/// A future coordinator injects one long-lived verifier instance for a single
/// reviewed library scope, not one task/agent per bibliographic work item.
/// Implementations are bounded/cooperative and must not fetch without their
/// independent authorization. Only a source with a verified receipt may be
/// supplied as OfficialCitationEvidence.
pub trait ReviewedCitationVerifier:Send+Sync{
    fn verify(&self,query:&CitationQuery,current:&dyn Fn()->bool)->Result<Option<OfficialCitationEvidence>>;
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct OfficialCitationEvidence{pub key:ValidationKey,pub provider:String,pub url:String,pub receipt_sha256:String,pub retrieved_unix_ms:i64,pub fields:CitationFields}
fn now()->i64{SystemTime::now().duration_since(UNIX_EPOCH).map(|d|i64::try_from(d.as_millis()).unwrap_or(i64::MAX)).unwrap_or(0)}
fn digest(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))}
fn bounded(s:&str)->Option<String>{let s=s.trim();(!s.is_empty()&&s.len()<=MAX_METADATA_FIELD&&!s.chars().any(char::is_control)).then(||s.to_owned())}
/// Only a definite bibliographic year, not a prefix of a range, approximate
/// statement or malformed date. Unsupported date syntax stays unknown.
fn year(s:&str)->Option<u16>{
    let s=s.trim();if !matches!(s.len(),4|7|10){return None}
    let p=s.split('-').collect::<Vec<_>>();
    if !(1..=3).contains(&p.len())||p[0].len()!=4||p.iter().any(|x|!x.bytes().all(|b|b.is_ascii_digit()))||p.iter().skip(1).any(|x|x.len()!=2){return None}
    let y=p[0].parse::<u16>().ok().filter(|v|(1000..=2999).contains(v))?;
    if p.len()>=2{let m=p[1].parse::<u8>().ok().filter(|v|(1..=12).contains(v))?;if p.len()==3{
        let max=match m{2 if y%4==0&&(y%100!=0||y%400==0)=>29,2=>28,4|6|9|11=>30,_=>31};
        p[2].parse::<u8>().ok().filter(|v|(1..=max).contains(v))?;
    }}
    Some(y)
}
fn clean(s:&str)->String{s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()}
fn authors(a:&[String])->Vec<String>{
    // A shortened list is not the article's complete authorship evidence.
    if a.len()>32||a.iter().map(|v|v.len()).sum::<usize>()>MAX_AUTHOR_BYTES{return vec![];}
    a.iter().map(|v|bounded(v)).collect::<Option<Vec<_>>>().unwrap_or_default()
}
fn current_manifest(root:&Path,id:&str)->Result<(UnitManifest,ValidationKey)>{
    let (m,sha)=index::load_current_digest(root,id,None)?;
    let key=ValidationKey{unit_id:m.id.clone(),revision:m.revision,manifest_sha256:sha};Ok((m,key))
}
fn current_key(root:&Path,key:&ValidationKey)->bool{current_manifest(root,&key.unit_id).is_ok_and(|(m,k)|!m.deleted&&k==*key)}
fn local_fields(m:&UnitManifest)->CitationFields{CitationFields{
    doi:m.metadata.doi.as_deref().and_then(identifier::normalize_doi),title:bounded(&m.title),authors:authors(&m.metadata.creators),
    year:m.metadata.date.as_deref().and_then(year),publication:m.metadata.publication.as_deref().and_then(bounded),url:m.metadata.url.as_deref().and_then(safe_url),
}}
fn finding(f:&mut Vec<Finding>,field:CitationField,result:CheckResult,evidence:usize){f.push(Finding{field,result,evidence});}
fn safe_url(s:&str)->Option<String>{
    let raw=bounded(s)?;let mut u=url::Url::parse(&raw).ok()?;
    if !matches!(u.scheme(),"http"|"https")||u.host_str().is_none()||!u.username().is_empty()||u.password().is_some(){return None;}
    // Query parameters and fragments can contain signed download tokens. A
    // bibliographic receipt needs only the safe locator, never credentials.
    u.set_query(None);u.set_fragment(None);bounded(u.as_str())
}
fn official_url(s:&str)->bool{url::Url::parse(s).is_ok_and(|u|u.scheme()=="https"&&u.host_str().is_some()&&u.username().is_empty()&&u.password().is_none()&&u.query().is_none()&&u.fragment().is_none())}
fn checked_fields(f:&CitationFields)->bool{f.doi.as_ref().is_none_or(|x|identifier::normalize_doi(x).as_deref()==Some(x))&&
    [&f.title,&f.publication,&f.url].into_iter().all(|x|x.as_deref().is_none_or(|s|bounded(s).is_some()))&&f.url.as_deref().is_none_or(|u|safe_url(u).as_deref()==Some(u))&&f.authors.len()<=32&&f.authors.iter().map(|s|s.len()).sum::<usize>()<=MAX_AUTHOR_BYTES&&f.authors.iter().all(|s|bounded(s).is_some())&&f.year.is_none_or(|y|(1000..=2999).contains(&y))}
fn pair<T:PartialEq>(a:Option<T>,b:Option<T>)->CheckResult{match(a,b){(Some(a),Some(b))if a==b=>CheckResult::Match,(Some(_),Some(_))=>CheckResult::Conflict,_=>CheckResult::Missing}}
fn compare(local:&CitationFields,observed:&CitationFields,f:&mut Vec<Finding>,i:usize,official:bool){
    let doi=pair(local.doi.as_deref(),observed.doi.as_deref());finding(f,CitationField::Doi,doi,i);
    // Generic HTML title/author metadata may describe a landing page. Only
    // compare identity-dependent fields if its DOI matches the article; an
    // independently reviewed official record has an explicit query binding.
    if doi!=CheckResult::Match&&!official{return;}
    finding(f,CitationField::Title,pair(local.title.as_deref().map(clean),observed.title.as_deref().map(clean)),i);
    let author_list=|v:&[String]|(!v.is_empty()).then(||v.iter().map(|a|clean(a)).collect::<Vec<_>>());
    finding(f,CitationField::Authors,pair(author_list(&local.authors),author_list(&observed.authors)),i);
    finding(f,CitationField::Year,pair(local.year,observed.year),i);
    // PublicationMetadata.publisher != journal/venue. Do not compare it as
    // the publication title from generic HTML metadata.
    if official{finding(f,CitationField::Publication,pair(local.publication.as_deref().map(clean),observed.publication.as_deref().map(clean)),i);}
}
fn local_report(root:&Path,m:&UnitManifest,key:&ValidationKey,verifier:Option<&dyn ReviewedCitationVerifier>,live:&dyn Fn()->bool)->Result<ValidationReport>{
    ensure!(live(),"Validation stopped");
    let local=local_fields(m);let mut evidence=vec![ValidationEvidence::LocalMetadata{fields:local.clone()}];let mut findings=vec![];
    if m.metadata.doi.as_deref().is_some_and(|s|!s.trim().is_empty())&&local.doi.is_none(){finding(&mut findings,CitationField::Doi,CheckResult::Malformed,0)}else if local.doi.is_none(){finding(&mut findings,CitationField::Doi,CheckResult::Missing,0)};
    for (field,missing) in [(CitationField::Title,local.title.is_none()),(CitationField::Authors,local.authors.is_empty()),(CitationField::Year,local.year.is_none()),(CitationField::Publication,local.publication.is_none())]{if missing{finding(&mut findings,field,CheckResult::Missing,0);}}
    if let Some(raw)=m.metadata.url.as_deref(){if bounded(raw).is_none()||local.url.is_none(){finding(&mut findings,CitationField::Url,CheckResult::NotChecked,0)}else if let Some(url)=local.url.as_deref(){if let Ok(u)=url::Url::parse(url){if matches!(u.host_str(),Some("doi.org"|"dx.doi.org")){
        let from_url=identifier::normalize_doi(url);if from_url.is_none()||local.doi.as_ref().zip(from_url.as_ref()).is_some_and(|(a,b)|a!=b){finding(&mut findings,CitationField::Url,CheckResult::Conflict,0);}
    }}}}
    let mut observed=0usize;
    for a in m.attachments.iter().filter(|a|a.media_type.split(';').next().is_some_and(|v|v.eq_ignore_ascii_case("text/html")||v.eq_ignore_ascii_case("application/xhtml+xml"))||Path::new(&a.file_name).extension().and_then(|s|s.to_str()).is_some_and(|v|["html","htm","xhtml","xht"].iter().any(|x|v.eq_ignore_ascii_case(x)))){
        if observed>=2{break;}observed+=1;ensure!(live(),"Validation stopped");
        let unavailable=|reason:&str|ValidationEvidence::OriginalUnavailable{attachment_id:a.id.clone(),version:a.version,sha256:a.sha256.clone(),reason:reason.into()};
        let i=evidence.len();
        if a.size>MAX_HTML_EVIDENCE_BYTES{evidence.push(unavailable("local_html_evidence_budget"));continue;}
        let unit=root.join("units").join(&m.id);
        let bytes=match read_unit_bytes(&unit,&a.relative_path,MAX_HTML_EVIDENCE_BYTES){Ok(b)=>b,Err(_)=>{evidence.push(unavailable("original_unavailable"));continue;}};
        ensure!(live(),"Validation stopped");
        if bytes.len() as u64!=a.size||hex::encode(Sha256::digest(&bytes))!=a.sha256{evidence.push(unavailable("original_checksum_mismatch"));finding(&mut findings,CitationField::AttachmentIntegrity,CheckResult::Conflict,i);continue;}
        let doc=match litshop_publication::parse_html(&bytes){Ok(v)=>v,Err(_)=>{evidence.push(unavailable("native_html_metadata_unavailable"));continue;}};
        let meta=doc.metadata;let dois=meta.identifiers.iter().filter_map(|v|identifier::normalize_doi(v)).collect::<BTreeSet<_>>();
        let fields=CitationFields{doi:if dois.len()==1{dois.into_iter().next()}else{None},title:meta.title.as_deref().and_then(bounded),authors:authors(&meta.creators),year:meta.date.as_deref().and_then(year),publication:None,url:None};
        compare(&local,&fields,&mut findings,i,false);finding(&mut findings,CitationField::AttachmentIntegrity,CheckResult::Match,i);
        evidence.push(ValidationEvidence::OriginalHtml{attachment_id:a.id.clone(),version:a.version,sha256:a.sha256.clone(),fields});
    }
    // This first local worker has no PDF/office bibliographic metadata
    // extraction authority. Report the gap rather than claim it read content.
    if observed==0{for a in m.attachments.iter().take(2){evidence.push(ValidationEvidence::OriginalUnavailable{attachment_id:a.id.clone(),version:a.version,sha256:a.sha256.clone(),reason:"original_bibliography_extraction_not_supported".into()});}}
    let mut official_match=false;
    if let Some(verifier)=verifier{
        ensure!(live(),"Validation stopped");
        if let Some(v)=verifier.verify(&CitationQuery{key:key.clone(),fields:local.clone()},live)?{
            ensure!(live()&&v.key==*key&&bounded(&v.provider).is_some()&&v.url.len()<=MAX_METADATA_FIELD&&official_url(&v.url)&&digest(&v.receipt_sha256)&&v.retrieved_unix_ms>0&&v.retrieved_unix_ms<=now().saturating_add(60_000)&&checked_fields(&v.fields),"Invalid official verification receipt");
            let i=evidence.len();let start=findings.len();compare(&local,&v.fields,&mut findings,i,true);
            official_match=findings[start..].len()==5&&findings[start..].iter().all(|f|f.result==CheckResult::Match);
            evidence.push(ValidationEvidence::Official{provider:v.provider,url:v.url,receipt_sha256:v.receipt_sha256,retrieved_unix_ms:v.retrieved_unix_ms,fields:v.fields});
        }
    }
    let suspicious=findings.iter().any(|f|matches!(f.result,CheckResult::Conflict|CheckResult::Malformed));
    let (state,reason)=if suspicious{(ValidationState::Suspicious,"bibliographic_or_original_conflict")}else if official_match{(ValidationState::Verified,"reviewed_official_fields_match")}else{(ValidationState::Unverifiable,"independent_official_evidence_unavailable_or_incomplete")};
    Ok(ValidationReport{state,reason:reason.into(),evidence,findings})
}
fn terminal_unverified(reason:&str)->ValidationReport{ValidationReport{state:ValidationState::Unverifiable,reason:reason.into(),evidence:vec![],findings:vec![]}}
fn encode_report(r:&ValidationReport)->Result<String>{let raw=serde_json::to_string(r)?;ensure!(raw.len()<=MAX_REPORT_BYTES,"Validation report exceeds bound");Ok(raw)}
fn check_sidecars(root:&Path)->Result<()>{for suffix in ["","-wal","-shm","-journal"]{let name=format!("{DB}{suffix}");match fs::symlink_metadata(root.join(&name)){Ok(_)=>{checked_file(root,&name)?;},Err(e) if e.kind()==io::ErrorKind::NotFound=>{},Err(e)=>return Err(e.into())}}Ok(())}
fn identity(db:&Connection)->Result<()>{let a:i64=db.pragma_query_value(None,"application_id",|r|r.get(0))?;let v:i64=db.pragma_query_value(None,"user_version",|r|r.get(0))?;ensure!(a==APP_ID&&(v==SCHEMA||v==1),"Unknown validation database");let extras:i64=db.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type IN ('trigger','view') OR (type='table' AND name NOT IN ('validation_jobs','validation_control','research_validation_actors','research_validation_jobs'))",[],|r|r.get(0))?;ensure!(extras==0,"Unexpected validation schema");Ok(())}
fn open_db(root:&Path,write:bool)->Result<Connection>{
    check_sidecars(root)?;
    if write&&!root.join(DB).exists(){
        let mut opt=OpenOptions::new();opt.write(true).create_new(true);
        #[cfg(unix)] {use std::os::unix::fs::OpenOptionsExt;opt.mode(0o600);}
        match opt.open(root.join(DB)){Ok(f)=>{f.sync_all()?;sync_dir(root)?;},Err(e)if e.kind()==io::ErrorKind::AlreadyExists=>{},Err(e)=>return Err(e.into())}
        check_sidecars(root)?;
    }
    let mode=if write{OpenFlags::SQLITE_OPEN_READ_WRITE|OpenFlags::SQLITE_OPEN_CREATE}else{OpenFlags::SQLITE_OPEN_READ_ONLY};
    let mut db=Connection::open_with_flags(root.join(DB),mode|OpenFlags::SQLITE_OPEN_NOFOLLOW)?;db.busy_timeout(Duration::from_millis(200))?;
    db.pragma_update(None,"trusted_schema",false)?;
    if write{
        let a:i64=db.pragma_query_value(None,"application_id",|r|r.get(0))?;let v:i64=db.pragma_query_value(None,"user_version",|r|r.get(0))?;
        if a==0&&v==0{
            let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;let count:i64=tx.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name NOT LIKE 'sqlite_%'",[],|r|r.get(0))?;
            if count==0{tx.execute_batch("CREATE TABLE validation_jobs(unit_id TEXT NOT NULL, revision INTEGER NOT NULL CHECK(revision>0), manifest_sha256 TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('pending','running','verified','suspicious','unverifiable')), attempts INTEGER NOT NULL DEFAULT 0 CHECK(attempts>=0), due_ms INTEGER NOT NULL, updated_ms INTEGER NOT NULL, lease TEXT, lease_until_ms INTEGER, report TEXT, PRIMARY KEY(unit_id,revision,manifest_sha256), CHECK((state='running')=(lease IS NOT NULL AND lease_until_ms IS NOT NULL))); CREATE INDEX validation_due ON validation_jobs(state,due_ms,unit_id,revision); CREATE INDEX validation_lease ON validation_jobs(state,lease_until_ms); CREATE TABLE validation_control(singleton INTEGER PRIMARY KEY CHECK(singleton=1), paused INTEGER NOT NULL CHECK(paused IN (0,1))); INSERT INTO validation_control VALUES(1,0);")?;tx.pragma_update(None,"application_id",APP_ID)?;tx.pragma_update(None,"user_version",1i64)?;}
            else{identity(&tx)?;}tx.commit()?;
        }
        // v1 was device-local validation only. Add the research lane in an
        // atomic compatible migration; never change the old report rows.
        let old:i64=db.pragma_query_value(None,"user_version",|r|r.get(0))?;
        if old==1{let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let old:i64=tx.pragma_query_value(None,"user_version",|r|r.get(0))?;
            let app:i64=tx.pragma_query_value(None,"application_id",|r|r.get(0))?;
            ensure!(app==APP_ID,"Unknown validation database");
            if old==1{let extras:i64=tx.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type IN ('trigger','view') OR (type='table' AND name NOT IN ('validation_jobs','validation_control'))",[],|r|r.get(0))?;ensure!(extras==0,"Unexpected legacy validation schema");tx.execute_batch(research_lane::SCHEMA_SQL)?;tx.pragma_update(None,"user_version",SCHEMA)?;}else{identity(&tx)?;}tx.commit()?;
        }
        identity(&db)?;
        db.pragma_update(None,"journal_mode","WAL")?;db.pragma_update(None,"synchronous","FULL")?;
    }else{identity(&db)?;db.pragma_update(None,"query_only",true)?;}
    Ok(db)
}
struct Claim{key:ValidationKey,token:String,attempt:u32}
struct ValidationQueue{root:PathBuf,db:Connection}
impl ValidationQueue{
    fn open(root:&Path)->Result<Self>{let root=LibraryReader::open(root)?.root().to_owned();let db=open_db(&root,true)?;Ok(Self{root,db})}
    fn enqueue(&self,key:&ValidationKey)->Result<()>{
        validate_id(&key.unit_id)?;ensure!(key.revision>0&&digest(&key.manifest_sha256),"Invalid validation identity");let t=now();
        self.db.execute("INSERT OR IGNORE INTO validation_jobs(unit_id,revision,manifest_sha256,state,due_ms,updated_ms) VALUES(?1,?2,?3,'pending',?4,?4)",params![key.unit_id,key.revision,key.manifest_sha256,t])?;Ok(())
    }
    fn paused(&self)->Result<bool>{Ok(self.db.query_row("SELECT paused FROM validation_control WHERE singleton=1",[],|r|r.get(0))?)}
    fn set_paused(&self,paused:bool)->Result<()>{ensure!(self.db.execute("UPDATE validation_control SET paused=?1 WHERE singleton=1",[paused])?==1,"Validation control row missing");Ok(())}
    fn reconcile_id(&self,id:&str)->Result<()>{let (m,key)=current_manifest(&self.root,id)?;if !m.deleted&&!is_sealed_research_result(&m){self.enqueue(&key)?;}Ok(())}
    fn claim(&mut self,t:i64)->Result<Option<Claim>>{
        let tx=self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let paused:bool=tx.query_row("SELECT paused FROM validation_control WHERE singleton=1",[],|r|r.get(0))?;
        if paused{tx.commit()?;return Ok(None);}
        let exhausted=encode_report(&terminal_unverified("worker_retry_limit"))?;
        tx.execute("UPDATE validation_jobs SET state='unverifiable',lease=NULL,lease_until_ms=NULL,updated_ms=?1,report=?2 WHERE state='running' AND lease_until_ms<=?1 AND attempts>=?3",params![t,exhausted,MAX_ATTEMPTS])?;
        tx.execute("UPDATE validation_jobs SET state='pending',lease=NULL,lease_until_ms=NULL,due_ms=?1,updated_ms=?1 WHERE state='running' AND lease_until_ms<=?1 AND attempts<?2",params![t,MAX_ATTEMPTS])?;
        let row=tx.query_row("SELECT unit_id,revision,manifest_sha256,attempts FROM validation_jobs WHERE state='pending' AND due_ms<=?1 AND attempts<?2 ORDER BY due_ms,unit_id,revision LIMIT 1",params![t,MAX_ATTEMPTS],|r|Ok((ValidationKey{unit_id:r.get(0)?,revision:r.get(1)?,manifest_sha256:r.get(2)?},r.get::<_,u32>(3)?))).optional()?;
        let claim=if let Some((key,attempt))=row{let token=Uuid::new_v4().to_string();let changed=tx.execute("UPDATE validation_jobs SET state='running',attempts=attempts+1,lease=?4,lease_until_ms=?5,updated_ms=?6 WHERE unit_id=?1 AND revision=?2 AND manifest_sha256=?3 AND state='pending'",params![key.unit_id,key.revision,key.manifest_sha256,token,t.saturating_add(LEASE_MS),t])?;ensure!(changed==1,"Validation claim changed");Some(Claim{key,token,attempt:attempt+1})}else{None};tx.commit()?;Ok(claim)
    }
    fn live(&self,c:&Claim,t:i64)->bool{self.db.query_row("SELECT 1 FROM validation_jobs WHERE unit_id=?1 AND revision=?2 AND manifest_sha256=?3 AND lease=?4 AND state='running' AND lease_until_ms>?5",params![c.key.unit_id,c.key.revision,c.key.manifest_sha256,c.token,t],|r|r.get::<_,i64>(0)).is_ok()}
    fn complete(&self,c:&Claim,report:ValidationReport,t:i64)->Result<bool>{
        let report=if current_key(&self.root,&c.key){report}else{terminal_unverified("source_revision_superseded")};
        let raw=encode_report(&report)?;ensure!(!matches!(report.state,ValidationState::Pending|ValidationState::Running),"Validation result not terminal");
        let n=self.db.execute("UPDATE validation_jobs SET state=?6,report=?7,lease=NULL,lease_until_ms=NULL,updated_ms=?5 WHERE unit_id=?1 AND revision=?2 AND manifest_sha256=?3 AND lease=?4 AND state='running' AND lease_until_ms>?5",params![c.key.unit_id,c.key.revision,c.key.manifest_sha256,c.token,t,report.state.wire(),raw])?;Ok(n==1)
    }
    fn retry(&self,c:&Claim,t:i64)->Result<()> {
        if c.attempt>=MAX_ATTEMPTS{self.complete(c,terminal_unverified("worker_retry_limit"),t)?;return Ok(());}
        let due=t.saturating_add(1000i64.saturating_mul(1i64<<c.attempt));
        self.db.execute("UPDATE validation_jobs SET state='pending',lease=NULL,lease_until_ms=NULL,due_ms=?6,updated_ms=?5 WHERE unit_id=?1 AND revision=?2 AND manifest_sha256=?3 AND lease=?4 AND state='running' AND lease_until_ms>?5",params![c.key.unit_id,c.key.revision,c.key.manifest_sha256,c.token,t,due])?;Ok(())
    }
    fn release(&self,c:&Claim,t:i64)->Result<()>{
        // Cooperative owner pause/shutdown is not a failed validation attempt.
        self.db.execute("UPDATE validation_jobs SET state='pending',attempts=MAX(attempts-1,0),lease=NULL,lease_until_ms=NULL,due_ms=?5,updated_ms=?5 WHERE unit_id=?1 AND revision=?2 AND manifest_sha256=?3 AND lease=?4 AND state='running' AND lease_until_ms>?5",params![c.key.unit_id,c.key.revision,c.key.manifest_sha256,c.token,t])?;Ok(())
    }
    fn process_one(&mut self,verifier:Option<&dyn ReviewedCitationVerifier>,current:&dyn Fn()->bool)->Result<bool>{
        if !current(){return Ok(false)};let Some(c)=self.claim(now())? else{return Ok(false)};
        let result=(||{let (m,k)=current_manifest(&self.root,&c.key.unit_id)?;if m.deleted||k!=c.key||is_sealed_research_result(&m){return Ok(terminal_unverified("source_revision_superseded"));}
            local_report(&self.root,&m,&c.key,verifier,&||current()&&self.live(&c,now()))})();
        if !current(){self.release(&c,now())?;return Ok(true);}
        match result{Ok(v)=>{if self.complete(&c,v,now()).is_err(){self.retry(&c,now())?;}},Err(_)=>self.retry(&c,now())?}Ok(true)
    }
}
/// Read-only current-version projection. Historical or same-number divergent
/// branch results are never returned as evidence for the current unit.
pub(crate) fn current_status(root:&Path,id:&str)->Result<Option<ValidationStatus>>{
    let (m,key)=current_manifest(root,id)?;if m.deleted||is_sealed_research_result(&m){return Ok(None);}
    let pending=||->Result<Option<ValidationStatus>>{ensure!(current_key(root,&key),"Literature version changed during validation status lookup");Ok(Some(ValidationStatus{key:key.clone(),state:ValidationState::Pending,attempts:0,updated_unix_ms:None,report:None}))};
    match fs::symlink_metadata(root.join(DB)){Err(e)if e.kind()==io::ErrorKind::NotFound=>return pending(),Err(e)=>return Err(e.into()),Ok(m)if m.is_file()&&!m.file_type().is_symlink()&&m.len()==0=>return pending(),Ok(_)=>{}}
    let db=open_db(root,false)?;
    let row=db.query_row("SELECT state,attempts,updated_ms,report FROM validation_jobs WHERE unit_id=?1 AND revision=?2 AND manifest_sha256=?3",params![key.unit_id,key.revision,key.manifest_sha256],|r|Ok((r.get::<_,String>(0)?,r.get::<_,u32>(1)?,r.get::<_,i64>(2)?,r.get::<_,Option<String>>(3)?))).optional()?;
    let Some((state,attempts,t,raw))=row else{return pending()};let state=ValidationState::parse(&state)?;
    let report=raw.map(|v|->Result<ValidationReport>{ensure!(v.len()<=MAX_REPORT_BYTES,"Validation report exceeds bound");let r:ValidationReport=serde_json::from_str(&v)?;ensure!(r.state==state,"Validation report state inconsistent");Ok(r)}).transpose()?;
    ensure!(current_key(root,&key),"Literature version changed during validation status lookup");
    Ok(Some(ValidationStatus{key,state,attempts,updated_unix_ms:Some(t),report}))
}

/// Automatic device-local worker. Hints are nonblocking; an authoritative
/// scan repairs a lost/overflowed notification and crash after unit commit.
/// Only one local validation is active per writer, off its import/read lane.
struct Hint{id:String,revision:u64}
struct PauseCommand{paused:bool,ack:mpsc::SyncSender<Result<()>>}
pub(crate) struct ValidationWorker{
    tx:mpsc::SyncSender<Hint>,control:mpsc::SyncSender<PauseCommand>,stop:Arc<AtomicBool>,pause_requested:Arc<AtomicBool>,
    health:Arc<AtomicU8>,thread:Option<std::thread::JoinHandle<()>>,
}
impl ValidationWorker{
    pub(crate) fn start(root:PathBuf)->Option<Self>{
        let(tx,rx)=mpsc::sync_channel::<Hint>(128);let(control,controls)=mpsc::sync_channel::<PauseCommand>(4);
        let stop=Arc::new(AtomicBool::new(false));let pause_requested=Arc::new(AtomicBool::new(false));
        let health=Arc::new(AtomicU8::new(0));let s=stop.clone();let p=pause_requested.clone();let h=health.clone();
        let thread=std::thread::Builder::new().name("literature-validation".into()).spawn(move||{
            let current=||!s.load(Ordering::Acquire);let mut queue=None;let mut scan:Option<fs::ReadDir>=None;let mut next_scan=Instant::now();
            while current(){
                if queue.is_none(){match ValidationQueue::open(&root){Ok(q)=>{queue=Some(q);h.store(1,Ordering::Release)},Err(_)=>{h.store(2,Ordering::Release);while let Ok(c)=controls.try_recv(){let _=c.ack.try_send(Err(anyhow!("Validation database unavailable")));}let _=rx.recv_timeout(Duration::from_secs(2));continue;}}}
                let q=queue.as_mut().unwrap();
                while let Ok(command)=controls.try_recv(){let result=q.set_paused(command.paused);if result.is_ok(){p.store(command.paused,Ordering::Release);}let _=command.ack.try_send(result);}
                let slice_until=Instant::now()+Duration::from_millis(40);
                let observe=|hint:Hint|{if current()&&hint.revision>0{let _=q.reconcile_id(&hint.id);}};
                // Coalesce hints by reading authoritative current revision;
                // superseded intermediate revisions need no new task. Already
                // queued prior revisions retain their separate evidence keys.
                for _ in 0..SCAN_BATCH{if Instant::now()>=slice_until{break;}match rx.try_recv(){Ok(hint)=>observe(hint),_=>break,}}
                if scan.is_none()&&Instant::now()>=next_scan{scan=fs::read_dir(root.join("units")).ok();next_scan=Instant::now()+Duration::from_secs(60);}
                if let Some(it)=scan.as_mut(){let mut ended=false;for _ in 0..SCAN_BATCH{if !current()||Instant::now()>=slice_until{break;}match it.next(){Some(Ok(e))=>{if let Some(id)=e.file_name().to_str().filter(|id|validate_id(id).is_ok()){let _=q.reconcile_id(id);}},Some(Err(_))=>{},None=>{ended=true;break;}}}if ended{scan=None;next_scan=Instant::now()+Duration::from_secs(60);}}
                let paused=q.paused();
                match paused{Ok(true)=>h.store(4,Ordering::Release),Ok(false)=>{
                    // A single persistent library worker handles a short
                    // batch of independent queue rows; no per-item agent or
                    // scheduler Task exists, and no provider is launched.
                    h.store(1,Ordering::Release);
                    for i in 0..RUN_BATCH{if !current()||p.load(Ordering::Acquire)||(i>0&&Instant::now()>=slice_until){break;}match q.process_one(None,&||current()&&!p.load(Ordering::Acquire)){Ok(true)=>{},Ok(false)=>break,Err(_)=>{h.store(2,Ordering::Release);break;}}}
                },Err(_)=>h.store(2,Ordering::Release)};
                match rx.recv_timeout(Duration::from_millis(200)){Ok(hint)if current()&&hint.revision>0=>{let _=q.reconcile_id(&hint.id);},_=>{}}
            }
            h.store(3,Ordering::Release);
        }).ok()?;
        Some(Self{tx,control,stop,pause_requested,health,thread:Some(thread)})
    }
    pub(crate) fn notice(&self,id:&str,revision:u64){if !self.stop.load(Ordering::Acquire){let _=self.tx.try_send(Hint{id:id.to_owned(),revision});}}
    /// Explicit host-only request. Success is the asynchronous durable ack,
    /// never just queue submission. Pause interrupts bounded local work.
    pub(crate) fn request_pause(&self,paused:bool)->Result<mpsc::Receiver<Result<()>>>{
        ensure!(!self.stop.load(Ordering::Acquire),"Validation worker closed");let(ack,rx)=mpsc::sync_channel(1);
        let previous=self.pause_requested.load(Ordering::Acquire);if paused{self.pause_requested.store(true,Ordering::Release);}
        if self.control.try_send(PauseCommand{paused,ack}).is_err(){self.pause_requested.store(previous,Ordering::Release);bail!("Validation control queue unavailable");}
        let _=self.tx.try_send(Hint{id:String::new(),revision:0});Ok(rx)
    }
    pub(crate) fn state(&self)->ValidationWorkerState{match self.health.load(Ordering::Acquire){0=>ValidationWorkerState::Starting,1=>ValidationWorkerState::Active,2=>ValidationWorkerState::Unavailable,4=>ValidationWorkerState::Paused,_=>ValidationWorkerState::Stopped}}
}
impl Drop for ValidationWorker{fn drop(&mut self){self.stop.store(true,Ordering::Release);let _=self.tx.try_send(Hint{id:String::new(),revision:0});if let Some(t)=self.thread.take(){let _=t.join();}}}

#[cfg(test)]
mod tests{
    use super::*;
    fn metadata(doi:&str)->Metadata{Metadata{doi:Some(doi.into()),creators:vec!["A Author".into()],date:Some("2024-01-01".into()),publication:Some("Fixture Journal".into()),url:Some(format!("https://doi.org/{doi}")),..Default::default()}}
    fn import(lib:&mut Library,source:&Path,title:&str,doi:&str)->Result<String>{let mut stage=lib.begin_import_unit(title)?;stage.add_attachment(source)?;lib.publish_import_unit(stage,metadata(doi))}
    fn wait_for(lib:&Library,id:&str,expected:ValidationState)->Result<ValidationStatus>{
        let deadline=Instant::now()+Duration::from_secs(15);loop{
            if let Ok(Some(s))=lib.validation_status(id){if s.state==expected{return Ok(s)}}
            ensure!(Instant::now()<deadline,"Validation worker did not reach {expected:?}: {:?}",lib.validation_status(id));std::thread::sleep(Duration::from_millis(20));
        }
    }
    #[test]
    fn actual_import_returns_while_paused_background_validates_exact_current_revision()->Result<()>{
        let td=tempfile::tempdir()?;let root=td.path().join("library");let mut lib=Library::open(&root)?;
        lib.request_validation_pause(true)?.recv_timeout(Duration::from_secs(10))??;
        let source=td.path().join("fixture.html");let bytes=br#"<html><head><meta name="citation_title" content="Fixture Paper"><meta name="citation_author" content="A Author"><meta name="citation_doi" content="10.1234/fixture"><meta name="citation_publication_date" content="2024"></head><body><p>Actual original evidence</p></body></html>"#;fs::write(&source,bytes)?;
        // No verifier or provider is called from this actual publication. The
        // durable pause proves the import returns without waiting for it.
        let id=import(&mut lib,&source,"Fixture Paper","10.1234/fixture")?;
        let before=lib.load(&id)?;assert_eq!(lib.validation_status(&id)?.unwrap().state,ValidationState::Pending);
        assert_eq!(fs::read(lib.verified_attachment_path(&id,&before.attachments[0].id)?)?,bytes);
        lib.request_validation_pause(false)?.recv_timeout(Duration::from_secs(10))??;
        let checked=wait_for(&lib,&id,ValidationState::Unverifiable)?;
        assert_eq!(checked.key.revision,before.revision);let report=checked.report.unwrap();
        assert!(report.evidence.iter().any(|e|matches!(e,ValidationEvidence::OriginalHtml{sha256,..} if sha256==&before.attachments[0].sha256)));
        assert!(!report.evidence.iter().any(|e|matches!(e,ValidationEvidence::Official{..})));
        assert!(report.findings.iter().any(|f|f.field==CitationField::Doi&&f.result==CheckResult::Match));
        assert_eq!(lib.load(&id)?,before);
        lib.request_validation_pause(true)?.recv_timeout(Duration::from_secs(10))??;
        lib.set_metadata(&id,metadata("10.1234/different"))?;
        let next=lib.validation_status(&id)?.unwrap();assert!(next.key.revision>checked.key.revision&&next.report.is_none());
        // Pause is durable across closing/reopening the actual writer.
        drop(lib);let lib=Library::open(&root)?;std::thread::sleep(Duration::from_millis(300));
        assert_eq!(lib.validation_status(&id)?.unwrap().state,ValidationState::Pending);
        lib.request_validation_pause(false)?.recv_timeout(Duration::from_secs(10))??;
        let suspicious=wait_for(&lib,&id,ValidationState::Suspicious)?;
        assert!(suspicious.report.unwrap().findings.iter().any(|f|f.field==CitationField::Doi&&f.result==CheckResult::Conflict));
        assert_eq!(lib.load(&id)?.metadata.doi.as_deref(),Some("10.1234/different"));
        assert_eq!(fs::read(lib.verified_attachment_path(&id,&before.attachments[0].id)?)?,bytes);Ok(())
    }
    #[test]
    fn durable_exact_claim_deduplication_expiry_recovery_and_stale_lease_fencing()->Result<()>{
        let td=tempfile::tempdir()?;let mut lib=Library::open(td.path().join("library"))?;
        // Explicitly stop the automatic loop to emulate a worker process that
        // died after acquiring a durable claim but before publishing a result.
        drop(lib.validation_worker.take());let id=lib.create_with_metadata("Fixture",metadata("10.1234/example"))?;
        let mut q=ValidationQueue::open(lib.root())?;q.reconcile_id(&id)?;q.reconcile_id(&id)?;
        assert_eq!(q.db.query_row("SELECT COUNT(*) FROM validation_jobs",[],|r|r.get::<_,u32>(0))?,1);
        let t=now();let first=q.claim(t)?.unwrap();assert_eq!(first.attempt,1);drop(q);
        let mut q=ValidationQueue::open(lib.root())?;assert!(q.claim(t+1)?.is_none());
        let second=q.claim(t+LEASE_MS+1)?.unwrap();assert_eq!(second.attempt,2);assert_ne!(first.token,second.token);
        assert!(!q.complete(&first,terminal_unverified("late worker"),t+LEASE_MS+2)?);
        assert!(q.complete(&second,terminal_unverified("fixture_no_network"),t+LEASE_MS+2)?);
        assert_eq!(lib.validation_status(&id)?.unwrap().attempts,2);
        lib.set_metadata(&id,metadata("10.1234/new"))?;q.reconcile_id(&id)?;
        let newer=lib.validation_status(&id)?.unwrap();assert_eq!(newer.state,ValidationState::Pending);assert!(newer.key.revision>first.key.revision);
        Ok(())
    }
    #[test]
    fn bibliographic_year_and_authors_never_infer_incomplete_evidence(){
        for (raw,expected) in [("2024",Some(2024)),("2024-02",Some(2024)),("2024-02-29",Some(2024)),("2023-02-29",None),("2024/2025",None),("2024?",None),("2024abc",None),("2024-13",None),("2024-01-40",None),("2024-2025",None)]{assert_eq!(year(raw),expected,"{raw}");}
        assert!(authors(&["Author".into(),"".into()]).is_empty());
        assert!(authors(&vec!["Author".into();33]).is_empty());
    }
    #[test]
    fn reviewed_fixture_only_official_fields_match_can_produce_verified()->Result<()>{
        struct Fixture;
        impl ReviewedCitationVerifier for Fixture{fn verify(&self,q:&CitationQuery,current:&dyn Fn()->bool)->Result<Option<OfficialCitationEvidence>>{ensure!(current(),"fixture stopped");Ok(Some(OfficialCitationEvidence{key:q.key.clone(),provider:"synthetic reviewed fixture".into(),url:"https://fixture.invalid/article".into(),receipt_sha256:"ab".repeat(32),retrieved_unix_ms:now(),fields:q.fields.clone()}))}}
        let td=tempfile::tempdir()?;let mut lib=Library::open(td.path().join("library"))?;drop(lib.validation_worker.take());
        let id=lib.create_with_metadata("Fixture",metadata("10.1234/example"))?;let (m,key)=current_manifest(lib.root(),&id)?;
        let local=local_report(lib.root(),&m,&key,None,&||true)?;assert_eq!(local.state,ValidationState::Unverifiable);
        assert_eq!(safe_url("https://doi.org/10.1234/example?download=fixture-token#opaque").as_deref(),Some("https://doi.org/10.1234/example"));
        assert!(safe_url("https://user:fixture-token@example.invalid/article").is_none());
        // This is a test-only callback; never contacts a real endpoint and
        // does not imply installed ACP/official provider capability.
        let reviewed=local_report(lib.root(),&m,&key,Some(&Fixture),&||true)?;assert_eq!(reviewed.state,ValidationState::Verified);
        Ok(())
    }
}
