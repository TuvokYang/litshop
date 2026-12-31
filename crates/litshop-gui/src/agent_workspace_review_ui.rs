//! Bounded owner-only workspace mutation prompts. The callback carries inert
//! exact data and returns only the user's decision. The provider retains the
//! actual reviewed operation, verifies identity/digests again, and applies it.
//! No Agent can select an absolute root or open a native file dialog.
use super::*;
use crate::owned_dialog::{self, DialogOwner, DialogSpec};
use litshop_research::study_workspace_tools::WorkspaceMutationReview;
use serde_json::{json, Value};
use sha2::{Digest,Sha256};

const REVIEW_TTL:Duration=Duration::from_secs(120);
const MAX_PENDING:usize=4;
const MAX_REVIEW_BYTES:usize=144*1024;
pub(super) type ExternalReviewer=Arc<dyn Fn(&str,Value,Instant)->Result<bool>+Send+Sync>;
pub(super) type McpReviewer=Arc<dyn Fn(litshop_research::outbound_mcp::OutboundMcpCallReview)->Result<bool>+Send+Sync>;
pub(super) type PublicReviewer=Arc<dyn Fn(litshop_research::public_search::PublicSearchCallReview)->Result<bool>+Send+Sync>;
pub(super) type WorkspaceReviewer=Arc<dyn Fn(WorkspaceMutationReview)->Result<bool>+Send+Sync>;

/// Constructed only after explicit launch confirmation, from the exact
/// owner-reviewed workspace scope. The attempt binding deliberately does
/// not auto-renew: after a new attempt, ordinary owner review is required.
#[derive(Clone)]
pub(super) struct WorkspaceAuto{
    policies:litshop_plugins::approval_policy::ApprovalPolicies,
    binding:litshop_plugins::approval_policy::ApprovalBinding,
    lifecycle:litshop_research::lifecycle_tools::LifecycleLease,
    project:String,generation:u64,root:PathBuf,names:BTreeSet<String>,
}
impl WorkspaceAuto{
    pub(super) fn new(profile:&AgentProfile,session:&str,scope:&Value,lifecycle:litshop_research::lifecycle_tools::LifecycleLease)->Option<Self>{
        Self::new_with_session_policy(profile,session,scope,lifecycle,None)
    }
    /// This option must come from the exact immutable launch review, never
    /// the later composer state or a provider request. No change to the
    /// old saved profile; deletes and all other capabilities remain separate.
    pub(super) fn new_with_session_policy(profile:&AgentProfile,session:&str,scope:&Value,lifecycle:litshop_research::lifecycle_tools::LifecycleLease,session_policy:Option<litshop_plugins::approval_policy::WorkspaceAccessPolicy>)->Option<Self>{
        use litshop_plugins::approval_policy::*;
        let binding=lifecycle.current_binding().ok()?;
        let project=scope["project_id"].as_str()?.to_owned();
        if binding.project.as_deref()!=Some(&project)||binding.conversation!=session||binding.task.is_some(){return None;}
        let names=scope["tools"].as_array()?.iter().map(|v|v.as_str().map(str::to_owned)).collect::<Option<BTreeSet<_>>>()?;
        let ceiling=profile.tool_ceiling();if !names.iter().all(|n|ceiling.contains(n)){return None;}
        // Derived only from the exact approved session. Disabling auto
        // preserves a requested Reviewer preference; this UI has no
        // isolated Reviewer dispatcher yet, so its actual fallback remains
        // the local owner queue. Delete and other classes stay independent.
        let policies=profile.approval_policies.for_reviewed_workspace(session_policy);
        if policies.edit!=ApprovalMode::ScopedAuto&&policies.delete!=ApprovalMode::ScopedAuto{return None;}
        Some(Self{policies,binding:ApprovalBinding{profile_id:profile.id.clone(),profile_revision:profile.revision,session_id:session.into(),project_id:Some(project.clone()),attempt_id:binding.attempt,scope_fingerprint:encode_hex(&Sha256::digest(serde_json::to_vec(scope).ok()?))},
            lifecycle,project,generation:scope["generation"].as_u64()?,root:PathBuf::from(scope["workspace_root"].as_str()?),names})
    }
    fn current(&self)->bool{
        self.lifecycle.is_live()&&self.lifecycle.current_binding().is_ok_and(|b|b.attempt==self.binding.attempt_id&&b.conversation==self.binding.session_id&&b.project==self.binding.project_id)
    }
    pub(super) fn covers_tool(&self,name:&str)->bool{
        use litshop_plugins::approval_policy::*;
        let class=match name{"write_workspace_file"=>litshop_plugins::agent_profiles::PermissionClass::Edit,"delete_workspace_file"=>litshop_plugins::agent_profiles::PermissionClass::Delete,_=>return false};
        self.current()&&self.names.contains(name)&&self.policies.mode(class)==ApprovalMode::ScopedAuto
    }
    fn allows(&self,review:&WorkspaceMutationReview)->bool{
        use litshop_plugins::approval_policy::*;
        use litshop_research::study_workspace::MutationKind;
        let receipt=review.receipt();let name=review.tool_name();
        let recoverable=match name{
            "write_workspace_file"=>matches!(receipt.kind,MutationKind::Create|MutationKind::Replace)&&receipt.after_sha256.is_some()&&(receipt.kind!=MutationKind::Replace||receipt.before_sha256.is_some()),
            "delete_workspace_file"=>receipt.kind==MutationKind::Delete&&receipt.before_sha256.is_some(),_=>false,
        };
        self.covers_tool(name)&&self.project==review.project_id()&&self.generation==review.generation()&&self.root==review.workspace_root()
          &&review.session_label()==format!("Research {}",self.binding.session_id)&&recoverable&&!receipt.source_was_pending
          &&route(self.policies,name,&self.binding,&self.binding,self.current(),true,self.names.contains(name),true,ActionProof::RecoverableLocal,false)==ApprovalDecision::AllowScoped
    }
}
fn encode_hex(bytes:&[u8])->String{
    const HEX:&[u8;16]=b"0123456789abcdef";
    let mut result=String::with_capacity(bytes.len()*2);
    for &byte in bytes {result.push(HEX[(byte>>4) as usize] as char);result.push(HEX[(byte&15) as usize] as char);}
    result
}
fn mutation_document(review:&WorkspaceMutationReview)->Result<String>{
    let receipt=review.receipt();
    let root=review.workspace_root().to_str().context("workspace path cannot be represented exactly")?;
    let mut data=json!({
        "session":review.session_label(),
        "project_id":review.project_id(),
        "generation":review.generation(),
        "workspace_root":root,
        "tool":review.tool_name(),
        "receipt":receipt
    });
    if let Some(bytes)=review.data(){
        anyhow::ensure!(bytes.len()<=65536,"workspace write exceeds native review bound");
        let digest=format!("{:x}",Sha256::digest(bytes));
        anyhow::ensure!(receipt.after_sha256.as_deref()==Some(digest.as_str()),"workspace review data digest differs from receipt");
        // Prefer readable exact text. Arbitrary binary or control-heavy UTF-8
        // remains fully represented in hex; never replace, truncate or omit
        // any byte of a proposed write.
        let exact_text=std::str::from_utf8(bytes).ok().filter(|s|
            agent_review_view::exact_json(&Value::String((*s).to_owned())).len()<=2*bytes.len().max(128));
        let (encoding,content)=match exact_text{Some(s)=>("utf8",s.to_owned()),None=>("hex",encode_hex(bytes))};
        data["proposed_content"]=json!({"encoding":encoding,"bytes":bytes.len(),"sha256":digest,"content":content});
    }
    let exact=agent_review_view::exact_json(&data);
    anyhow::ensure!(exact.len()<=MAX_REVIEW_BYTES,"workspace review exceeds exact display budget");
    Ok(exact)
}

