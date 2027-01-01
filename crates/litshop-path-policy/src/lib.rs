//! Shared, purely lexical sensitive-location policy for the native tool wire,
//! workspace storage and transfer boundaries. No scan, filesystem access,
//! credential bytes, pattern expansion, or alias creation is performed here.
use std::{error::Error,fmt};
use unicode_normalization::UnicodeNormalization;

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum SensitiveLocatorKind{
    CredentialDirectory,
    CredentialFile,
    PrivateKeyContainer,
    AlternateDataStream,
    InvalidLocator,
}
/// A broker routing signal: a normal file path cannot be used here. The
/// credential manager may separately return an owner-approved exact alias.
/// Neither this value nor its Display/Debug contains the original locator,
/// actual credential value, account, host name, or inferred alias.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct DeniedSensitiveLocator{kind:SensitiveLocatorKind}
impl DeniedSensitiveLocator{
    pub fn kind(self)->SensitiveLocatorKind{self.kind}
}
impl fmt::Display for DeniedSensitiveLocator{
    fn fmt(&self,f:&mut fmt::Formatter<'_>)->fmt::Result{
        match self.kind{
            SensitiveLocatorKind::InvalidLocator=>f.write_str("Invalid locator"),
            _=>f.write_str("Sensitive locator requires an owner-approved credential alias"),
        }
    }
}
impl Error for DeniedSensitiveLocator{}
fn denied(kind:SensitiveLocatorKind)->Option<DeniedSensitiveLocator>{Some(DeniedSensitiveLocator{kind})}
fn folded(s:&str)->String{
    s.nfkc().flat_map(char::to_uppercase).flat_map(char::to_lowercase)
        .collect::<String>().nfkc().collect()
}
fn component(s:&str)->&str{s.trim_end_matches([' ','.'])}
fn directory(s:&str)->bool{
    matches!(s,".ssh"|".aws"|".azure"|".gnupg"|".kube"|".gcloud"|".docker"
        |".password-store"|".vault"|".credentials"|".secrets")
}
fn data_name(s:&str)->bool{
    if matches!(s,".env"|".envrc"|".netrc"|"_netrc"|".npmrc"|".pypirc"|".git-credentials"|".gitconfig-credentials"
        |"credentials"|"credential"|"secrets"|"secret"|"password"|"passwords"|"token"|"tokens"
        |"id_rsa"|"id_dsa"|"id_ecdsa"|"id_ed25519"|"id_ecdsa_sk"|"id_ed25519_sk"
        |"private_key"|"private-key"|"privatekey"|"client_secret"|"client-secret"
        |"service_account"|"service-account"|"ssh_config"|"known_hosts"|"authorized_keys"){return true}
    // Even example/template names can contain real values. Only the owner
    // broker's explicit no-value validation can release a safe derivative.
    if s.starts_with(".env."){return true}
    if s.ends_with(".env"){return true}
    let Some((stem,extension))=s.rsplit_once('.')else{return false};
    // Exact data/config credential names only. Do NOT ban ordinary source
    // modules like credentials.rs, secret_manager.ts, password.py or
    // token_parser.cpp by substring or regular expression.
    matches!(extension,"json"|"jsonl"|"yaml"|"yml"|"toml"|"ini"|"cfg"|"conf"|"txt"|"xml"|"csv"|"properties"|"dat"|"db"|"sqlite"|"sqlite3")
        &&matches!(stem,"credential"|"credentials"|"secret"|"secrets"|"password"|"passwords"
            |"token"|"tokens"|"private_key"|"private-key"|"privatekey"
            |"client_secret"|"client-secret"|"service_account"|"service-account"
            |"id_rsa"|"id_dsa"|"id_ecdsa"|"id_ed25519"|"id_ecdsa_sk"|"id_ed25519_sk")
}
fn key_container(s:&str)->bool{
    s.rsplit_once('.').is_some_and(|(_,ext)|matches!(ext,"key"|"pem"|"p12"|"pfx"|"ppk"|"kdbx"|"jks"|"keystore"))
}

