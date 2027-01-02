//! Local owner artifact presentation. The host must hold the independently
//! approved, still-live ResearchSessionLease. This module is not an Agent
//! tool, unauthenticated RPC command, path resolver or workspace browser.
//! Only exact current verified committed receipts may issue opaque tickets.
pub mod svg;
pub mod static_html;
use crate::{ResearchSessionLease,study_workspace::RelativePath,workspace_artifact::{ArtifactSnapshot,MAX_ARTIFACT_BYTES}};
use anyhow::{ensure,Context,Result};
use base64::{engine::general_purpose::STANDARD,Engine};
use litshop_plugins::acp::WorkspaceArtifactReceipt;
use serde::{Deserialize,Serialize};
use std::{collections::BTreeMap,sync::{Arc,Weak},time::{Duration,Instant}};
use uuid::Uuid;

const MAX_TICKETS:usize=256;
const TICKET_LIFETIME:Duration=Duration::from_secs(300);
const MAX_SAFE_INTEGER:u64=9_007_199_254_740_991;
const MAX_DOCUMENT_JSON:usize=450*1024; // below the 512 KiB framed host budget
const MAX_RASTER_EDGE:u32=224;
fn canonical_uuid(s:&str)->bool{Uuid::parse_str(s).is_ok_and(|id|!id.is_nil()&&id.to_string()==s)}
fn digest(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}

