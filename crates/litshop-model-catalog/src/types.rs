use anyhow::{bail,ensure,Context,Result};
use serde::{Deserialize,Serialize};
use serde_json::{Map,Value};
use std::collections::{BTreeMap,BTreeSet};

pub const SCHEMA_VERSION:u32=1;
pub const MAX_CATALOG_BYTES:usize=16*1024*1024;
pub const MAX_MODELS:usize=10_000;
pub const MAX_PROVIDERS:usize=1_000;
pub const MAX_OFFERS:usize=20_000;
pub const MAX_PRICES:usize=100_000;
pub(crate) const MAX_PRICES_PER_METER:usize=256;
const MAX_JSON_FIELD_BYTES:usize=32*1024;
const MAX_JSON_NODES:usize=4096;
const MAX_JSON_DEPTH:usize=8;
/// Conservative projection allowlist. Unknown capabilities remain absent/null;
/// a catalog claim does not override actual ACP protocol negotiation.
pub const KNOWN_CAPABILITY_KEYS:&[&str]=&[
    "text_input","text_output","image_input","image_output","audio_input","audio_output",
    "video_input","pdf_input","tool_calling","structured_output","reasoning","prompt_cache","streaming",
    "web_search","web_fetch","code_execution","asr","tts","realtime","parallel_tool_calling",
    "cache_read","cache_write","embedding","rerank","video_output","pdf_output",
];

