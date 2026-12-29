//! Narrow owner-confirmed same-origin browser navigation handoff. This module
//! never opens a URL, accesses browser state, starts a process or performs I/O.
use anyhow::{ensure,Result};
use serde::{Deserialize,Serialize};
use sha2::{Digest,Sha256};
use std::collections::BTreeSet;
use url::Url;
pub const MAX_NAV_LINKS:usize=16;
pub const MAX_NAV_URL:usize=768;
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputLink{pub label:String,pub url:String}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct BrowserLink{pub id:String,pub label:String,pub url:String}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NavigationIdentity{pub tab_id:u64,pub origin:String,pub url:String,pub document:String,pub digest:String}
#[derive(Deserialize)]#[serde(deny_unknown_fields)]
pub(crate) struct NavigationPublish{pub generation:String,pub tab_id:u64,pub origin:String,pub title:String,pub text:String,pub url:String,pub document:String,pub links:Vec<InputLink>}
#[derive(Deserialize)]#[serde(deny_unknown_fields)]
pub(crate) struct NavigationDecision{pub identity:NavigationIdentity,pub action_id:String}
#[derive(Clone,Debug)]pub(crate) struct ReviewedNavigation{pub identity:NavigationIdentity,pub links:Vec<BrowserLink>,pub extension:String}
#[derive(Clone,Debug,Serialize,PartialEq,Eq)]pub(crate) struct NavigationHandoff{pub action_id:String,pub source_url:String,pub target_url:String,pub label:String,pub link_id:String}
// Strictly ordinary literal HTTPS path; no credentials, encoded segments,
// arbitrary query parameters, fragments, nonstandard port or action routes.
// This is an eligibility gate, not proof that a GET has no side effects.
pub fn ordinary_same_origin_url(raw:&str,origin:&str)->bool{
    if raw.len()>MAX_NAV_URL||!raw.is_ascii()||raw.bytes().any(|b|b.is_ascii_control())||raw.contains(['%','\\'])||!super::browser_session::canonical_origin(origin){return false;}
    let Ok(u)=Url::parse(raw)else{return false};if u.as_str()!=raw||u.scheme()!="https"||u.origin().ascii_serialization()!=origin||u.port().is_some()||!u.username().is_empty()||u.password().is_some()||u.query().is_some()||u.fragment().is_some(){return false;}
    let p=u.path();if !p.starts_with('/')||p.contains("//")||!p.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'/'|b'-'|b'_'|b'.'|b'~')){return false;}
    const BLOCKED:&[&str]=&["auth","oauth","sso","login","logon","signin","signout","logout","signup","register","account","accounts","profile","settings","password","reset","captcha","challenge","verify","verification","passport","checkout","payment","pay","purchase","cart","order","orders","admin","delete","remove","unsubscribe","subscribe","confirm","accept","reject","token","session","callback","private","download","export","upload","api","rpc","execute"];
    !p.split(|c:char|!c.is_ascii_alphanumeric()).any(|s|BLOCKED.contains(&s.to_ascii_lowercase().as_str()))&&!p.split('/').any(|s|BLOCKED.contains(&s.to_ascii_lowercase().replace(['-','_','.'],"").as_str()))
}
fn canonical_document(s:&str)->bool{!s.is_empty()&&s.len()<=32&&s.bytes().all(|b|b.is_ascii_digit()||b==b'.')&&s.matches('.').count()<=1&&s.parse::<f64>().is_ok_and(|n|n.is_finite()&&n>0.0)}
fn valid_digest(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}
pub(crate) fn valid_identity(v:&NavigationIdentity)->bool{v.tab_id<=9_007_199_254_740_991&&ordinary_same_origin_url(&v.url,&v.origin)&&canonical_document(&v.document)&&valid_digest(&v.digest)}
pub(crate) fn digest(title:&str,text:&str,url:&str,document:&str,links:&[InputLink])->String{
    let mut h=Sha256::new();for v in [title,text,url,document]{h.update(v.as_bytes());h.update([0]);}for l in links{h.update(l.label.as_bytes());h.update([0]);h.update(l.url.as_bytes());h.update([0]);}hex::encode(h.finalize())
}
pub(crate) fn validate_publish(p:&NavigationPublish,extension:&str,expected_digest:&str)->Result<ReviewedNavigation>{
    let identity=NavigationIdentity{tab_id:p.tab_id,origin:p.origin.clone(),url:p.url.clone(),document:p.document.clone(),digest:expected_digest.to_owned()};
    ensure!(valid_identity(&identity)&&p.links.len()<=MAX_NAV_LINKS&&digest(&p.title,&p.text,&p.url,&p.document,&p.links)==expected_digest,"navigation preview mismatch");
    let mut urls=BTreeSet::new();let mut links=Vec::new();
    for (i,l) in p.links.iter().enumerate(){ensure!(super::browser_session::safe_text(&l.label,256)&&!super::browser_session::sensitive_content(&l.label)&&ordinary_same_origin_url(&l.url,&p.origin)&&l.url!=p.url&&urls.insert(l.url.as_str()),"invalid visible link");links.push(BrowserLink{id:format!("L{}",i+1),label:l.label.clone(),url:l.url.clone()});}
    Ok(ReviewedNavigation{identity,links,extension:extension.to_owned()})
}
#[cfg(test)]mod tests{use super::*;#[test]fn strict_same_origin_paths(){let origin="https://example.org";assert!(ordinary_same_origin_url("https://example.org/articles/123",origin));for bad in ["http://example.org/articles/123","https://other.org/articles/123","https://user@example.org/articles/123","https://example.org:444/articles/123","https://example.org/articles/123?token=x","https://example.org/a#part","https://example.org/%6cogin","https://example.org/log-out","https://example.org/account/remove","https://example.org/a/../b","https://example.org//a","https://example.org/api/v1","file:///etc/passwd"]{assert!(!ordinary_same_origin_url(bad,origin),"accepted {bad}");}}}