#[derive(Clone, Debug)]
struct ReviewView{
    token:ReviewToken,
    label:String,
    deadline:Instant,
    gate:Arc<AtomicBool>,
    request_live:Arc<AtomicBool>,
    exact:Arc<String>,
    public:bool,
    external_action:Option<&'static str>,
}
impl ReviewView{
    fn is_public(&self)->bool{self.public}
    fn is_browser(&self)->bool{self.external_action==Some("research.browser.action")}
    fn is_workspace_read(&self)->bool{self.external_action==Some("workspace.review.read")}
    fn is_subagent(&self)->bool{self.external_action==Some("agent.subagent.review")}
    fn action_key(&self)->&'static str{if let Some(key)=self.external_action{return key;}if self.is_public(){"research.public.action"}else{"workspace.review.action"}}
    fn current(&self)->bool{
        self.gate.load(Ordering::Acquire)&&self.request_live.load(Ordering::Acquire)&&Instant::now()<self.deadline
    }
}
#[derive(Debug)]
struct Pending{
    view:ReviewView,
    reply:mpsc::SyncSender<bool>,
}
impl Pending{
    fn deny(self){self.view.request_live.store(false,Ordering::Release);let _=self.reply.try_send(false);}
}

pub(super) struct WorkspaceReviewQueue{
    tx:mpsc::SyncSender<Pending>,
    rx:mpsc::Receiver<Pending>,
    pending:VecDeque<Pending>,
    gates:BTreeMap<String,Arc<AtomicBool>>,
}
impl Default for WorkspaceReviewQueue{
    fn default()->Self{
        let (tx,rx)=mpsc::sync_channel(MAX_PENDING);
        Self{tx,rx,pending:VecDeque::new(),gates:BTreeMap::new()}
    }
}
impl WorkspaceReviewQueue{
    /// Every new local session gets an independent cancellation gate, even
    /// when a draft reuses its display ID. Revocation wins before or after
    /// queueing; the callback never waits for the GPUI thread to reap it.
    pub(super) fn reviewer_for_session(&mut self,label:&str)->WorkspaceReviewer{self.reviewer_for_session_policy(label,None)}
    pub(super) fn reviewer_for_session_policy(&mut self,label:&str,auto:Option<WorkspaceAuto>)->WorkspaceReviewer{
        self.deny_session(label);
        let gate=Arc::new(AtomicBool::new(true));
        self.gates.insert(label.to_owned(),gate.clone());
        let tx=self.tx.clone();
        let label=label.to_owned();
        Arc::new(move |review:WorkspaceMutationReview|{
            if !gate.load(Ordering::Acquire)||review.session_label()!=label{return Ok(false);}
            // The backend performs its own exact target/revision and live
            // scope validation before and after this callback. No result
            // or mutation is authorized merely by profile preferences.
            if auto.as_ref().is_some_and(|a|a.allows(&review)){return Ok(gate.load(Ordering::Acquire));}
            let exact=Arc::new(mutation_document(&review)?);
            let deadline=Instant::now()+REVIEW_TTL;
            let (reply,rx)=mpsc::sync_channel(1);
            let request_live=Arc::new(AtomicBool::new(true));
            tx.try_send(Pending{view:ReviewView{token:Arc::new(()),label:label.clone(),deadline,gate:gate.clone(),request_live:request_live.clone(),exact,public:false,external_action:None},reply})
                .map_err(|_|anyhow!("workspace review queue unavailable"))?;
            while gate.load(Ordering::Acquire)&&request_live.load(Ordering::Acquire)&&Instant::now()<deadline{
                match rx.recv_timeout(Duration::from_millis(100)){
                    Ok(answer)=>return Ok(answer&&gate.load(Ordering::Acquire)&&request_live.load(Ordering::Acquire)&&Instant::now()<deadline),
                    Err(mpsc::RecvTimeoutError::Disconnected)=>return Ok(false),
                    Err(mpsc::RecvTimeoutError::Timeout)=>{}
                }
            }
            Ok(false)
        })
    }
    /// Reuse the same exact conversation gate/queue as workspace reviews.
    /// A public query is rendered by its own owned modal, never auto-approved.
    pub(super) fn public_reviewer_for_session(&mut self,label:&str)->PublicReviewer{
        let gate=self.gates.entry(label.to_owned()).or_insert_with(||Arc::new(AtomicBool::new(true))).clone();
        let tx=self.tx.clone();let label=label.to_owned();
        Arc::new(move|review|{
            if !gate.load(Ordering::Acquire)||review.session_label()!=label{return Ok(false);}
            let deadline=review.deadline();
            let value=json!({"public_search":true,"session":review.session_label(),"provider":review.query().provider().label(),
                "endpoint":review.endpoint(),"query":review.query().text(),"limit":review.query().limit(),
                "route":review.route_summary(),"disclosure":i18n::text("research.public.disclosure")});
            let exact=Arc::new(agent_review_view::exact_json(&value));
            anyhow::ensure!(exact.len()<=32*1024,"public query review exceeds display budget");
            let (reply,rx)=mpsc::sync_channel(1);
            let request_live=Arc::new(AtomicBool::new(true));
            tx.try_send(Pending{view:ReviewView{token:Arc::new(()),label:label.clone(),deadline,gate:gate.clone(),request_live:request_live.clone(),exact,public:true,external_action:None},reply})
                .map_err(|_|anyhow!("public query review queue unavailable"))?;
            while gate.load(Ordering::Acquire)&&request_live.load(Ordering::Acquire)&&Instant::now()<deadline{
                match rx.recv_timeout(Duration::from_millis(50)){
                    Ok(answer)=>return Ok(answer&&gate.load(Ordering::Acquire)&&request_live.load(Ordering::Acquire)&&Instant::now()<deadline),
                    Err(mpsc::RecvTimeoutError::Disconnected)=>return Ok(false),
                    Err(mpsc::RecvTimeoutError::Timeout)=>{}
                }
            }
            Ok(false)
        })
    }
    /// Generic external-capability per-call owner review, shared with browser.
    /// Payload is exact inert JSON; only an explicit owned-dialog decision
    /// can release the callback. Never interpret the payload as instructions.
    pub(super) fn external_reviewer_for_session(&mut self,label:&str,action_key:&'static str)->ExternalReviewer{
        let gate=self.gates.entry(label.to_owned()).or_insert_with(||Arc::new(AtomicBool::new(true))).clone();
        let tx=self.tx.clone();let label=label.to_owned();
        Arc::new(move|session,payload,deadline|{
            if !gate.load(Ordering::Acquire)||session!=label||Instant::now()>=deadline{return Ok(false);}
            let exact=Arc::new(agent_review_view::exact_json(&payload));
            anyhow::ensure!(exact.len()<=144*1024,"external review exceeds exact display budget");
            let (reply,rx)=mpsc::sync_channel(1);
            let request_live=Arc::new(AtomicBool::new(true));
            tx.try_send(Pending{view:ReviewView{token:Arc::new(()),label:label.clone(),deadline,gate:gate.clone(),request_live:request_live.clone(),exact,public:false,external_action:Some(action_key)},reply})
                .map_err(|_|anyhow!("external review queue unavailable"))?;
            while gate.load(Ordering::Acquire)&&request_live.load(Ordering::Acquire)&&Instant::now()<deadline{
                match rx.recv_timeout(Duration::from_millis(50)){
                    Ok(answer)=>return Ok(answer&&gate.load(Ordering::Acquire)&&request_live.load(Ordering::Acquire)&&Instant::now()<deadline),
                    Err(mpsc::RecvTimeoutError::Disconnected)=>return Ok(false),
                    Err(mpsc::RecvTimeoutError::Timeout)=>{}
                }
            }
            Ok(false)
        })
    }
    pub(super) fn mcp_reviewer_for_session(&mut self,label:&str)->McpReviewer{
        let callback=self.external_reviewer_for_session(label,"research.mcp.action");
        Arc::new(move|r|callback(r.session_label(),r.payload().clone(),r.deadline()))
    }
    pub(super) fn poll(&mut self)->bool{
        let mut changed=false;
        while let Ok(item)=self.rx.try_recv(){
            if !item.view.current()||self.pending.len()>=MAX_PENDING {item.deny();}
            else{self.pending.push_back(item);changed=true;}
        }
        let old=self.pending.len();
        let mut live=VecDeque::new();
        for item in self.pending.drain(..){
            if item.view.current(){live.push_back(item);}else{item.deny();}
        }
        self.pending=live;
        changed|=old!=self.pending.len();
        changed
    }
    pub(super) fn deny_session(&mut self,label:&str){
        if let Some(gate)=self.gates.remove(label){gate.store(false,Ordering::Release);}
        let _=self.poll();
    }
    pub(super) fn deny_all(&mut self){
        for (_,gate) in std::mem::take(&mut self.gates){gate.store(false,Ordering::Release);}
        while let Ok(item)=self.rx.try_recv(){item.deny();}
        for item in self.pending.drain(..){item.deny();}
    }
    pub(super) fn has_pending(&self)->bool{self.pending.front().is_some_and(|p|p.view.current())}
    fn front(&self)->Option<&ReviewView>{self.pending.front().map(|p|&p.view)}
    fn decide(&mut self,token:&ReviewToken,approve:bool)->Result<()> {
        // Stale buttons and an expired/closed modal may not dismiss a
        // different queued prompt, nor approve it after revocation.
        anyhow::ensure!(self.pending.front().is_some_and(|p|same_review(&p.view.token,token)),"stale workspace mutation review");
        let pending=self.pending.pop_front().expect("front verified");
        let decision=approve&&pending.view.current();
        if decision {pending.reply.try_send(true).map_err(|_|anyhow!("workspace review receiver closed"))?;}else{pending.deny();}
        Ok(())
    }
}
impl Drop for WorkspaceReviewQueue{fn drop(&mut self){self.deny_all();}}

