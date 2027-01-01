//! Bounded streaming semantic HTML, deliberately *not* an arbitrary HTML5
//! tree builder. A strict UTF-8 document/independent-block grammar fences
//! each fragment before the existing HTML5 native layout parser handles it.
//! Unsupported structure fails explicitly; the established large inert
//! embedded-payload snapshot reader remains unchanged.
use super::*;
use sha2::{Digest,Sha256};
use std::{collections::{BTreeSet,VecDeque},io::{BufRead,BufReader}};

pub const HTML_STREAM_SCOPE:&str="strict_explicit_utf8_independent_blocks_v1";
pub const MAX_HTML_STREAM_PAGE_BLOCKS:usize=48;
pub const MAX_HTML_STREAM_PAGE_BYTES:usize=512*1024;
pub const MAX_HTML_STREAM_GROUP_SOURCE:usize=512*1024;
pub const MAX_HTML_STREAM_PAGE_SOURCE:u64=4*1024*1024;
const MAX_TOKEN:usize=64*1024;
const MAX_DEPTH:usize=64;
const MAX_GROUP_BLOCKS:usize=512;
const MAX_GROUP_PROJECTED:usize=2*1024*1024;

#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
pub struct HtmlStreamBlock{
    /// A streaming-scope ordinal, not an old full-DOM index record locator.
    pub ordinal:u64,
    pub block:LayoutBlock,
    /// Exact half-open UTF-8 input bytes for the independently parsed group.
    /// Multiple semantic rows/images in a group share this enclosing range;
    /// never infer a rendered-character offset directly from it.
    pub source_start:u64,pub source_end:u64,pub group_blocks:usize,
    pub group_index:usize,pub group_sha256:[u8;32],
    /// Fragment aliases proved *inside this group*, not global uniqueness.
    /// A separate complete ID-occurrence index (including ambiguous IDs
    /// omitted by the fragment parser) is required for global resolution.
    /// These candidates alone cannot prove uniqueness, even after EOF.
    pub fragment_candidates:Vec<String>,
}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
pub struct HtmlStreamPage{
    pub scope:String,
    pub blocks:Vec<HtmlStreamBlock>,
    pub raw_consumed:u64,
    /// Includes text, resource identifiers, run/cell overhead and fragment
    /// candidates; not a count of Unicode characters.
    pub projected_bytes:usize,
    /// False until the entire source has passed structure and SHA checks.
    pub source_verified:bool,
}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
pub struct HtmlStreamCompletion{
    pub scope:String,pub source_sha256:String,pub source_bytes:u64,pub total_blocks:u64,
    pub metadata:PublicationMetadata,
}


