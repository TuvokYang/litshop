//! Exact owner-supplied document snapshots and UTF-16 LSP coordinates.
//! No filesystem read, server-provided URI dereference, path guessing or
//! lossy cursor clamping. The host must authorize the actual document and
//! executable independently before sending any URI/text to a server.
use anyhow::{ensure,Context,Result};
use serde::{Deserialize,Serialize};
use std::{path::{Component,Path,PathBuf},sync::Arc};
use url::Url;
use uuid::Uuid;

pub const MAX_DOCUMENT_BYTES:usize=4*1024*1024;
pub const MAX_DOCUMENT_LINES:usize=262_144;
const MAX_URI_BYTES:usize=16*1024;
const CHECKPOINT_UTF16:u32=128;

#[derive(Clone,Debug,Eq,PartialEq,Ord,PartialOrd,Hash)]
pub struct DocumentUri{uri:String,path:PathBuf}
impl DocumentUri{
    /// Construct from a previously owner-selected absolute local path.
    /// This does not read/canonicalize any path or grant file access. The
    /// native launch/document host must bind the actual physical root.
    pub fn from_absolute_path(path:&Path)->Result<Self>{
        ensure!(path.is_absolute()&&!path.components().any(|c|matches!(c,Component::ParentDir)),
            "LSP document requires an absolute local path without parent traversal");
        ensure!(path.to_str().is_some_and(|s|!s.contains('\0')),"Invalid LSP UTF-8 path");
        let url=Url::from_file_path(path).map_err(|_|anyhow::anyhow!("Invalid LSP local file path"))?;
        ensure!(url.scheme()=="file"&&url.host_str().is_none()&&url.query().is_none()&&url.fragment().is_none()
            &&url.as_str().len()<=MAX_URI_BYTES,"LSP remote/invalid file URI refused");
        Ok(Self{uri:url.as_str().to_owned(),path:path.to_owned()})
    }
    pub fn as_str(&self)->&str{&self.uri}
    pub(crate) fn under(&self,root:&Self)->bool{self.path.starts_with(&root.path)&&self.path!=root.path}
    /// Never parse an arbitrary server URI into a path. Only exact
    /// equality with the previously sent owner URI matches a document.
    pub fn matches_server_uri(&self,uri:&str)->bool{self.uri==uri}
}
#[derive(Clone,Copy,Debug,Eq,PartialEq,Ord,PartialOrd,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Position{pub line:u32,pub character:u32}
#[derive(Clone,Copy,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Range{pub start:Position,pub end:Position}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct OffsetRange{pub start:usize,pub end:usize}
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct DocumentStamp{
    pub session_id:Uuid,pub uri:DocumentUri,pub version:i32,pub revision:u64,
}
#[derive(Clone,Copy,Debug)]
struct Checkpoint{utf16:u32,byte:u32}
#[derive(Clone,Debug)]
struct Line{start:u32,end:u32,utf16:u32,first:usize,after:usize}
#[derive(Clone,Debug)]
pub struct TextSnapshot{text:Arc<str>,lines:Arc<[Line]>,checkpoints:Arc<[Checkpoint]>}
impl TextSnapshot{
    pub fn from_text(text:String)->Result<Self>{
        ensure!(text.len()<=MAX_DOCUMENT_BYTES,"LSP document exceeds bounded UTF-8 size");
        let mut lines=Vec::new();let mut checkpoints=Vec::new();let mut start=0usize;
        let bytes=text.as_bytes();
        loop{
            ensure!(lines.len()<MAX_DOCUMENT_LINES,"LSP document has too many lines");
            let end=bytes[start..].iter().position(|b|matches!(*b,b'\r'|b'\n')).map_or(bytes.len(),|i|start+i);
            let first=checkpoints.len();let mut utf16=0u32;let mut last=0u32;
            for (at,ch) in text[start..end].char_indices(){
                if utf16-last>=CHECKPOINT_UTF16{
                    checkpoints.push(Checkpoint{utf16,byte:(start+at) as u32});last=utf16;
                }
                utf16+=ch.len_utf16() as u32;
            }
            lines.push(Line{start:start as u32,end:end as u32,utf16,first,after:checkpoints.len()});
            if end==bytes.len(){break;}
            start=end+if bytes[end]==b'\r'&&bytes.get(end+1)==Some(&b'\n'){2}else{1};
        }
        Ok(Self{text:Arc::from(text),lines:lines.into(),checkpoints:checkpoints.into()})
    }
    pub fn text(&self)->&str{&self.text}
    pub fn line_count(&self)->usize{self.lines.len()}
    pub fn byte_len(&self)->usize{self.text.len()}
    pub fn end_position(&self)->Position{
        let i=self.lines.len()-1;Position{line:i as u32,character:self.lines[i].utf16}
    }
    pub fn line_utf16_length(&self,line:u32)->Option<u32>{Some(self.lines.get(line as usize)?.utf16)}
    pub fn byte_offset(&self,p:Position)->Option<usize>{
        let line=self.lines.get(p.line as usize)?;
        // Reject out-of-line positions and surrogate interiors instead of
        // silently highlighting a different character.
        if p.character>line.utf16{return None;}
        let checkpoints=&self.checkpoints[line.first..line.after];
        let i=checkpoints.partition_point(|c|c.utf16<=p.character);
        let (mut utf16,start)=if i==0{(0,line.start as usize)}else{let c=checkpoints[i-1];(c.utf16,c.byte as usize)};
        let end=line.end as usize;
        for (i,ch) in self.text.get(start..end)?.char_indices(){
            if utf16==p.character{return Some(start+i);}
            utf16+=ch.len_utf16() as u32;
            if utf16>p.character{return None;}
        }
        (utf16==p.character).then_some(end)
    }
    pub fn position_at_byte(&self,offset:usize)->Option<Position>{
        if offset>self.text.len()||!self.text.is_char_boundary(offset){return None;}
        let i=self.lines.partition_point(|l|l.start as usize<=offset).checked_sub(1)?;
        let line=&self.lines[i];if offset>line.end as usize{return None;}
        let checkpoints=&self.checkpoints[line.first..line.after];
        let j=checkpoints.partition_point(|c|c.byte as usize<=offset);
        let (base,start)=if j==0{(0,line.start as usize)}else{let c=checkpoints[j-1];(c.utf16,c.byte as usize)};
        let n=self.text.get(start..offset)?.encode_utf16().count() as u32;
        Some(Position{line:i as u32,character:base+n})
    }
    pub fn range_bytes(&self,range:Range)->Option<OffsetRange>{
        if range.end<range.start{return None;}
        let start=self.byte_offset(range.start)?;let end=self.byte_offset(range.end)?;
        (start<=end).then_some(OffsetRange{start,end})
    }
}
pub(crate) fn valid_language_id(s:&str)->Result<()>{
    ensure!(!s.is_empty()&&s.len()<=64&&s.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'|b'.'|b'+')),
        "Invalid LSP language identifier");Ok(())
}
pub(crate) fn version_for_wire(version:i32)->Result<i32>{
    (version>0).then_some(version).context("Invalid LSP document version")
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn exact_utf16_ranges_crlf_emoji_and_final_line()->Result<()>{
        let s=TextSnapshot::from_text("甲😀B\r\nC\r尾\n".into())?;
        let p=|line,character|Position{line,character};
        assert_eq!(s.line_count(),4);
        assert_eq!(s.end_position(),p(3,0));
        assert_eq!(s.byte_offset(p(0,1)),Some("甲".len()));
        assert_eq!(s.byte_offset(p(0,2)),None);
        assert_eq!(s.byte_offset(p(0,3)),Some("甲😀".len()));
        assert_eq!(s.byte_offset(p(0,4)),Some("甲😀B".len()));
        assert_eq!(s.byte_offset(p(0,5)),None);
        assert_eq!(s.position_at_byte("甲😀B\r".len()),None);
        let range=Range{start:p(0,1),end:p(0,3)};
        let b=s.range_bytes(range).unwrap();assert_eq!(&s.text()[b.start..b.end],"😀");
        assert_eq!(s.range_bytes(Range{start:p(1,1),end:p(0,0)}),None);
        for (i,_) in s.text().char_indices(){if let Some(pos)=s.position_at_byte(i){assert_eq!(s.byte_offset(pos),Some(i));}}
        Ok(())
    }
    #[test]fn sparse_utf16_checkpoint_and_uri_exact_match()->Result<()>{
        let text="😀中".repeat(2000);let s=TextSnapshot::from_text(text.clone())?;
        let at="😀中".len()*1500;
        let p=s.position_at_byte(at).unwrap();assert_eq!(p.character,4500);assert_eq!(s.byte_offset(p),Some(at));
        assert_eq!(s.byte_offset(Position{line:0,character:4501}),None);
        #[cfg(unix)]{
            let uri=DocumentUri::from_absolute_path(Path::new("/tmp/owner #中.py"))?;
            assert!(uri.as_str().contains("%23")&&uri.as_str().contains("%20"));
            assert!(uri.matches_server_uri(uri.as_str()));assert!(!uri.matches_server_uri("https://untrusted.example/owner.py"));
            assert!(DocumentUri::from_absolute_path(Path::new("/tmp/../other")).is_err());
        }
        Ok(())
    }
}