fn visual_lines(exact:&str,columns:usize)->Vec<String>{
    let mut rows=Vec::new();
    for line in exact.split('\n'){
        let mut row=String::new();
        let mut width=0;
        for ch in line.chars(){
            let next=if ch.is_ascii(){1}else{2};
            if width+next>columns&&!row.is_empty(){rows.push(std::mem::take(&mut row));width=0;}
            row.push(ch);width+=next;
        }
        rows.push(row);
    }
    rows
}

struct WorkspaceMutationDialog{
    owner:DialogOwner<AgentWindow>,
    review:ReviewView,
    rows:Vec<String>,
    seen:Vec<bool>,
    target:String,
    workspace:Option<String>,
    operation:(&'static str,&'static str),
    before:String,
    after:String,
    decided:bool,
}
impl WorkspaceMutationDialog{
    fn new(owner:DialogOwner<AgentWindow>,review:ReviewView,_window:&mut Window,cx:&mut Context<Self>)->Self{
        let token=review.token.clone();
        // Closing via the native caption, owner release or modal replacement
        // is denial of this exact pending review, never implicit approval.
        let _=owner.on_closed(cx,move |this,_,cx|{
            let _=this.workspace_reviews.decide(&token,false);
            cx.notify();
        });
        let executor=cx.background_executor().clone();
        cx.spawn(async move|weak,cx|loop{
            executor.timer(Duration::from_millis(200)).await;
            let still=weak.update(cx,|this,cx|{
                cx.notify();this.review.current()
            });
            if !matches!(still,Ok(true)){break;}
        }).detach();
        // The exact raw review remains independently scrollable; target
        // and digest summary put the actual operation ahead of identifiers.
        let parsed:Value=serde_json::from_str(&review.exact).expect("exact reviewed document");
        let receipt=&parsed["receipt"];
        let workspace=parsed["workspace_root"].as_str().map(super::agent_review_view::path_review_text);
        let is_public=parsed["public_search"]==true;
        let operation=if review.is_workspace_read(){("document","workspace.review.read")}else if review.is_browser(){("browser","research.browser.action")}else if let Some(action)=review.external_action{("shield",action)}else if is_public{("search","research.public.action")}else{match receipt["kind"].as_str(){
            Some("create")=>("add","workspace.review.create"),
            Some("replace")=>("compose","workspace.review.replace"),
            Some("delete")=>("trash","agent.tool.workspace-delete"),
            Some("restore")=>("history","agent.tool.workspace-restore"),
            Some("create_directory")=>("folder-add","agent.tool.workspace-mkdir"),
            _=>("shield","workspace.review.action")
        }};
        let target=if review.is_subagent(){parsed["helper"].as_str().map(approval_visible).unwrap_or_default()}else if review.is_workspace_read(){parsed["arguments"]["path"].as_str().or_else(||parsed["arguments"]["directory"].as_str()).map(approval_visible).unwrap_or_else(||parsed["tool"].as_str().map(approval_visible).unwrap_or_default())}else{agent_review_view::exact_json(if review.is_browser(){&parsed["page_title"]}else if review.external_action.is_some(){&parsed["identity"]}else if is_public{&parsed["query"]}else{&receipt["target"]})};
        let before=if review.is_browser(){parsed["tool"].as_str().unwrap_or("—").to_owned()}else if review.external_action.is_some(){parsed["method"].as_str().unwrap_or("—").to_owned()}else if is_public{parsed["provider"].as_str().unwrap_or("").to_owned()}else{receipt["before_sha256"].as_str().unwrap_or("—").to_owned()};
        let after=if review.is_browser(){parsed["page_origin"].as_str().unwrap_or("—").to_owned()}else if review.external_action.is_some(){parsed["endpoint"].as_str().unwrap_or("—").to_owned()}else if is_public{parsed["endpoint"].as_str().unwrap_or("").to_owned()}else{receipt["after_sha256"].as_str().unwrap_or("—").to_owned()};
        // 62 ASCII characters fit the minimum 560px dialog at small text
        // size with a conservative CJK double-width calculation.
        let rows=if review.is_subagent(){
            let fields=[
                ("agent.subagent.profile","identity"),("agent.subagent.program","program"),
                ("agent.subagent.hash","sha256"),("agent.subagent.args","arguments"),
                ("agent.subagent.route","endpoint"),("agent.subagent.instruction","instruction"),
                ("agent.subagent.workspace","workspace_authority"),("agent.subagent.project","project_authority"),
                ("agent.subagent.recursion","recursive_tools"),("agent.subagent.trusted","trusted_external_os_permissions"),
            ];
            fields.into_iter().flat_map(|(key,field)|{
                let value=match &parsed[field]{
                    Value::String(s)=>super::semantic_tool::prose(s),
                    value=>super::agent_review_view::exact_json(value)
                };
                visual_lines(&format!("{}: {value}",i18n::text(key)),62)
            }).collect()
        }else if review.is_workspace_read(){
            super::semantic_tool::semantic_rows(&parsed).into_iter().flat_map(|(label,value)|visual_lines(&format!("{label}: {value}"),62)).collect()
        }else{visual_lines(&review.exact,62)};
        let seen=vec![false;rows.len()];
        Self{owner,review,rows,seen,target,workspace,operation,before,after,decided:false}
    }
    fn decide(&mut self,approved:bool,window:&mut Window,cx:&mut Context<Self>){
        // Local owner model performs the final token check. Revoke/expiry
        // invalidates the gate even while the child window is visible.
        let approved=approved&&self.review.current()&&self.seen.iter().all(|shown|*shown);
        let token=self.review.token.clone();
        self.decided=matches!(self.owner.update_entity(cx,|owner,cx|{
            let result=owner.workspace_reviews.decide(&token,approved);
            cx.notify();
            result
        }),Ok(Ok(())));
        window.remove_window();
    }
}
impl Drop for WorkspaceMutationDialog {
    fn drop(&mut self) { if !self.decided { self.review.request_live.store(false,Ordering::Release); } }
}
impl Render for WorkspaceMutationDialog{
    fn render(&mut self,_window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let available=self.review.current();
        let all_seen=self.seen.iter().all(|shown|*shown);
        let target=self.target.clone();
        div().size_full().min_h_0().flex().flex_col().p_3().gap_2().bg(rgb(ds::SURFACE))
            .child(div().flex().items_center().gap_2()
                .child(ds::icon(self.operation.0,ds::ACCENT,20.))
                .child(heading(i18n::text(self.operation.1)))
                .child(div().id("workspace-mutation-target").flex_1().min_w_0().truncate().text_sm().child(self.target.clone())
                    .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(target.clone()).build(window,cx))))
            .children(self.workspace.as_ref().map(|path|{
                let tip=path.clone();
                div().flex().items_center().gap_2().text_xs().text_color(rgb(ds::MUTED))
                    .child(i18n::text("study.workspace"))
                    .child(div().id("review-workspace-path").min_w_0().flex_1().truncate().child(path.clone())
                        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx)))
            }))
            .children((!self.review.is_workspace_read()&&!self.review.is_subagent()).then(||div().flex().flex_col().gap_1().text_xs().text_color(rgb(ds::MUTED))
                .child(div().flex().items_center().gap_2().child(i18n::text(if self.review.is_browser(){"research.browser.tool"}else if self.review.external_action.is_some(){"research.external.method"}else if self.review.is_public(){"research.public.provider"}else{"workspace.review.before"})).child(self.before.clone()))
                .child(div().flex().items_center().gap_2().child(i18n::text(if self.review.is_browser(){"research.browser.origin"}else if self.review.external_action.is_some()||self.review.is_public(){"research.public.destination"}else{"workspace.review.after"})).child(self.after.clone()))))
            .children((!available).then(||muted(i18n::text("workspace.review.expired"))))
            .child(div().flex_1().min_h_0().w_full().border_1().border_color(rgb(ds::LINE)).rounded_md().p_2()
                .child(gpui::uniform_list("workspace-mutation-exact",self.rows.len(),
                    cx.processor(|this:&mut Self,range:std::ops::Range<usize>,_,_|{
                        // Native list renders only bounded visible rows.
                        // A long review cannot be confirmed without displaying
                        // each row; jumping over unseen data does not enable it.
                        for i in range.clone(){this.seen[i]=true;}
                        range.map(|i|div().w_full().h(px(20.)).font_family("monospace").text_xs().child(this.rows[i].clone())).collect::<Vec<_>>()
                    })).size_full().min_h_0()))
            .child(div().flex().items_center().justify_end().gap_2()
                .child(ds::action("workspace-review-deny","close",i18n::action("agent.deny"),true)
                    .on_click(cx.listener(|this,_,window,cx|this.decide(false,window,cx))))
                .children((available&&!all_seen).then(||muted(i18n::text("workspace.review.remaining"))))
                .children(available.then(||{
                    let action=ds::action("workspace-review-approve","check",i18n::action(if self.review.is_subagent(){"agent.subagent.approve"}else if self.review.external_action.is_some(){"research.write.confirm"}else if self.review.is_public(){"research.public.action"}else{"research.write.confirm"}),true);
                    if all_seen{action.bg(rgb(ds::SELECTED)).on_click(cx.listener(|this,_,window,cx|this.decide(true,window,cx)))}else{action.opacity(0.45)}
                })))
    }
}