/// Classify a PATH LOCATOR, not arbitrary source code, a prompt, or a URL
/// description. Windows separators, drive/extended prefixes, NTFS trailing
/// dot/space normalization, ADS and Unicode compatibility/case spelling are
/// considered on every OS to preserve portable export invariants.
pub fn classify(path:&str)->Option<DeniedSensitiveLocator>{
    if path.len()>16*1024||path.chars().any(char::is_control){return denied(SensitiveLocatorKind::InvalidLocator)}
    let folded=folded(path);
    if folded.len()>32*1024{return denied(SensitiveLocatorKind::InvalidLocator)}
    let mut parent="";
    for part in folded.split(['/', '\\']).filter(|s|!s.is_empty()){
        let normalized=component(part);
        // Permit drive markers and recognized URI-scheme markers as prefixes
        // only; a colon elsewhere in a path component is an unsafe NTFS ADS.
        if normalized.contains(':'){
            let drive=(parent.is_empty()||parent=="file:")&&normalized.len()==2
                &&normalized.as_bytes()[0].is_ascii_alphabetic()&&normalized.ends_with(':');
            let scheme=parent.is_empty()&&matches!(normalized,"file:"|"http:"|"https:"|"ssh:");
            if !drive&&!scheme{return denied(SensitiveLocatorKind::AlternateDataStream)}
        }
        if directory(normalized)||matches!(parent,".litship"|".litshop")&&normalized=="security"{
            return denied(SensitiveLocatorKind::CredentialDirectory)
        }
        if data_name(normalized){return denied(SensitiveLocatorKind::CredentialFile)}
        if key_container(normalized){return denied(SensitiveLocatorKind::PrivateKeyContainer)}
        if !matches!(normalized,""|"."|"?"){parent=normalized;}
    }
    None
}
pub fn reject_sensitive_locator(path:&str)->Result<(),DeniedSensitiveLocator>{
    match classify(path){Some(error)=>Err(error),None=>Ok(())}
}
pub fn is_sensitive_locator(path:&str)->bool{classify(path).is_some()}

/// Only the FIRST workspace-relative component is ephemeral. A project
/// source directory named results/tmp is not the designated workspace/tmp.
pub fn is_root_tmp(path:&str)->bool{
    if path.len()>16*1024{return false}
    let normalized=folded(path);
    normalized.split(['/', '\\']).next().is_some_and(|part|component(part)=="tmp")
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn exact_credentials_and_unicode_windows_aliases_are_denied_without_leaks(){
        for path in [
            "~/.ssh/id_ed25519","C:\\Users\\Alice\\.SSH\\config","\\\\?\\C:\\Users\\Alice\\.Aws. \\credentials",
            ".ＡＷＳ/config",".ＳＳＨ／id_rsa","/home/user/.azure/msal_token_cache.json",
            ".gnupg/private-keys-v1.d/a.txt","C:/Users/XX/.kube/config","~/.litship/security/records",
            ".litshop/security/db","workspace/.env.local","nested/.envrc",".env.example",".env.template","prod.env","config/credentials.JSON",
            "id_rsa","id_ed25519_sk","private.pem","client-secret.json","data/passwords.txt",
            "safe.txt:stream","safe.txt：stream","C:/data/a:/hidden","C:\\Temp\\normal.txt:secret","a\\.ssh. \\secret",
        ]{
            let e=reject_sensitive_locator(path).unwrap_err();
            assert_eq!(e.to_string(),"Sensitive locator requires an owner-approved credential alias");
            assert!(!format!("{e:?}").contains(path));
        }
    }
    #[test]
    fn source_and_normal_project_paths_are_not_false_positives(){
        for path in [
            ".agents/tools/analysis/main.ts",".agents/skills/demo/SKILL.md","credentials.rs","secret_manager.ts",
            "password.py","tokens.cpp","docs/ssh_configuration.md","docs/passwords-notes.md",
            "id_rsa.pub","src/key_parser.rs","results/final.txt",
            "data/tmp/results.csv","C:/project/main.cpp","/usr/bin/node",
        ]{assert_eq!(classify(path),None,"safe source path rejected");}
    }
    #[test]
    fn root_tmp_only_and_case_compatibility(){
        for path in ["tmp","tmp/x","TMP/x","ＴＭＰ/x","tmp. /x","tmp\\foo"]{assert!(is_root_tmp(path));}
        for path in ["results/tmp/a","tmp-notes/x",".tmp","/tmp/x","data/ＴＭＰ"]{assert!(!is_root_tmp(path));}
    }
}
