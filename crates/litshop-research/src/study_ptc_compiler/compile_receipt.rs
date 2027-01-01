//! Test-only strict conversion of a fixed compiler's actual terminal report
//! into compile-check evidence. Never a checked PTC execution artifact, a
//! callable tool, a process launch approval, or raw compiler stdout.
use super::{managed_compiler::ManagedCompilerSummary,PtcLanguage,Report,TS,PY,SOURCE_MAX,OUTPUT_MAX};
use anyhow::{ensure,Result};
use base64::{engine::general_purpose::STANDARD,Engine};
use litshop_plugins::execution_result_guard::ResultGuard;
use serde_json::json;
use sha2::{Digest,Sha256};

const MAX_ISSUES:usize=20;
const MAX_POSITION:u32=(SOURCE_MAX+1) as u32;
fn sha(bytes:&[u8])->String{format!("{:x}",Sha256::digest(bytes))}
fn valid_sha(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))}
fn language_name(language:PtcLanguage)->&'static str{match language{PtcLanguage::TypeScript=>"typescript",PtcLanguage::Python=>"python"}}
fn canonical_number(s:&str,max:usize)->bool{
    !s.is_empty()&&s.len()<=max&&s.bytes().all(|b|b.is_ascii_digit())&&(s.len()==1||!s.starts_with('0'))
}
fn valid_compiler(language:PtcLanguage,value:&str)->bool{
    match language{
        PtcLanguage::TypeScript=>value=="ts-5.7.3",
        PtcLanguage::Python=>{
            let Some(version)=value.strip_prefix("py-")else{return false};
            let mut parts=version.split('.');
            parts.next()==Some("3")&&parts.next().is_some_and(|n|canonical_number(n,3))
                &&parts.next().is_some_and(|n|canonical_number(n,3))&&parts.next().is_none()
        }
    }
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(super) enum FixedDiagnosticCode{TypeScript(u32),PythonSyntax,Entry,TypeScriptDirective}
impl FixedDiagnosticCode{
    fn parse(language:PtcLanguage,value:&str)->Result<Self>{
        if value=="ENTRY"{return Ok(Self::Entry)}
        match language{
            PtcLanguage::Python if value=="PY_SYNTAX"=>Ok(Self::PythonSyntax),
            PtcLanguage::TypeScript if value=="TS_DIRECTIVE"=>Ok(Self::TypeScriptDirective),
            PtcLanguage::TypeScript=>{
                let number=value.strip_prefix("TS").filter(|s|canonical_number(s,6))
                    .and_then(|s|s.parse::<u32>().ok()).filter(|n|*n>0);
                number.map(Self::TypeScript).ok_or_else(||anyhow::anyhow!("invalid fixed TypeScript diagnostic code"))
            },
            _=>anyhow::bail!("invalid fixed Python diagnostic code"),
        }
    }
    pub(super) fn label(self)->String{match self{
        Self::TypeScript(n)=>format!("TS{n}"),Self::PythonSyntax=>"PY_SYNTAX".into(),
        Self::Entry=>"ENTRY".into(),Self::TypeScriptDirective=>"TS_DIRECTIVE".into(),
    }}
}
#[derive(Clone,Debug,Eq,PartialEq)]
pub(super) struct FixedDiagnostic{pub code:FixedDiagnosticCode,pub line:u32,pub column:u32}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(super) enum CompileCheckStatus{Checked,Rejected}
#[derive(Clone,Debug,Eq,PartialEq)]
pub(super) struct EmittedDigest{pub sha256:String,pub byte_count:usize}

/// Only bounded validated metadata. No source, artifact bytes, raw report,
/// paths, arbitrary compiler error, output member, or execution grant.
#[derive(Debug)]
pub(super) struct CompileOnlyReceipt{
    language:PtcLanguage,status:CompileCheckStatus,reported_compiler:String,
    executable_sha256:String,pinned_library_sha256:Option<String>,
    source_sha256:String,driver_sha256:String,review_sha256:String,
    diagnostics:Vec<FixedDiagnostic>,emitted:Option<EmittedDigest>,
}
impl CompileOnlyReceipt{
    pub(super) fn status(&self)->CompileCheckStatus{self.status}
    pub(super) fn reported_compiler(&self)->&str{&self.reported_compiler}
    pub(super) fn diagnostics(&self)->&[FixedDiagnostic]{&self.diagnostics}
    pub(super) fn emitted(&self)->Option<&EmittedDigest>{self.emitted.as_ref()}
    /// Binds the terminal receipt to exactly the independently approved
    /// fixture compiler review, not just a matching source hash or status.
    pub(super) fn matches_review(&self,review:&ManagedCompilerSummary)->bool{
        self.language==review.language&&self.executable_sha256==review.executable_sha256
            &&self.pinned_library_sha256==review.pinned_library_sha256&&self.source_sha256==review.source_sha256
            &&self.driver_sha256==review.driver_sha256&&self.review_sha256==review.review_sha256
    }
    /// This private constructor belongs only to the controlled fixed-driver
    /// fixture after actual terminal process receipt and current review
    /// verification. Unit tests use synthetic reports to attack its decoder.
    pub(super) fn from_report(report:Report,review:&ManagedCompilerSummary,source:&[u8],guard:&ResultGuard)->Result<Self>{
        let language=review.language;
        ensure!(!source.is_empty()&&source.len()<=SOURCE_MAX&&std::str::from_utf8(source).is_ok()
            &&sha(source)==review.source_sha256,"compiler receipt source review changed");
        let driver=match language{PtcLanguage::TypeScript=>TS,PtcLanguage::Python=>PY};
        ensure!(sha(driver.as_bytes())==review.driver_sha256&&valid_sha(&review.executable_sha256)&&valid_sha(&review.review_sha256),
            "compiler receipt review invalid");
        ensure!(match language{
            PtcLanguage::TypeScript=>review.pinned_library_sha256.as_deref().is_some_and(valid_sha),
            PtcLanguage::Python=>review.pinned_library_sha256.is_none(),
        },"compiler receipt library review invalid");
        guard.check_bytes(source)?;
        ensure!(valid_compiler(language,&report.compiler)&&report.issues.len()<=MAX_ISSUES,
            "invalid fixed compiler report identity");
        let mut diagnostics=Vec::with_capacity(report.issues.len());
        for issue in report.issues{
            ensure!(issue.line>0&&issue.line<=MAX_POSITION&&issue.column>0&&issue.column<=MAX_POSITION,
                "invalid fixed compiler diagnostic position");
            diagnostics.push(FixedDiagnostic{code:FixedDiagnosticCode::parse(language,&issue.code)?,line:issue.line,column:issue.column});
        }
        let status=if diagnostics.is_empty(){CompileCheckStatus::Checked}else{CompileCheckStatus::Rejected};
        let emitted_bytes=match (language,status,report.output){
            (PtcLanguage::TypeScript,CompileCheckStatus::Checked,Some(encoded))=>{
                // Bounded encoded input independently of the wire parser.
                ensure!(!encoded.is_empty()&&encoded.len()<=OUTPUT_MAX,"invalid emitted compiler size");
                let bytes=STANDARD.decode(encoded.as_bytes()).map_err(|_|anyhow::anyhow!("invalid emitted compiler encoding"))?;
                ensure!(!bytes.is_empty()&&bytes.len()<=OUTPUT_MAX&&std::str::from_utf8(&bytes).is_ok()
                    &&STANDARD.encode(&bytes)==encoded,"invalid emitted compiler bytes");
                // Guard the actual emitted text, not its base64 transport.
                // Bytes are never carried into this receipt or persisted.
                guard.check_bytes(&bytes)?;
                Some(bytes)
            }
            (PtcLanguage::Python,_,None)|(_,CompileCheckStatus::Rejected,None)=>None,
            _=>anyhow::bail!("fixed compiler output conflicts with check status"),
        };
        let emitted=emitted_bytes.as_ref().map(|bytes|EmittedDigest{sha256:sha(bytes),byte_count:bytes.len()});
        let result=Self{language,status,reported_compiler:report.compiler,executable_sha256:review.executable_sha256.clone(),
            pinned_library_sha256:review.pinned_library_sha256.clone(),source_sha256:review.source_sha256.clone(),
            driver_sha256:review.driver_sha256.clone(),review_sha256:review.review_sha256.clone(),diagnostics,emitted};
        guard.check_bytes(source)?;
        if let Some(bytes)=emitted_bytes.as_ref(){guard.check_bytes(bytes)?;}
        result.validate_disclosure(guard)?;
        // Drop the temporary decoded output here. Only metadata survives.
        Ok(result)
    }
    pub(super) fn validate_disclosure(&self,guard:&ResultGuard)->Result<()>{
        // Guard both individual decoded strings and final serialized
        // projection; no source or output bytes are projected.
        let status=match self.status{CompileCheckStatus::Checked=>"checked",CompileCheckStatus::Rejected=>"rejected"};
        let view=json!({"language":language_name(self.language),"status":status,"compiler":self.reported_compiler,
            "executable_sha256":self.executable_sha256,"library_sha256":self.pinned_library_sha256,
            "source_sha256":self.source_sha256,"driver_sha256":self.driver_sha256,"review_sha256":self.review_sha256,
            "diagnostics":self.diagnostics.iter().map(|d|json!({"code":d.code.label(),"line":d.line,"column":d.column})).collect::<Vec<_>>(),
            "emitted":self.emitted.as_ref().map(|e|json!({"sha256":e.sha256,"byte_count":e.byte_count}))});
        guard.check_json(&view)?;guard.check_bytes(&serde_json::to_vec(&view)?)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use super::super::{decode_fixed_compiler_report,Issue};
    use std::sync::Arc;
    const SOURCE:&[u8]=b"fixed fixture source only";
    fn review(language:PtcLanguage)->ManagedCompilerSummary{
        let driver=match language{PtcLanguage::TypeScript=>TS,PtcLanguage::Python=>PY};
        ManagedCompilerSummary{language,executable_sha256:"a".repeat(64),pinned_library_sha256:(language==PtcLanguage::TypeScript).then(||"b".repeat(64)),
            source_sha256:sha(SOURCE),driver_sha256:sha(driver.as_bytes()),review_sha256:"c".repeat(64)}
    }
    fn report(compiler:&str,issues:Vec<Issue>,output:Option<String>)->Report{
        Report{compiler:compiler.to_owned(),issues,output}
    }
    fn issue(code:&str,line:u32,column:u32)->Issue{Issue{code:code.to_owned(),line,column}}
    fn make(language:PtcLanguage,r:Report)->Result<CompileOnlyReceipt>{
        CompileOnlyReceipt::from_report(r,&review(language),SOURCE,&ResultGuard::default())
    }
    #[test]
    fn fixed_report_decoder_rejects_unknown_missing_duplicate_and_invalid_fields(){
        for raw in [
            r#"{"compiler":"py-3.13.0","issues":[],"output":null,"SYNTHETIC_PRIVATE_UNKNOWN":true}"#,
            r#"{"compiler":"py-3.13.0","issues":[]}"#,
            r#"{"compiler":"py-3.13.0","compiler":"py-3.13.1","issues":[],"output":null}"#,
            r#"{"compiler":"py-3.13.0","issues":[{"code":"PY_SYNTAX","line":1,"column":2,"body":"SYNTHETIC_PRIVATE_UNKNOWN"}],"output":null}"#,
            r#"{"compiler":"py-3.13.0","issues":[{"code":"PY_SYNTAX","line":1,"line":2,"column":2}],"output":null}"#,
            r#"{"compiler":"py-3.13.0","issues":[{"code":"PY_SYNTAX","line":-1,"column":2}],"output":null}"#,
            r#"{"compiler":"py-3.13.0","issues":[],"output":7}"#,
            r#"{"compiler":"py-3.13.0","issues":[],"output":null} extra"#,
        ]{
            let error=decode_fixed_compiler_report(raw.as_bytes()).err().expect("malformed report denied");
            assert!(!error.to_string().contains("SYNTHETIC_PRIVATE_UNKNOWN"),"raw report leaked");
        }
        assert!(decode_fixed_compiler_report(br#"{"compiler":"py-3.13.0","issues":[],"output":null}"#).is_ok());
    }
    #[test]
    fn compiler_id_version_diagnostic_codes_and_positions_are_exact()->Result<()>{
        for version in ["py-2.7.0","py-3.013.0","py-3.13","py-3.13.0-unknown","ts-5.7.3"]{
            assert!(make(PtcLanguage::Python,report(version,vec![],None)).is_err());
        }
        for version in ["ts-5.7.4","ts-5.7.3-extra","py-3.13.0"]{
            assert!(make(PtcLanguage::TypeScript,report(version,vec![issue("TS2322",1,1)],None)).is_err());
        }
        for code in ["TS0","TS0001","TS1234567","TSABC","PY_SYNTAX","UNKNOWN"]{
            assert!(make(PtcLanguage::TypeScript,report("ts-5.7.3",vec![issue(code,1,1)],None)).is_err());
        }
        for code in ["TS2322","TS_DIRECTIVE","SOMETHING"]{
            assert!(make(PtcLanguage::Python,report("py-3.13.0",vec![issue(code,1,1)],None)).is_err());
        }
        for (line,column) in [(0,1),(1,0),(MAX_POSITION+1,1),(1,MAX_POSITION+1)]{
            assert!(make(PtcLanguage::Python,report("py-3.13.0",vec![issue("PY_SYNTAX",line,column)],None)).is_err());
        }
        assert!(make(PtcLanguage::Python,report("py-3.13.0",(0..21).map(|_|issue("ENTRY",1,1)).collect(),None)).is_err());
        let good=make(PtcLanguage::Python,report("py-3.13.0",vec![issue("PY_SYNTAX",2,3),issue("ENTRY",1,1)],None))?;
        assert_eq!(good.status,CompileCheckStatus::Rejected);assert_eq!(good.diagnostics[0].code,FixedDiagnosticCode::PythonSyntax);
        let good=make(PtcLanguage::TypeScript,report("ts-5.7.3",vec![issue("TS2322",3,4),issue("TS_DIRECTIVE",1,1)],None))?;
        assert_eq!(good.diagnostics[0].code,FixedDiagnosticCode::TypeScript(2322));assert_eq!(good.diagnostics[0].column,4);
        Ok(())
    }
    #[test]
    fn output_requires_language_and_status_match_canonical_bounded_actual_text()->Result<()>{
        let emitted=b"exports.run = function run(){};";
        let good=make(PtcLanguage::TypeScript,report("ts-5.7.3",vec![],Some(STANDARD.encode(emitted))))?;
        assert_eq!(good.status,CompileCheckStatus::Checked);
        assert_eq!(good.emitted,Some(EmittedDigest{sha256:sha(emitted),byte_count:emitted.len()}));
        assert!(!format!("{good:?}").contains("exports.run"));
        assert!(make(PtcLanguage::Python,report("py-3.13.0",vec![],None))?.emitted.is_none());
        for output in [None,Some(String::new()),Some("not-base64!".into()),Some(STANDARD.encode([0xff])),Some("Zg".into()),Some("Zh==".into()),Some("A".repeat(OUTPUT_MAX+1))]{
            assert!(make(PtcLanguage::TypeScript,report("ts-5.7.3",vec![],output)).is_err());
        }
        for language in [PtcLanguage::Python,PtcLanguage::TypeScript]{
            let (compiler,code)=if language==PtcLanguage::Python{("py-3.13.0","PY_SYNTAX")}else{("ts-5.7.3","TS2322")};
            assert!(make(language,report(compiler,vec![issue(code,1,1)],Some(STANDARD.encode(emitted)))).is_err());
        }
        assert!(make(PtcLanguage::Python,report("py-3.13.0",vec![],Some(STANDARD.encode(emitted)))).is_err());
        Ok(())
    }
    #[test]
    fn exact_source_and_decoded_output_guard_never_releases_source_bytes()->Result<()>{
        let mut scope=review(PtcLanguage::TypeScript);
        let guard=ResultGuard::default();
        let emitted=b"var marker='SYNTHETIC_GUARDED_OUTPUT';";
        let r=||report("ts-5.7.3",vec![],Some(STANDARD.encode(emitted)));
        assert!(CompileOnlyReceipt::from_report(r(),&scope,b"changed source",&guard).is_err());
        scope.driver_sha256="f".repeat(64);
        assert!(CompileOnlyReceipt::from_report(r(),&scope,SOURCE,&guard).is_err());
        scope=review(PtcLanguage::TypeScript);
        let secret=b"SYNTHETIC_GUARDED_OUTPUT";
        guard.replace_matcher(Arc::new(move|bytes|bytes.windows(secret.len()).any(|w|w==secret)));
        let error=CompileOnlyReceipt::from_report(r(),&scope,SOURCE,&guard).err().expect("decoded emitted text withheld");
        assert!(!error.to_string().contains("SYNTHETIC_GUARDED_OUTPUT"));
        let guard=ResultGuard::default();let receipt=CompileOnlyReceipt::from_report(r(),&scope,SOURCE,&guard)?;
        assert!(receipt.matches_review(&scope));
        let mut other=review(PtcLanguage::TypeScript);other.review_sha256="d".repeat(64);
        assert!(!receipt.matches_review(&other),"same source is not a different compiler review");
        let mut other=review(PtcLanguage::TypeScript);other.executable_sha256="e".repeat(64);
        assert!(!receipt.matches_review(&other));
        assert!(!receipt.matches_review(&review(PtcLanguage::Python)));
        assert!(!format!("{receipt:?}").contains("SYNTHETIC_GUARDED_OUTPUT"));
        guard.block();assert!(receipt.validate_disclosure(&guard).is_err());
        Ok(())
    }
}