fn empty_object()->Value{Value::Object(Map::new())}

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct CatalogMeta {
    pub schema_version:u32,
    /// Monotonically increasing source revision; not a local wall clock.
    pub catalog_version:u64,
    pub generated_at_ms:u64,
    pub source_url:Option<String>,
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct Model {
    pub id:String,
    /// Model maker, not the deployment/API provider.
    pub vendor:String,
    pub name:String,
    pub family:Option<String>,
    pub context_window:Option<u64>,
    pub max_input:Option<u64>,
    pub max_output:Option<u64>,
    pub description:Option<String>,
    #[serde(default="empty_object")]
    pub capabilities:Value,
    #[serde(default="empty_object")]
    pub parameters:Value,
    pub source_url:Option<String>,
}
#[derive(Clone,Copy,Debug,Serialize,Deserialize,PartialEq,Eq,Hash,Ord,PartialOrd)]
#[serde(rename_all="snake_case")]
pub enum ReadTokenBasis {
    /// Fresh input count excludes cache-read/cache-write tokens.
    Fresh,
    /// Input count includes cache-read/cache-write; pricing must subtract
    /// the separately reported cached counts where the provider defines it.
    Inclusive,
}
impl ReadTokenBasis{
    pub const fn as_str(self)->&'static str{match self{Self::Fresh=>"fresh",Self::Inclusive=>"inclusive"}}
    pub(crate) fn parse(v:&str)->Result<Self>{match v{
        "fresh"=>Ok(Self::Fresh),"inclusive"=>Ok(Self::Inclusive),_=>bail!("Unknown provider input token basis")
    }}
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct Provider {
    pub id:String,
    pub name:String,
    /// Reference endpoint only; never automatically used to configure ACP
    /// or network access. Unknown endpoints/currency/timezone stay null.
    pub base_url:Option<String>,
    pub protocol:String,
    pub currency:Option<String>,
    pub timezone:Option<String>,
    pub read_basis:Option<ReadTokenBasis>,
    pub source_url:Option<String>,
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct Offer {
    pub provider_id:String,
    pub api_model_id:String,
    pub model_id:String,
    pub context_override:Option<u64>,
    pub input_override:Option<u64>,
    pub output_override:Option<u64>,
    #[serde(default="empty_object")]
    pub capabilities:Value,
    #[serde(default="empty_object")]
    pub parameters:Value,
    pub source_url:Option<String>,
}
#[derive(Clone,Copy,Debug,Serialize,Deserialize,PartialEq,Eq,Hash,Ord,PartialOrd)]
#[serde(rename_all="snake_case")]
pub enum PriceMeter {Input,Output,CacheRead,CacheWrite}
impl PriceMeter {
    pub const fn as_str(self)->&'static str{match self{
        Self::Input=>"input",Self::Output=>"output",Self::CacheRead=>"cache_read",Self::CacheWrite=>"cache_write"
    }}
    pub(crate) fn parse(v:&str)->Result<Self>{match v{
        "input"=>Ok(Self::Input),"output"=>Ok(Self::Output),"cache_read"=>Ok(Self::CacheRead),
        "cache_write"=>Ok(Self::CacheWrite),_=>bail!("Unknown price meter")
    }}
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct Price {
    pub id:String,
    pub provider_id:String,
    pub api_model_id:String,
    pub meter:PriceMeter,
    /// Integer micro-units of the provider currency for 1,000,000 tokens.
    /// Null means unknown/unrepresentable tariff, not zero/free.
    pub rate_micros_per_million_tokens:Option<u64>,
    /// Context-token interval [min,max); absent min=0, absent max=unbounded.
    pub context_min_tokens:Option<u64>,
    pub context_max_tokens_exclusive:Option<u64>,
    /// Provider-local minute-of-day interval [start,end); wrapping midnight
    /// is represented by start>end. Both absent means entire local day.
    pub time_start_minute:Option<u16>,
    pub time_end_minute:Option<u16>,
    /// Local calendar weekday, Monday bit 0 through Sunday bit 6.
    /// Absent = all seven days. Does not imply any public-holiday policy.
    pub weekday_mask:Option<u8>,
    pub source_url:Option<String>,
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct CatalogDocument {
    pub meta:CatalogMeta,
    pub models:Vec<Model>,
    pub providers:Vec<Provider>,
    pub offers:Vec<Offer>,
    pub prices:Vec<Price>,
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct ModelOverview {
    pub model:Model,
    pub provider:Provider,
    pub offer:Offer,
    pub prices:Vec<Price>,
}
impl ModelOverview{
    pub fn context_window(&self)->Option<u64>{self.offer.context_override.or(self.model.context_window)}
    pub fn max_input(&self)->Option<u64>{self.offer.input_override.or(self.model.max_input)}
    pub fn max_output(&self)->Option<u64>{self.offer.output_override.or(self.model.max_output)}
}

/// Ordinary request limit and conditional long-decode catalog metadata are
/// separate facts. Neither claims that a currently selected ACP offers a
/// long-decode mode, or that the complete shared budget is free for output.
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
pub struct LongDecodeOutputReference {
    pub default_max_output_tokens:u64,
    pub conditional_max_output_tokens:u64,
    pub shared_context_tokens:Option<u64>,
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct ReferenceOutputLimits {
    pub ordinary:Option<u64>,pub long_decode:Option<LongDecodeOutputReference>,
}
pub fn reference_output_limits(model:&Model,offer:Option<&Offer>)->ReferenceOutputLimits {
    let unknown=||ReferenceOutputLimits{ordinary:None,long_decode:None};
    let effective=offer.and_then(|o|o.output_override).or(model.max_output);
    let context=offer.and_then(|o|o.context_override).or(model.context_window);
    let flag=|name:&str|->Option<bool>{
        let model=model.parameters.get(name);let offered=offer.and_then(|o|o.parameters.get(name));
        let value=|v:Option<&Value>|match v{None=>Some(false),Some(v)=>v.as_bool()};
        let a=value(model)?;let b=value(offered)?;Some(a||b)
    };
    let Some(conditional)=flag("max_output_requires_long_decode")else{return unknown()};
    let offered_default=offer.and_then(|o|o.parameters.get("default_max_output"));
    let default_parameter=offered_default.or_else(||model.parameters.get("default_max_output"));
    // An explicitly retained ordinary limit must not be discarded because a
    // newer catalog record lost (or negated) the conditional-mode flag.
    // The unqualified raw ceiling is ordinary only without a separate default.
    if !conditional&&default_parameter.is_none(){return ReferenceOutputLimits{ordinary:effective,long_decode:None}}
    let Some(default)=default_parameter.and_then(Value::as_u64).filter(|v|*v>0&&*v<=i64::MAX as u64)else{return unknown()};
    // A malformed declared default cannot make a conditional ceiling appear
    // unconditional. A legitimately narrower deployment only reduces a
    // canonical default; a contradictory explicit deployment default is not
    // silently repaired.
    let declared_max=if offered_default.is_some(){effective}else{model.max_output};
    let declared_context=if offered_default.is_some(){context}else{model.context_window};
    if declared_max.is_some_and(|v|default>v)||declared_context.is_some_and(|v|default>v){return unknown()}
    let ordinary=default.min(effective.unwrap_or(default)).min(context.unwrap_or(default));
    // A valid explicit bound is safe for ordinary reference display, but
    // absent/false mode evidence cannot establish a conditional capability.
    if !conditional{return ReferenceOutputLimits{ordinary:Some(ordinary),long_decode:None}}
    let Some(shared)=flag("unified_input_output_budget")else{return unknown()};
    let conditional_max=effective.map(|v|context.map_or(v,|c|v.min(c)));
    let long_decode=conditional_max.filter(|maximum|*maximum>ordinary).map(|maximum|LongDecodeOutputReference{
        default_max_output_tokens:ordinary,conditional_max_output_tokens:maximum,shared_context_tokens:if shared{context}else{None}});
    ReferenceOutputLimits{ordinary:Some(ordinary),long_decode}
}

pub(crate) fn stable_id(s:&str)->Result<()>{
    ensure!(!s.is_empty()&&s.len()<=128&&s.bytes().all(|c|c.is_ascii_lowercase()||c.is_ascii_digit()||matches!(c,b'_'|b'-'|b'.'|b':'|b'/'))
        &&s.as_bytes()[0].is_ascii_alphanumeric(),"Invalid canonical catalog identifier");
    Ok(())
}
pub(crate) fn exact_api_id(s:&str)->Result<()>{
    ensure!(!s.is_empty()&&s.len()<=256&&s.bytes().all(|c|c.is_ascii_alphanumeric()||matches!(c,b'_'|b'-'|b'.'|b':'|b'/'|b'@'|b'+')),
        "Invalid exact API model identifier");
    Ok(())
}
fn text(s:&str,max:usize)->Result<()>{
    ensure!(!s.trim().is_empty()&&s.len()<=max&&!s.chars().any(char::is_control),"Invalid catalog text");
    Ok(())
}
fn optional_text(s:Option<&str>,max:usize)->Result<()>{
    if let Some(s)=s{text(s,max)?}Ok(())
}
fn url_field(s:Option<&str>,endpoint:bool)->Result<()>{
    let Some(s)=s else{return Ok(())};
    ensure!(!s.is_empty()&&s.len()<=2048&&!s.chars().any(|c|c.is_whitespace()||c.is_control()),"Invalid catalog URL length");
    // Do not silently normalize a malformed URL, credentials, or endpoints
    // with query parameters. These are references, not executable routes.
    let url=url::Url::parse(s).context("Invalid catalog HTTPS URL")?;
    ensure!(url.scheme()=="https"&&url.host_str().is_some()&&url.username().is_empty()&&url.password().is_none(),
        "Catalog URL must be HTTPS without credentials");
    ensure!(url.query().is_none(),"Catalog URL cannot contain query data");
    if endpoint{ensure!(url.fragment().is_none(),"Provider endpoint cannot contain a URL fragment")}
    Ok(())
}
fn fits_sqlite(v:u64)->bool{v<=i64::MAX as u64}
fn positive(v:Option<u64>)->Result<()>{
    ensure!(v.is_none_or(|x|x>0&&fits_sqlite(x)),"Invalid model capacity");Ok(())
}
fn capacities(context:Option<u64>,input:Option<u64>,output:Option<u64>)->Result<()>{
    positive(context)?;positive(input)?;positive(output)?;
    if let Some(c)=context{
        ensure!(input.is_none_or(|i|i<=c)&&output.is_none_or(|o|o<=c),"Model limit exceeds context window");
    }
    Ok(())
}
fn restricted_key(k:&str)->bool{
    let lower=k.to_ascii_lowercase();
    matches!(lower.as_str(),"api_key"|"apikey"|"access_token"|"refresh_token"|"password"|"secret"|"credential"|"credentials"|"authorization"|"cookie"|"headers"|"environment"|"env")
}
fn json_object(value:&Value,capabilities:bool)->Result<()>{
    let map=value.as_object().context("Catalog JSON field must be an object")?;
    if capabilities{
        for k in KNOWN_CAPABILITY_KEYS{
            ensure!(map.get(*k).is_none_or(|v|v.is_boolean()||v.is_null()),"Known capability must be Boolean or null");
        }
    }
    // Bound depth and node count BEFORE serializing a caller-created JSON
    // value, and never persist provider credentials in descriptive metadata.
    let mut stack=vec![(value,0usize)];let mut nodes=0usize;
    while let Some((node,depth))=stack.pop(){
        nodes+=1;ensure!(nodes<=MAX_JSON_NODES&&depth<=MAX_JSON_DEPTH,"Catalog JSON field exceeds complexity limit");
        match node{
            Value::Object(m)=>{
                ensure!(stack.len().saturating_add(m.len())<=MAX_JSON_NODES,"Catalog JSON object exceeds limit");
                for (key,value) in m{
                    ensure!(!key.is_empty()&&key.len()<=128&&!key.chars().any(char::is_control)&&!restricted_key(key),"Invalid or sensitive catalog JSON key");
                    stack.push((value,depth+1));
                }
            }
            Value::Array(a)=>{
                ensure!(stack.len().saturating_add(a.len())<=MAX_JSON_NODES,"Catalog JSON array exceeds limit");
                for item in a{stack.push((item,depth+1));}
            }
            Value::String(v)=>{
                ensure!(v.len()<=4096&&!v.chars().any(char::is_control),"Invalid catalog JSON text");
            }
            _=>{}
        }
    }
    ensure!(serde_json::to_vec(value)?.len()<=MAX_JSON_FIELD_BYTES,"Catalog JSON field exceeds byte limit");
    Ok(())
}
impl CatalogMeta{
    pub(crate) fn validate(&self)->Result<()>{
        ensure!(self.schema_version==SCHEMA_VERSION&&self.catalog_version>0&&fits_sqlite(self.catalog_version)
            &&self.generated_at_ms>0&&fits_sqlite(self.generated_at_ms),"Invalid catalog metadata version");
        url_field(self.source_url.as_deref(),false)
    }
}
impl Model{
    pub(crate) fn validate(&self)->Result<()>{
        stable_id(&self.id)?;text(&self.vendor,128)?;text(&self.name,256)?;
        optional_text(self.family.as_deref(),128)?;optional_text(self.description.as_deref(),4096)?;
        capacities(self.context_window,self.max_input,self.max_output)?;
        json_object(&self.capabilities,true)?;json_object(&self.parameters,false)?;
        url_field(self.source_url.as_deref(),false)
    }
}
impl Provider{
    pub(crate) fn validate(&self)->Result<()>{
        stable_id(&self.id)?;text(&self.name,256)?;
        ensure!(!self.protocol.is_empty()&&self.protocol.len()<=64&&self.protocol.bytes().all(|c|c.is_ascii_lowercase()||c.is_ascii_digit()||matches!(c,b'_'|b'-')),
            "Invalid provider protocol");
        if let Some(currency)=&self.currency{
            ensure!(currency.len()==3&&currency.bytes().all(|c|c.is_ascii_uppercase()),"Invalid provider currency");
        }
        if let Some(timezone)=&self.timezone{
            ensure!(!timezone.is_empty()&&timezone.len()<=128&&(matches!(timezone.as_str(),"UTC"|"GMT")||timezone.contains('/'))
                &&timezone.split('/').all(|part|!part.is_empty()&&part.bytes().all(|c|c.is_ascii_alphanumeric()||matches!(c,b'_'|b'-'|b'+'))),
                "Invalid provider-local timezone label");
        }
        url_field(self.base_url.as_deref(),true)?;url_field(self.source_url.as_deref(),false)
    }
}
impl Offer{
    pub(crate) fn validate(&self)->Result<()>{
        stable_id(&self.provider_id)?;stable_id(&self.model_id)?;exact_api_id(&self.api_model_id)?;
        // Individual overrides may be known independently. Check combined
        // effective capacity when the referenced model is available below.
        capacities(self.context_override,self.input_override,self.output_override)?;
        json_object(&self.capabilities,true)?;json_object(&self.parameters,false)?;
        url_field(self.source_url.as_deref(),false)
    }
}
impl Price{
    pub(crate) fn validate(&self)->Result<()>{
        stable_id(&self.id)?;stable_id(&self.provider_id)?;exact_api_id(&self.api_model_id)?;
        ensure!(self.rate_micros_per_million_tokens.is_none_or(fits_sqlite)
            &&self.context_min_tokens.is_none_or(fits_sqlite)
            &&self.context_max_tokens_exclusive.is_none_or(fits_sqlite),"Price numeric value exceeds SQLite bound");
        if let Some(max)=self.context_max_tokens_exclusive{
            ensure!(max>self.context_min_tokens.unwrap_or(0),"Empty or inverted context tariff window");
        }
        match (self.time_start_minute,self.time_end_minute){
            (None,None)=>{}
            (Some(start),Some(end))=>ensure!(start<1440&&end<=1440&&start!=end,"Invalid provider-local tariff window"),
            _=>bail!("Tariff time endpoints must be declared together"),
        }
        ensure!(self.weekday_mask.is_none_or(|v|v>0&&v<=0x7f),"Invalid weekday tariff mask");
        ensure!(self.rate_micros_per_million_tokens.is_none()||self.source_url.is_some(),"Known tariff requires source provenance");
        url_field(self.source_url.as_deref(),false)
    }
}
fn interval_overlap(a0:u64,a1:Option<u64>,b0:u64,b1:Option<u64>)->bool{
    a1.is_none_or(|end|b0<end)&&b1.is_none_or(|end|a0<end)
}
fn time_parts(p:&Price)->[(u16,u16);2]{
    match(p.time_start_minute,p.time_end_minute){
        (Some(a),Some(b)) if a>b=>[(a,1440),(0,b)],
        (Some(a),Some(b))=>[(a,b),(0,0)],
        _=>[(0,1440),(0,0)],
    }
}
fn prices_overlap(a:&Price,b:&Price)->bool{
    if a.weekday_mask.unwrap_or(127)&b.weekday_mask.unwrap_or(127)==0{return false}
    if !interval_overlap(a.context_min_tokens.unwrap_or(0),a.context_max_tokens_exclusive,
        b.context_min_tokens.unwrap_or(0),b.context_max_tokens_exclusive){return false}
    time_parts(a).iter().any(|&(x,y)|x<y&&time_parts(b).iter().any(|&(z,w)|z<w&&x<w&&z<y))
}
fn validate_price_group(prices:&[&Price])->Result<()>{
    ensure!(prices.len()<=MAX_PRICES_PER_METER,"Too many tariff rows for one exact meter");
    for (i,a) in prices.iter().enumerate(){
        ensure!(!prices[..i].iter().any(|b|prices_overlap(a,b)),"Overlapping tariff rows for the same offer and meter");
    }
    Ok(())
}
fn validate_effective(model:&Model,offer:&Offer)->Result<()>{
    capacities(offer.context_override.or(model.context_window),offer.input_override.or(model.max_input),offer.output_override.or(model.max_output))
}
fn validate_tariff_provider(provider:&Provider,price:&Price)->Result<()>{
    ensure!(price.rate_micros_per_million_tokens.is_none()||provider.currency.is_some(),"Known tariff lacks provider currency");
    ensure!((price.time_start_minute.is_none()&&price.weekday_mask.is_none())||provider.timezone.is_some(),
        "Time/weekday tariff lacks provider timezone");
    Ok(())
}
impl CatalogDocument{
    /// Validate the complete proposed snapshot. Duplicate keys, dangling rows,
    /// ambiguous overlapping tariffs and unsupported content fail before write.
    pub fn validate(&self)->Result<()>{
        self.meta.validate()?;
        ensure!(!self.models.is_empty()&&self.models.len()<=MAX_MODELS&&!self.providers.is_empty()&&self.providers.len()<=MAX_PROVIDERS
            &&!self.offers.is_empty()&&self.offers.len()<=MAX_OFFERS&&self.prices.len()<=MAX_PRICES,"Catalog row counts exceed limits or required rows are absent");
        let mut models=BTreeMap::new();let mut providers=BTreeMap::new();let mut offers=BTreeSet::new();let mut price_ids=BTreeSet::new();
        for m in &self.models{
            m.validate()?;ensure!(models.insert(m.id.as_str(),m).is_none(),"Duplicate canonical model ID");
        }
        for p in &self.providers{
            p.validate()?;ensure!(providers.insert(p.id.as_str(),p).is_none(),"Duplicate provider ID");
        }
        for o in &self.offers{
            o.validate()?;
            let model=models.get(o.model_id.as_str()).context("Offer references unknown canonical model")?;
            ensure!(providers.contains_key(o.provider_id.as_str()),"Offer references unknown provider");
            ensure!(offers.insert((o.provider_id.as_str(),o.api_model_id.as_str())),"Duplicate exact provider/model API offer");
            validate_effective(model,o)?;
        }
        let mut groups:BTreeMap<(&str,&str,PriceMeter),Vec<&Price>>=BTreeMap::new();
        for p in &self.prices{
            p.validate()?;
            ensure!(price_ids.insert(p.id.as_str()),"Duplicate price ID");
            ensure!(offers.contains(&(p.provider_id.as_str(),p.api_model_id.as_str())),"Tariff references unknown offer");
            let provider=providers.get(p.provider_id.as_str()).context("Tariff references unknown provider")?;
            validate_tariff_provider(provider,p)?;
            groups.entry((&p.provider_id,&p.api_model_id,p.meter)).or_default().push(p);
        }
        for group in groups.values(){validate_price_group(group)?;}
        // Bounded serialization without retaining another full document.
        struct Counter{bytes:usize}
        impl std::io::Write for Counter{
            fn write(&mut self,b:&[u8])->std::io::Result<usize>{
                self.bytes=self.bytes.checked_add(b.len()).ok_or_else(||std::io::Error::other("catalog size overflow"))?;
                if self.bytes>MAX_CATALOG_BYTES{return Err(std::io::Error::other("catalog size limit"))}Ok(b.len())
            }
            fn flush(&mut self)->std::io::Result<()>{Ok(())}
        }
        serde_json::to_writer(Counter{bytes:0},self).context("Catalog snapshot exceeds serialized byte budget")?;
        Ok(())
    }
}
impl ModelOverview{
    pub(crate) fn validate(&self)->Result<()>{
        self.model.validate()?;self.provider.validate()?;self.offer.validate()?;
        ensure!(self.offer.provider_id==self.provider.id&&self.offer.model_id==self.model.id,"Invalid offer relationship");
        validate_effective(&self.model,&self.offer)?;
        ensure!(self.prices.len()<=MAX_PRICES_PER_METER*4,"Price count exceeds bound");
        let mut ids=BTreeSet::new();let mut groups:BTreeMap<PriceMeter,Vec<&Price>>=BTreeMap::new();
        for p in &self.prices{
            p.validate()?;ensure!(p.provider_id==self.provider.id&&p.api_model_id==self.offer.api_model_id&&ids.insert(&p.id),"Invalid offer tariff identity");
            validate_tariff_provider(&self.provider,p)?;
            groups.entry(p.meter).or_default().push(p);
        }
        for group in groups.values(){validate_price_group(group)?;}
        Ok(())
    }
}