/// Retain the already checked descriptor; do not reopen untrusted resource paths
/// when navigating. Content witnesses are authoritative (metadata alone is not).
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct SourceStamp{
    bytes:u64,modified:std::time::SystemTime,
    #[cfg(unix)] dev:u64,#[cfg(unix)] ino:u64,
}
impl SourceStamp{
    fn from_metadata(m:&std::fs::Metadata)->Result<Self>{
        ensure!(m.is_file()&&!m.file_type().is_symlink(),"HTML source is not a regular file");
        #[cfg(windows)] {use std::os::windows::fs::MetadataExt;ensure!(m.file_attributes()&0x400==0,"HTML source is a reparse point");}
        #[cfg(unix)] use std::os::unix::fs::MetadataExt;
        Ok(Self{bytes:m.len(),modified:m.modified()?,#[cfg(unix)] dev:m.dev(),#[cfg(unix)] ino:m.ino()})
    }
    pub(super) fn check(&self,m:&std::fs::Metadata)->Result<()>{ensure!(Self::from_metadata(m)?==*self,"HTML source changed after verification");Ok(())}
}
pub(super) fn open_source(path:&Path,expected_bytes:u64)->Result<(File,SourceStamp)>{
    let before=SourceStamp::from_metadata(&std::fs::symlink_metadata(path)?)?;
    ensure!(before.bytes==expected_bytes&&expected_bytes<=MAX_HTML_SOURCE_BYTES,"HTML source length changed or exceeds 10240 MiB");
    #[cfg(windows)] let file={use std::os::windows::fs::OpenOptionsExt;std::fs::OpenOptions::new().read(true).custom_flags(0x00200000).open(path)?};
    #[cfg(not(windows))] let file=File::open(path)?;
    before.check(&file.metadata()?)?;before.check(&std::fs::symlink_metadata(path)?)?;
    Ok((file,before))
}

struct Scanner{
    reader:BufReader<File>,offset:u64,expected:u64,digest:Sha256,text_status:SourceTextScan,
}
#[derive(Debug)]
enum TokenKind{Text,Comment,Doctype,Open(Tag),Close(String)}
#[derive(Debug)]
struct Tag{name:String,attrs:BTreeSet<String>,self_close:bool}
struct Token{kind:TokenKind,bytes:Vec<u8>,start:u64}
fn unsupported(message:&str)->anyhow::Error{anyhow!("Unsupported streaming HTML: {message}")}
fn ws(b:u8)->bool{matches!(b,b' '|b'\t'|b'\r'|b'\n'|0x0c)}
fn valid_name(b:u8)->bool{b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'|b':')}
fn void(name:&str)->bool{matches!(name,"br"|"img"|"hr"|"meta"|"link")}
fn wrappers(name:&str)->bool{matches!(name,"div"|"section"|"article"|"main"|"header"|"footer"|"aside")}
fn independent(name:&str)->bool{matches!(name,"h1"|"h2"|"h3"|"h4"|"h5"|"h6"|"p"|"blockquote"|"pre"|"ul"|"ol"|"table"|"img"|"hr")}
fn inline(name:&str)->bool{matches!(name,"a"|"span"|"b"|"strong"|"i"|"em"|"code"|"kbd"|"samp"|"small"|"sub"|"sup"|"mark"|"s"|"del"|"br"|"img")}
fn allowed_child(parent:&str,child:&str,stack:&[String])->bool{
    // Prevent HTML5 implied-closing/misnested formatting from changing the
    // interpretation of a fragment versus the full explicit document.
    if child=="a"&&stack.iter().any(|p|p=="a"){return false}
    match parent{
        "ul"|"ol"=>child=="li",
        "table"=>matches!(child,"thead"|"tbody"|"tfoot"|"tr"),
        "thead"|"tbody"|"tfoot"=>child=="tr",
        "tr"=>matches!(child,"th"|"td"),
        "li"=>inline(child)||matches!(child,"p"|"ul"|"ol"|"pre"),
        "td"|"th"=>inline(child)||matches!(child,"p"|"ul"|"ol"|"pre"),
        "p"|"blockquote"|"pre"|"h1"|"h2"|"h3"|"h4"|"h5"|"h6"=>inline(child),
        p if inline(p)&&!void(p)=>inline(child),
        "head"=>matches!(child,"title"|"meta"|"link"),
        _=>false,
    }
}
fn whitespace_only(parent:&str)->bool{
    matches!(parent,"ul"|"ol"|"table"|"thead"|"tbody"|"tfoot"|"tr"|"head")
}
fn parse_tag(bytes:&[u8])->Result<TokenKind>{
    let s=std::str::from_utf8(bytes).context("Streaming HTML requires UTF-8")?;
    if s.eq_ignore_ascii_case("<!doctype html>"){return Ok(TokenKind::Doctype)}
    if let Some(body)=s.strip_prefix("<!--").and_then(|v|v.strip_suffix("-->")){
        ensure!(!body.contains("--")&&!body.starts_with('>')&&!body.starts_with("->"),
            "Unsupported streaming HTML: ambiguous comment");
        return Ok(TokenKind::Comment)
    }
    let b=s.as_bytes();let end=b.len().checked_sub(1).context("Missing tag terminator")?;
    ensure!(b.first()==Some(&b'<')&&b.last()==Some(&b'>'),"Malformed HTML tag");
    let closing=b.get(1)==Some(&b'/');
    let mut i=if closing{2}else{1};let start=i;
    while i<end&&b[i].is_ascii_alphanumeric(){i+=1;}
    ensure!(i>start&&b[start].is_ascii_alphabetic(),"Unsupported streaming HTML: tag name");
    let name=s[start..i].to_ascii_lowercase();
    let mut attrs=BTreeSet::new();let mut self_close=false;
    if closing{
        ensure!(b[i..end].iter().copied().all(ws),"Unsupported streaming HTML: nonliteral close tag");
        return Ok(TokenKind::Close(name))
    }
    while i<end{
        if b[i]==b'/'&&i+1==end{self_close=true;break}
        ensure!(ws(b[i]),"Unsupported streaming HTML: malformed or unquoted attribute");
        while i<end&&ws(b[i]){i+=1}
        if i==end{break}
        if b[i]==b'/'&&i+1==end{self_close=true;break}
        let start=i;
        while i<end&&valid_name(b[i]){i+=1}
        ensure!(i>start,"Unsupported streaming HTML: attribute name");
        let key=s[start..i].to_ascii_lowercase();
        ensure!(attrs.insert(key),"Unsupported streaming HTML: duplicate attribute");
        let after_name=i;
        while i<end&&ws(b[i]){i+=1}
        if i<end&&b[i]==b'='{
            i+=1;while i<end&&ws(b[i]){i+=1}
            ensure!(i<end&&matches!(b[i],b'\''|b'"'),"Unsupported streaming HTML: attribute value must be quoted");
            let quote=b[i];i+=1;
            while i<end&&b[i]!=quote{i+=1}
            ensure!(i<end,"Malformed HTML attribute quote");i+=1;
        }else{
            // Revisit separators in the next iteration (boolean attribute).
            i=after_name;
        }
    }
    ensure!(!self_close||void(&name),"Unsupported streaming HTML: nonvoid self-closing element");
    Ok(TokenKind::Open(Tag{name,attrs,self_close}))
}
impl Scanner{
    fn one(&mut self)->Result<Option<u8>>{
        let b=self.reader.fill_buf()?.first().copied();
        if let Some(b)=b{
            self.offset=self.offset.checked_add(1).context("HTML offset overflow")?;
            ensure!(self.offset<=self.expected,"Streaming HTML changed size");
            self.digest.update([b]);self.reader.consume(1);
        }Ok(b)
    }
    fn token(&mut self)->Result<Option<Token>>{
        let start=self.offset;
        let Some(first)=self.reader.fill_buf()?.first().copied()else{return Ok(None)};
        let mut bytes=vec![];
        let kind=if first!=b'<'{
            // Fixed-size buffer scan; never read an unbounded text token.
            loop{
                let buf=self.reader.fill_buf()?;
                if buf.is_empty(){break}
                let len=buf.iter().position(|b|*b==b'<').unwrap_or(buf.len());
                ensure!(bytes.len()+len<=MAX_TOKEN,"Streaming HTML token budget exceeded");
                bytes.extend_from_slice(&buf[..len]);self.digest.update(&buf[..len]);
                self.reader.consume(len);
                self.offset=self.offset.checked_add(len as u64).context("HTML offset overflow")?;
                ensure!(self.offset<=self.expected,"Streaming HTML changed size");
                if len==0{break}
            }
            TokenKind::Text
        }else{
            let mut quote=None;
            let mut comment=false;
            loop{
                let b=self.one()?.context("Incomplete HTML tag")?;
                bytes.push(b);ensure!(bytes.len()<=MAX_TOKEN,"Streaming HTML token budget exceeded");
                if bytes.len()==4&&bytes==b"<!--"{comment=true;}
                if comment{
                    if bytes.ends_with(b"-->"){break}
                }else if quote==Some(b){quote=None;}
                else if quote.is_none(){
                    if matches!(b,b'"'|b'\''){quote=Some(b);}
                    else if b==b'>'{break}
                }
            }
            parse_tag(&bytes)?
        };
        let text=std::str::from_utf8(&bytes).context("Streaming HTML requires UTF-8")?;
        ensure!(!text.chars().any(|c|c.is_control()&&!matches!(c,'\t'|'\r'|'\n'|'\u{c}')),
            "Invalid streaming HTML source control character");
        self.text_status.update(&bytes); // accepted complete token, raw physical bytes
        Ok(Some(Token{kind,bytes,start}))
    }
}
fn plain_text(token:&Token)->bool{token.bytes.iter().copied().all(ws)}
fn block_cost(block:&HtmlStreamBlock)->usize{
    let b=&block.block;
    128+b.anchor.as_ref().map_or(0,String::len)+block.fragment_candidates.iter().map(String::len).sum::<usize>()
        +b.runs.iter().map(|r|48+r.text.len()+r.link.as_ref().map_or(0,String::len)).sum::<usize>()
        +b.table_cells.iter().map(|c|32+c.text.len()).sum::<usize>()
        +match &b.kind{
            LayoutKind::Image{resource,alt}=>resource.len()+alt.len(),
            LayoutKind::Formula{expression,notation}=>expression.len()+notation.len(),
            LayoutKind::Media{resource,media_type,label}=>resource.len()+media_type.len()+label.len(),
            _=>0,
        }
}
#[derive(PartialEq,Eq)]
enum DocumentState{Start,Html,AfterHead,Body,AfterBody,Done}

/// A caller-owned sequential stream, bound to the exact reviewed attachment
/// length and SHA256. A page is provisional until completion(); no source
/// index, annotation, global fragment map or "covered" status may commit
/// based on just a successful prefix. No network, JS or CSS execution.
pub struct HtmlStreamingReader{
    scanner:Scanner,expected_sha:String,base:String,state:DocumentState,doctype:bool,
    wrappers:Vec<String>,pending:VecDeque<HtmlStreamBlock>,next_ordinal:u64,
    metadata:PublicationMetadata,completion:Option<HtmlStreamCompletion>,failed:bool,source_stamp:SourceStamp,
}
impl HtmlStreamingReader{
    pub fn open(path:&Path,expected_bytes:u64,expected_sha256:&str)->Result<Self>{
        ensure!(expected_bytes<=MAX_HTML_SOURCE_BYTES&&expected_sha256.len()==64&&
            expected_sha256.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')),
            "Invalid reviewed streaming HTML source identity");
        let base=path.file_name().and_then(|s|s.to_str()).context("HTML filename is not UTF-8")?.to_owned();
        zip_name(&base)?;
        let (file,source_stamp)=open_source(path,expected_bytes)?;
        Ok(Self{scanner:Scanner{reader:BufReader::with_capacity(64*1024,file),offset:0,expected:expected_bytes,digest:Sha256::new(),text_status:SourceTextScan::default()},
            expected_sha:expected_sha256.into(),base,state:DocumentState::Start,doctype:false,wrappers:vec![],pending:VecDeque::new(),
            next_ordinal:0,metadata:Default::default(),completion:None,failed:false,source_stamp})
    }
    pub fn completion(&self)->Option<&HtmlStreamCompletion>{self.completion.as_ref()}
    pub fn metadata(&self)->&PublicationMetadata{&self.metadata}
    fn into_complete_source(self)->Result<(File,SourceStamp,HtmlStreamCompletion,String,SourceTextStatus)>{
        ensure!(!self.failed&&self.pending.is_empty(),"Streaming HTML source is not complete");
        let completion=self.completion.context("Streaming HTML has no verified EOF")?;
        let file=self.scanner.reader.into_inner();self.source_stamp.check(&file.metadata()?)?;
        let text_status=self.scanner.text_status.finish();ensure!(text_status.bytes()==completion.source_bytes,"HTML text metadata byte coverage mismatch");
        Ok((file,self.source_stamp,completion,self.base,text_status))
    }
    fn capture(&mut self,first:Token,tag:Tag,head:bool)->Result<()>{
        let start=first.start;let mut bytes=first.bytes;
        let mut stack=vec![];
        if !void(&tag.name){stack.push(tag.name);}
        while let Some(parent)=stack.last().cloned(){
            let token=self.scanner.token()?.context("Unclosed streaming HTML group")?;
            ensure!(bytes.len()+token.bytes.len()<=MAX_HTML_STREAM_GROUP_SOURCE,
                "Streaming HTML independent group source budget exceeded");
            bytes.extend_from_slice(&token.bytes);
            match token.kind{
                TokenKind::Comment=>(),
                TokenKind::Text=>{
                    if whitespace_only(&parent){ensure!(plain_text(&token),"Unsupported streaming HTML: text outside explicit semantic block");}
                }
                TokenKind::Close(name)=>{
                    ensure!(name==parent,"Unsupported streaming HTML: implied closing or misnested tag");stack.pop();
                }
                TokenKind::Open(tag)=>{
                    ensure!(allowed_child(&parent,&tag.name,&stack),"Unsupported streaming HTML: element requires full DOM context");
                    if !void(&tag.name){stack.push(tag.name);}
                    ensure!(stack.len()<=MAX_DEPTH,"Streaming HTML nesting budget exceeded");
                }
                TokenKind::Doctype=>return Err(unsupported("doctype inside group")),
            }
        }
        // The raw enclosing span is exact; the standard parser determines
        // the same inert/native semantic layout for this confined fragment.
        let layout=parse_html_layout(&bytes,&self.base)?;
        if head{
            ensure!(layout.blocks.is_empty(),"Unsupported streaming HTML: head contains visible blocks");
            self.metadata=layout.metadata;return Ok(())
        }
        ensure!(layout.blocks.len()<=MAX_GROUP_BLOCKS,"Streaming HTML group block budget exceeded");
        let count=layout.blocks.len();let end=self.scanner.offset;let group_sha256: [u8;32]=Sha256::digest(&bytes).into();
        let mut cost=0usize;
        for (index,block) in layout.blocks.into_iter().enumerate(){
            let fragment_candidates=layout.fragment_targets.iter().filter(|(_,i)|**i==index).map(|(k,_)|k.clone()).collect();
            let item=HtmlStreamBlock{ordinal:self.next_ordinal,block,source_start:start,source_end:end,group_blocks:count,group_index:index,group_sha256,fragment_candidates};
            let size=block_cost(&item);
            ensure!(size<=MAX_HTML_STREAM_PAGE_BYTES,"Streaming HTML block exceeds page budget");
            cost=cost.checked_add(size).context("Streaming HTML group byte overflow")?;
            ensure!(cost<=MAX_GROUP_PROJECTED,"Streaming HTML group projected budget exceeded");
            self.next_ordinal=self.next_ordinal.checked_add(1).context("Streaming HTML ordinal overflow")?;
            self.pending.push_back(item);
        }
        Ok(())
    }
    fn step(&mut self)->Result<()>{
        let Some(mut token)=self.scanner.token()? else{
            ensure!(self.state==DocumentState::Done&&self.wrappers.is_empty(),"Streaming HTML source structure incomplete");
            let sha=format!("{:x}",self.scanner.digest.clone().finalize());
            ensure!(self.scanner.offset==self.scanner.expected&&sha==self.expected_sha,"Streaming HTML source digest mismatch");
            self.source_stamp.check(&self.scanner.reader.get_ref().metadata()?)?;
            self.completion=Some(HtmlStreamCompletion{scope:HTML_STREAM_SCOPE.into(),source_sha256:sha,
                source_bytes:self.scanner.offset,total_blocks:self.next_ordinal,metadata:self.metadata.clone()});return Ok(())
        };
        // Separate the enum from the owned token to allow capture without
        // double buffering the source bytes.
        match std::mem::replace(&mut token.kind,TokenKind::Text){
            TokenKind::Comment=>Ok(()),
            TokenKind::Text=>{
                ensure!(plain_text(&token),"Unsupported streaming HTML: text outside independent block");Ok(())
            }
            TokenKind::Doctype=>{
                ensure!(self.state==DocumentState::Start&&!self.doctype,"Unsupported streaming HTML: unexpected doctype");
                self.doctype=true;Ok(())
            }
            TokenKind::Open(tag)=>{
                let n=tag.name.as_str();
                match self.state{
                    DocumentState::Start if n=="html"&&tag.attrs.is_empty()&&!tag.self_close=>{self.state=DocumentState::Html;Ok(())}
                    DocumentState::Html if n=="head"&&tag.attrs.is_empty()&&!tag.self_close=>{
                        self.capture(token,tag,true)?;self.state=DocumentState::AfterHead;Ok(())
                    }
                    DocumentState::Html|DocumentState::AfterHead if n=="body"&&tag.attrs.is_empty()&&!tag.self_close=>{
                        self.state=DocumentState::Body;Ok(())
                    }
                    DocumentState::Body if wrappers(n)&&tag.attrs.is_empty()&&!tag.self_close=>{
                        self.wrappers.push(tag.name);ensure!(self.wrappers.len()<=MAX_DEPTH,"Streaming HTML wrapper depth budget exceeded");Ok(())
                    }
                    DocumentState::Body if independent(n)=>self.capture(token,tag,false),
                    _=>Err(unsupported("explicit document/container/independent block required")),
                }
            }
            TokenKind::Close(name)=>{
                if self.state==DocumentState::Body{
                    if let Some(w)=self.wrappers.last(){
                        ensure!(w==&name,"Unsupported streaming HTML: container mismatch");self.wrappers.pop();Ok(())
                    }else{
                        ensure!(name=="body","Unsupported streaming HTML: expected body close");
                        self.state=DocumentState::AfterBody;Ok(())
                    }
                }else if self.state==DocumentState::AfterBody&&name=="html"{
                    self.state=DocumentState::Done;Ok(())
                }else{Err(unsupported("unexpected closing element"))}
            }
        }
    }
    /// A bounded page may contain no visible blocks (only whitespace, head,
    /// or hidden blocks) but reports consumed source progress. None is EOF
    /// only after source verification. Any error permanently poisons reader.
    pub fn next_page(&mut self)->Result<Option<HtmlStreamPage>>{
        ensure!(!self.failed,"Streaming HTML reader is no longer valid");
        let result=self.next_inner();
        if result.is_err(){self.failed=true;self.completion=None;self.pending.clear();}
        result
    }
    fn next_inner(&mut self)->Result<Option<HtmlStreamPage>>{
        if self.completion.is_some()&&self.pending.is_empty(){return Ok(None)}
        let start=self.scanner.offset;
        let mut blocks=vec![];let mut projected=0;
        loop{
            if let Some(front)=self.pending.front(){
                let size=block_cost(front);
                if blocks.len()==MAX_HTML_STREAM_PAGE_BLOCKS||projected+size>MAX_HTML_STREAM_PAGE_BYTES{break}
                projected+=size;blocks.push(self.pending.pop_front().unwrap());
                continue
            }
            if self.completion.is_some()||blocks.len()==MAX_HTML_STREAM_PAGE_BLOCKS||
                self.scanner.offset-start>=MAX_HTML_STREAM_PAGE_SOURCE{break}
            self.step()?;
        }
        if blocks.is_empty()&&self.completion.is_some(){return Ok(None)}
        Ok(Some(HtmlStreamPage{scope:HTML_STREAM_SCOPE.into(),blocks,raw_consumed:self.scanner.offset,
            projected_bytes:projected,source_verified:self.completion.is_some()}))
    }
}

#[path="html_verified_pages.rs"]
mod verified_pages;
pub use verified_pages::*;

#[cfg(test)]
mod tests{
    use super::*;
    use std::io::Write;
    fn write(path:&Path,data:&[u8])->Result<String>{
        std::fs::write(path,data)?;Ok(format!("{:x}",Sha256::digest(data)))
    }
    #[test]
    fn explicit_stream_matches_existing_native_blocks_and_offsets()->Result<()>{
        let temp=tempfile::tempdir()?;let path=temp.path().join("reader.html");
        let source=concat!(
            "<!doctype html><html><head><title>研究</title><meta name=\"citation_title\" content=\"Evidence\"></head><body><main>",
            "<h1 id=\"intro\">研究内容</h1><p id=\"paragraph\"><strong>Bold</strong> <a href=\"#intro\">link</a> <img src=\"plot.png\" alt=\"图\"></p>",
            "<ul><li>A</li><li>B</li></ul><table><thead><tr><th>M</th><th>N</th></tr></thead><tbody><tr><td>1</td><td>2</td></tr></tbody></table>",
            "<p hidden>Private hidden content</p><pre><code>x = 1</code></pre></main></body></html>",
        );
        let sha=write(&path,source.as_bytes())?;
        let mut reader=HtmlStreamingReader::open(&path,source.len() as u64,&sha)?;
        let mut witnessed=vec![];
        while let Some(page)=reader.next_page()?{witnessed.extend(page.blocks);}
        let completed=reader.completion().unwrap();
        assert_eq!(completed.source_sha256,sha);assert_eq!(completed.source_bytes,source.len()as u64);
        let old=read_html_layout(&path)?;
        let blocks=witnessed.iter().map(|b|b.block.clone()).collect::<Vec<_>>();
        assert_eq!(blocks,old.blocks);
        assert_eq!(completed.metadata,old.metadata);
        for (i,b) in witnessed.iter().enumerate(){
            assert_eq!(b.ordinal,i as u64);
            let raw=&source[b.source_start as usize..b.source_end as usize];
            assert!(raw.starts_with('<')&&raw.ends_with('>'));
            if let Some(id)=&b.block.anchor{assert!(raw.contains(id));}
        }
        assert!(witnessed.iter().any(|b|b.fragment_candidates.iter().any(|a|a=="intro")&&
            &source[b.source_start as usize..b.source_end as usize]=="<h1 id=\"intro\">研究内容</h1>"));
        Ok(())
    }
    #[test]
    fn larger_than_dom_budget_visible_document_streams_all_pages()->Result<()>{
        let temp=tempfile::tempdir()?;let path=temp.path().join("large-visible.html");
        let mut file=File::create(&path)?;let mut hash=Sha256::new();let mut size=0u64;
        let mut append=|data:&[u8]|->Result<()>{
            file.write_all(data)?;hash.update(data);size+=data.len()as u64;Ok(())
        };
        append(b"<html><body>")?;
        let text="研究".repeat(5000);
        let count=600u64;
        for i in 0..count{append(format!("<p id=\"block-{i}\">{text} {i}</p>").as_bytes())?;}
        append(b"</body></html>")?;file.sync_all()?;drop(file);
        let sha=format!("{:x}",hash.finalize());
        assert!(size>MAX_MARKUP as u64);
        // The old effective semantic DOM cap still rejects this visible
        // document. The separate streaming path must read the whole source.
        assert!(read_html_layout(&path).is_err());
        let mut r=HtmlStreamingReader::open(&path,size,&sha)?;
        let mut seen=0u64;let mut previous=0u64;let mut pages=0usize;
        let mut file=File::open(&path)?;
        while let Some(page)=r.next_page()?{
            pages+=1;
            assert!(page.blocks.len()<=MAX_HTML_STREAM_PAGE_BLOCKS&&page.projected_bytes<=MAX_HTML_STREAM_PAGE_BYTES);
            for block in page.blocks{
                assert_eq!(block.ordinal,seen);assert!(block.source_start>=previous);
                assert_eq!(block.block.anchor.as_deref(),Some(format!("block-{seen}").as_str()));
                assert!(html_index_block_text(&block.block).ends_with(&format!(" {seen}")));
                assert_eq!(block.group_blocks,1);
                if seen==0||seen+1==count{
                    file.seek(SeekFrom::Start(block.source_start))?;
                    let mut bytes=vec![0;usize::try_from(block.source_end-block.source_start)?];
                    file.read_exact(&mut bytes)?;
                    assert_eq!(bytes,format!("<p id=\"block-{seen}\">{text} {seen}</p>").as_bytes());
                }
                previous=block.source_end;seen+=1;
            }
        }
        assert!(pages>1);assert_eq!(seen,count);
        let complete=r.completion().unwrap();
        assert_eq!(complete.total_blocks,count);assert_eq!(complete.source_sha256,sha);assert_eq!(complete.source_bytes,size);
        Ok(())
    }
    #[test]
    fn late_structure_or_digest_failure_never_certifies_prefix()->Result<()>{
        let temp=tempfile::tempdir()?;let path=temp.path().join("bad.html");
        let mut bad=String::from("<html><body>");
        for _ in 0..(MAX_HTML_STREAM_PAGE_BLOCKS+1){bad.push_str("<p>visible</p>");}
        bad.push_str("<script>unsafe()</script></body></html>");
        let sha=write(&path,bad.as_bytes())?;
        let mut r=HtmlStreamingReader::open(&path,bad.len()as u64,&sha)?;
        let prefix=r.next_page()?.unwrap();
        assert_eq!(prefix.blocks.len(),MAX_HTML_STREAM_PAGE_BLOCKS);assert!(!prefix.source_verified);
        assert!(r.next_page().is_err());assert!(r.completion().is_none());assert!(r.next_page().is_err());
        let good=b"<html><body><p id=\"duplicate\">hi</p><p id=\"duplicate\">there</p></body></html>";
        let sha=write(&path,good)?;
        let mut r=HtmlStreamingReader::open(&path,good.len()as u64,&"0".repeat(64))?;
        assert!(r.next_page().is_err()&&r.completion().is_none());
        let mut r=HtmlStreamingReader::open(&path,good.len()as u64,&sha)?;
        let page=r.next_page()?.unwrap();
        // Candidate IDs are intentionally not globally resolved until an
        // external verified projection checks uniqueness across all groups.
        assert_eq!(page.blocks.iter().filter(|b|b.fragment_candidates==["duplicate"]).count(),2);
        assert!(r.completion().is_some());assert!(page.source_verified);
        for input in [
            "<html><body><div hidden><p>concealed</p></div></body></html>",
            "<html><body><p>a<p>b</p></p></body></html>",
            "<html><body><p id=unquoted>unsupported</p></body></html>",
            "<html><body><p><a href=\"x\"><a href=\"y\">nested</a></a></p></body></html>",
            "<html><body><p>visible</p></body></html><!-- bad --!> -->",
        ]{
            let sha=write(&path,input.as_bytes())?;
            let mut r=HtmlStreamingReader::open(&path,input.len()as u64,&sha)?;
            assert!(r.next_page().is_err(),"must reject {input}");
            assert!(r.completion().is_none());
        }
        Ok(())
    }
}
