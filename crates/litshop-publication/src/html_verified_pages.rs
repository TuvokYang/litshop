//! Verified random-access semantic viewport for the strict streaming grammar.
//! Only a compact source witness index is staged, not copied markup or DOM.
use super::*;
use std::sync::Mutex;
use std::io::{Seek,SeekFrom,Write};
const WITNESS_BYTES:usize=62;
const MAX_PAGES:usize=262_144;
const MAX_INDEX_BYTES:u64=128*1024*1024;
#[derive(Clone)]
struct PageIndex{offset:u64,bytes:usize,blocks:usize,first:u64,digest:[u8;32]}
struct Files{source:File,index:File}
struct Witness{start:u64,end:u64,sha:[u8;32],first:u16,count:u16,total:u16,ordinal:u64}
impl Witness{
    fn encode(&self,out:&mut Vec<u8>){out.extend(self.start.to_le_bytes());out.extend(self.end.to_le_bytes());out.extend(self.sha);out.extend(self.first.to_le_bytes());out.extend(self.count.to_le_bytes());out.extend(self.total.to_le_bytes());out.extend(self.ordinal.to_le_bytes());}
    fn decode(b:&[u8])->Result<Self>{
        ensure!(b.len()==WITNESS_BYTES,"Invalid HTML page witness");
        Ok(Self{start:u64::from_le_bytes(b[0..8].try_into()?),end:u64::from_le_bytes(b[8..16].try_into()?),sha:b[16..48].try_into()?,first:u16::from_le_bytes(b[48..50].try_into()?),count:u16::from_le_bytes(b[50..52].try_into()?),total:u16::from_le_bytes(b[52..54].try_into()?),ordinal:u64::from_le_bytes(b[54..62].try_into()?)})
    }
}
/// Verified, session-local and read-only. The temporary index is discarded
/// automatically on error/close; the original attachment is never copied,
/// modified, or published as a legacy full-DOM search index.
pub struct VerifiedHtmlPages{
    files:Mutex<Files>,pages:Vec<PageIndex>,stamp:SourceStamp,completion:HtmlStreamCompletion,base:String,path:std::path::PathBuf,text_status:SourceTextStatus,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct VerifiedHtmlPage{pub number:u32,pub first_ordinal:u64,pub blocks:Vec<LayoutBlock>}
impl VerifiedHtmlPages{
    /// The caller supplies the exact reviewed stored-file bytes and SHA, not a
    /// guessed source identity. No viewport is returned from a partial scan.
    pub fn build(path:&Path,bytes:u64,sha:&str,current:&dyn Fn()->bool)->Result<Self>{
        ensure!(current(),"HTML reader cancelled");
        let mut reader=HtmlStreamingReader::open(path,bytes,sha)?;
        let mut index=tempfile::tempfile()?;let mut pages=vec![];let mut offset=0u64;let mut ordinal=0u64;
        loop{
            ensure!(current(),"HTML reader cancelled");
            let Some(page)=reader.next_page()? else{break;};
            if page.blocks.is_empty(){continue;}
            ensure!(pages.len()<MAX_PAGES,"HTML viewport page-index limit; source retained");
            let first=ordinal;let mut groups:Vec<Witness>=vec![];
            for item in page.blocks{
                ensure!(item.ordinal==ordinal&&item.group_index<item.group_blocks&&item.group_blocks<=MAX_GROUP_BLOCKS,"Invalid HTML group witness");
                ordinal=ordinal.checked_add(1).context("HTML ordinal overflow")?;
                if let Some(last)=groups.last_mut().filter(|w|w.start==item.source_start&&w.end==item.source_end&&w.sha==item.group_sha256&&usize::from(w.first+w.count)==item.group_index){last.count+=1;}
                else{groups.push(Witness{start:item.source_start,end:item.source_end,sha:item.group_sha256,first:item.group_index.try_into()?,count:1,total:item.group_blocks.try_into()?,ordinal:item.ordinal});}
            }
            let mut raw=Vec::with_capacity(groups.len()*WITNESS_BYTES);for g in groups{g.encode(&mut raw);}
            let len=raw.len();let end=offset.checked_add(len as u64).context("HTML index overflow")?;
            ensure!(end<=MAX_INDEX_BYTES,"HTML viewport index exceeds 128 MiB; source retained");
            index.write_all(&raw)?;
            pages.push(PageIndex{offset,bytes:len,blocks:(ordinal-first).try_into()?,first,digest:Sha256::digest(&raw).into()});offset=end;
        }
        ensure!(current(),"HTML reader cancelled");
        let (source,stamp,completion,base,text_status)=reader.into_complete_source()?;stamp.check(&std::fs::symlink_metadata(path)?)?;
        ensure!(completion.total_blocks==ordinal&&!pages.is_empty(),"HTML has no complete visible static content");
        // The only publication point: full source digest, grammar, all page
        // witnesses and source descriptor checks have succeeded. No persistent
        // index/catalog registration or partial render can precede this.
        index.flush()?;
        Ok(Self{files:Mutex::new(Files{source,index}),pages,stamp,completion,base,path:path.to_owned(),text_status})
    }
    pub fn page_count(&self)->u32{self.pages.len() as u32}
    pub fn completion(&self)->&HtmlStreamCompletion{&self.completion}
    pub fn source_text_status(&self)->&SourceTextStatus{&self.text_status}
    pub fn read_page(&self,page:u32,current:&dyn Fn()->bool)->Result<VerifiedHtmlPage>{
        ensure!(current(),"HTML reader cancelled");
        let desc=self.pages.get(page.checked_sub(1).context("HTML page starts at 1")? as usize).context("HTML viewport page unavailable")?;
        ensure!(desc.bytes<=MAX_HTML_STREAM_PAGE_BLOCKS*WITNESS_BYTES&&desc.bytes%WITNESS_BYTES==0,"HTML witness page exceeds limit");
        let mut files=self.files.lock().map_err(|_|anyhow!("HTML viewport unavailable"))?;
        self.stamp.check(&files.source.metadata()?)?;self.stamp.check(&std::fs::symlink_metadata(&self.path)?)?;
        let mut raw=vec![0;desc.bytes];files.index.seek(SeekFrom::Start(desc.offset))?;files.index.read_exact(&mut raw)?;
        ensure!(<[u8;32]>::from(Sha256::digest(&raw))==desc.digest,"HTML viewport index integrity mismatch");
        let mut blocks=Vec::with_capacity(desc.blocks);let mut ordinal=desc.first;
        for row in raw.chunks_exact(WITNESS_BYTES){
            ensure!(current(),"HTML reader cancelled");let g=Witness::decode(row)?;
            let len=g.end.checked_sub(g.start).context("Invalid HTML group range")?;
            ensure!(len>0&&len<=MAX_HTML_STREAM_GROUP_SOURCE as u64&&g.end<=self.completion.source_bytes&&g.count>0
                &&g.first.checked_add(g.count).is_some_and(|n|n<=g.total)&&g.total as usize<=MAX_GROUP_BLOCKS&&g.ordinal==ordinal,"Invalid HTML group span or ordinal");
            let mut bytes=vec![0;len as usize];files.source.seek(SeekFrom::Start(g.start))?;files.source.read_exact(&mut bytes)?;
            ensure!(<[u8;32]>::from(Sha256::digest(&bytes))==g.sha,"HTML source group changed after verification");
            let layout=parse_html_layout(&bytes,&self.base)?;
            ensure!(layout.blocks.len()==g.total as usize,"HTML source group projection changed");
            blocks.extend(layout.blocks.into_iter().skip(g.first as usize).take(g.count as usize));ordinal+=u64::from(g.count);
        }
        ensure!(blocks.len()==desc.blocks&&blocks.len()<=MAX_HTML_STREAM_PAGE_BLOCKS&&current(),"Invalid or cancelled HTML viewport");
        self.stamp.check(&files.source.metadata()?)?;self.stamp.check(&std::fs::symlink_metadata(&self.path)?)?;
        Ok(VerifiedHtmlPage{number:page,first_ordinal:desc.first,blocks})
    }
}

#[cfg(test)]
mod tests{
 use super::*;
 #[test]
 fn actual_reader_fallback_paginates_large_verified_document_without_content_copy()->Result<()>{
    let td=tempfile::tempdir()?;let path=td.path().join("large.html");
    let mut f=File::create(&path)?;let mut sha=Sha256::new();let mut size=0u64;
    let mut append=|b:&[u8]|->Result<()>{f.write_all(b)?;sha.update(b);size+=b.len() as u64;Ok(())};
    append(b"<!doctype html><html><head><title>Verified</title></head><body><main>")?;
    let body="界".repeat(10_500);let count=600u64;
    for n in 0..count{append(format!("<p id=\"p{n}\">row-{n}:{body}</p>").as_bytes())?;}
    append(b"</main></body></html>")?;drop(append);f.sync_all()?;drop(f);
    let digest=format!("{:x}",sha.finalize());assert!(size>18*1024*1024);
    assert!(read_html_layout(&path).is_err(),"old native DOM must not admit >16MiB visible markup");
    let HtmlReaderLayout::Stream(reader)=read_html_for_reader(&path,size,&digest,&||true)? else{panic!("strict fallback not used")};
    assert_eq!(reader.completion().source_sha256,digest);assert_eq!(reader.completion().total_blocks,count);
    assert_eq!(reader.source_text_status().bytes(),size);assert_eq!(reader.source_text_status().lines(),Some(1));
    assert_eq!(reader.source_text_status().encoding(),SourceEncoding::Utf8);
    let mut next=count;
    for p in (1..=reader.page_count()).rev(){
        let view=reader.read_page(p,&||true)?;assert!(view.blocks.len()<=MAX_HTML_STREAM_PAGE_BLOCKS);
        assert_eq!(view.first_ordinal+view.blocks.len() as u64,next);next=view.first_ordinal;
        for (i,b) in view.blocks.iter().enumerate(){let n=view.first_ordinal+i as u64;assert_eq!(html_index_block_text(b),format!("row-{n}:{body}"));}
    }
    assert_eq!(next,0);assert!(reader.files.lock().unwrap().index.metadata()?.len()<64*1024);
    assert!(reader.read_page(0,&||true).is_err());assert!(reader.read_page(reader.page_count()+1,&||true).is_err());
    assert!(reader.read_page(1,&||false).is_err());
    assert_eq!(std::fs::metadata(&path)?.len(),size); // no source writes
    eprintln!("verified {size} source bytes, {count} semantic groups, {} bounded pages; private index {} bytes",reader.page_count(),reader.files.lock().unwrap().index.metadata()?.len());
    Ok(())
 }
 #[test]
 fn actual_native_html_text_status_is_exact_raw_not_rendered_text()->Result<()>{
    let td=tempfile::tempdir()?;let path=td.path().join("raw.html");
    let raw="<!doctype html>\r\n<html><body><p>甲😀</p><script>inert</script>\n</body></html>";
    std::fs::write(&path,raw)?;let digest=format!("{:x}",Sha256::digest(raw.as_bytes()));
    let (layout,status)=read_html_for_reader_with_text_status(&path,raw.len() as u64,&digest,&||true)?;
    assert!(matches!(layout,HtmlReaderLayout::Native(_)));
    assert_eq!(status.encoding(),SourceEncoding::Utf8);assert_eq!(status.bytes(),raw.len() as u64);
    assert_eq!(status.lines(),Some(3));assert_eq!(status.line_ending(),Some(SourceLineEnding::Mixed));
    let index=raw.find("😀").unwrap()+"😀".len();
    let column=raw[raw.find("<html>").unwrap()..index].chars().count() as u64+1;
    assert_eq!(status.cursor(0,raw,index),Some((2,column)));
    assert!(read_html_for_reader_with_text_status(&path,raw.len() as u64,&"0".repeat(64),&||true).is_err());
    assert!(read_html_for_reader_with_text_status(&path,raw.len() as u64,&digest,&||false).is_err());
    assert_eq!(std::fs::read(&path)?,raw.as_bytes());Ok(())
 }
 #[test]
 fn exact_eof_and_group_digest_fence_cancellation_and_late_failure()->Result<()>{
    let td=tempfile::tempdir()?;let path=td.path().join("small.html");
    let source=b"<!doctype html><html><body><p>first</p><p>last</p></body></html>";
    std::fs::write(&path,source)?;let sha=format!("{:x}",Sha256::digest(source));
    assert!(matches!(read_html_for_reader(&path,source.len() as u64,&sha,&||true)?,HtmlReaderLayout::Native(_)));
    assert!(read_html_for_reader(&path,source.len() as u64,&"0".repeat(64),&||true).is_err());
    assert!(VerifiedHtmlPages::build(&path,source.len() as u64,&sha,&||false).is_err());
    let pages=VerifiedHtmlPages::build(&path,source.len() as u64,&sha,&||true)?;
    assert_eq!(pages.read_page(1,&||true)?.blocks.len(),2);
    let mut changed=std::fs::OpenOptions::new().write(true).open(&path)?;
    changed.seek(SeekFrom::Start(source.windows(5).position(|b|b==b"first").unwrap() as u64))?;changed.write_all(b"wrong")?;changed.sync_all()?;
    assert!(pages.read_page(1,&||true).is_err());drop(pages);
    std::fs::write(&path,source)?;let pinned=VerifiedHtmlPages::build(&path,source.len() as u64,&sha,&||true)?;
    // Atomic path replacement must not render from a now-detached old handle.
    #[cfg(unix)] {let backup=td.path().join("old.html");std::fs::rename(&path,&backup)?;std::fs::write(&path,source)?;assert!(pinned.read_page(1,&||true).is_err());}
    drop(pinned);
    let bad=b"<!doctype html><html><body><p>first</p><script>bad()</script></body></html>";
    std::fs::write(&path,bad)?;assert!(VerifiedHtmlPages::build(&path,bad.len() as u64,&format!("{:x}",Sha256::digest(bad)),&||true).is_err());
    Ok(())
 }
}
