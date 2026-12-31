//! Offline Markdown publication adapter. Parse the locked CommonMark/GFM
//! AST directly; do not invoke an HTML compiler, browser, scripting runtime,
//! network or filesystem resource resolver while interpreting document text.
use super::*;
use markdown::{mdast::Node, ParseOptions};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// Independent from the immutable attachment size limit. The reader refuses
/// over-budget Markdown rather than freezing, truncating, or claiming the
/// document was fully parsed.
pub const MAX_MARKDOWN_SOURCE_BYTES: usize = 4 * 1024 * 1024;
const MAX_LINE_BYTES: usize = 64 * 1024;
const MAX_LINES: usize = 100_000;
const MAX_MARKUP_MARKERS: usize = 200_000;
const MAX_NODES: usize = 100_000;
const MAX_DEPTH: usize = 64;
const MAX_BLOCKS: usize = 50_000;
const MAX_RUNS: usize = 200_000;
const MAX_PROJECTED_BYTES: usize = 8 * 1024 * 1024;
const MAX_FORMULA: usize = 64 * 1024;
const MAX_TABLE_CELLS: usize = 1000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MarkdownBlockLocation {
    /// Half-open range of original UTF-8 source bytes, never offsets in
    /// rendered/decoded text. Split inline images and math have their own
    /// source range. A rendered prefix may omit Markdown delimiters.
    pub byte_start: usize,
    pub byte_end: usize,
    pub code_language: Option<String>,
    pub list_depth: u8,
    pub ordinal: Option<u32>,
    pub checked: Option<bool>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MarkdownPublication {
    pub layout: PublicationLayout,
    pub source_sha256: String,
    pub source_bytes: usize,
    /// Same order and count as layout.blocks. Match source SHA before
    /// applying this locator, and never reinterpret it as an HTML index hit.
    pub locations: Vec<MarkdownBlockLocation>,
}
impl MarkdownPublication {
    pub fn source_range(&self, index: usize) -> Option<std::ops::Range<usize>> {
        self.locations.get(index).map(|p| p.byte_start..p.byte_end)
    }
}

type Span = (usize, usize);
fn span(node: &Node, source: &str) -> Result<Span> {
    let p = node.position().context("Markdown node lacks source position")?;
    let (a, b) = (p.start.offset, p.end.offset);
    ensure!(a <= b && b <= source.len() && source.is_char_boundary(a)
        && source.is_char_boundary(b), "Invalid Markdown source byte range");
    Ok((a, b))
}
fn preflight(source: &str) -> Result<()> {
    ensure!(source.len() <= MAX_MARKDOWN_SOURCE_BYTES, "Markdown source byte budget exceeded");
    ensure!(!source.chars().any(|c|c.is_control()&&!matches!(c,'\r'|'\n'|'\t')),
        "Invalid Markdown control character");
    let mut lines = 0usize;
    let mut markers=0usize;
    for line in source.split('\n') {
        lines += 1;
        markers+=line.bytes().filter(|b|matches!(b,b'*'|b'_'|b'~'|b'['|b']'|b'>'|b'|'|b'$'|b'#'|b'!'|96)).count();
        ensure!(markers<=MAX_MARKUP_MARKERS,"Markdown markup marker budget exceeded");
        ensure!(lines <= MAX_LINES && line.len() <= MAX_LINE_BYTES, "Markdown line budget exceeded");
        // Cap extreme structural-marker nesting before the AST parser. Code
        // in fenced blocks is still subject to ordinary line limits.
        let structural = line.bytes().take_while(|b| matches!(b,b' '|b'\t'|b'>'|b'-'|b'+'|b'*')).count();
        ensure!(structural <= 4096, "Markdown structural prefix budget exceeded");
    }
    Ok(())
}
// An adversarial deeply nested tree must not recurse on destruction after a
// budget rejection. Drain children iteratively even on the error path.
struct Parsed(Node);
impl Drop for Parsed {
    fn drop(&mut self) {
        let mut stack = self.0.children_mut().map(std::mem::take).unwrap_or_default();
        while let Some(mut node)=stack.pop(){
            if let Some(children)=node.children_mut(){stack.append(children);}
        }
    }
}
fn inspect<'a>(root:&'a Node,source:&str)->Result<HashMap<&'a str,&'a str>> {
    let mut stack=vec![(root,0usize)];
    let mut definitions=HashMap::new();
    let mut count=0usize;
    while let Some((node,depth))=stack.pop(){
        count+=1;
        ensure!(count<=MAX_NODES&&depth<=MAX_DEPTH,"Markdown AST node/depth budget exceeded");
        if node.position().is_some(){span(node,source)?;}
        if let Node::Definition(d)=node{
            // CommonMark first definition wins in source order.
            definitions.entry(d.identifier.as_str()).or_insert(d.url.as_str());
        }
        if let Some(children)=node.children(){stack.extend(children.iter().rev().map(|n|(n,depth+1)));}
    }
    Ok(definitions)
}
fn local_link(base:&str,raw:&str,fragment_allowed:bool)->Option<String>{
    // No remote, protocol-relative, absolute, query, decoded traversal or
    // backslash URI. A permitted relative locator is still not read here.
    if raw.is_empty()||raw.len()>4096||raw.chars().any(char::is_control){return None}
    let (path,frag)=raw.split_once('#').map_or((raw,None),|(p,f)|(p,Some(f)));
    let frag=match frag{
        None=>None,
        Some(f) if fragment_allowed=>{
            let f=decode_percent(f).ok()?;
            if f.is_empty()||f.len()>256||f.chars().any(|c|c.is_control()||matches!(c,'/'|'\\'|'#'|'?')){return None}
            Some(f)
        }
        Some(_)=>return None,
    };
    if path.is_empty(){return frag.map(|f|format!("#{f}"))}
    if path.split('/').any(|p|decode_percent(p).ok().is_none_or(|v|v=="..")){return None}
    let mut target=resolve_href(base,path).ok()?;
    if let Some(f)=frag{target.push('#');target.push_str(&f);}
    Some(target)
}
fn safe_language(raw:Option<&str>)->Option<String>{
    raw.filter(|v|!v.is_empty()&&v.len()<=32&&v.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'_'|b'-'|b'+'|b'#'))).map(str::to_owned)
}
fn heading_slug(text:&str)->Option<String>{
    let mut out=String::new();
    for c in text.chars().flat_map(char::to_lowercase){
        if c.is_alphanumeric()||matches!(c,'-'|'_'){out.push(c);}
        else if c.is_whitespace()&&!out.ends_with('-')&&!out.is_empty(){out.push('-');}
        if out.len()>240{return None}
    }
    let out=out.trim_matches('-').to_owned();
    (!out.is_empty()).then_some(out)
}
#[derive(Clone, Default)]
struct Style {bold:bool,italic:bool,code:bool,link:Option<String>}
#[derive(Clone,Copy,Default)]
struct Flow { quote:bool, list_depth:u8, ordered:Option<bool>,ordinal:Option<u32>,checked:Option<bool> }
enum Part { Text(LayoutRun,Span), Special(LayoutKind,Span) }
struct Builder<'a>{
    source:&'a str,base:&'a str,definitions:HashMap<&'a str,&'a str>,
    blocks:Vec<LayoutBlock>,locations:Vec<MarkdownBlockLocation>,
    fragments:BTreeMap<String,usize>,heading_next:BTreeMap<String,usize>,title:Option<String>,spent:usize,runs:usize,
}
impl Builder<'_>{
    fn charge(&mut self,n:usize)->Result<()>{
        self.spent=self.spent.checked_add(n).context("Markdown projected byte overflow")?;
        ensure!(self.spent<=MAX_PROJECTED_BYTES,"Markdown projected byte budget exceeded");
        Ok(())
    }
    fn run(&mut self,output:&mut Vec<Part>,text:&str,style:&Style,pos:Span)->Result<()>{
        if text.is_empty(){return Ok(())}
        self.runs+=1;ensure!(self.runs<=MAX_RUNS,"Markdown run budget exceeded");
        self.charge(text.len()+style.link.as_ref().map_or(0,String::len))?;
        output.push(Part::Text(LayoutRun{text:text.to_owned(),bold:style.bold,italic:style.italic,code:style.code,link:style.link.clone()},pos));
        Ok(())
    }
    fn special(&mut self,output:&mut Vec<Part>,kind:LayoutKind,pos:Span)->Result<()>{
        self.charge(match &kind{LayoutKind::Formula{expression,notation}=>expression.len()+notation.len(),
            LayoutKind::Image{resource,alt}=>resource.len()+alt.len(),_=>0})?;
        output.push(Part::Special(kind,pos));Ok(())
    }
    fn math(&mut self,output:&mut Vec<Part>,expression:&str,pos:Span)->Result<()>{
        ensure!(expression.len()<=MAX_FORMULA,"Markdown formula budget exceeded");
        self.special(output,LayoutKind::Formula{expression:expression.into(),notation:"latex".into()},pos)
    }
    fn image(&mut self,output:&mut Vec<Part>,raw:Option<&str>,alt:&str,style:&Style,pos:Span)->Result<()>{
        if let Some(resource)=raw.and_then(|v|local_link(self.base,v,false)){
            self.special(output,LayoutKind::Image{resource,alt:alt.to_owned()},pos)
        }else{
            // Retain readable alt text without the untrusted resource URL.
            if alt.is_empty(){self.run(output,"[image]",style,pos)}else{self.run(output,alt,style,pos)}
        }
    }
    fn inline(&mut self,node:&Node,style:&Style,pos:Span,output:&mut Vec<Part>)->Result<()>{
        let pos=if node.position().is_some(){span(node,self.source)?}else{pos};
        match node{
            Node::Text(v)=>self.run(output,&v.value,style,pos),
            Node::InlineCode(v)=>self.run(output,&v.value,&Style{code:true,..style.clone()},pos),
            Node::Break(_)=>self.run(output,"\n",style,pos),
            Node::InlineMath(v)=>self.math(output,&v.value,pos),
            Node::Image(v)=>self.image(output,Some(&v.url),&v.alt,style,pos),
            Node::ImageReference(v)=>{let raw=self.definitions.get(v.identifier.as_str()).copied();self.image(output,raw,&v.alt,style,pos)},
            Node::Strong(v)=>self.inlines(&v.children,&Style{bold:true,..style.clone()},pos,output),
            Node::Emphasis(v)=>self.inlines(&v.children,&Style{italic:true,..style.clone()},pos,output),
            Node::Delete(v)=>{
                // LayoutRun does not yet represent strike styling. Preserve
                // the visible markers rather than losing this distinction.
                self.run(output,"~~",style,pos)?;
                self.inlines(&v.children,style,pos,output)?;
                self.run(output,"~~",style,pos)
            }
            Node::Link(v)=>self.inlines(&v.children,&Style{link:local_link(self.base,&v.url,true),..style.clone()},pos,output),
            Node::LinkReference(v)=>{
                let link=self.definitions.get(v.identifier.as_str()).and_then(|raw|local_link(self.base,raw,true));
                self.inlines(&v.children,&Style{link,..style.clone()},pos,output)
            }
            // Literal text/code is not HTML interpretation. Event handlers,
            // script tags and embedded URLs can never become active nodes.
            Node::Html(v)=>self.run(output,&v.value,&Style{code:true,link:None,..style.clone()},pos),
            Node::FootnoteReference(v)=>self.run(output,&format!("[^{}]",v.label.as_deref().unwrap_or(&v.identifier)),style,pos),
            _=>if let Some(children)=node.children(){self.inlines(children,style,pos,output)}
                else{let source=self.source;self.run(output,&source[pos.0..pos.1],&Style{code:true,link:None,..style.clone()},pos)}
        }
    }
    fn inlines(&mut self,nodes:&[Node],style:&Style,pos:Span,output:&mut Vec<Part>)->Result<()>{
        for node in nodes{self.inline(node,style,pos,output)?;}Ok(())
    }
    fn emit(&mut self,kind:LayoutKind,runs:Vec<LayoutRun>,cells:Vec<LayoutCell>,range:Span,
        flow:Flow,language:Option<String>)->Result<usize>{
        ensure!(self.blocks.len()<MAX_BLOCKS,"Markdown block budget exceeded");
        let index=self.blocks.len();
        // Stable in this exact source. Heading slug aliases are added
        // separately; the byte anchor is not an HTML fragment/offset.
        let id=format!("md-byte-{}-{}-{index}",range.0,range.1);
        self.charge(id.len()+cells.iter().map(|c|c.text.len()).sum::<usize>())?;
        self.fragments.insert(id.clone(),index);
        self.blocks.push(LayoutBlock{kind,anchor:Some(id),runs,table_cells:cells});
        self.locations.push(MarkdownBlockLocation{byte_start:range.0,byte_end:range.1,
            code_language:language,list_depth:flow.list_depth,ordinal:flow.ordinal,checked:flow.checked});
        Ok(index)
    }
    fn paragraph(&mut self,kind:LayoutKind,nodes:&[Node],range:Span,flow:Flow)->Result<()>{
        let mut parts=vec![];
        self.inlines(nodes,&Style::default(),range,&mut parts)?;
        let heading=matches!(kind,LayoutKind::Heading{..});
        let heading_text=if heading{
            let mut text=String::new();
            for part in &parts{match part{
                Part::Text(t,_)=>text.push_str(&t.text),
                Part::Special(LayoutKind::Image{alt,..},_)=>text.push_str(alt),
                Part::Special(LayoutKind::Formula{expression,..},_)=>text.push_str(expression),
                _=>(),
            }}
            Some(text)
        }else{None};
        let split=parts.iter().any(|p|matches!(p,Part::Special(..)));
        let first=self.blocks.len();
        let mut runs=vec![];let mut current:Option<Span>=None;
        for part in parts {
            match part{
                Part::Text(run,range)=>{current=Some(current.map_or(range,|(a,b)|(a.min(range.0),b.max(range.1))));runs.push(run);}
                Part::Special(special,pos)=>{
                    if !runs.is_empty(){
                        self.emit(kind.clone(),std::mem::take(&mut runs),vec![],current.take().unwrap_or(range),flow,None)?;
                    }
                    self.emit(special,vec![],vec![],pos,flow,None)?;
                }
            }
        }
        if !runs.is_empty(){self.emit(kind,runs,vec![],if split{current.unwrap_or(range)}else{range},flow,None)?;}
        if let Some(text)=heading_text{
            if self.blocks.len()>first{
                if self.title.is_none(){self.title=nonempty(text.chars().take(1024).collect());}
                if let Some(slug)=heading_slug(&text){
                    // Deterministic heading links. Disambiguate repeated
                    // names and reserve synthetic source anchors.
                    let base=if slug.starts_with("md-byte-"){format!("heading-{slug}")}else{slug};
                    let suffix=self.heading_next.entry(base.clone()).or_insert(0);
                    let mut key=if *suffix==0{base.clone()}else{format!("{base}-{suffix}")};
                    while self.fragments.contains_key(&key){*suffix+=1;key=format!("{base}-{suffix}");}
                    *suffix+=1;
                    self.charge(key.len())?;
                    self.fragments.insert(key,first);
                }
            }
        }
        Ok(())
    }
    fn code(&mut self,value:&str,lang:Option<&str>,range:Span,flow:Flow)->Result<()>{
        if matches!(lang,Some("latex"|"tex"|"math")){
            let mut parts=vec![];self.math(&mut parts,value,range)?;
            let Part::Special(kind,span)=parts.pop().unwrap() else{unreachable!()};
            self.emit(kind,vec![],vec![],span,flow,safe_language(lang))?;
        }else{
            let mut parts=vec![];self.run(&mut parts,value,&Style{code:true,..Default::default()},range)?;
            let runs=parts.into_iter().filter_map(|p|match p{Part::Text(r,_)=>Some(r),_=>None}).collect();
            self.emit(LayoutKind::Code,runs,vec![],range,flow,safe_language(lang))?;
        }Ok(())
    }
    fn table(&mut self,nodes:&[Node],flow:Flow)->Result<()>{
        for (index,row) in nodes.iter().enumerate(){
            let Node::TableRow(r)=row else{continue};
            let range=span(row,self.source)?;
            ensure!(r.children.len()<=MAX_TABLE_CELLS,"Markdown table column budget exceeded");
            let mut cells=vec![];let mut runs=vec![];
            for cell in &r.children{
                let Node::TableCell(c)=cell else{continue};
                let mut parts=vec![];self.inlines(&c.children,&Style{bold:index==0,..Default::default()},range,&mut parts)?;
                let mut text=String::new();
                if !cells.is_empty(){self.charge(5)?;self.runs+=1;ensure!(self.runs<=MAX_RUNS,"Markdown run budget exceeded");runs.push(LayoutRun{text:"  |  ".into(),bold:false,italic:false,code:false,link:None});}
                for part in parts{match part{
                    Part::Text(run,_)=>{text.push_str(&run.text);runs.push(run);}
                    Part::Special(kind,_)=>{
                        let value=match kind{LayoutKind::Image{alt,..}=>alt,LayoutKind::Formula{expression,..}=>format!("${expression}$"),_=>String::new()};
                        self.charge(value.len())?;self.runs+=1;ensure!(self.runs<=MAX_RUNS,"Markdown run budget exceeded");text.push_str(&value);
                        runs.push(LayoutRun{text:value,bold:index==0,italic:false,code:false,link:None});
                    }
                }}
                ensure!(text.len()<=MAX_LINE_BYTES,"Markdown table cell text budget exceeded");
                cells.push(LayoutCell{text,header:index==0,col_span:1,row_span:1});
            }
            self.emit(LayoutKind::TableRow,runs,cells,range,flow,None)?;
        }Ok(())
    }
    fn flow(&mut self,node:&Node,flow:Flow)->Result<()>{
        match node{
            Node::Root(v)=>{for n in &v.children{self.flow(n,flow)?;}Ok(())}
            Node::Blockquote(v)=>{for n in &v.children{self.flow(n,Flow{quote:true,..flow})?;}Ok(())}
            Node::List(v)=>{
                for (idx,item) in v.children.iter().enumerate(){
                    let Node::ListItem(item)=item else{continue};
                    let depth=flow.list_depth.saturating_add(1);
                    let ordinal=if v.ordered{Some(v.start.unwrap_or(1).checked_add(u32::try_from(idx)?).context("Markdown list ordinal overflow")?)}else{None};
                    let mut first=true;
                    for n in &item.children{
                        let ctx=Flow{list_depth:depth,ordered:first.then_some(v.ordered),
                            ordinal:if first{ordinal}else{None},checked:if first{item.checked}else{None},..flow};
                        self.flow(n,ctx)?;first=false;
                    }
                }Ok(())
            }
            Node::Heading(v)=>self.paragraph(LayoutKind::Heading{level:v.depth},&v.children,span(node,self.source)?,flow),
            Node::Paragraph(v)=>{
                let kind=if let Some(ordered)=flow.ordered{LayoutKind::ListItem{ordered}}
                    else if flow.quote{LayoutKind::Quote}else{LayoutKind::Paragraph};
                self.paragraph(kind,&v.children,span(node,self.source)?,flow)
            }
            Node::Code(v)=>self.code(&v.value,v.lang.as_deref(),span(node,self.source)?,flow),
            Node::Math(v)=>{
                let range=span(node,self.source)?;
                let mut parts=vec![];self.math(&mut parts,&v.value,range)?;
                let Part::Special(kind,pos)=parts.pop().unwrap()else{unreachable!()};
                self.emit(kind,vec![],vec![],pos,flow,None)?;Ok(())
            }
            Node::Table(v)=>self.table(&v.children,flow),
            Node::ThematicBreak(_)=>{self.emit(LayoutKind::Divider,vec![],vec![],span(node,self.source)?,flow,None)?;Ok(())}
            Node::Html(v)=>self.code(&v.value,Some("html"),span(node,self.source)?,flow),
            Node::Definition(_)=>Ok(()),
            Node::FootnoteDefinition(v)=>{
                let range=span(node,self.source)?;
                let label=format!("[^{}]",v.label.as_deref().unwrap_or(&v.identifier));
                let mut parts=vec![];self.run(&mut parts,&label,&Style::default(),range)?;
                let runs=parts.into_iter().filter_map(|p|match p{Part::Text(r,_)=>Some(r),_=>None}).collect();
                self.emit(LayoutKind::Quote,runs,vec![],range,flow,None)?;
                for n in &v.children{self.flow(n,Flow{quote:true,..flow})?;}Ok(())
            }
            // Unsupported flow syntax is rendered literally, never executed.
            _=>{let source=self.source;let range=span(node,source)?;self.code(&source[range.0..range.1],None,range,flow)}
        }
    }
}

