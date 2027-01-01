//! Device-local observation of the ACTUAL reviewed ACP initialize capability.
//! It never authorizes tools, provider login, workspace access or execution.
//! A Both profile uses one frozen exact mode and rechecks the observation at
//! fresh initialize before exposing any tool schema. No provider-brand guess.
use anyhow::{ensure,Context,Result};
use fs2::FileExt;
use serde::{Deserialize,Serialize};
use sha2::{Digest,Sha256};
use std::{collections::{BTreeMap,BTreeSet},fs::{self,File,OpenOptions},io::{Read,Write},path::{Path,PathBuf},time::{SystemTime,UNIX_EPOCH}};
use crate::agent_profiles::{AgentLaunchReview,AgentRegistry,ResearchTransport,default_registry_path};

const MAX_BYTES:u64=128*1024;
const MAX_ENTRIES:usize=64;
// Exact identity changes invalidate immediately. Time expiry makes an old
// unrefreshed observation advisory-only even if the binary is unchanged.
const MAX_OBSERVATION_AGE_MS:u64=30*24*60*60*1000;
fn wall_clock_ms()->Result<u64>{
    let ms=u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
    ensure!(ms>0,"Transport observation clock unavailable");Ok(ms)
}

#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservedToolCapabilities{
    pub native_v1:bool,
    pub system_append:bool,
}
impl ObservedToolCapabilities{
    // Only callers with an actual completed ACP handshake create these
    // observations. Public DTO booleans do not confer any transport grant.
    pub(crate) fn from_initialize(caps:&serde_json::Value)->Self{
        Self{native_v1:crate::acp::research_capability(caps),system_append:crate::agy_session::supports_new_session_instructions(caps)}
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum EffectiveToolMode{Native,Xml}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct EffectiveToolTransport{mode:EffectiveToolMode,expected:Option<ObservedToolCapabilities>}
impl EffectiveToolTransport{
    pub fn mode(self)->EffectiveToolMode{self.mode}
    pub fn uses_xml(self)->bool{self.mode==EffectiveToolMode::Xml}
    pub(crate) fn expected(self)->Option<ObservedToolCapabilities>{self.expected}
    pub fn label(self)->&'static str{match self.mode{EffectiveToolMode::Native=>"native",EffectiveToolMode::Xml=>"xml"}}
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransportProbeWitness{
    profile_revision:u64,
    #[serde(default)]
    observed_at_ms:u64,
    executable_sha256:String,
    binding_sha256:String,
    capabilities:ObservedToolCapabilities,
}
impl TransportProbeWitness{
    pub fn profile_revision(&self)->u64{self.profile_revision}
    pub fn executable_sha256(&self)->&str{&self.executable_sha256}
    pub fn capabilities(&self)->ObservedToolCapabilities{self.capabilities}
    pub(crate) fn observed(review:&AgentLaunchReview,caps:&serde_json::Value)->Result<Self>{
        Ok(Self{profile_revision:review.profile().revision,observed_at_ms:wall_clock_ms().unwrap_or(0),executable_sha256:review.sha256().into(),
            binding_sha256:binding_digest(review)?,capabilities:ObservedToolCapabilities::from_initialize(caps)})
    }
    fn fresh_at(&self,now:u64)->bool{
        self.observed_at_ms>0&&now.checked_sub(self.observed_at_ms).is_some_and(|age|age<=MAX_OBSERVATION_AGE_MS)
    }
    fn matches(&self,review:&AgentLaunchReview)->Result<bool>{
        Ok(self.fresh_at(wall_clock_ms()?)&&self.profile_revision==review.profile().revision&&self.executable_sha256==review.sha256()&&self.binding_sha256==binding_digest(review)?)
    }
}
fn digest(b:&[u8])->String{format!("{:x}",Sha256::digest(b))}
fn profile_key(id:&str)->String{digest(id.as_bytes())}
fn binding_digest(review:&AgentLaunchReview)->Result<String>{
    // Digest only, never persist the profile, path, argv, environment names,
    // proxy endpoint, custom prompt or credentials in this observation cache.
    Ok(digest(&serde_json::to_vec(&(review.profile(),review.program(),review.sha256(),
        review.auxiliary_fingerprint(),review.cwd_fingerprint(),review.network_summary()))?))
}
#[derive(Default,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Cache{version:u16,entries:BTreeMap<String,TransportProbeWitness>}
fn cache_path(registry:&Path)->Result<PathBuf>{Ok(registry.parent().context("Missing device registry directory")?.join("agent-transport-observations.json"))}
fn empty_cache()->Cache{Cache{version:1,entries:BTreeMap::new()}}
fn ordinary_file(meta:&fs::Metadata)->bool{
    #[cfg(windows)]{
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes()&0x400!=0{return false}
    }
    meta.file_type().is_file()
}
fn read_cache(path:&Path,allow_regular_decode_repair:bool)->Result<Cache>{
    let meta=match fs::symlink_metadata(path){Ok(m)=>m,Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(empty_cache()),Err(e)=>return Err(e.into())};
    ensure!(ordinary_file(&meta)&&meta.len()<=MAX_BYTES,"Invalid transport observation cache");
    let mut options=OpenOptions::new();options.read(true);
    #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;options.custom_flags(libc::O_NOFOLLOW);}
    #[cfg(windows)]{use std::os::windows::fs::OpenOptionsExt;options.custom_flags(0x00200000);}
    let file=options.open(path)?;ensure!(ordinary_file(&file.metadata()?),"Invalid transport observation cache file");
    let mut bytes=vec![];file.take(MAX_BYTES+1).read_to_end(&mut bytes)?;ensure!(bytes.len() as u64<=MAX_BYTES,"Transport observation cache too large");
    // A readable bounded ordinary file with an invalid advisory document
    // can be regenerated ONLY on a fresh approved actual observation.
    // Unsafe paths, oversized files or I/O errors remain failures.
    match serde_json::from_slice::<Cache>(&bytes){
        Ok(cache) if cache.version!=1=>anyhow::bail!("Unsupported transport observation cache version"),
        Ok(cache) if cache.entries.len()<=MAX_ENTRIES=>Ok(cache),
        _ if allow_regular_decode_repair=>Ok(empty_cache()),
        _=>anyhow::bail!("Invalid transport observation cache version or contents"),
    }
}
/// Record a real initialized *saved* profile only. No filesystem writes to a
/// project, arbitrary profile argument, or imported research. This is a small
/// advisory settings cache; actual fresh negotiation is still authoritative.
pub(crate) fn remember(review:&AgentLaunchReview,witness:&TransportProbeWitness)->Result<()>{remember_at(&default_registry_path()?,review,witness)}
fn remember_at(registry:&Path,review:&AgentLaunchReview,witness:&TransportProbeWitness)->Result<()>{
    ensure!(witness.matches(review)?,"Transport observation belongs to another reviewed launch");
    let current=AgentRegistry::load(registry)?;
    if !current.profiles.iter().any(|p|p==review.profile()){return Ok(())}
    let path=cache_path(registry)?;let parent=path.parent().context("Missing transport cache directory")?;
    let lock_path=parent.join("agent-transport-observations.lock");
    if let Ok(meta)=fs::symlink_metadata(&lock_path){ensure!(ordinary_file(&meta),"Invalid transport observation lock")}
    let mut options=OpenOptions::new();options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;options.mode(0o600).custom_flags(libc::O_NOFOLLOW);}
    #[cfg(windows)]{use std::os::windows::fs::OpenOptionsExt;options.custom_flags(0x00200000);}
    let lock=options.open(&lock_path)?;ensure!(ordinary_file(&lock.metadata()?),"Invalid transport observation lock file");
    FileExt::try_lock_exclusive(&lock).context("Transport observation cache busy")?;
    let current=AgentRegistry::load(registry)?;
    if !current.profiles.iter().any(|p|p==review.profile()){return Ok(())}
    let mut cache=read_cache(&path,true)?;
    let allowed=current.profiles.iter().map(|p|profile_key(&p.id)).collect::<BTreeSet<_>>();
    let now=wall_clock_ms()?;cache.entries.retain(|k,w|allowed.contains(k)&&w.fresh_at(now));
    cache.entries.insert(profile_key(&review.profile().id),witness.clone());
    ensure!(cache.entries.len()<=MAX_ENTRIES,"Transport observation cache is full");
    let bytes=serde_json::to_vec(&cache)?;ensure!(bytes.len() as u64<=MAX_BYTES,"Transport observation cache too large");
    let mut pending=tempfile::NamedTempFile::new_in(parent)?;pending.write_all(&bytes)?;pending.as_file().sync_all()?;
    pending.persist(&path).map_err(|e|e.error)?;
    #[cfg(unix)]{File::open(parent)?.sync_all()?;}
    Ok(())
}
fn freeze_at(registry:&Path,review:&AgentLaunchReview)->Result<EffectiveToolTransport>{
    match review.profile().research_transport{
        ResearchTransport::Native=>Ok(EffectiveToolTransport{mode:EffectiveToolMode::Native,expected:None}),
        ResearchTransport::Xml=>Ok(EffectiveToolTransport{mode:EffectiveToolMode::Xml,expected:None}),
        ResearchTransport::Both=>{
            let cache=read_cache(&cache_path(registry)?,false)?;
            let witness=cache.entries.get(&profile_key(&review.profile().id)).filter(|w|w.matches(review).unwrap_or(false))
                .context("Tool transport not yet observed for this exact saved profile. Test connection or explicitly select Native/XML.")?;
            Ok(EffectiveToolTransport{mode:if witness.capabilities.native_v1{EffectiveToolMode::Native}else{EffectiveToolMode::Xml},expected:Some(witness.capabilities)})
        }
    }
}
/// Display/filter hint only: no binary hash on a UI repaint. Unknown or
/// edited profile remains unidentified. Every actual launch independently
/// revalidates the complete exact executable/aux/argv/route binding.
pub fn configured_mode_hint(profile:&crate::agent_profiles::AgentProfile)->Option<EffectiveToolMode>{
    match profile.research_transport{
        ResearchTransport::Native=>Some(EffectiveToolMode::Native),
        ResearchTransport::Xml=>Some(EffectiveToolMode::Xml),
        ResearchTransport::Both=>{
            let cache=read_cache(&cache_path(&default_registry_path().ok()?).ok()?,false).ok()?;
            let witness=cache.entries.get(&profile_key(&profile.id))?;
            (witness.profile_revision==profile.revision&&witness.fresh_at(wall_clock_ms().ok()?)).then_some(if witness.capabilities.native_v1{EffectiveToolMode::Native}else{EffectiveToolMode::Xml})
        }
    }
}
pub(crate) fn freeze(review:&AgentLaunchReview)->Result<EffectiveToolTransport>{
    // Explicit mode works without a device cache, including a tool-free
    // transient test profile. Both never uses an unverified brand guess.
    match review.profile().research_transport{
        ResearchTransport::Native=>Ok(EffectiveToolTransport{mode:EffectiveToolMode::Native,expected:None}),
        ResearchTransport::Xml=>Ok(EffectiveToolTransport{mode:EffectiveToolMode::Xml,expected:None}),
        ResearchTransport::Both=>freeze_at(&default_registry_path()?,review),
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::agent_profiles::AgentProfile;
    #[cfg(unix)]
    #[test]
    fn both_needs_actual_exact_profile_observation_and_preserves_frozen_mode()->Result<()>{
        let dir=tempfile::tempdir()?;let registry=dir.path().join("profiles.json");
        let mut profile=AgentProfile::new("Controlled profile".into(),Path::new("/usr/bin/python3").canonicalize()?)?;
        let mut reg=AgentRegistry::load(&registry)?;reg.insert(profile.clone())?;reg.save(&registry)?;
        let initial=profile.review()?;
        assert!(freeze_at(&registry,&initial).is_err());
        let observed=TransportProbeWitness::observed(&initial,&serde_json::json!({"_meta":{"antigravity":{"systemPrompt":{"append":true}}}}))?;
        remember_at(&registry,&initial,&observed)?;
        let xml=freeze_at(&registry,&initial)?;assert!(xml.uses_xml());assert_eq!(xml.expected().unwrap(),ObservedToolCapabilities{native_v1:false,system_append:true});
        let native=TransportProbeWitness::observed(&initial,&serde_json::json!({"_meta":{"litshop.researchTools":{"version":1}}}))?;
        let mut expired=native.clone();expired.observed_at_ms=1;
        let mut future=native.clone();future.observed_at_ms=wall_clock_ms()?.saturating_add(MAX_OBSERVATION_AGE_MS);
        assert!(!expired.fresh_at(wall_clock_ms()?));assert!(!future.fresh_at(wall_clock_ms()?));
        assert!(remember_at(&registry,&initial,&expired).is_err());
        let path=cache_path(&registry)?;
        let mut expired_cache=empty_cache();
        expired_cache.entries.insert(profile_key(&profile.id),expired);
        fs::write(&path,serde_json::to_vec(&expired_cache)?)?;
        assert!(freeze_at(&registry,&initial).is_err());
        fs::write(&path,b"{ malformed cache")?;
        assert!(freeze_at(&registry,&initial).is_err());
        remember_at(&registry,&initial,&native)?;assert_eq!(freeze_at(&registry,&initial)?.mode(),EffectiveToolMode::Native);
        let mut future_cache=empty_cache();future_cache.version=2;
        let future_bytes=serde_json::to_vec(&future_cache)?;fs::write(&path,&future_bytes)?;
        assert!(remember_at(&registry,&initial,&native).is_err());assert_eq!(fs::read(&path)?,future_bytes);
        fs::remove_file(&path)?;let outside=dir.path().join("outside");
        fs::write(&outside,b"untouched")?;
        std::os::unix::fs::symlink(&outside,&path)?;
        assert!(remember_at(&registry,&initial,&native).is_err());assert_eq!(fs::read(&outside)?,b"untouched");
        fs::remove_file(&path)?;remember_at(&registry,&initial,&native)?;
        assert!(xml.uses_xml(),"Already reviewed transport must not change");
        profile.revision=2;reg.update(profile.clone(),1)?;reg.save(&registry)?;
        assert!(freeze_at(&registry,&profile.review()?).is_err());
        profile.research_transport=ResearchTransport::Xml;assert!(freeze_at(&registry,&profile.review()?)?.uses_xml());
        profile.research_transport=ResearchTransport::Native;assert_eq!(freeze_at(&registry,&profile.review()?)?.mode(),EffectiveToolMode::Native);
        Ok(())
    }
}
