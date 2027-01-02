//! Bounded saved content for the explicitly selected, private native owner.
//! No provider/model credentials, filesystem paths, source digests, executable
//! data, or mutation capability. An ordinary library projection never calls it.
use anyhow::{ensure,Result};
use litshop_core::{LibraryReader,UnitManifest};
use litshop_core::reader_assistant::{ReaderAssistantKind,ReaderAssistantRole,ReaderAssistantRecord};
use serde_json::{json,Value};
const ROWS:usize=12;
const SCANNED:usize=4096;
const SECTION:usize=48*1024;
const RECORD: u64=512*1024;

fn bounded_text(s:&str,limit:usize)->(String,bool){
    let mut end=s.len().min(limit);
    while !s.is_char_boundary(end){end-=1;}
    let text=s[..end].replace('\0'," ");
    (text,end<s.len()||s[..end].contains('\0'))
}
#[derive(Default)]
struct Section{rows:Vec<Value>,partial:bool,bytes:usize,attempts:usize}
impl Section{
    fn add(&mut self,row:Value){
        let bytes=serde_json::to_vec(&row).map_or(SECTION,|v|v.len());
        if self.rows.len()>=ROWS||self.bytes.saturating_add(bytes+2)>SECTION{self.partial=true;return}
        self.bytes+=bytes+2;self.rows.push(row);
    }
    fn finish(self)->Value{json!({"rows":self.rows,"partial":self.partial})}
}
fn source_label<'a>(m:&'a UnitManifest,r:&ReaderAssistantRecord)->Option<&'a str>{
    let s=&r.key.source;
    m.attachments.iter().find(|a|a.id==s.attachment_id&&a.version==s.attachment_version&&
        (s.delta_id.is_some()||a.sha256==s.sha256)).map(|a|a.file_name.as_str()).filter(|n|{
        !n.trim().is_empty()&&n.len()<=512&&*n!="."&&*n!=".."&&!n.contains(['/','\\'])&&!n.chars().any(char::is_control)
    })
}
fn assistant_row(m:&UnitManifest,r:&ReaderAssistantRecord)->Value{
    let (selection,mut partial)=bounded_text(&r.selected_text,2048);
    // Preserve chronological order, show exact retained text. A bounded
    // prefix is marked partial, not represented as the entire transcript.
    partial|=r.messages.len()>16;
    let messages=r.messages.iter().take(16).map(|message|{
        let (text,clipped)=bounded_text(&message.text,4096);partial|=clipped;
        json!({"role":match message.role{ReaderAssistantRole::User=>"user",ReaderAssistantRole::Assistant=>"assistant"},
            "text":text,"createdAtMs":message.created_at_ms.to_string()})
    }).collect::<Vec<_>>();
    let mut value=json!({"selection":selection,"sourceVersion":r.key.source.attachment_version.to_string(),"messages":messages,"partial":partial});
    if let Some(label)=source_label(m,r){value["source"]=json!(label);}
    value
}
pub(crate) fn project(reader:&LibraryReader,item:&str,revision:u64,view:u64)->Result<Value>{
    let m=reader.load(item)?;
    ensure!(!m.deleted&&m.id==item&&m.revision==revision,"Selected literature changed");
    let mut summary=Section::default();let mut dialogue=Section::default();let mut notes=Section::default();
    let mut assistant=m.notes.iter().take(SCANNED).filter_map(|n|n.reader_assistant.as_ref().map(|d|(n,d))).collect::<Vec<_>>();
    assistant.sort_by(|(_,a),(_,b)|b.updated_at_ms.cmp(&a.updated_at_ms).then_with(||a.id.cmp(&b.id)));
    for (n,d) in assistant {
        let section=match d.key.kind{ReaderAssistantKind::Summary=>&mut summary,ReaderAssistantKind::Conversation=>&mut dialogue,_=>continue};
        if section.attempts>=ROWS||section.rows.len()>=ROWS||section.bytes>=SECTION||n.document.as_ref().is_none_or(|doc|doc.size>RECORD){section.partial=true;continue}
        section.attempts+=1;
        match reader.load_reader_assistant(item,&n.id){
            Ok(record) if record.revision==d.revision&&record.key==d.key&&record.key.source.unit_id==item=>section.add(assistant_row(&m,&record)),
            _=>section.partial=true,
        }
    }
    for note in m.notes.iter().take(SCANNED).filter(|n|n.reader_assistant.is_none()){
        let (text,partial)=bounded_text(&note.text,16*1024);
        notes.add(json!({"text":text,"partial":partial}));
    }
    if m.notes.len()>SCANNED{summary.partial=true;dialogue.partial=true;notes.partial=true;}
    let current=reader.load(item)?;
    ensure!(!current.deleted&&current.revision==m.revision&&current==m,"Selected literature changed");
    Ok(json!({"itemId":item,"itemRevision":revision.to_string(),"viewRevision":view,
        "summary":summary.finish(),"dialogue":dialogue.finish(),"notes":notes.finish()}))
}