/// Parse immutable UTF-8 Markdown bytes into the shared native publication
/// layout. Neither the source base nor an embedded URL is a filesystem grant.
pub fn parse_markdown_layout(bytes:&[u8],base:&str)->Result<MarkdownPublication>{
    ensure!(bytes.len()<=MAX_MARKDOWN_SOURCE_BYTES,"Markdown source byte budget exceeded");
    zip_name(base)?;
    let source=std::str::from_utf8(bytes).context("Markdown is not UTF-8")?;
    preflight(source)?;
    let mut opts=ParseOptions::gfm();
    opts.constructs.math_flow=true;opts.constructs.math_text=true;
    let parsed=Parsed(markdown::to_mdast(source,&opts).map_err(|_|anyhow!("Malformed Markdown"))?);
    let definitions=inspect(&parsed.0,source)?;
    let mut builder=Builder{source,base,definitions,blocks:vec![],locations:vec![],fragments:BTreeMap::new(),heading_next:BTreeMap::new(),title:None,spent:0,runs:0};
    builder.flow(&parsed.0,Flow::default())?;
    let metadata=PublicationMetadata{title:builder.title,..Default::default()};
    Ok(MarkdownPublication{layout:PublicationLayout{metadata,blocks:builder.blocks,fragment_targets:builder.fragments},
        source_sha256:format!("{:x}",Sha256::digest(bytes)),source_bytes:bytes.len(),locations:builder.locations})
}
/// Reads only the caller-selected document, never referenced resources. The
/// caller must verify the attachment identity/hash and resource-root approval.
pub fn read_markdown_layout(path:&Path)->Result<MarkdownPublication>{
    let base=path.file_name().and_then(|s|s.to_str()).context("Markdown filename is not UTF-8")?;
    let file=File::open(path)?;
    let meta=file.metadata()?;
    ensure!(meta.is_file()&&meta.len()<=MAX_MARKDOWN_SOURCE_BYTES as u64,"Markdown source byte budget exceeded");
    let mut bytes=vec![];
    file.take(MAX_MARKDOWN_SOURCE_BYTES as u64+1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64==meta.len(),"Markdown source changed during read");
    parse_markdown_layout(&bytes,base)
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn typed_markdown_retains_exact_utf8_source_locations() -> Result<()> {
        let source=concat!(
            "# 研究结果\r\n\r\n",
            "**重要** 和 *限制*，代码 \x60α=1\x60。 [局部](#研究结果)\r\n\r\n",
            "3. 第三项\r\n   - [x] 完成\r\n\r\n",
            "| 方法 | 结果 |\r\n|---|---|\r\n| A | 0.95 |\r\n\r\n",
            "~~~rust\r\nlet answer = 42;\r\n~~~\r\n\r\n",
            "内联 $x^2$ 结束。\r\n\r\n",
            "$$\r\n\\frac{a}{b}\r\n$$\r\n\r\n",
            "~~~latex\r\n\\sqrt{x}\r\n~~~\r\n\r\n",
            "![曲线](figures/plot.png)\r\n\r\n",
            "# 研究结果\r\n",
        );
        let doc=parse_markdown_layout(source.as_bytes(),"paper.md")?;
        assert_eq!(doc.source_sha256,format!("{:x}",Sha256::digest(source.as_bytes())));
        assert_eq!(doc.source_bytes,source.len());
        assert_eq!(doc.layout.metadata.title.as_deref(),Some("研究结果"));
        assert_eq!(doc.locations.len(),doc.layout.blocks.len());
        for (i,block) in doc.layout.blocks.iter().enumerate(){
            let range=doc.source_range(i).unwrap();
            assert!(source.is_char_boundary(range.start)&&source.is_char_boundary(range.end)&&range.start<=range.end);
            assert_eq!(doc.layout.resolve_fragment(block.anchor.as_deref().unwrap()),Some(i));
        }
        let first=doc.layout.resolve_fragment("研究结果").unwrap();
        assert_eq!(&source[doc.source_range(first).unwrap()],"# 研究结果");
        let duplicate=doc.layout.resolve_fragment("研究结果-1").unwrap();assert_ne!(first,duplicate);
        let block=&doc.layout.blocks[1];
        assert!(block.runs.iter().any(|r|r.text=="重要"&&r.bold));
        assert!(block.runs.iter().any(|r|r.text=="限制"&&r.italic));
        assert!(block.runs.iter().any(|r|r.text=="α=1"&&r.code));
        assert!(block.runs.iter().any(|r|r.text=="局部"&&r.link.as_deref()==Some("#研究结果")));
        let ordered=doc.layout.blocks.iter().position(|b|matches!(b.kind,LayoutKind::ListItem{ordered:true})).unwrap();
        assert_eq!(doc.locations[ordered].ordinal,Some(3));
        let nested=doc.layout.blocks.iter().position(|b|matches!(b.kind,LayoutKind::ListItem{ordered:false})).unwrap();
        assert_eq!(doc.locations[nested].list_depth,2);assert_eq!(doc.locations[nested].checked,Some(true));
        let rows=doc.layout.blocks.iter().filter(|b|matches!(b.kind,LayoutKind::TableRow)).collect::<Vec<_>>();
        assert_eq!(rows.len(),2);assert!(rows[0].table_cells[0].header);assert_eq!(rows[1].table_cells[1].text,"0.95");
        let code=doc.layout.blocks.iter().position(|b|matches!(b.kind,LayoutKind::Code)).unwrap();
        assert_eq!(doc.locations[code].code_language.as_deref(),Some("rust"));
        assert!(&source[doc.source_range(code).unwrap()].starts_with("~~~rust"));
        assert_eq!(doc.layout.blocks[code].runs[0].text,"let answer = 42;");
        let equations=doc.layout.blocks.iter().filter_map(|b|if let LayoutKind::Formula{expression,notation}=&b.kind{
            assert_eq!(notation,"latex");Some(expression.as_str())}else{None}).collect::<Vec<_>>();
        assert_eq!(equations,vec!["x^2","\\frac{a}{b}","\\sqrt{x}"]);
        let inline=doc.layout.blocks.iter().position(|b|matches!(&b.kind,LayoutKind::Formula{expression,..} if expression=="x^2")).unwrap();
        assert_eq!(&source[doc.source_range(inline).unwrap()],"$x^2$");
        assert!(doc.layout.blocks.iter().any(|b|matches!(&b.kind,LayoutKind::Image{resource,alt} if resource=="figures/plot.png"&&alt=="曲线")));
        Ok(())
    }
    #[test]
    fn no_active_html_network_or_path_escape_and_literal_references()->Result<()>{
        let temp=tempfile::tempdir()?;
        let path=temp.path().join("notes.md");
        let source=concat!(
            "# Notes\n\n",
            "[local][label] [remote](https://example.invalid/private) [abs](/private/file) [escape](%2e%2e/secret) [scheme](javascript:alert)\n\n",
            "[label]: data/figure.png\n\n",
            "![local](data/figure.png) ![external](https://example.invalid/a.png) ![drive](file:///etc/passwd)\n\n",
            "<script>window.secret()</script>\n\n",
            "<span onclick=\"run()\">literal</span>\n",
        );
        std::fs::write(&path,source)?;
        let doc=read_markdown_layout(&path)?;
        let links=doc.layout.blocks.iter().flat_map(|b|b.runs.iter()).filter_map(|r|r.link.as_deref()).collect::<Vec<_>>();
        assert_eq!(links,vec!["data/figure.png"]);
        let images=doc.layout.blocks.iter().filter_map(|b|if let LayoutKind::Image{resource,..}=&b.kind{Some(resource.as_str())}else{None}).collect::<Vec<_>>();
        assert_eq!(images,vec!["data/figure.png"]);
        assert!(doc.layout.blocks.iter().any(|b|matches!(b.kind,LayoutKind::Code)&&b.runs.iter().any(|r|r.code&&r.text.contains("<script>"))));
        // No resource exists and no external filesystem/network read was
        // required to parse the document. Approved resource reading is separate.
        assert!(!temp.path().join("data").exists());
        assert_eq!(std::fs::read(&path)?,source.as_bytes());
        assert!(local_link("nested/paper.md","a/%2e%2e/private",true).is_none());
        assert!(local_link("paper.md","%2fetc/passwd",true).is_none());
        assert!(local_link("paper.md","a.png#x",false).is_none());
        Ok(())
    }
    #[test]
    fn independent_byte_line_depth_and_marker_budgets_fail_closed()->Result<()>{
        assert!(parse_markdown_layout(&[0xff],"x.md").is_err());
        assert!(parse_markdown_layout(b"a\0b","x.md").is_err());
        assert!(parse_markdown_layout(&vec![b'a';MAX_MARKDOWN_SOURCE_BYTES+1],"x.md").is_err());
        assert!(parse_markdown_layout("a".repeat(MAX_LINE_BYTES+1).as_bytes(),"x.md").is_err());
        let nested=format!("{}deep","> ".repeat(MAX_DEPTH+4));
        assert!(parse_markdown_layout(nested.as_bytes(),"x.md").is_err());
        let reserved=parse_markdown_layout(b"# md-byte-0-1-0\n\n# md-byte-0-1-0","x.md")?;
        assert!(reserved.layout.resolve_fragment("heading-md-byte-0-1-0").is_some());
        assert!(reserved.layout.resolve_fragment("heading-md-byte-0-1-0-1").is_some());
        let empty=parse_markdown_layout(b"","x.md")?;
        assert!(empty.layout.blocks.is_empty()&&empty.locations.is_empty());
        Ok(())
    }
}
