//! Local source metadata collected during the already verified raw input
//! pass. No renderer, filesystem path, external encoding guess or provider
//! metadata enters this scanner. A caller must still verify the original
//! digest before publishing the result.
use std::sync::Arc;

/// Also the exact native literal-source viewport range size.
pub const SOURCE_TEXT_RANGE_BYTES:u64=32*1024;
// 10 GiB / 32 KiB plus the initial or exact EOF boundary.
const MAX_CHECKPOINTS:usize=327_681;

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum SourceEncoding{
    Utf8,Utf8Bom,InvalidUtf8,InvalidUtf8Bom,Utf16LeBom,Utf16BeBom,Utf32LeBom,Utf32BeBom,Unknown,
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum SourceLineEnding{None,Lf,Crlf,Cr,Mixed}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
struct Position{line:u64,column:u64,previous_cr:bool}
impl Default for Position{
    fn default()->Self{Self{line:1,column:1,previous_cr:false}}
}
impl Position{
    fn consume(&mut self,text:&str,ending:&mut u8){
        // Columns count Unicode scalar values, not bytes or glyph widths.
        // CRLF is one logical newline, including across range boundaries.
        for b in text.bytes().filter(|b|b&0xc0!=0x80){
            if self.previous_cr&&b!=b'\n'{*ending|=4;}
            match b{
                b'\r'=>{self.line+=1;self.column=1;self.previous_cr=true;}
                b'\n'=>{
                    if self.previous_cr{*ending|=2;}else{self.line+=1;*ending|=1;}
                    self.column=1;self.previous_cr=false;
                }
                _=>{self.column+=1;self.previous_cr=false;}
            }
        }
    }
}
#[derive(Debug,Clone)]
pub struct SourceTextStatus{
    bytes:u64,encoding:SourceEncoding,lines:Option<u64>,line_ending:Option<SourceLineEnding>,
    checkpoints:Arc<[Option<Position>]>,
}
impl SourceTextStatus{
    pub fn bytes(&self)->u64{self.bytes}
    pub fn encoding(&self)->SourceEncoding{self.encoding}
    pub fn lines(&self)->Option<u64>{self.lines}
    pub fn line_ending(&self)->Option<SourceLineEnding>{self.line_ending}
    /// Called only with the exact currently verified literal UTF-8 range.
    /// The source proof remains the reader's responsibility. No prefix
    /// re-read: the checkpoint exists only on a real Unicode boundary.
    pub fn cursor(&self,range_offset:u64,range_text:&str,byte_index:usize)->Option<(u64,u64)>{
        if !matches!(self.encoding,SourceEncoding::Utf8|SourceEncoding::Utf8Bom)
            ||range_offset%SOURCE_TEXT_RANGE_BYTES!=0||range_offset>self.bytes
            ||range_text.len() as u64!=(self.bytes-range_offset).min(SOURCE_TEXT_RANGE_BYTES){return None;}
        let checkpoint=usize::try_from(range_offset/SOURCE_TEXT_RANGE_BYTES).ok()?;
        let mut position=self.checkpoints.get(checkpoint).copied().flatten()?;
        let prefix=range_text.get(..byte_index)?;
        let prefix=if range_offset==0&&self.encoding==SourceEncoding::Utf8Bom{prefix.strip_prefix('\u{feff}').unwrap_or(prefix)}else{prefix};
        position.consume(prefix,&mut 0);
        Some((position.line,position.column))
    }
}
/// Incremental strict UTF-8 validation and editor line coordinates. The
/// checkpoint count is bounded by the existing 10 GiB HTML source limit.
/// Neither the decoded text nor a second full copy of the file is retained.
pub struct SourceTextScan{
    bytes:u64,prefix:[u8;4],prefix_len:usize,tail:Vec<u8>,invalid:bool,overflow:bool,decoded:bool,
    position:Position,first_scalar:bool,ending:u8,checkpoints:Vec<Option<Position>>,
}
impl Default for SourceTextScan{
    fn default()->Self{Self{bytes:0,prefix:[0;4],prefix_len:0,tail:Vec::new(),invalid:false,overflow:false,decoded:false,
        position:Position::default(),first_scalar:true,ending:0,checkpoints:vec![Some(Position::default())]}}
}
impl SourceTextScan{
    fn valid_text(&mut self,mut text:&str){
        if self.first_scalar&&!text.is_empty(){
            self.first_scalar=false;
            text=text.strip_prefix('\u{feff}').unwrap_or(text);
        }
        self.position.consume(text,&mut self.ending);
    }
    fn decode_part(&mut self,bytes:&[u8]){
        match std::str::from_utf8(bytes){
            Ok(text)=>self.valid_text(text),
            Err(error)=>{
                let (head,tail)=bytes.split_at(error.valid_up_to());
                self.valid_text(std::str::from_utf8(head).expect("UTF-8 valid prefix"));
                if error.error_len().is_none(){self.tail.extend_from_slice(tail);}
                else{self.invalid=true;self.checkpoints.clear();}
            }
        }
    }
    pub fn update(&mut self,mut bytes:&[u8]){
        let prefix_len=(4-self.prefix_len).min(bytes.len());
        self.prefix[self.prefix_len..self.prefix_len+prefix_len].copy_from_slice(&bytes[..prefix_len]);self.prefix_len+=prefix_len;
        while !bytes.is_empty(){
            let segment_len=((SOURCE_TEXT_RANGE_BYTES-self.bytes%SOURCE_TEXT_RANGE_BYTES) as usize).min(bytes.len());
            let (segment,rest)=bytes.split_at(segment_len);bytes=rest;
            if !self.invalid&&!self.overflow{
                if self.tail.is_empty(){self.decode_part(segment);}
                else{
                    let mut joined=std::mem::take(&mut self.tail);joined.extend_from_slice(segment);
                    self.decode_part(&joined);
                }
            }
            let Some(next)=self.bytes.checked_add(segment_len as u64)else{self.overflow=true;self.checkpoints.clear();return;};
            self.bytes=next;
            if self.bytes%SOURCE_TEXT_RANGE_BYTES==0&&!self.invalid&&!self.overflow{
                if self.checkpoints.len()==MAX_CHECKPOINTS{self.overflow=true;self.checkpoints.clear();}
                else{self.checkpoints.push(self.tail.is_empty().then_some(self.position));}
            }
        }
    }
    pub fn finish(mut self)->SourceTextStatus{
        let prefix=&self.prefix[..self.prefix_len];
        let valid=!self.invalid&&!self.overflow&&self.tail.is_empty();
        let encoding=if self.overflow{SourceEncoding::Unknown}
            else if self.decoded{if valid{SourceEncoding::Utf8}else{SourceEncoding::InvalidUtf8}}
            else if prefix.starts_with(&[0xff,0xfe,0,0]){SourceEncoding::Utf32LeBom}
            else if prefix.starts_with(&[0,0,0xfe,0xff]){SourceEncoding::Utf32BeBom}
            else if prefix.starts_with(&[0xff,0xfe]){SourceEncoding::Utf16LeBom}
            else if prefix.starts_with(&[0xfe,0xff]){SourceEncoding::Utf16BeBom}
            else if prefix.starts_with(&[0xef,0xbb,0xbf]){if valid{SourceEncoding::Utf8Bom}else{SourceEncoding::InvalidUtf8Bom}}
            else if valid{SourceEncoding::Utf8}else{SourceEncoding::InvalidUtf8};
        let utf8=matches!(encoding,SourceEncoding::Utf8|SourceEncoding::Utf8Bom);
        if !utf8{self.checkpoints.clear();}
        if self.position.previous_cr{self.ending|=4;}
        let line_ending=utf8.then(||match self.ending{
            0=>SourceLineEnding::None,1=>SourceLineEnding::Lf,2=>SourceLineEnding::Crlf,4=>SourceLineEnding::Cr,_=>SourceLineEnding::Mixed
        });
        SourceTextStatus{bytes:self.bytes,encoding,lines:utf8.then_some(self.position.line),line_ending,checkpoints:self.checkpoints.into()}
    }
}
impl SourceTextStatus{
    /// Small already verified in-memory input (e.g. native Markdown parser).
    pub fn from_bytes(bytes:&[u8])->Self{let mut scan=SourceTextScan::default();scan.update(bytes);scan.finish()}
    /// A strictly decoded in-memory Unicode buffer. The real source codec
    /// has already consumed any physical BOM. A leading U+FEFF *remaining*
    /// in this buffer is therefore a content character and occupies a
    /// column; the internal UTF-8 byte coordinates are not original bytes.
    pub fn from_decoded_text(text:&str)->Self{
        let mut scan=SourceTextScan{decoded:true,first_scalar:false,..Default::default()};
        scan.update(text.as_bytes());scan.finish()
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn decoded_buffer_does_not_reinterpret_remaining_bom_as_original_signature(){
        let text="\u{feff}甲😀\r\nB";
        let status=SourceTextStatus::from_decoded_text(text);
        assert_eq!(status.encoding(),SourceEncoding::Utf8);assert_eq!(status.bytes(),text.len() as u64);
        assert_eq!(status.lines(),Some(2));
        assert_eq!(status.cursor(0,text,"\u{feff}".len()),Some((1,2)));
        assert_eq!(status.cursor(0,text,"\u{feff}甲😀".len()),Some((1,4)));
    }
    #[test]fn exact_utf8_bom_line_col_and_split_crlf(){
        let raw="\u{feff}甲😀\r\nA\rB\n";
        let mut scan=SourceTextScan::default();
        for part in raw.as_bytes().chunks(1){scan.update(part);}
        let status=scan.finish();
        assert_eq!(status.encoding(),SourceEncoding::Utf8Bom);assert_eq!(status.lines(),Some(4));
        assert_eq!(status.line_ending(),Some(SourceLineEnding::Mixed));
        assert_eq!(status.cursor(0,raw,0),Some((1,1)));
        assert_eq!(status.cursor(0,raw,"\u{feff}".len()),Some((1,1)));
        assert_eq!(status.cursor(0,raw,"\u{feff}甲😀".len()),Some((1,3)));
        assert_eq!(status.cursor(0,raw,"\u{feff}甲😀\r\n".len()),Some((2,1)));
        assert_eq!(status.cursor(0,raw,4),None);
        assert_eq!(status.cursor(0,raw,raw.len()),Some((4,1)));
        assert_eq!(SourceTextStatus::from_bytes(b"").lines(),Some(1));
    }
    #[test]fn range_checkpoint_retains_crlf_and_unicode_boundary_exactly(){
        let size=SOURCE_TEXT_RANGE_BYTES as usize;
        let mut raw=vec![b'a';size-1];raw.push(b'\r');raw.extend_from_slice("\n😀B".as_bytes());
        let status=SourceTextStatus::from_bytes(&raw);
        assert_eq!(status.lines(),Some(2));assert_eq!(status.line_ending(),Some(SourceLineEnding::Crlf));
        let page=std::str::from_utf8(&raw[size..]).unwrap();
        assert_eq!(status.cursor(size as u64,page,0),Some((2,1)));
        assert_eq!(status.cursor(size as u64,page,1),Some((2,1)));
        assert_eq!(status.cursor(size as u64,page,5),Some((2,2)));
        let mut raw=vec![b'a';size-1];raw.extend_from_slice("甲\n".as_bytes());
        let status=SourceTextStatus::from_bytes(&raw);assert_eq!(status.lines(),Some(2));
        assert!(status.checkpoints[1].is_none(),"range begins inside UTF-8 character");
        assert_eq!(status.cursor(size as u64,"xy\n",0),None);
    }
    #[test]fn invalid_and_foreign_bom_never_guess_line_or_column(){
        for (bytes,expected) in [(&[0xff,0xfe,0,0][..],SourceEncoding::Utf32LeBom),
            (&[0xff,0xfe,0x41,0][..],SourceEncoding::Utf16LeBom),(&[0xfe,0xff][..],SourceEncoding::Utf16BeBom),
            (&[0,0,0xfe,0xff][..],SourceEncoding::Utf32BeBom),(&[0xef,0xbb,0xbf,0xff][..],SourceEncoding::InvalidUtf8Bom),
            (&[0xe7,0x94][..],SourceEncoding::InvalidUtf8)]{
            let status=SourceTextStatus::from_bytes(bytes);assert_eq!(status.encoding(),expected);
            assert_eq!(status.lines(),None);assert_eq!(status.line_ending(),None);
            assert_eq!(status.cursor(0,"",0),None);
        }
    }
}