#[cfg(test)]
mod tests{
    use super::*;
    use litshop_core::{Library,reader_assistant::{ReaderAssistantAnchor,ReaderAssistantSource,ReaderAssistantKey,ReaderAssistantMessage}};
    #[test]
    fn exact_saved_reader_and_notes_projection_no_hidden_metadata()->Result<()>{
        let temp=tempfile::tempdir()?;
        let mut lib=Library::open(temp.path().join("library"))?;
        let item=lib.create("Saved records")?;
        let other=lib.create("Unrelated")?;
        lib.add_note(&other,"PRIVATE_OTHER_UNIT")?;
        let file=temp.path().join("paper.md");let selected="研究原文";std::fs::write(&file,selected)?;
        lib.add_attachment(&item,&file)?;
        lib.add_note(&item,"实际笔记")?;
        let m=lib.load(&item)?;let a=&m.attachments[0];
        let source=ReaderAssistantSource{unit_id:item.clone(),attachment_id:a.id.clone(),attachment_version:a.version,delta_id:None,sha256:a.sha256.clone()};
        let key=|kind|ReaderAssistantKey::new(source.clone(),ReaderAssistantAnchor::Markdown{start:0,end:selected.len() as u64},selected,None,"a".repeat(64),kind);
        let message=|role,text:&str,time|ReaderAssistantMessage{role,text:text.into(),created_at_ms:time};
        let summary=ReaderAssistantRecord::new(key(ReaderAssistantKind::Summary)?,selected.into(),vec![message(ReaderAssistantRole::Assistant,"真实总结",1)])?;
        let dialogue=ReaderAssistantRecord::new(key(ReaderAssistantKind::Conversation)?,selected.into(),vec![message(ReaderAssistantRole::User,"问题",2),message(ReaderAssistantRole::Assistant,"回答",3)])?;
        lib.save_reader_assistant(&summary,None,&||true)?;
        lib.save_reader_assistant(&dialogue,None,&||true)?;
        let revision=lib.load(&item)?.revision;
        let reader=LibraryReader::open(lib.root())?;
        let p=project(&reader,&item,revision,7)?;
        assert_eq!(p["summary"]["rows"][0]["messages"][0]["text"],"真实总结");
        assert_eq!(p["dialogue"]["rows"][0]["messages"][1]["text"],"回答");
        assert_eq!(p["notes"]["rows"][0]["text"],"实际笔记");
        assert_eq!(p["summary"]["rows"][0]["source"],"paper.md");
        assert_eq!(p["summary"]["partial"],false);
        let raw=p.to_string();
        for forbidden in [temp.path().to_str().unwrap(),source.attachment_id.as_str(),source.sha256.as_str(),summary.id.as_str(),"PRIVATE_OTHER_UNIT","model_key","relative_path"]{assert!(!raw.contains(forbidden));}
        assert!(project(&reader,&item,revision-1,8).is_err());
        Ok(())
    }
    #[test]
    fn utf8_and_wire_budget_mark_partial(){
        let (s,partial)=bounded_text("研究\0",4);assert_eq!(s,"研");assert!(partial);
        let mut section=Section::default();
        section.add(json!({"text":"\"".repeat(SECTION)}));
        assert!(section.rows.is_empty()&&section.partial);
    }
}