#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct ArtifactPreviewScope{pub project_id:String,pub task_id:String,pub view_revision:u64}
impl ArtifactPreviewScope{fn valid(&self)->bool{canonical_uuid(&self.project_id)&&canonical_uuid(&self.task_id)&&(1..=MAX_SAFE_INTEGER).contains(&self.view_revision)}}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="lowercase")]
pub enum ArtifactDocumentKind{Source,Svg,Html}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="lowercase")]
pub enum ArtifactAction{Open,Preview}
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct ArtifactFileRef{pub workspace_id:String,pub generation:u64,pub relative_path:String,pub sha256:String}
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct ArtifactRef{pub project_id:String,pub receipt_id:String,pub file:ArtifactFileRef,pub kind:ArtifactDocumentKind,pub document_handle:String,pub actions:Vec<ArtifactAction>}
/// Exact current view request; no raw path, root or arbitrary file selector.
/// The relative path inside the reference is checked against the held ticket
/// byte-for-byte, never used as the authority to select a file.
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct ArtifactPreviewRequest{pub project_id:String,pub task_id:String,pub view_revision:u64,pub artifact:ArtifactRef,pub action:ArtifactAction}
#[derive(Debug,Clone,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
pub struct ArtifactDocumentProjection{
    pub project_id:String,pub task_id:String,pub view_revision:u64,pub artifact:ArtifactRef,pub source_text:String,
    #[serde(skip_serializing_if="Option::is_none")]
    pub rendered:Option<StaticArtifactProjection>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub preview_unavailable:Option<bool>,
}
/// Separate owner-only exact diff. No diff inferred from its file name,
/// model text, Git index or an arbitrary earlier version.
#[derive(Debug,Clone,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
pub struct ArtifactDiffProjection{
    pub project_id:String,pub task_id:String,pub view_revision:u64,pub artifact:ArtifactRef,
    pub before_text:String,pub after_text:String,pub before_sha256:String,
}
#[derive(Debug,Clone,PartialEq,Eq,Serialize)]
#[serde(tag="kind",rename_all="camelCase",rename_all_fields="camelCase")]
pub enum StaticArtifactProjection{
    /// Straight-alpha RGBA bytes produced by the restricted Rust renderer.
    /// The client paints ImageData; no original SVG enters a live DOM.
    SvgRaster{width:u32,height:u32,rgba_base64:String},
    /// Text/layout-only; no URI, active element, link action or style fields.
    HtmlDocument{blocks:Vec<HtmlBlock>,omitted_resources:usize},
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
pub enum HtmlTextStyle{Paragraph,Heading,Quote,Code,ListItem,Formula}
#[derive(Debug,Clone,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
pub struct HtmlCell{pub text:String,pub header:bool}
#[derive(Debug,Clone,PartialEq,Eq,Serialize)]
#[serde(tag="kind",rename_all="camelCase",rename_all_fields="camelCase")]
pub enum HtmlBlock{
    Text{style:HtmlTextStyle,text:String,#[serde(skip_serializing_if="Option::is_none")] heading_level:Option<u8>},
    TableRow{cells:Vec<HtmlCell>},
    Divider,
}
struct Ticket{reference:ArtifactRef,receipt:WorkspaceArtifactReceipt,expires:Instant,diff_before:Option<String>}
/// Owned by the actual local application view. Clear/drop on view replacement
/// or close. Tickets are random per instance, strictly bound to the current
/// project/task/view revision and live READ lease, and never persisted/synced.
pub struct OwnerArtifactPreview{lease:Arc<ResearchSessionLease>,scope:ArtifactPreviewScope,workspace_id:String,generation:u64,tickets:BTreeMap<String,Ticket>,revoked:bool,sealed:bool,scheduled_receipts:Option<Vec<WorkspaceArtifactReceipt>>,interactive_epoch:Arc<()>,authority:Option<Arc<dyn Fn()->bool+Send+Sync>>}
/// An immutable HTML candidate for a future independently attested native
/// interactive renderer. Not a renderer capability, execution grant, URL,
/// serializable DTO, or exposed byte accessor. It remains crate-private
/// while no verified isolated runtime exists. The private owner witness is
/// not claimed to be a physically isolated web origin.
pub(crate) struct InteractiveArtifactCandidate{
    owner_epoch:Weak<()>,request:ArtifactPreviewRequest,expires:Instant,source:Box<[u8]>,
}
impl OwnerArtifactPreview{
    pub fn new(lease:Arc<ResearchSessionLease>,scope:ArtifactPreviewScope)->Result<Self>{
        ensure!(scope.valid(),"invalid artifact view scope");
        let (project,task,generation)=lease.artifact_preview_scope().context("artifact workspace read unavailable")?;
        ensure!(project==scope.project_id&&task==scope.task_id&&(1..=MAX_SAFE_INTEGER).contains(&generation),"artifact view scope differs from reviewed lease");
        Ok(Self{lease,scope,workspace_id:Uuid::new_v4().simple().to_string(),generation,tickets:BTreeMap::new(),revoked:false,sealed:false,scheduled_receipts:None,interactive_epoch:Arc::new(()),authority:None})
    }
    pub(crate) fn new_guarded(lease:Arc<ResearchSessionLease>,scope:ArtifactPreviewScope,authority:Arc<dyn Fn()->bool+Send+Sync>)->Result<Self>{
        ensure!(authority(),"artifact attempt unavailable");
        let mut owner=Self::new(lease,scope)?;
        owner.authority=Some(authority);owner.current()?;Ok(owner)
    }
    pub fn scope(&self)->&ArtifactPreviewScope{&self.scope}
    fn current(&self)->Result<()>{
        ensure!(!self.revoked&&self.authority.as_ref().is_none_or(|live|live())&&self.lease.artifact_preview_scope()==Some((self.scope.project_id.as_str(),self.scope.task_id.as_str(),self.generation))&&self.authority.as_ref().is_none_or(|live|live()),"artifact authority unavailable");Ok(())
    }
    /// A receipt comes from the trusted actual committed workspace mutation,
    /// not a provider text claim or untrusted webview. Independently verify
    /// the durable current transaction/read now, before publishing the opaque
    /// reference; bytes are discarded until an exact current owner action.
    pub fn publish(&mut self,receipt:WorkspaceArtifactReceipt)->Result<ArtifactRef>{
        self.current()?;
        ensure!(!self.sealed,"artifact publication sealed");
        ensure!(receipt.project_id==self.scope.project_id&&receipt.generation==self.generation&&canonical_uuid(&receipt.receipt_id)&&digest(&receipt.sha256),"invalid artifact receipt scope");
        RelativePath::new(receipt.path.clone())?;
        let kind=kind_for_path(&receipt.path).context("unsupported artifact source")?;
        let snapshot=self.lease.read_workspace_artifact(receipt.clone())?;
        checked_text(&snapshot)?;self.current()?;
        let now=Instant::now();self.tickets.retain(|_,t|t.expires>now);
        if let Some(ticket)=self.tickets.values().find(|t|t.receipt==receipt){return Ok(ticket.reference.clone());}
        ensure!(self.tickets.len()<MAX_TICKETS,"artifact ticket budget exceeded");
        let handle=Uuid::new_v4().simple().to_string();
        let actions=if kind==ArtifactDocumentKind::Source{vec![ArtifactAction::Open]}else{vec![ArtifactAction::Open,ArtifactAction::Preview]};
        let reference=ArtifactRef{project_id:receipt.project_id.clone(),receipt_id:receipt.receipt_id.clone(),file:ArtifactFileRef{workspace_id:self.workspace_id.clone(),generation:receipt.generation,relative_path:receipt.path.clone(),sha256:receipt.sha256.clone()},kind,document_handle:handle.clone(),actions};
        let diff_before=make_diff(&self.scope,&reference,&snapshot).ok().map(|diff|diff.before_sha256);
        self.tickets.insert(handle,Ticket{reference:reference.clone(),receipt,expires:now+TICKET_LIFETIME,diff_before});Ok(reference)
    }
    fn ticket_for_request(&self,request:&ArtifactPreviewRequest)->Result<&Ticket>{
        self.current()?;
        ensure!(request.project_id==self.scope.project_id&&request.task_id==self.scope.task_id&&request.view_revision==self.scope.view_revision,"stale artifact view");
        let ticket=self.tickets.get(&request.artifact.document_handle).context("artifact ticket unavailable")?;
        ensure!(ticket.expires>Instant::now()&&ticket.reference==request.artifact&&ticket.reference.actions.contains(&request.action),"artifact ticket mismatch or expired");
        Ok(ticket)
    }
    /// Host-only adapter for exact issued UI intent. No fallback to a direct
    /// filesystem read, no new grant, no lookup by user-supplied path/hash.
    pub fn read(&self,request:&ArtifactPreviewRequest)->Result<ArtifactDocumentProjection>{
        let ticket=self.ticket_for_request(request)?;
        let snapshot=self.lease.read_workspace_artifact(ticket.receipt.clone())?;
        let source_text=checked_text(&snapshot)?.to_owned();
        let mut document=ArtifactDocumentProjection{project_id:self.scope.project_id.clone(),task_id:self.scope.task_id.clone(),view_revision:self.scope.view_revision,artifact:ticket.reference.clone(),source_text,rendered:None,preview_unavailable:None};
        if request.action==ArtifactAction::Preview{
            match render_static(ticket.reference.kind,&snapshot){Ok(rendered)=>document.rendered=Some(rendered),Err(_)=>document.preview_unavailable=Some(true)}
            if serde_json::to_vec(&document)?.len()>MAX_DOCUMENT_JSON{document.rendered=None;document.preview_unavailable=Some(true);}
        }
        ensure!(serde_json::to_vec(&document)?.len()<=MAX_DOCUMENT_JSON,"artifact response exceeds view budget");
        self.current()?;ensure!(ticket.expires>Instant::now(),"artifact ticket expired");Ok(document)
    }
    /// Read only the exact issued OPEN ticket with a verified retained
    /// predecessor. Every call rechecks the live workspace and before/after
    /// digests; no direct filesystem or Git read is introduced.
    pub fn read_diff(&self,request:&ArtifactPreviewRequest)->Result<ArtifactDiffProjection>{
        let ticket=self.ticket_for_request(request)?;
        ensure!(request.action==ArtifactAction::Open&&ticket.diff_before.is_some(),"artifact diff unavailable");
        let snapshot=self.lease.read_workspace_artifact(ticket.receipt.clone())?;
        let projection=make_diff(&self.scope,&ticket.reference,&snapshot)?;
        ensure!(ticket.diff_before.as_deref()==Some(projection.before_sha256.as_str()),"artifact predecessor changed");
        self.current()?;ensure!(ticket.expires>Instant::now(),"artifact ticket expired");Ok(projection)
    }
    /// The predecessor digest was checked at publication from durable full
    /// before/after bytes. It is only offer metadata; clicking revalidates
    /// current bytes via read_diff, not this stored digest.
    pub fn diff_before_sha256(&self,reference:&ArtifactRef)->Option<&str>{
        self.ticket_for_request(&ArtifactPreviewRequest{project_id:self.scope.project_id.clone(),task_id:self.scope.task_id.clone(),
            view_revision:self.scope.view_revision,artifact:reference.clone(),action:ArtifactAction::Open}).ok()?.diff_before.as_deref()
    }
    pub fn diff_available(&self,reference:&ArtifactRef)->bool{self.diff_before_sha256(reference).is_some()}
    /// The scheduled owner exposes issued references plus read methods only;
    /// a caller cannot subsequently publish another project's/task's receipt
    /// through the already sealed selected-task preview instance.
    pub(crate) fn seal_issued(&mut self){self.sealed=true;}
    pub(crate) fn seal_scheduled_issued(&mut self,receipts:Vec<WorkspaceArtifactReceipt>){
        self.seal_issued();self.scheduled_receipts=Some(receipts);
    }
    /// A normal presentation refresh can issue **new** one-use view
    /// handles from the same still-live verified committed receipts, without
    /// reading every unchanged file again. Never extends the original
    /// verified expiry; content/diff still repeat the full durable read.
    /// Caller must prove exact same current attempt and receipt revision
    /// independently and supply the newly acquired scope/lease.
    pub(crate) fn reissue_verified(&self,lease:Arc<ResearchSessionLease>,scope:ArtifactPreviewScope,
        receipts:&[WorkspaceArtifactReceipt],authority:Arc<dyn Fn()->bool+Send+Sync>)
        ->Result<(Self,Vec<ArtifactRef>)>{
        self.current()?;
        let now=Instant::now();
        ensure!(self.sealed&&self.scheduled_receipts.as_deref()==Some(receipts)&&!self.tickets.is_empty()&&Arc::ptr_eq(&lease,&self.lease)&&scope.project_id==self.scope.project_id
            &&scope.task_id==self.scope.task_id&&scope.view_revision>self.scope.view_revision
            &&self.tickets.values().all(|t|t.expires>now&&receipts.contains(&t.receipt)),
            "verified artifact refresh unavailable");
        let mut owner=Self::new_guarded(lease,scope,authority)?;
        ensure!(owner.generation==self.generation,"artifact workspace generation changed");
        let mut refs=Vec::new();
        // Iterate actual current journal order, not random opaque-handle order.
        for receipt in receipts{
            let Some(prior)=self.tickets.values().find(|t|&t.receipt==receipt)else{continue};
            let handle=Uuid::new_v4().simple().to_string();let mut reference=prior.reference.clone();
            reference.document_handle=handle.clone();reference.file.workspace_id=owner.workspace_id.clone();
            owner.tickets.insert(handle,Ticket{reference:reference.clone(),receipt:receipt.clone(),expires:prior.expires,diff_before:prior.diff_before.clone()});
            refs.push(reference);
        }
        ensure!(refs.len()==self.tickets.len(),"verified artifact receipt set changed");
        owner.seal_scheduled_issued(receipts.to_vec());owner.current()?;Ok((owner,refs))
    }
    #[cfg(test)]
    pub(crate) fn test_expiry(&self,reference:&ArtifactRef)->Option<Instant>{
        self.tickets.get(&reference.document_handle).filter(|t|&t.reference==reference).map(|t|t.expires)
    }
    /// Admission proof only. A future physical owner must call this after
    /// its independently reviewed explicit native interactive switch. Do
    /// not route the existing ordinary HTML Preview action here by default.
    /// It cannot start a browser, add JS execution to the current renderer,
    /// or release source bytes. Publish/read continue serving static DTOs.
    pub(crate) fn prepare_interactive_candidate(&mut self,request:&ArtifactPreviewRequest)->Result<InteractiveArtifactCandidate>{
        let ticket=self.ticket_for_request(request)?;
        ensure!(request.action==ArtifactAction::Preview&&ticket.reference.kind==ArtifactDocumentKind::Html,"interactive HTML candidate unavailable");
        let snapshot=self.lease.read_workspace_artifact(ticket.receipt.clone())?;
        checked_text(&snapshot)?;
        self.current()?;
        let expires=ticket.expires;
        ensure!(expires>Instant::now(),"artifact ticket expired");
        let source=snapshot.bytes().to_vec().into_boxed_slice();
        // A newly verified candidate revokes the previous candidate, even
        // under the same still-live owner. No old tab/gesture can be reused.
        self.retire_interactive_candidate();
        Ok(InteractiveArtifactCandidate{owner_epoch:Arc::downgrade(&self.interactive_epoch),request:request.clone(),expires,source})
    }
    /// Revalidate exact held bytes and authority before any eventual native
    /// host admission. This is still NOT proof of sandbox/origin/network
    /// isolation. No raw data escapes the candidate from this API.
    pub(crate) fn revalidate_interactive_candidate(&self,candidate:&InteractiveArtifactCandidate)->Result<()>{
        ensure!(candidate.owner_epoch.upgrade().is_some_and(|epoch|Arc::ptr_eq(&epoch,&self.interactive_epoch))&&candidate.expires>Instant::now(),"interactive artifact candidate retired");
        let ticket=self.ticket_for_request(&candidate.request)?;
        ensure!(ticket.expires==candidate.expires&&ticket.reference.kind==ArtifactDocumentKind::Html&&candidate.request.action==ArtifactAction::Preview,"interactive artifact candidate changed");
        let snapshot=self.lease.read_workspace_artifact(ticket.receipt.clone())?;
        checked_text(&snapshot)?;self.current()?;
        ensure!(ticket.expires>Instant::now()&&snapshot.bytes()==candidate.source.as_ref(),"interactive artifact bytes changed");
        Ok(())
    }
    /// Source switch or physical artifact viewer close retires only this
    /// candidate, retaining the still-authorized static artifact tickets.
    pub(crate) fn retire_interactive_candidate(&mut self){self.interactive_epoch=Arc::new(());}
    pub fn revoke(&mut self){self.revoked=true;self.tickets.clear();self.retire_interactive_candidate();}

}
fn make_diff(scope:&ArtifactPreviewScope,artifact:&ArtifactRef,snapshot:&ArtifactSnapshot)->Result<ArtifactDiffProjection>{
    ensure!(snapshot.receipt().kind==litshop_plugins::acp::WorkspaceArtifactKind::Replace,"artifact diff unavailable");
    let after_text=checked_text(snapshot)?.to_owned();
    let before=snapshot.previous_bytes().context("verified predecessor unavailable")?;
    let before_text=std::str::from_utf8(before).context("predecessor is not UTF-8")?.to_owned();
    ensure!(before_text.len()<=MAX_ARTIFACT_BYTES&&!before_text.contains('\0')&&before_text!=after_text,"predecessor outside diff budget or unchanged");
    let before_sha256=snapshot.receipt().before_sha256.clone().context("predecessor digest unavailable")?;
    let projection=ArtifactDiffProjection{project_id:scope.project_id.clone(),task_id:scope.task_id.clone(),
        view_revision:scope.view_revision,artifact:artifact.clone(),before_text,after_text,before_sha256};
    ensure!(serde_json::to_vec(&projection)?.len()<=MAX_DOCUMENT_JSON,"artifact diff exceeds view budget");
    Ok(projection)
}
fn checked_text(snapshot:&ArtifactSnapshot)->Result<&str>{
    let text=snapshot.text().context("artifact source is not UTF-8")?;
    ensure!(text.len()<=MAX_ARTIFACT_BYTES&&!text.contains('\0'),"artifact source outside text budget");Ok(text)
}
fn kind_for_path(path:&str)->Option<ArtifactDocumentKind>{
    let name=path.rsplit('/').next()?;let suffix=name.rsplit_once('.')?.1.to_ascii_lowercase();
    match suffix.as_str(){"svg"=>Some(ArtifactDocumentKind::Svg),"html"|"htm"=>Some(ArtifactDocumentKind::Html),"md"|"markdown"|"txt"|"rs"|"py"|"r"|"js"|"mjs"|"jsx"|"ts"|"tsx"|"c"|"h"|"cpp"|"hpp"|"java"|"css"|"json"|"toml"|"yaml"|"yml"|"csv"|"tsv"|"tex"|"sh"|"ps1"|"log"|"xml"|"sql"=>Some(ArtifactDocumentKind::Source),_=>None}
}
fn render_static(kind:ArtifactDocumentKind,snapshot:&ArtifactSnapshot)->Result<StaticArtifactProjection>{
    match kind{
        ArtifactDocumentKind::Svg=>{
            let raster=svg::render_bounded(snapshot.bytes(),MAX_RASTER_EDGE)?;
            let mut rgba=raster.rgba;
            // tiny-skia uses premultiplied RGBA; browser ImageData expects
            // straight alpha. No browser SVG parser, navigation or URL.
            for p in rgba.chunks_exact_mut(4){let a=u32::from(p[3]);if a==0{p[..3].fill(0);}else if a<255{for c in &mut p[..3]{*c=((u32::from(*c)*255+a/2)/a).min(255) as u8;}}}
            ensure!(raster.width<=MAX_RASTER_EDGE&&raster.height<=MAX_RASTER_EDGE&&rgba.len()==(raster.width as usize)*(raster.height as usize)*4,"invalid SVG raster");
            Ok(StaticArtifactProjection::SvgRaster{width:raster.width,height:raster.height,rgba_base64:STANDARD.encode(rgba)})
        }
        ArtifactDocumentKind::Html=>{
            let document=static_html::parse(snapshot.bytes())?;
            let blocks=document.blocks.into_iter().map(|block|match block{
                static_html::Block::Text{kind,text}=>{let (style,heading_level)=match kind{
                    static_html::TextKind::Paragraph=>(HtmlTextStyle::Paragraph,None),static_html::TextKind::Heading(level)=>(HtmlTextStyle::Heading,Some(level)),static_html::TextKind::Quote=>(HtmlTextStyle::Quote,None),static_html::TextKind::Code=>(HtmlTextStyle::Code,None),static_html::TextKind::ListItem=>(HtmlTextStyle::ListItem,None),static_html::TextKind::Formula=>(HtmlTextStyle::Formula,None)};HtmlBlock::Text{style,text,heading_level}},
                static_html::Block::TableRow(row)=>HtmlBlock::TableRow{cells:row.into_iter().map(|c|HtmlCell{text:c.text,header:c.header}).collect()},
                static_html::Block::Divider=>HtmlBlock::Divider,
            }).collect();
            Ok(StaticArtifactProjection::HtmlDocument{blocks,omitted_resources:document.omitted_resources})
        }
        ArtifactDocumentKind::Source=>anyhow::bail!("source-only artifact"),
    }
}

mod interactive;
