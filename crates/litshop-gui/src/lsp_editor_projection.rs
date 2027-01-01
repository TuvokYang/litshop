//! Host-normalized LSP presentation, independent of editor mutation, server
//! launch, workspace grants, and immutable literature readers. No raw URI.
use std::ops::Range;
pub(crate) const MAX_BYTES:usize=2*1024*1024;
const MAX_DIAGNOSTICS:usize=1024;
const MAX_TOKENS:usize=32_768;
const MAX_LINES:usize=50_000;
const MAX_SEQUENCE:u64=9_007_199_254_740_991;
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct Stamp{pub document_id:String,pub server_epoch:String,pub version:u32,pub revision:u64}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) struct Position{pub line:u32,pub character:u32}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) struct Utf16Range{pub start:Position,pub end:Position}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) struct Bytes{pub start:usize,pub end:usize}
#[derive(Clone,Copy,Debug,PartialEq,Eq,PartialOrd,Ord)]
pub(crate) enum Severity{Hint,Info,Warning,Error}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct Diagnostic{
    pub range:Utf16Range,pub bytes:Bytes,pub severity:Option<Severity>,
    pub message:String,pub source:Option<String>,pub code:Option<String>,
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct Token{pub range:Utf16Range,pub bytes:Bytes,pub token_type:String,pub modifiers:Vec<String>}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct Hover{pub range:Utf16Range,pub bytes:Bytes,pub text:String}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct TokenEdit{pub start:usize,pub delete_count:usize,pub tokens:Vec<Token>}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) enum Update{
    Diagnostics{items:Option<Vec<Diagnostic>>},
    SemanticTokens{tokens:Option<Vec<Token>>,result_id:Option<String>},
    /// Host-normalized token-index delta, NOT raw LSP flat-array indices.
    /// Only a separately negotiated transport may submit this.
    SemanticDelta{base_result_id:String,result_id:String,edits:Vec<TokenEdit>},
    Hover{item:Option<Hover>},
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct Frame{pub stamp:Stamp,pub sequence:u64,pub update:Update}
fn opaque(s:&str)->bool{(16..=96).contains(&s.len())&&s.bytes().all(|c|c.is_ascii_alphanumeric()||c==b'-'||c==b'_')}
fn identifier(s:&str)->bool{(1..=64).contains(&s.len())&&s.bytes().all(|c|c.is_ascii_alphanumeric()||matches!(c,b'-'|b'_'|b'.'))}
fn bounded(s:&str,max:usize)->bool{!s.is_empty()&&s.len()<=max&&!s.chars().any(|c|c.is_control()&&c!='\n'&&c!='\r'&&c!='\t')}
fn result_id(s:&str)->bool{bounded(s,256)&&!s.chars().any(char::is_control)}
impl Stamp{
    fn valid(&self)->bool{opaque(&self.document_id)&&opaque(&self.server_epoch)&&self.version>0&&self.version<=i32::MAX as u32&&self.revision>0&&self.revision<=MAX_SEQUENCE}
}
/// Physical lines in the exact UTF-8 buffer. LSP coordinates exclude line
/// terminators, including CRLF and lone CR, and are measured in UTF-16 units.
pub(crate) struct TextSnapshot{text:String,lines:Vec<Range<usize>>}
impl TextSnapshot{
    pub(crate) fn new(text:&str)->Option<Self>{
        if text.len()>MAX_BYTES{return None}
        let b=text.as_bytes();let mut lines=vec![];let(mut start,mut i)=(0,0);
        while i<b.len(){
            match b[i]{b'\r'|b'\n'=>{lines.push(start..i);if lines.len()>=MAX_LINES{return None}if b[i]==b'\r'&&b.get(i+1)==Some(&b'\n'){i+=1}i+=1;start=i;},_=>i+=1}
        }
        lines.push(start..b.len());Some(Self{text:text.into(),lines})
    }
    pub(crate) fn byte_and_scalar(&self,p:Position)->Option<(usize,u32)>{
        let line=self.lines.get(p.line as usize)?;
        let mut units=0u32;let mut scalar=0u32;
        for (off,c) in self.text[line.clone()].char_indices(){
            if units==p.character{return Some((line.start+off,scalar))}
            units+=c.len_utf16()as u32;scalar+=1;
            if units>p.character{return None}
        }
        (units==p.character).then_some((line.end,scalar))
    }
    fn valid_range(&self,r:Utf16Range,b:Bytes)->bool{
        self.byte_and_scalar(r.start).zip(self.byte_and_scalar(r.end)).is_some_and(|((a,_),(z,_))|a<=z&&a==b.start&&z==b.end)
    }
    fn valid_diagnostic(&self,d:&Diagnostic)->bool{
        self.valid_range(d.range,d.bytes)&&bounded(&d.message,8*1024)&&d.source.as_ref().is_none_or(|x|bounded(x,128))&&d.code.as_ref().is_none_or(|x|bounded(x,128))
    }
    fn valid_tokens(&self,tokens:&[Token])->bool{
        if tokens.len()>MAX_TOKENS||tokens.iter().map(|t|t.token_type.len()+t.modifiers.iter().map(String::len).sum::<usize>()).fold(0usize,usize::saturating_add)>MAX_BYTES{return false}
        let mut end=0;
        tokens.iter().all(|t|{
            let valid=self.valid_range(t.range,t.bytes)&&t.range.start.line==t.range.end.line&&t.bytes.start<t.bytes.end&&end<=t.bytes.start
                &&identifier(&t.token_type)&&t.modifiers.len()<=32&&t.modifiers.iter().all(|x|identifier(x));
            end=t.bytes.end;valid
        })
    }
    pub(crate) fn line(&self,line:usize)->Option<(&str,Range<usize>)>{
        let span=self.lines.get(line)?.clone();Some((&self.text[span.clone()],span))
    }
}
/// Missing and empty are different. No server observation means None.
/// Independent streams advance monotonically without rebuilding editor text.
pub(crate) struct Projection{
    stamp:Stamp,source:TextSnapshot,sequence:u64,
    diagnostics:Option<Vec<Diagnostic>>,tokens:Option<Vec<Token>>,result_id:Option<String>,hover:Option<Hover>,
}
impl Projection{
    pub(crate) fn new(stamp:Stamp,text:&str)->Option<Self>{
        if !stamp.valid(){return None}
        Some(Self{stamp,source:TextSnapshot::new(text)?,sequence:0,diagnostics:None,tokens:None,result_id:None,hover:None})
    }
    pub(crate) fn current(&self,stamp:&Stamp,text:&str)->bool{&self.stamp==stamp&&self.source.text==text}
    pub(crate) fn sequence(&self)->u64{self.sequence}
    pub(crate) fn view(&self,stamp:&Stamp,text:&str)->Option<CurrentProjection<'_>>{
        self.current(stamp,text).then_some(CurrentProjection(self))
    }
    /// Atomic replacement after exact document/version/content check. No
    /// stale, unknown or malformed payload can partially recolor the source.
    pub(crate) fn apply(&mut self,text:&str,frame:Frame)->bool{
        if !self.current(&frame.stamp,text)||frame.sequence<=self.sequence||frame.sequence>MAX_SEQUENCE{return false}
        match frame.update{
            Update::Diagnostics{items}=>{
                if items.as_ref().is_some_and(|v|v.len()>MAX_DIAGNOSTICS||v.iter().map(|d|d.message.len()+d.source.as_ref().map_or(0,String::len)+d.code.as_ref().map_or(0,String::len)).fold(0usize,usize::saturating_add)>MAX_BYTES||v.iter().any(|d|!self.source.valid_diagnostic(d))){return false}
                self.diagnostics=items;
            },
            Update::SemanticTokens{tokens,result_id:id}=>{
                if tokens.as_ref().is_some_and(|v|!self.source.valid_tokens(v))||id.as_ref().is_some_and(|s|!result_id(s))||tokens.is_none()&&id.is_some(){return false}
                self.tokens=tokens;self.result_id=id;
            },
            Update::SemanticDelta{base_result_id,result_id:id,edits}=>{
                if self.result_id.as_ref()!=Some(&base_result_id)||!result_id(&id)||id==base_result_id||edits.is_empty()||edits.len()>128{return false}
                let Some(old)=self.tokens.as_ref()else{return false};
                let(mut previous_end,mut total)=(0usize,old.len());
                for edit in &edits{
                    let Some(end)=edit.start.checked_add(edit.delete_count)else{return false};
                    if edit.start<previous_end||end>old.len()||edit.tokens.len()>MAX_TOKENS{return false}
                    let Some(n)=total.checked_sub(edit.delete_count).and_then(|n|n.checked_add(edit.tokens.len()))else{return false};
                    if n>MAX_TOKENS{return false}
                    total=n;previous_end=end;
                }
                let mut next=old.clone();
                for edit in edits.into_iter().rev(){next.splice(edit.start..edit.start+edit.delete_count,edit.tokens);}
                if !self.source.valid_tokens(&next){return false}
                self.tokens=Some(next);self.result_id=Some(id);
            },
            Update::Hover{item}=>{
                if item.as_ref().is_some_and(|h|!self.source.valid_range(h.range,h.bytes)||!bounded(&h.text,8*1024)){return false}
                self.hover=item;
            },
        }
        self.sequence=frame.sequence;true
    }
    fn line(&self,index:usize)->Option<(&str,Range<usize>)>{self.source.line(index)}
    fn diagnostics(&self)->Option<&[Diagnostic]>{self.diagnostics.as_deref()}
    fn tokens(&self)->Option<&[Token]>{self.tokens.as_deref()}
    /// Inert display string only; not Markdown/HTML, no server action/link.
    fn hover_text_at(&self,offset:usize)->Option<String>{
        let contains=|b:Bytes|if b.start==b.end{offset==b.start}else{b.start<=offset&&offset<b.end};
        let mut texts=vec![];
        if let Some(d)=&self.diagnostics{
            for item in d.iter().filter(|d|contains(d.bytes)).take(4){texts.push(plain_text(&item.message));}
        }
        if let Some(h)=self.hover.as_ref().filter(|h|contains(h.bytes)){texts.push(plain_text(&h.text));}
        (!texts.is_empty()).then(||texts.join("\n\n"))
    }
}
/// Borrow scoped to a verified current owner text/stamp snapshot. The
/// owner must reacquire it after an edit, server restart or new frame.
pub(crate) struct CurrentProjection<'a>(&'a Projection);
impl CurrentProjection<'_>{
    pub(crate) fn line(&self,index:usize)->Option<(&str,Range<usize>)>{self.0.line(index)}
    pub(crate) fn diagnostics(&self)->Option<&[Diagnostic]>{self.0.diagnostics()}
    pub(crate) fn tokens(&self)->Option<&[Token]>{self.0.tokens()}
    pub(crate) fn hover_text_at(&self,offset:usize)->Option<String>{self.0.hover_text_at(offset)}
    pub(crate) fn sequence(&self)->u64{self.0.sequence()}
    pub(crate) fn stamp(&self)->&Stamp{&self.0.stamp}
}
pub(crate) fn plain_text(text:&str)->String{
    text.chars().map(|c|if (c.is_control()&&!matches!(c,'\n'|'\t'))||matches!(c,'\u{202A}'..='\u{202E}'|'\u{2066}'..='\u{2069}'|'\u{200E}'|'\u{200F}'){ '�' }else{c}).collect()
}
#[cfg(test)]
mod tests{
    use super::*;
    fn stamp()->Stamp{Stamp{document_id:"editor-document-0001".into(),server_epoch:"language-server-0001".into(),version:1,revision:1}}
    fn pos(line:u32,character:u32)->Position{Position{line,character}}
    fn span(a:u32,z:u32)->Utf16Range{Utf16Range{start:pos(0,a),end:pos(0,z)}}
    fn token(a:u32,z:u32,bytes:Bytes)->Token{Token{range:span(a,z),bytes,token_type:"string".into(),modifiers:vec![]}}
    #[test]
    fn lsp_render_utf16_crlf_surrogates_and_exact_ranges(){
        let t=TextSnapshot::new("中😀x\r\nñ\ry\n").unwrap();
        assert_eq!(t.byte_and_scalar(pos(0,1)),Some((3,1)));
        assert_eq!(t.byte_and_scalar(pos(0,2)),None);
        assert_eq!(t.byte_and_scalar(pos(0,3)),Some((7,2)));
        assert_eq!(t.byte_and_scalar(pos(0,4)),Some((8,3)));
        assert_eq!(t.byte_and_scalar(pos(0,5)),None);
        assert_eq!(t.byte_and_scalar(pos(1,1)),Some((12,1)));
        assert_eq!(t.byte_and_scalar(pos(2,0)),Some((13,0)));
        assert_eq!(t.byte_and_scalar(pos(3,0)),Some((15,0)));
    }
    #[test]
    fn lsp_render_exact_revision_missing_and_normalized_delta_atomic(){
        let text="中😀x";
        let mut p=Projection::new(stamp(),text).unwrap();assert!(p.diagnostics().is_none());
        let f=|sequence,update|Frame{stamp:stamp(),sequence,update};
        let t=token(1,3,Bytes{start:3,end:7});
        assert!(p.apply(text,f(1,Update::SemanticTokens{tokens:Some(vec![t.clone()]),result_id:Some("initial".into())})));
        let wrong=token(2,3,Bytes{start:3,end:7});
        let bad=Update::SemanticDelta{base_result_id:"initial".into(),result_id:"new".into(),edits:vec![TokenEdit{start:0,delete_count:1,tokens:vec![wrong]}]};
        assert!(!p.apply(text,f(2,bad)));assert_eq!(p.sequence(),1);assert_eq!(p.tokens().unwrap(),&[t]);
        let newer=token(3,4,Bytes{start:7,end:8});
        assert!(p.apply(text,f(2,Update::SemanticDelta{base_result_id:"initial".into(),result_id:"new".into(),edits:vec![TokenEdit{start:0,delete_count:1,tokens:vec![newer.clone()]}]})));
        assert_eq!(p.tokens().unwrap(),&[newer]);
        let d=Diagnostic{range:span(1,3),bytes:Bytes{start:3,end:7},severity:None,message:"![image](https://example.invalid)".into(),source:None,code:None};
        assert!(!p.apply("edited",f(3,Update::Diagnostics{items:Some(vec![d.clone()])})));
        let mut stale=f(3,Update::Diagnostics{items:Some(vec![d.clone()])});stale.stamp.version+=1;
        assert!(!p.apply(text,stale));
        assert!(p.apply(text,f(3,Update::Diagnostics{items:Some(vec![d])})));
        assert_eq!(p.hover_text_at(4).as_deref(),Some("![image](https://example.invalid)"));
        assert!(p.apply(text,f(4,Update::Diagnostics{items:Some(vec![])})));
        assert_eq!(p.diagnostics().unwrap().len(),0);assert!(p.hover_text_at(4).is_none());
        assert!(!p.apply(text,f(4,Update::Diagnostics{items:None})));
    }
}
