//! Explicit, strict text decoding. No replacement characters or implicit
//! fallback may turn a failed owner encoding choice into a successful open.
//! Uses the already locked encoding_rs implementation; UTF-16 encoding is
//! explicit because the WHATWG encoder uses UTF-8 for UTF-16 input labels.
use anyhow::{Context, Result, ensure};
use encoding_rs::{BIG5, GB18030, GBK, SHIFT_JIS, UTF_16BE, UTF_16LE, UTF_8, WINDOWS_1252, Encoding};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TextEncoding { Utf8, Utf8Bom, Gb18030, Gbk, Gb2312, Big5, ShiftJis, Utf16Le, Utf16Be, Windows1252 }

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DecodedText { pub text:String, pub encoding:TextEncoding, pub bom:bool }

impl TextEncoding {
    pub const ALL:[Self;10]=[Self::Utf8,Self::Utf8Bom,Self::Gb18030,Self::Gbk,Self::Gb2312,
        Self::Big5,Self::ShiftJis,Self::Utf16Le,Self::Utf16Be,Self::Windows1252];
    pub const fn id(self)->&'static str{match self{
        Self::Utf8=>"utf-8",Self::Utf8Bom=>"utf-8-bom",Self::Gb18030=>"gb18030",Self::Gbk=>"gbk",Self::Gb2312=>"gb2312-compatible",
        Self::Big5=>"big5",Self::ShiftJis=>"shift_jis",Self::Utf16Le=>"utf-16le",Self::Utf16Be=>"utf-16be",Self::Windows1252=>"windows-1252",
    }}
    pub const fn label(self)->&'static str{match self{
        Self::Utf8=>"UTF-8",Self::Utf8Bom=>"UTF-8 BOM",Self::Gb18030=>"GB18030",Self::Gbk=>"GBK",Self::Gb2312=>"GB2312 (GBK-compatible)",
        Self::Big5=>"Big5",Self::ShiftJis=>"Shift_JIS",Self::Utf16Le=>"UTF-16 LE",Self::Utf16Be=>"UTF-16 BE",Self::Windows1252=>"Windows-1252",
    }}
    pub fn parse(id:&str)->Option<Self>{Self::ALL.into_iter().find(|enc|enc.id()==id)}
    pub fn default_for_bytes(bytes:&[u8])->Self{
        if bytes.starts_with(&[0xef,0xbb,0xbf]){Self::Utf8Bom}
        else if bytes.starts_with(&[0xff,0xfe]){Self::Utf16Le}
        else if bytes.starts_with(&[0xfe,0xff]){Self::Utf16Be}
        else{Self::Utf8}
    }
    fn codec(self)->&'static Encoding{match self{
        Self::Utf8|Self::Utf8Bom=>UTF_8,Self::Gb18030=>GB18030,Self::Gbk|Self::Gb2312=>GBK,
        Self::Big5=>BIG5,Self::ShiftJis=>SHIFT_JIS,Self::Utf16Le=>UTF_16LE,Self::Utf16Be=>UTF_16BE,Self::Windows1252=>WINDOWS_1252,
    }}
    /// encoding_rs's WHATWG GBK decoder also recognizes GB18030 four-byte
    /// sequences. Restrict the actual selected wire repertoire before using
    /// it. GB2312 compatibility uses the GBK mapping in the original GB2312
    /// lead/trail ranges; this is deliberately *not* advertised as a separate
    /// historically exact GB2312 mapping table (CP936 differs in a few slots).
    fn validate_legacy_range(self,bytes:&[u8])->Result<()>{
        if !matches!(self,Self::Gbk|Self::Gb2312){return Ok(());}
        let mut i=0;
        while i<bytes.len(){
            let lead=bytes[i];i+=1;
            if lead<=0x7f||(self==Self::Gbk&&lead==0x80){continue;}
            let trail=*bytes.get(i).context("Incomplete double-byte character")?;i+=1;
            let valid=if self==Self::Gb2312{
                ((0xa1..=0xa9).contains(&lead)||(0xb0..=0xf7).contains(&lead))&&(0xa1..=0xfe).contains(&trail)
            }else{(0x81..=0xfe).contains(&lead)&&(0x40..=0xfe).contains(&trail)&&trail!=0x7f};
            ensure!(valid,"Bytes outside selected {} double-byte range",self.label());
        }
        Ok(())
    }
    pub fn decode_strict(self,bytes:&[u8])->Result<DecodedText>{
        // UTF-32 is not a supported selection. Its little-endian BOM also
        // starts with a UTF-16LE BOM, so reject ambiguous UTF-32 signatures
        // rather than silently decode an unsupported document as UTF-16.
        ensure!(!bytes.starts_with(&[0xff,0xfe,0,0])&&!bytes.starts_with(&[0,0,0xfe,0xff]),"UTF-32 source encoding is unsupported");
        let detected=Self::default_for_bytes(bytes);
        let bom=detected!=Self::Utf8;
        ensure!(!bom||self==detected,"Source BOM does not match selected {}",self.label());
        ensure!(self!=Self::Utf8Bom||bom,"UTF-8 BOM is absent");
        let body=if bom{&bytes[if self==Self::Utf8Bom{3}else{2}..]}else{bytes};
        self.validate_legacy_range(body)?;
        let text=self.codec().decode_without_bom_handling_and_without_replacement(body)
            .with_context(||format!("Invalid {} byte sequence",self.label()))?.into_owned();
        Ok(DecodedText{text,encoding:self,bom})
    }
    pub fn encode_strict(self,text:&str,bom:bool)->Result<Vec<u8>>{
        ensure!(!bom||matches!(self,Self::Utf8Bom|Self::Utf16Le|Self::Utf16Be),"Invalid encoding/BOM combination");
        ensure!(self!=Self::Utf8Bom||bom,"UTF-8 BOM required");
        let mut bytes=Vec::new();
        match self{
            Self::Utf8|Self::Utf8Bom=>{if bom{bytes.extend_from_slice(&[0xef,0xbb,0xbf]);}bytes.extend_from_slice(text.as_bytes());}
            Self::Utf16Le|Self::Utf16Be=>{
                if bom{bytes.extend_from_slice(if self==Self::Utf16Le{&[0xff,0xfe]}else{&[0xfe,0xff]});}
                for unit in text.encode_utf16(){bytes.extend_from_slice(&if self==Self::Utf16Le{unit.to_le_bytes()}else{unit.to_be_bytes()});}
            }
            _=>{
                let (encoded,_,errors)=self.codec().encode(text);
                ensure!(!errors,"Text is not representable in {}",self.label());
                self.validate_legacy_range(&encoded)?;
                bytes.extend_from_slice(&encoded);
            }
        }
        // Some legacy encoders have non-roundtripping mappings. Do not write
        // a different text value even if the encoder reported no replacement.
        ensure!(self.decode_strict(&bytes)?.text==text,"{} does not preserve edited text exactly",self.label());
        Ok(bytes)
    }
}
impl DecodedText{
    /// Write back with the exact selected encoding and original BOM policy.
    pub fn encode_strict(&self,text:&str)->Result<Vec<u8>>{self.encoding.encode_strict(text,self.bom)}
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test] fn every_explicit_encoding_roundtrips_supported_text(){
        for (encoding,text,bom) in [
            (TextEncoding::Utf8,"中文😀",false),(TextEncoding::Utf8Bom,"中文😀",true),
            (TextEncoding::Gb18030,"中文😀",false),(TextEncoding::Gbk,"中文",false),(TextEncoding::Gb2312,"中文",false),
            (TextEncoding::Big5,"中文",false),(TextEncoding::ShiftJis,"日本語",false),
            (TextEncoding::Utf16Le,"中文😀",true),(TextEncoding::Utf16Be,"中文😀",false),(TextEncoding::Windows1252,"café €",false),
        ]{
            let bytes=encoding.encode_strict(text,bom).unwrap();
            let decoded=encoding.decode_strict(&bytes).unwrap();assert_eq!(decoded.text,text);assert_eq!(decoded.bom,bom);
            assert_eq!(decoded.encode_strict(text).unwrap(),bytes);
            assert_eq!(TextEncoding::parse(encoding.id()),Some(encoding));
        }
    }
    #[test] fn rejects_wrong_bom_malformed_bytes_and_unrepresentable_edits(){
        assert!(TextEncoding::Utf8.decode_strict(&[0xff,0x31]).is_err());
        assert!(TextEncoding::Utf8Bom.decode_strict(b"missing bom").is_err());
        assert!(TextEncoding::Utf16Be.decode_strict(&[0xff,0xfe,0x41,0]).is_err());
        assert!(TextEncoding::Utf16Le.decode_strict(&[0x00,0xd8]).is_err());
        assert!(TextEncoding::Utf16Le.decode_strict(&[0xff,0xfe,0,0,0x41,0,0,0]).is_err());
        assert!(TextEncoding::ShiftJis.decode_strict(&[0x82]).is_err());
        assert!(TextEncoding::Gbk.encode_strict("😀",false).is_err());
        assert!(TextEncoding::Windows1252.encode_strict("中文",false).is_err());
        assert_eq!(TextEncoding::default_for_bytes(&[0xef,0xbb,0xbf,0x41]),TextEncoding::Utf8Bom);
    }
    #[test] fn gbk_and_compatible_gb2312_refuse_broader_wire_repertoires(){
        let wider=TextEncoding::Gb18030.encode_strict("😀",false).unwrap();assert_eq!(wider.len(),4);
        assert!(TextEncoding::Gbk.decode_strict(&wider).is_err());
        assert!(TextEncoding::Gb2312.decode_strict(&wider).is_err());
        assert!(TextEncoding::Gbk.decode_strict(&[0x81,0x40]).is_ok());
        assert!(TextEncoding::Gb2312.decode_strict(&[0x81,0x40]).is_err());
        assert!(TextEncoding::Gb2312.decode_strict(&[0xaa,0xa1]).is_err());
        assert!(TextEncoding::Gb2312.label().contains("compatible"));
    }
}
