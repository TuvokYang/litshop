//! Lightweight per-selected MCP catalogue. The remote provider and grants
//! stay in OutboundMcpLease. Loading one opaque alias merely reveals one
//! exact schema and permits that selected alias through the lazy view.
use crate::{lazy_capabilities::{CapabilityKind,Entry},outbound_mcp::{CALL_TOOL,READ_RESOURCE}};
use anyhow::{ensure,Context,Result};
use serde_json::{json,Value};
use sha2::{Digest,Sha256};
use std::collections::{BTreeMap,BTreeSet};

pub(crate) fn is_gateway(name:&str)->bool{matches!(name,CALL_TOOL|READ_RESOURCE)}
fn alias(id:&str)->String{format!("mcp/{id}")}
struct Selection{entry:Entry,gateway:String,id:String,public:Value}
#[derive(Default)]
pub(crate) struct McpCatalog{gateways:BTreeMap<String,Value>,selected:BTreeMap<String,Selection>}
impl McpCatalog{
    /// Raw is the exact reviewed host definition. Public is the same
    /// schema after existing policy/prose stripping. Neither remote URI,
    /// server endpoint nor connection ID is exposed by this projection.
    pub(crate) fn add(&mut self,raw:&Value,mut public:Value)->Result<()>{
        let gateway=raw["name"].as_str().filter(|n|is_gateway(n)).context("Invalid MCP gateway")?;
        ensure!(!self.gateways.contains_key(gateway)&&public["name"]==gateway,"Duplicate MCP gateway");
        let ids=raw.pointer("/inputSchema/properties/selection_id/enum").and_then(Value::as_array).context("Missing reviewed MCP selections")?;
        let descriptors=raw.pointer("/reviewed_catalog/entries").and_then(Value::as_array).context("Missing reviewed MCP descriptors")?;
        let rows=public.pointer("/selections/entries").and_then(Value::as_array).context("Missing public MCP selections")?;
        ensure!(!ids.is_empty()&&ids.len()==descriptors.len()&&ids.len()==rows.len()&&self.selected.len()+ids.len()<=8,"Invalid reviewed MCP selection count");
        let mut seen=BTreeSet::new();
        for id in ids{
            let id=id.as_str().context("Invalid MCP alias")?;
            ensure!(uuid::Uuid::parse_str(id).is_ok_and(|v|v.get_version_num()==4&&v.to_string()==id)&&seen.insert(id),"Invalid or duplicate MCP alias");
            let exact=descriptors.iter().find(|d|d["selection_id"]==id).context("MCP descriptor mismatch")?;
            let row=rows.iter().find(|d|d["selection_id"]==id).context("Public MCP descriptor mismatch")?;
            let raw_label=row["name"].as_str().unwrap_or("");
            // Remote labels are data, never instructions. Conservative
            // identifier/title projection avoids raw URLs or paths.
            let label=if !raw_label.trim().is_empty()&&raw_label.len()<=160&&raw_label.chars().all(|c|c.is_alphanumeric()||matches!(c,' '|'-'|'_'|'.')){
                raw_label.to_owned()
            }else if gateway==CALL_TOOL{"Selected tool".into()}else{"Selected resource".into()};
            let name=alias(id);
            let desc=format!("MCP {}: {label}",if gateway==CALL_TOOL{"tool"}else{"resource"});
            let revision=format!("{:x}",Sha256::digest(serde_json::to_vec(&(gateway,exact))?));
            let entry=Entry::new(CapabilityKind::Mcp,&name,&desc,&revision)?;
            let mut public_row=row.clone();public_row["name"]=json!(label);
            ensure!(self.selected.insert(name,Selection{entry,gateway:gateway.into(),id:id.into(),public:public_row}).is_none(),"Duplicate MCP capability");
        }
        // The base gateway contains no selected schemas until requested.
        public["inputSchema"]["properties"]["selection_id"]["enum"]=json!([]);
        public["selections"]["entries"]=json!([]);
        self.gateways.insert(gateway.into(),public);Ok(())
    }
    pub(crate) fn entries(&self)->Vec<Entry>{self.selected.values().map(|v|v.entry.clone()).collect()}
    pub(crate) fn target(&self,gateway:&str,args:&Value)->Option<&str>{
        let id=args["selection_id"].as_str()?;
        let selected=self.selected.get(&alias(id)).filter(|s|s.gateway==gateway)?;
        Some(selected.entry.name())
    }
    pub(crate) fn any_active(&self,gateway:&str,mut active:impl FnMut(&str)->bool)->bool{
        self.selected.values().any(|s|s.gateway==gateway&&active(s.entry.name()))
    }
    fn gateway_schema<'a>(&self,gateway:&str,mut selected:impl Iterator<Item=&'a Selection>)->Option<Value>{
        let first=selected.next()?;let all=std::iter::once(first).chain(selected).collect::<Vec<_>>();
        let mut def=self.gateways.get(gateway)?.clone();
        def["inputSchema"]["properties"]["selection_id"]["enum"]=json!(all.iter().map(|s|s.id.as_str()).collect::<Vec<_>>());
        def["selections"]["entries"]=json!(all.iter().map(|s|&s.public).collect::<Vec<_>>());
        Some(def)
    }
    pub(crate) fn load_schema(&self,name:&str)->Option<Value>{
        let selected=self.selected.get(name)?;
        self.gateway_schema(&selected.gateway,std::iter::once(selected))
    }
    pub(crate) fn visible(&self,mut active:impl FnMut(&str)->bool)->Vec<Value>{
        self.gateways.keys().filter_map(|gateway|self.gateway_schema(gateway,
            self.selected.values().filter(|s|s.gateway.as_str()==gateway.as_str()&&active(s.entry.name())))).collect()
    }
}