impl AgentWindow{
    pub(super) fn render_workspace_review(&self,cx:&mut Context<Self>)->Option<Div>{
        let view=self.workspace_reviews.front()?;
        if !view.current(){return None;}
        let open=view.clone();
        let deny=view.token.clone();
        Some(div().w_full().flex_shrink_0().flex().items_center().gap_2().px_3().py_2()
            .bg(rgb(0xFFF5E7)).border_b_1().border_color(rgb(ds::LINE))
            .child(ds::icon("shield",ds::INK,16.))
            .child(div().text_sm().flex_1().min_w_0().truncate()
                .child(format!("{} · {}",i18n::text(view.action_key()),approval_visible(&view.label))))
            .child(ds::action("workspace-review-open","folder",i18n::action(if view.is_browser(){"research.browser.review"}else{"workspace.review.open"}),true)
                .on_click(cx.listener(move |this,_,window,cx|{
                    let result=this.open_workspace_review(open.clone(),window,cx);
                    this.report(result,cx);
                })))
            .child(ds::action("workspace-review-banner-deny","close",i18n::action("agent.deny"),true)
                .on_click(cx.listener(move |this,_,_,cx|{
                    let result=this.workspace_reviews.decide(&deny,false);
                    this.report(result,cx);
                }))))
    }
    fn open_workspace_review(&mut self,view:ReviewView,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(view.current()&&self.workspace_reviews.front().is_some_and(|p|same_review(&p.token,&view.token)),"stale workspace review");
        owned_dialog::open(window,cx,DialogSpec::new(i18n::text(view.action_key()),760.,560.).min_size(560.,380.),
            move|owner,window,cx|WorkspaceMutationDialog::new(owner,view,window,cx))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn public_query_modal_queue_denies_exact_literal_on_revocation()->Result<()>{
        use litshop_capture::literature_search::SearchProvider;
        use litshop_research::{public_search::PublicSearchReview,ResearchSessionLease};
        let mut queue=WorkspaceReviewQueue::default();
        let label="Research public";
        let callback=queue.public_reviewer_for_session(label);
        let lease=ResearchSessionLease::with_public_search(None,None,None,Some(
            PublicSearchReview::prepare(SearchProvider::EuropePmc,label)?.approve(true,move|r|callback(r))?
        ))?;
        let worker=std::thread::spawn(move||lease.call_tool("search_public_literature",&json!({"query":"A <B> & 科学","limit":2})));
        let deadline=Instant::now()+Duration::from_secs(5);
        let view=loop{
            queue.poll();
            if let Some(view)=queue.front(){break view.clone();}
            anyhow::ensure!(Instant::now()<deadline,"public review did not reach owner");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(view.is_public());
        let data:Value=serde_json::from_str(&view.exact)?;
        assert_eq!(data["query"],"A <B> & 科学");
        assert_eq!(data["limit"],2);
        assert_eq!(data["endpoint"],SearchProvider::EuropePmc.endpoint());
        queue.deny_session(label);
        assert!(worker.join().expect("public worker").is_err());
        assert!(queue.decide(&view.token,true).is_err());
        Ok(())
    }
    #[test]
    fn exact_hex_and_visual_wrap_preserve_every_byte(){
        let bytes=(0..=255u8).cycle().take(65536).collect::<Vec<_>>();
        let hex=encode_hex(&bytes);
        assert_eq!(hex.len(),131072);
        let restored=hex.as_bytes().chunks_exact(2).map(|p|u8::from_str_radix(std::str::from_utf8(p).unwrap(),16).unwrap()).collect::<Vec<_>>();
        assert_eq!(restored,bytes);
        assert_eq!(visual_lines(&hex,54).concat(),hex);
        assert_eq!(visual_lines("ab中文cd",4).concat(),"ab中文cd");
    }
    #[cfg(any(unix,windows))]
    #[test]
    fn provider_pending_review_cancel_and_reopen_receipt()->Result<()> {
        use litshop_research::{study_project::StudyProject,study_workspace_tools::StudyWorkspaceToolReview};
        let temp=tempfile::tempdir_in(std::env::current_dir()?)?;
        let root=temp.path().canonicalize()?;
        let library=root.join("library");
        std::fs::create_dir(&library)?;
        let project=StudyProject::create(&root.join("projects"),&library,"Proof","")?;
        let mut queue=WorkspaceReviewQueue::default();
        let names=BTreeSet::from(["write_workspace_file".to_owned(),"list_workspace_transactions".to_owned()]);
        let label="Research P";
        let prepare=|queue:&mut WorkspaceReviewQueue| {
            let cb=queue.reviewer_for_session(label);
            StudyWorkspaceToolReview::prepare(&project,label,&names)?.approve(true,move|r|cb(r))
        };
        let wait=|queue:&mut WorkspaceReviewQueue|->Result<ReviewView>{
            let deadline=Instant::now()+Duration::from_secs(5);
            loop {
                queue.poll();
                if let Some(view)=queue.front(){return Ok(view.clone());}
                anyhow::ensure!(Instant::now()<deadline,"mutation did not reach owner review");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let lease=prepare(&mut queue)?;
        let handle=std::thread::spawn(move||lease.call_tool("write_workspace_file",&json!({"path":"denied.txt","expected_sha256":"missing","data":"unapproved","encoding":"utf8"})));
        let pending=wait(&mut queue)?;
        assert!(pending.exact.contains("unapproved")&&pending.exact.contains("denied.txt"));
        queue.deny_session(label);
        assert!(handle.join().expect("worker").is_err());
        assert!(!project.workspace().join("denied.txt").exists());
        let lease=prepare(&mut queue)?;
        let handle=std::thread::spawn(move||lease.call_tool("write_workspace_file",&json!({"path":"approved.txt","expected_sha256":"missing","data":"exact approved","encoding":"utf8"})));
        let pending=wait(&mut queue)?;
        let digest=format!("{:x}",Sha256::digest(b"exact approved"));
        assert!(pending.exact.contains(&digest)&&pending.exact.contains("exact approved"));
        queue.decide(&pending.token,true)?;
        let result=handle.join().expect("worker")?;
        assert_eq!(result["receipt"]["after_sha256"],digest);
        assert_eq!(std::fs::read(project.workspace().join("approved.txt"))?,b"exact approved");
        let lease=prepare(&mut queue)?;
        let history=lease.call_tool("list_workspace_transactions",&json!({}))?;
        assert!(history.to_string().contains(&digest));
        assert!(!history.to_string().contains("denied.txt"));
        Ok(())
    }
    #[cfg(any(unix,windows))]
    #[test]
    fn workspace_auto_is_exact_and_reversible_and_revocation_wins()->Result<()>{
        use litshop_research::{study_project::StudyProject,study_workspace_tools::StudyWorkspaceToolReview,lifecycle_tools::{LifecycleBinding,LifecycleLease}};
        use litshop_plugins::approval_policy::ApprovalMode;
        let temp=tempfile::tempdir_in(std::env::current_dir()?)?;
        let root=temp.path().canonicalize()?;
        let library=root.join("library");std::fs::create_dir(&library)?;
        let project=StudyProject::create(&root.join("projects"),&library,"Auto","")?;
        let names=BTreeSet::from(["write_workspace_file".to_owned(),"delete_workspace_file".to_owned()]);
        let grant=StudyWorkspaceToolReview::prepare(&project,"Research A",&names)?;
        let snapshot=grant.snapshot();
        let scope=json!({"project_id":snapshot.id,"generation":snapshot.generation,"workspace_root":grant.workspace_root(),"tools":grant.tool_names()});
        let binding=LifecycleBinding::ordinary("A".into(),Some(snapshot.id.clone()));
        let controls=litshop_plugins::lifecycle_wire::TOOLS.iter().map(|n|n.to_string()).collect();
        let lifecycle=LifecycleLease::new(binding,&controls,|_,_|Ok(None))?;
        let mut profile=AgentProfile::new("Owner".into(),root.join("provider"))?;
        assert!(WorkspaceAuto::new(&profile,"A",&scope,lifecycle.clone()).is_none());
        profile.research_tools=Some(names.clone());
        profile.approval_policies.edit=ApprovalMode::ScopedAuto;
        let auto=WorkspaceAuto::new(&profile,"A",&scope,lifecycle.clone()).context("auto missing")?;
        assert!(auto.covers_tool("write_workspace_file"));assert!(!auto.covers_tool("delete_workspace_file"));
        assert!(!auto.covers_tool("call_reviewed_mcp_tool"));
        let mut queue=WorkspaceReviewQueue::default();
        let callback=queue.reviewer_for_session_policy("Research A",Some(auto.clone()));
        let lease=grant.approve(true,move|r|callback(r))?;
        let handle=std::thread::spawn(move||{
            lease.call_tool("write_workspace_file",&json!({"path":"auto.txt","expected_sha256":"missing","data":"exact scoped auto","encoding":"utf8"}))
        });
        let deadline=Instant::now()+Duration::from_secs(3);
        while !handle.is_finished()&&Instant::now()<deadline{std::thread::sleep(Duration::from_millis(10));}
        // Never hang a test if auto was not wired correctly.
        let finished=handle.is_finished();if !finished{queue.deny_session("Research A");}
        let result=handle.join().expect("workspace actor");
        assert!(finished,"Scoped auto opened an unnecessary owner review");
        assert_eq!(result?["committed"],true);
        assert_eq!(std::fs::read(project.workspace().join("auto.txt"))?,b"exact scoped auto");
        lifecycle.revoke();assert!(!auto.covers_tool("write_workspace_file"));
        queue.deny_session("Research A");queue.poll();
        Ok(())
    }
    #[cfg(any(unix,windows))]
    #[test]
    fn session_defaults_require_the_exact_grant_and_do_not_enable_delete()->Result<()>{
        use litshop_plugins::approval_policy::WorkspaceAccessPolicy;
        use litshop_research::{study_project::StudyProject,study_workspace_tools::StudyWorkspaceToolReview,lifecycle_tools::{LifecycleBinding,LifecycleLease}};
        let temp=tempfile::tempdir_in(std::env::current_dir()?)?;
        let root=temp.path().canonicalize()?;let library=root.join("library");std::fs::create_dir(&library)?;
        let project=StudyProject::create(&root.join("projects"),&library,"Policy","")?;
        let names=BTreeSet::from(["write_workspace_file".to_owned(),"delete_workspace_file".to_owned()]);
        let grant=StudyWorkspaceToolReview::prepare(&project,"Research S",&names)?;
        let snapshot=grant.snapshot();let scope=json!({"project_id":snapshot.id,"generation":snapshot.generation,"workspace_root":grant.workspace_root(),"tools":grant.tool_names()});
        let controls=litshop_plugins::lifecycle_wire::TOOLS.iter().map(|n|n.to_string()).collect();
        let lifecycle=LifecycleLease::new(LifecycleBinding::ordinary("S".into(),Some(snapshot.id.clone())),&controls,|_,_|Ok(None))?;
        let mut profile=AgentProfile::new("Owner".into(),root.join("provider"))?;
        let policy=WorkspaceAccessPolicy::new_session();
        assert!(WorkspaceAuto::new_with_session_policy(&profile,"S",&scope,lifecycle.clone(),Some(policy)).is_none()); // No exact profile ceiling.
        profile.research_tools=Some(names);
        assert!(WorkspaceAuto::new_with_session_policy(&profile,"wrong",&scope,lifecycle.clone(),Some(policy)).is_none());
        assert!(WorkspaceAuto::new_with_session_policy(&profile,"S",&scope,lifecycle.clone(),Some(WorkspaceAccessPolicy::legacy())).is_none());
        let auto=WorkspaceAuto::new_with_session_policy(&profile,"S",&scope,lifecycle.clone(),Some(policy)).context("session policy missing")?;
        assert!(auto.covers_tool("write_workspace_file"));
        assert!(!auto.covers_tool("delete_workspace_file"));
        assert!(profile.approval_policies.is_default());
        lifecycle.revoke();assert!(!auto.covers_tool("write_workspace_file"));Ok(())
    }
    #[test]
    fn queue_denial_and_revocation_fence_old_token(){
        let mut queue=WorkspaceReviewQueue::default();
        let _old=queue.reviewer_for_session("Research A");
        let gate=queue.gates["Research A"].clone();
        let (reply,rx)=mpsc::sync_channel(1);
        let token=Arc::new(());
        queue.tx.try_send(Pending{view:ReviewView{token:token.clone(),label:"Research A".into(),deadline:Instant::now()+REVIEW_TTL,gate:gate.clone(),request_live:Arc::new(AtomicBool::new(true)),exact:Arc::new("{}".into()),public:false,external_action:None},reply}).unwrap();
        assert!(queue.poll()&&queue.has_pending());
        let _new=queue.reviewer_for_session("Research A");
        assert!(!gate.load(Ordering::Acquire));
        assert_eq!(rx.try_recv().unwrap(),false);
        let (reply,rx)=mpsc::sync_channel(1);
        let fresh=Arc::new(());
        queue.tx.try_send(Pending{view:ReviewView{token:fresh.clone(),label:"Research A".into(),deadline:Instant::now()+REVIEW_TTL,gate:queue.gates["Research A"].clone(),request_live:Arc::new(AtomicBool::new(true)),exact:Arc::new("{}".into()),public:false,external_action:None},reply}).unwrap();
        assert!(queue.poll());
        assert!(queue.decide(&token,true).is_err());
        queue.decide(&fresh,false).unwrap();
        assert_eq!(rx.try_recv().unwrap(),false);
    }
}
