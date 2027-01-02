//! Device-local last opened literature view. No content, path, title, or
//! library mutation is serialized. All addresses are hints; native loaders
//! still revalidate the exact immutable original before restoring position.
use super::*;
use serde::{Deserialize,Serialize};
use sha2::{Digest,Sha256};
use std::{fs,io::{Read,Write},path::{Path,PathBuf}};

const LIMIT:u64=4096;
const MAX_SCROLL:u32=100_000_000;
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Memory{schema:u8,view:View}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
enum View{
    Details,
    Attachment{attachment:String,version:u64,sha256:String,cursor:Cursor},
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(tag="mode",rename_all="snake_case",deny_unknown_fields)]
enum Cursor{
    Pdf{delta:Option<String>,delta_sha:Option<String>,page:u32,zoom:u32,fit:bool,offset_milli:u16},
    Publication{epub:bool,streamed:bool,chapter:u32,block:usize,source_offset:Option<u64>,encoding:Option<String>,scroll:Option<u32>},
    Media{time_ms:u64},
}
fn id(s:&str)->bool{!s.is_empty()&&s.len()<=128&&s.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_')}
fn hash(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}
impl Memory{
    // The metadata editor is a management view, not a reading destination.
    // Retain legacy details for decoding only; no details record can hide a PDF.
    #[cfg(test)] fn details()->Self{Self{schema:2,view:View::Details}}
    fn attachment(a:&litshop_core::Attachment,cursor:Cursor)->Self{Self{schema:1,view:View::Attachment{attachment:a.id.clone(),version:a.version,sha256:a.sha256.clone(),cursor}}}
    fn valid(&self)->bool{match &self.view{
        View::Details=>matches!(self.schema,1|2),
        View::Attachment{attachment,version,sha256,cursor}=>self.schema==1&&id(attachment)&&*version>0&&hash(sha256)&&match cursor{
            Cursor::Pdf{delta,delta_sha,page,zoom,offset_milli,..}=>*page>0&&(35..=250).contains(zoom)&&*offset_milli<=1000
                &&match (delta,delta_sha){(None,None)=>true,(Some(d),Some(h))=>id(d)&&hash(h),_=>false},
            Cursor::Publication{epub,streamed,chapter,block,source_offset,encoding,scroll}=>*chapter>0&&*block<=100_000_000
                &&(!*epub||(!*streamed&&source_offset.is_none()&&encoding.is_none()))
                &&source_offset.is_none_or(|n|n<=10*1024*1024*1024)
                &&encoding.as_ref().is_none_or(|e|litshop_publication::text_encoding::TextEncoding::parse(e).is_some())
                &&scroll.is_none_or(|n|n<=MAX_SCROLL),
            Cursor::Media{time_ms}=>*time_ms<=365*24*60*60*1000,
        }
    }}
    pub(super) fn match_original(&self,unit:&str,attachment:&str,a:&litshop_core::Attachment,
        delta:Option<&str>,display_sha:&str)->Result<()>{
        // Unit is independently pinned by pending_location, not by a
        // filename or persisted raw path.
        anyhow::ensure!(id(unit)&&self.valid(),"Invalid stored reader view");
        let View::Attachment{attachment:expected,version,sha256,cursor}=&self.view else{anyhow::bail!("Stored reader view is not an attachment")};
        anyhow::ensure!(expected==attachment&&a.id==attachment&&a.version==*version&&a.sha256==*sha256,"Stored reader original version changed");
        match cursor{
            Cursor::Pdf{delta:d,delta_sha,..}=>anyhow::ensure!(d.as_deref()==delta&&delta_sha.as_deref().unwrap_or(sha256)==display_sha,"Stored PDF display version changed"),
            _=>anyhow::ensure!(delta.is_none()&&display_sha==sha256,"Stored reader display version changed")
        }
        Ok(())
    }
    fn location(&self,m:&UnitManifest)->Option<reader_tabs::Location>{
        if !self.valid()||m.deleted{return None;}
        let View::Attachment{attachment,version,sha256,cursor}=&self.view else{return None};
        let a=m.attachments.iter().find(|a|a.id==*attachment&&a.version==*version&&a.sha256==*sha256)?;
        let kind=readable(a)?;
        let cursor=match cursor{
            Cursor::Pdf{delta,delta_sha,page,zoom,fit,offset_milli} if kind==Kind::Pdf=>{
                if let Some(d)=delta{let _=m.deltas.iter().find(|v|v.id==*d&&v.attachment_id==a.id&&v.attachment_version==a.version&&Some(v.sha256.as_str())==delta_sha.as_deref())?;}
                reader_tabs::Cursor::Pdf{delta:delta.clone(),page:*page,zoom:*zoom,fit:*fit,offset_milli:*offset_milli}
            }
            Cursor::Publication{epub,streamed,chapter,block,..} if kind==(if *epub{Kind::Epub}else{Kind::Document})=>{
                reader_tabs::Cursor::Publication{epub:*epub,streamed:*streamed,chapter:*chapter,offset:*block,fragment:None}
            }
            Cursor::Media{time_ms} if kind==Kind::Media=>reader_tabs::Cursor::Media{time_ms:*time_ms},
            _=>return None
        };
        Some(reader_tabs::Location{unit:m.id.clone(),attachment:a.id.clone(),version:a.version,title:a.file_name.clone(),cursor})
    }
    /// Only actual ready byte range or rendered block state may restore.
    pub(super) fn publication_state(&self,p:&publication_ui::Publication)->Result<(Option<u64>,Option<u32>)>{
        let View::Attachment{cursor:Cursor::Publication{epub,streamed,chapter,block,source_offset,encoding,scroll},..}=&self.view else{anyhow::bail!("Stored publication view differs")};
        anyhow::ensure!(p.epub==*epub&&p.is_streamed()==*streamed&&p.page==*chapter&&p.offset==*block
            &&p.selected_encoding().map(|e|e.id().to_owned())==*encoding,"Stored publication layout or encoding changed");
        Ok((*source_offset,*scroll))
    }
    pub(super) fn publication_scroll(&self,p:&publication_ui::Publication)->Option<u32>{
        let (source,scroll)=self.publication_state(p).ok()?;
        if source!=p.memory_source_offset(){return None;}scroll
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)] enum Kind{Pdf,Document,Epub,Media}
/// Importers may omit a MIME type or report a generic binary attachment.
/// The name only selects the internal reader; its normal immutable-byte and PDFium checks still apply.
pub(super) fn pdf_candidate(a:&litshop_core::Attachment)->bool{
    let mime=a.media_type.split(';').next().unwrap_or("").trim();
    mime.eq_ignore_ascii_case("application/pdf")||mime.eq_ignore_ascii_case("application/x-pdf")
        ||((mime.is_empty()||mime.eq_ignore_ascii_case("application/octet-stream")||mime.eq_ignore_ascii_case("binary/octet-stream"))
           &&Path::new(&a.file_name).extension().and_then(|x|x.to_str()).is_some_and(|x|x.eq_ignore_ascii_case("pdf")))
}
fn readable(a:&litshop_core::Attachment)->Option<Kind>{
    if pdf_candidate(a){Some(Kind::Pdf)}
    else if html_attachment::is_html(&a.media_type,&a.file_name)||publication_ui::is_markdown(&a.media_type,&a.file_name){Some(Kind::Document)}
    else if a.media_type=="application/epub+zip"||a.file_name.to_ascii_lowercase().ends_with(".epub"){Some(Kind::Epub)}
    else if a.media_type.starts_with("audio/")||a.media_type.starts_with("video/"){Some(Kind::Media)}
    else{None}
}
fn default_candidates(m:&UnitManifest)->VecDeque<litshop_core::Attachment>{
    m.attachments.iter().filter(|a|readable(a)==Some(Kind::Pdf))
        .chain(m.attachments.iter().filter(|a|readable(a).is_some_and(|k|k!=Kind::Pdf)))
        .take(32).cloned().collect()
}
#[cfg(test)]fn default_attachment(m:&UnitManifest)->Option<litshop_core::Attachment>{default_candidates(m).pop_front()}
struct Store{directory:PathBuf,library:PathBuf,projected:PathBuf}
impl Store{
    fn new(directory:PathBuf,root:&Path)->Result<Self>{
        let library=root.canonicalize()?;
        let projected=reader_encoding::check_device_preference_directory(&directory,&library)?;
        Ok(Self{directory,library,projected})
    }
    fn open(root:&Path)->Result<Self>{Self::new(litshop_plugins::agent_profiles::default_registry_path()?.with_file_name("reader-last-views"),root)}
    fn directory(&self,create:bool)->Result<Option<PathBuf>>{
        let projected=reader_encoding::check_device_preference_directory(&self.directory,&self.library)?;
        anyhow::ensure!(projected==self.projected,"Reader view preference root changed");
        if create{fs::create_dir_all(&projected)?;}
        let md=match fs::symlink_metadata(&self.directory){
            Ok(md)=>md,Err(e) if e.kind()==std::io::ErrorKind::NotFound&&!create=>return Ok(None),Err(e)=>return Err(e.into())};
        anyhow::ensure!(md.is_dir()&&!reader_encoding::preference_link(&md),"Invalid view preference directory");
        let now=self.directory.canonicalize()?;
        anyhow::ensure!(now==projected&&!now.starts_with(&self.library),"Reader view preference root changed");Ok(Some(now))
    }
    fn key(&self,unit:&str)->Result<String>{
        anyhow::ensure!(id(unit),"Invalid literature identity");
        let mut h=Sha256::new();h.update(b"litshop-last-literature-view-v1\0");
        for bytes in [self.library.as_os_str().as_encoded_bytes(),unit.as_bytes()]{h.update((bytes.len() as u64).to_be_bytes());h.update(bytes);}
        Ok(format!("{:x}",h.finalize()))
    }
    fn read(&self,unit:&str)->Result<Option<Memory>>{
        let Some(directory)=self.directory(false)?else{return Ok(None)};
        let path=directory.join(self.key(unit)?);
        let md=match fs::symlink_metadata(&path){Ok(md)=>md,Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(None),Err(e)=>return Err(e.into())};
        anyhow::ensure!(md.is_file()&&!reader_encoding::preference_link(&md)&&md.len()<=LIMIT,"Invalid reader view preference");
        let mut bytes=Vec::new();fs::File::open(&path)?.take(LIMIT+1).read_to_end(&mut bytes)?;
        anyhow::ensure!(bytes.len() as u64<=LIMIT,"Invalid reader view preference length");
        let value:Memory=serde_json::from_slice(&bytes)?;anyhow::ensure!(value.valid(),"Invalid reader view preference fields");Ok(Some(value))
    }
    fn write(&self,unit:&str,m:&Memory)->Result<()>{
        anyhow::ensure!(m.valid(),"Invalid reader view preference fields");
        let bytes=serde_json::to_vec(m)?;anyhow::ensure!(bytes.len() as u64<=LIMIT,"Reader view preference exceeds bound");
        let directory=self.directory(true)?.context("Reader view preference directory unavailable")?;
        let target=directory.join(self.key(unit)?);
        match fs::symlink_metadata(&target){Ok(md)=>anyhow::ensure!(md.is_file()&&!reader_encoding::preference_link(&md),"Invalid reader view preference"),Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},Err(e)=>return Err(e.into())}
        let mut stage=tempfile::NamedTempFile::new_in(&directory)?;
        stage.write_all(&bytes)?;stage.as_file().sync_all()?;
        anyhow::ensure!(self.directory(false)?.as_ref()==Some(&directory),"Reader view preference root changed");
        stage.persist(&target).map_err(|e|e.error)?;Ok(())
    }
}
struct DefaultOpen{root:PathBuf,unit:String,remaining:VecDeque<litshop_core::Attachment>,previous:Option<reader_tabs::Location>}
#[derive(Default)]pub(super) struct ViewMemory{last:Option<(PathBuf,String,Memory)>,default_open:Option<DefaultOpen>}
impl ViewMemory{
    fn remember(&mut self,root:&Path,unit:&str,m:Memory){
        // Another window may have changed the same unit record. Reuse a
        // cached write only after checking the actual device record.
        if self.last.as_ref().is_some_and(|(r,u,v)|r==root&&u==unit&&v==&m)
            &&Store::open(root).and_then(|s|s.read(unit)).ok().flatten().as_ref()==Some(&m){return;}
        // Best effort, on actual view boundaries only. A device preference
        // failure never invalidates a successfully verified reader open.
        if Store::open(root).and_then(|s|s.write(unit,&m)).is_ok(){self.last=Some((root.to_owned(),unit.to_owned(),m));}
    }
}
impl Workbench{
    fn capture_literature_view(&self)->Option<(String,Memory)>{
        if self.comparison_open()||self.editable_text.active(){return None;}
        let m=self.item.as_ref().filter(|m|!m.deleted)?;
        let (a,cursor)=if let Some(r)=&self.reader{
            if r.viewport_source.is_none()||r.pages==0||r.source.unit_id!=m.id{return None;}
            let a=m.attachments.iter().find(|a|a.id==r.source.attachment_id&&a.version==r.source.attachment_version)?;
            let delta_sha=if let Some(id)=&r.source.delta_id{
                let d=m.deltas.iter().find(|d|d.id==*id&&d.attachment_id==a.id&&d.attachment_version==a.version&&d.sha256==r.source.sha256)?;Some(d.sha256.clone())
            }else{if a.sha256!=r.source.sha256{return None;}None};
            let loc=self.current_location()?;
            let reader_tabs::Cursor::Pdf{delta,page,zoom,fit,offset_milli}=loc.cursor else{return None};
            (a,Cursor::Pdf{delta,delta_sha,page:page.clamp(1,r.pages),zoom,fit,offset_milli})
        }else if let Some(p)=&self.publication{
            if p.unit_id!=m.id||p.page==0{return None;}
            let a=m.attachments.iter().find(|a|a.id==p.attachment_id&&a.version==p.version&&a.sha256==p.sha256)?;
            let source_offset=p.memory_source_offset();
            if p.source_mode()&&source_offset.is_none(){return None;}
            (a,Cursor::Publication{epub:p.epub,streamed:p.is_streamed(),chapter:p.page,block:p.offset,source_offset,
                encoding:p.selected_encoding().map(|v|v.id().to_owned()),scroll:self.publication_viewport.memory_scroll(p)})
        }else if let Some(media)=&self.media{
            let (loc,sha)=media.memory_location()?;
            if loc.unit!=m.id{return None;}
            let a=m.attachments.iter().find(|a|a.id==loc.attachment&&a.version==loc.version&&a.sha256==sha)?;
            let reader_tabs::Cursor::Media{time_ms}=loc.cursor else{return None};
            (a,Cursor::Media{time_ms})
        }else{return None};
        let v=Memory::attachment(a,cursor);v.valid().then_some((m.id.clone(),v))
    }
    pub(super) fn remember_literature_view(&mut self){
        if let Some((unit,view))=self.capture_literature_view(){self.reader_view_memory.remember(&self.root,&unit,view);}
    }
    pub(super) fn open_literature_last_view(&mut self,m:UnitManifest,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(!m.deleted&&self.guard_switch(cx),"Finish current reader draft or job");
        // Selecting a different reference to the same visible unit isn't a request
        // to tear down or reopen a verified tab. A changed original is not a match.
        if self.selected.as_deref()==Some(m.id.as_str())&&self.reader_in_center()
            &&(self.capture_literature_view().is_some_and(|(unit,view)|unit==m.id&&view.location(&m).is_some())
                ||self.reader.as_ref().is_some_and(|r|r.loading&&r.error.is_none()&&r.source.unit_id==m.id
                    &&m.attachments.iter().any(|a|a.id==r.source.attachment_id&&a.version==r.source.attachment_version
                        &&r.source.delta_id.as_ref().map_or(a.sha256==r.source.sha256,|id|m.deltas.iter().any(|d|&d.id==id&&d.attachment_id==a.id&&d.attachment_version==a.version&&d.sha256==r.source.sha256))))){

            return Ok(());
        }
        self.cancel_literature_default();
        self.remember_literature_view();
        let memory=Store::open(&self.root).and_then(|s|s.read(&m.id)).ok().flatten();
        if let Some(memory)=memory{
            if let Some(location)=memory.location(&m){
                self.desktop.inspector=desktop_ui::Inspector::Info;self.desktop.inspector_visible=true;
                self.tabs.pending_memory=Some(memory);
                let result=self.navigate_location(location,cx);
                if result.is_err(){self.tabs.abort();}
                return result;
            }
        }
        // Changed/missing manifest identity: never apply old coordinates.
        // Native open verifies the selected original; no arbitrary external
        // program is launched for an unsupported first attachment.
        self.begin_fresh_literature_default(m,cx)
    }
    fn begin_fresh_literature_default(&mut self,m:UnitManifest,cx:&mut Context<Self>)->Result<()>{
        let candidates=default_candidates(&m);
        if candidates.is_empty(){self.select_loaded(m)?;self.show_literature_metadata_fallback();return Ok(());}
        let previous=if self.reader_in_center()&&!self.comparison.is_open()&&!self.editable_text.active() {self.current_location()}else{None};
        let unit=m.id.clone();self.select_loaded(m)?;
        self.reader_view_memory.default_open=Some(DefaultOpen{root:self.root.clone(),unit,remaining:candidates,previous});
        if self.try_next_literature_default(cx)?{Ok(())}else{
            self.show_literature_metadata_fallback();Ok(())
        }
    }
    fn try_next_literature_default(&mut self,cx:&mut Context<Self>)->Result<bool>{
        self.tabs.abort();
        loop{
            let Some(chain)=self.reader_view_memory.default_open.as_mut()else{return Ok(false)};
            if self.root!=chain.root||self.selected.as_deref()!=Some(chain.unit.as_str()){
                self.reader_view_memory.default_open=None;return Ok(false);
            }
            let unit=chain.unit.clone();let previous=chain.previous.clone();
            let Some(a)=chain.remaining.pop_front()else{self.reader_view_memory.default_open=None;return Ok(false)};
            // The next candidate is fresh, and no coordinates from a failed
            // saved source or a previous candidate can enter its prompt.
            // Exact current manifest membership is rechecked ahead of the
            // existing native loader; candidate failure is not success.
            let m=self.lib()?.load(&unit)?;
            if m.deleted||!m.attachments.iter().any(|v|v.id==a.id&&v.version==a.version&&v.sha256==a.sha256){continue;}
            let kind=readable(&a);
            self.tabs.stage_default_previous(previous);
            self.desktop.inspector=desktop_ui::Inspector::Info;self.desktop.inspector_visible=true;
            let start=match kind{
                Some(Kind::Pdf)=>self.open_pdf_checked(a.id,None,1,Some((a.version,Some(a.sha256))),cx),
                Some(Kind::Document|Kind::Epub)=>self.open_publication(a.id,a.file_name,kind==Some(Kind::Epub),cx),
                Some(Kind::Media)=>self.open_media(a.id,a.file_name,cx),
                None=>continue
            };
            // Synchronous denial (busy, tab bound, review) must not
            // be interpreted as an unreadable attachment and retried.
            if let Err(error)=start{self.reader_view_memory.default_open=None;self.tabs.abort();return Err(error)}
            return Ok(true)
        }
    }
    pub(super) fn literature_default_probe_pending(&self)->bool{self.reader_view_memory.default_open.is_some()||self.tabs.pending_memory.is_some()}
    pub(super) fn cancel_literature_default(&mut self){self.reader_view_memory.default_open=None;}
    /// A failed actual native open only retries while the exact owner and
    /// unit are still selected. Saved coordinates are discarded first.
    pub(super) fn retry_failed_literature_open(&mut self,failed_saved:Option<&str>,cx:&mut Context<Self>)->Result<bool>{
        if let Some(unit)=failed_saved{
            if self.selected.as_deref()!=Some(unit){return Ok(false);}
            let m=self.lib()?.load(unit)?;
            self.begin_fresh_literature_default(m,cx)?;
            return Ok(self.job.is_some())
        }
        if self.reader_view_memory.default_open.is_none(){return Ok(false);}
        if self.try_next_literature_default(cx)?{return Ok(true);}
        if self.reader.is_none()&&self.publication.is_none()&&self.media.is_none(){
            self.show_literature_metadata_fallback();
        }
        Ok(false)
    }
    fn show_literature_metadata_fallback(&mut self){
        // The inspector is the unit's normal metadata surface. A unit with no
        // readable original (or a transient render error) isn't an edit request.
        self.desktop.details=false;self.desktop.inspector=desktop_ui::Inspector::Info;self.desktop.inspector_visible=true;
    }
}
#[cfg(test)] mod tests{
    use super::*;
    #[test]fn old_automatic_details_does_not_override_a_readable_attachment()->Result<()>{
        let tmp=tempfile::tempdir()?;let mut lib=Library::open(tmp.path().join("library"))?;
        let id=lib.create("Reading target")?;
        let pdf=tmp.path().join("paper.pdf");fs::write(&pdf,b"%PDF-1.4 test fixture")?;
        lib.add_attachment(&id,&pdf)?;
        let m=lib.load(&id)?;
        let old=Memory{schema:1,view:View::Details};let explicit=Memory::details();
        for stored in [old,explicit]{assert!(stored.valid());assert!(stored.location(&m).is_none());}
        assert_eq!(default_candidates(&m).front().map(|a|a.id.as_str()),Some(m.attachments[0].id.as_str()));
        let unknown=Memory{schema:99,view:View::Details};assert!(!unknown.valid());
        Ok(())
    }
    #[test]fn device_view_roundtrip_does_not_store_path_or_content() -> Result<()>{
        let tmp=tempfile::tempdir()?;let root=tmp.path().join("library");fs::create_dir(&root)?;
        let outside=tmp.path().join("device").join("views");
        let store=Store::new(outside.clone(),&root)?;
        let v=Memory{schema:1,view:View::Attachment{attachment:"attachment-a".into(),version:3,sha256:"a".repeat(64),
            cursor:Cursor::Pdf{delta:Some("delta-a".into()),delta_sha:Some("b".repeat(64)),page:19,zoom:125,fit:false,offset_milli:625}}};
        assert!(store.read("unit-a")?.is_none());assert!(!outside.exists());
        store.write("unit-a",&v)?;assert_eq!(store.read("unit-a")?,Some(v.clone()));
        assert!(store.read("unit-b")?.is_none());
        let raw=fs::read_to_string(outside.join(store.key("unit-a")?))?;
        assert!(!raw.contains(root.to_str().unwrap()));assert!(!raw.contains("title"));assert!(!raw.contains("path"));
        let root2=tmp.path().join("other");fs::create_dir(&root2)?;
        assert!(Store::new(outside.clone(),&root2)?.read("unit-a")?.is_none());
        assert!(Store::new(root.join("views"),&root).is_err());
        store.write("unit-a",&Memory::details())?;assert_eq!(store.read("unit-a")?,Some(Memory::details()));
        Ok(())
    }
    #[test]fn real_attachment_preference_never_applies_changed_original_or_delta() -> Result<()>{
        let tmp=tempfile::tempdir()?;let mut lib=Library::open(tmp.path().join("library"))?;
        let unit=lib.create("fixture")?;let md=tmp.path().join("fixture.md");
        let original=b"# fixture\n\nImportant original text.";fs::write(&md,original)?;lib.add_attachment(&unit,&md)?;
        let html=tmp.path().join("fixture.html");fs::write(&html,b"<p>other fixture</p>")?;lib.add_attachment(&unit,&html)?;
        let manifest=lib.load(&unit)?;let a=manifest.attachments.iter().find(|a|a.file_name.ends_with(".md")).unwrap();
        let v=Memory::attachment(a,Cursor::Publication{epub:false,streamed:false,chapter:1,block:4,source_offset:Some(0),encoding:None,scroll:Some(100)});
        assert!(v.valid());let loc=v.location(&manifest).unwrap();assert_eq!(loc.attachment,a.id);
        v.match_original(&unit,&a.id,a,None,&a.sha256)?;
        let mut changed=manifest.clone();let a2=changed.attachments.iter_mut().find(|a|a.id==loc.attachment).unwrap();a2.version+=1;
        assert!(v.match_original(&unit,&a2.id,a2,None,&a2.sha256).is_err());assert!(v.location(&changed).is_none());
        let mut changed=manifest.clone();changed.attachments.iter_mut().find(|a|a.id==loc.attachment).unwrap().sha256="b".repeat(64);
        assert!(v.location(&changed).is_none());
        let mut changed=manifest.clone();changed.attachments.retain(|a|a.id!=loc.attachment);assert!(v.location(&changed).is_none());
        let mut preferred=manifest.clone();preferred.attachments.last_mut().unwrap().media_type="application/pdf".into();
        assert_eq!(default_attachment(&preferred).unwrap().media_type,"application/pdf");
        let mut generic=preferred.clone();
        let a=generic.attachments.last_mut().unwrap();a.media_type="application/octet-stream".into();a.file_name="paper.PDF".into();
        let expected=a.id.clone();assert_eq!(default_attachment(&generic).unwrap().id,expected);
        let a=generic.attachments.last_mut().unwrap();a.media_type="Application/PDF; version=1.7".into();assert!(pdf_candidate(a));
        a.media_type="text/html".into();assert!(!pdf_candidate(a));
        let candidates=default_candidates(&preferred);assert_eq!(candidates.len(),2);assert_eq!(candidates[0].media_type,"application/pdf");assert_ne!(candidates[1].media_type,"application/pdf");
        let mut pdf=manifest.clone();pdf.attachments[0].media_type="application/pdf".into();
        let a=&pdf.attachments[0];let stale=Memory::attachment(a,Cursor::Pdf{delta:Some("removed-delta".into()),
            delta_sha:Some("c".repeat(64)),page:5,zoom:125,fit:false,offset_milli:500});
        assert!(stale.location(&pdf).is_none());assert_eq!(fs::read(&md)?,original);
        Ok(())
    }
}
