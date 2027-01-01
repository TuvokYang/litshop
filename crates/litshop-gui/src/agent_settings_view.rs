//! Native GPUI Agent profiles and capability editor. All process launches flow
//! through the existing exact review path; capability data is a live probe,
//! not a library grant or optimistic model/provider catalog.
use super::*;
use gpui_component::Disableable;
use gpui::IntoElement;
use litshop_plugins::agent_settings_projection::{AgentModelOverview,ModelInformationSource,LongDecodeOutputReference,ModelPriceInfo,PriceMeter,ReadTokenBasis,model_overview,model_overview_with_catalog};
use litshop_plugins::acp_sessions::SessionStatus;

fn section(title:&'static str,icon:&'static str,body:Div)->Div{
    div().flex().flex_col().min_w_0().border_1().border_color(rgb(ds::LINE)).rounded_md().bg(rgb(ds::SURFACE))
        .child(div().flex().items_center().gap_2().px_3().py_2().border_b_1().border_color(rgb(ds::LINE)).bg(rgb(0xF8F9FA))
            .child(ds::icon(icon,ds::MUTED,16.)).child(div().font_weight(gpui::FontWeight::SEMIBOLD).text_sm().child(i18n::text(title))))
        .child(body)
}
fn row(title:&'static str,value:impl IntoElement,compact:bool)->Div{
    div().flex().min_w_0().gap_2().px_3().py_2().border_b_1().border_color(rgb(0xEEEEF0))
        .when(compact,|d|d.flex_col()).when(!compact,|d|d.items_center())
        .child(div().when(!compact,|d|d.w(px(126.)).flex_shrink_0()).text_sm().text_color(rgb(ds::INK)).child(i18n::text(title)))
        .child(div().flex_1().min_w_0().child(value))
}
fn input_row(title:&'static str,value:&Entity<InputState>,compact:bool)->Div{row(title,Input::new(value),compact)}
fn status_chip(key:&'static str)->Div{
    div().flex().items_center().gap_1().text_xs().rounded_md().bg(rgb(0xE9EDF3)).text_color(rgb(0x475569)).px_2().py_1().child(i18n::compact(key))
}
fn onoff(id:impl Into<ElementId>,value:bool)->gpui::Stateful<Div>{
    let a=i18n::selected(i18n::action(if value{"agent.settings.on"}else{"agent.settings.off"}),value);
    ds::action(id,if value{"check"}else{"close"},a,true).w(px(86.)).border_1().border_color(rgb(if value{0xBDD1F5}else{ds::LINE})).bg(rgb(if value{0xE3ECFC}else{0xFFFFFF}))
}
fn access_key(a:ResearchAccess)->&'static str{match a{ResearchAccess::Off=>"agent.settings.off",ResearchAccess::Read=>"agent.settings.read",ResearchAccess::ReadWrite=>"agent.settings.read-write"}}
fn transport_key(a:ResearchTransport)->&'static str{match a{ResearchTransport::Both=>"agent.settings.both",ResearchTransport::Native=>"agent.settings.native",ResearchTransport::Xml=>"agent.settings.xml"}}
fn template_key(t:ResearchTemplate)->&'static str{match t{
    ResearchTemplate::None=>"agent.settings.none",ResearchTemplate::DeepRead=>"agent.settings.deep-read",ResearchTemplate::Review=>"agent.settings.review-template",
    ResearchTemplate::Evidence=>"agent.settings.evidence",ResearchTemplate::Methods=>"agent.settings.methods",ResearchTemplate::Gaps=>"agent.settings.gaps",
    ResearchTemplate::Verify=>"agent.settings.verify",ResearchTemplate::Synthesis=>"agent.settings.synthesis",ResearchTemplate::Reproduce=>"agent.settings.reproduce"}}
fn config_label(value:&ConfigValue)->String{match value{
    ConfigValue::Select(s)=>approval_visible(s),ConfigValue::Boolean(b)=>i18n::compact(if *b{"agent.settings.on"}else{"agent.settings.off"}).into()}}
fn profile_role_key(role:AgentRoleKind)->&'static str{
    match role{
        AgentRoleKind::Coordinator=>"study.agent.coordinator",
        AgentRoleKind::Executor=>"study.agent.executor",
        AgentRoleKind::Verifier=>"study.agent.verifier",
        AgentRoleKind::Writer=>"study.agent.writer",
        AgentRoleKind::Reviewer=>"study.agent.reviewer",
        AgentRoleKind::Translator=>"agent.role.translator",
        AgentRoleKind::Assistant=>"agent.role.assistant",
        AgentRoleKind::Researcher=>"study.agent.researcher",
    }
}
fn role_label(role:AgentRoleKind)->&'static str{i18n::compact(profile_role_key(role))}
fn profile_option_display(profile:&AgentProfile,caps:Option<&NegotiatedCapabilities>,category:&str)->Option<String>{
    use litshop_plugins::agent_settings_projection::{saved_model_choice,saved_thinking_choice,public_model_label,public_thinking_label};
    let valid=if category=="model"{public_model_label as fn(&str)->bool}else{public_thinking_label};
    let Some(caps)=caps else{
        return if category=="model"{saved_model_choice(profile).1}else{saved_thinking_choice(profile).1};
    };
    if let Some(option)=caps.options.iter().find(|o|o.category.as_deref()==Some(category)&&o.research_control_allowed()){
        return match &option.current{ConfigValue::Select(value) if valid(value)=>Some(approval_visible(value)),_=>None};
    }
    if category=="model"{return caps.current_model.as_ref().filter(|v|valid(v)).map(|v|approval_visible(v));}
    None
}
// Only the owned settings window reads the local model catalogue. One
// bounded batch runs in the background on opening, profile revisions or
// a new actual probe. No periodic database reads and no model/API calls.
type OverviewKey=(String,u64,Option<(String,u64)>);
type OverviewRows=BTreeMap<String,(AgentProfile,AgentModelOverview)>;
#[derive(Default)]
pub(super) struct NativeModelOverviewCache{
    observed:BTreeMap<String,(AgentProfile,SessionStatus)>,
    probes:BTreeMap<String,(u64,String,SessionPhase,u64)>,
    rows:OverviewRows,
    requested:Option<Vec<OverviewKey>>,
    pending:Option<(Vec<OverviewKey>,mpsc::Receiver<OverviewRows>)>,
}
impl NativeModelOverviewCache{
    pub(super) fn observe(&mut self,profile:&AgentProfile,status:&SessionStatus)->bool{
        // A failed/closed retest cannot continue advertising the old live
        // model. Preserve only exact Ready observations, not transcripts.
        if status.binding.profile_id!=profile.id||status.binding.profile_revision!=profile.revision{return false;}
        let probe=(profile.revision,status.session_epoch.clone(),status.phase,status.runtime_revision);
        if self.probes.get(&profile.id)==Some(&probe){return false;}
        self.probes.insert(profile.id.clone(),probe);
        self.rows.remove(&profile.id);
        self.observed.remove(&profile.id);
        if status.phase==SessionPhase::Ready{
            if let Some(overview)=model_overview(profile,Some(status)){
                self.rows.insert(profile.id.clone(),(profile.clone(),overview));
            }
            // Even an opaque current model is an observed state. Passing
            // it to the catalogue adapter prevents guessing a saved model.
            self.observed.insert(profile.id.clone(),(profile.clone(),status.clone()));
        }
        self.requested=None;true
    }
    fn key(&self,profiles:&[AgentProfile])->Vec<OverviewKey>{
        profiles.iter().map(|p|{
            let observation=self.observed.get(&p.id).filter(|(observed,_)|observed==p)
                .map(|(_,status)|(status.session_epoch.clone(),status.runtime_revision));
            (p.id.clone(),p.revision,observation)
        }).collect()
    }
    fn get(&self,profile:&AgentProfile)->Option<&AgentModelOverview>{
        self.rows.get(&profile.id).filter(|(saved,_)|saved==profile).map(|(_,view)|view)
    }
    pub(super) fn poll(&mut self,profiles:&[AgentProfile],active:bool)->bool{
        if !active{return false;}
        self.observed.retain(|id,(p,_)|profiles.iter().any(|current|&current.id==id&&current==&*p));
        self.probes.retain(|id,(revision,_,_,_)|profiles.iter().any(|p|&p.id==id&&p.revision==*revision));
        let key=self.key(profiles);let mut changed=false;
        let finished=self.pending.as_ref().and_then(|(request,rx)|match rx.try_recv(){
            Ok(rows)=>Some((request.clone(),Some(rows))),
            Err(mpsc::TryRecvError::Disconnected)=>Some((request.clone(),None)),
            Err(mpsc::TryRecvError::Empty)=>None,
        });
        if let Some((request,rows))=finished{
            self.pending=None;
            // On changed or invalidated profile/probe, discard an in-flight
            // earlier lookup even if the model id happens to be the same.
            if request==key&&self.requested.as_ref()==Some(&request){
                if let Some(rows)=rows{changed=self.rows!=rows;self.rows=rows;}
            }
        }
        if self.pending.is_some()||self.requested.as_ref()==Some(&key){return changed;}
        if profiles.is_empty(){self.requested=Some(key);let had=!self.rows.is_empty();self.rows.clear();return changed||had;}
        let inputs=profiles.iter().map(|p|(p.clone(),self.observed.get(&p.id).filter(|(prior,_)|prior==p).map(|(_,s)|s.clone()))).collect::<Vec<_>>();
        let request=key.clone();self.requested=Some(key);
        let(tx,rx)=mpsc::sync_channel(1);
        if std::thread::Builder::new().name("agent-model-catalog-overview".into()).spawn(move||{
            let catalog=litshop_plugins::agent_settings_projection::open_default_model_catalog().ok();
            let rows=inputs.into_iter().filter_map(|(profile,status)|{
                let view=model_overview_with_catalog(&profile,status.as_ref(),catalog.as_ref()).ok().flatten()
                    .or_else(||model_overview(&profile,status.as_ref()))?;
                Some((profile.id.clone(),(profile,view)))
            }).collect::<OverviewRows>();
            let _=tx.send(rows);
        }).is_ok(){self.pending=Some((request,rx));}
        changed
    }
}
fn source_label(source:&ModelInformationSource)->&'static str{
    i18n::compact(match source{
        ModelInformationSource::Acp=>"agent.model.source-acp",
        ModelInformationSource::CatalogReference=>"agent.model.source-reference",
        ModelInformationSource::AcpWithCatalogReference=>"agent.model.source-mixed",
    })
}
fn model_count(n:u64)->String{
    if n>=999_995_000{format!("{:.2}B",n as f64/1_000_000_000.)}
    else{litshop_plugins::agent_telemetry::format_token_count(n)}
}
fn limit_display(value:Option<u64>,source:Option<&ModelInformationSource>)->Option<String>{
    let count=value.filter(|n|*n>0)?;
    Some(format!("{} ({})",model_count(count),source_label(source?)))
}
fn exact_reference_tokens(n:u64)->String{
    let digits=n.to_string();let mut out=String::new();
    for(i,c)in digits.chars().enumerate(){if i>0&&(digits.len()-i)%3==0{out.push(',')}out.push(c)}
    out
}
fn reference_default_output(view:&AgentModelOverview)->bool{
    view.catalog_long_decode.is_some()&&view.max_output_source==Some(ModelInformationSource::CatalogReference)
}
fn output_limit_display(view:&AgentModelOverview)->Option<String>{
    if reference_default_output(view){return Some(format!("{} ({})",exact_reference_tokens(view.max_output_tokens?),source_label(view.max_output_source.as_ref()?)))}
    limit_display(view.max_output_tokens,view.max_output_source.as_ref())
}
fn long_decode_detail(v:&LongDecodeOutputReference,show_default:bool,compact:bool)->Div{
    let mut body=div().flex().flex_col().min_w_0();
    if show_default{body=body.child(row("agent.model.reference-default-output",muted(exact_reference_tokens(v.default_max_output_tokens)+" tokens"),compact));}
    body=body.child(row("agent.model.reference-long-decode",muted(exact_reference_tokens(v.conditional_max_output_tokens)+" tokens"),compact));
    if let Some(shared)=v.shared_context_tokens{body=body.child(row("agent.model.reference-shared-budget",muted(format!("{} tokens · {}",exact_reference_tokens(shared),i18n::text("agent.model.reference-long-decode-shared-note"))),compact));}
    else{body=body.child(row("agent.model.reference-long-decode",muted(i18n::text("agent.model.reference-long-decode-note")),compact));}
    body
}
fn model_overview_limits(view:&AgentModelOverview)->[(&'static str,Option<String>);3]{
    [
        ("agent.model.context-window",limit_display(view.context_window,view.context_source.as_ref())),
        ("agent.model.max-input",limit_display(view.max_input_tokens,view.max_input_source.as_ref())),
        (if reference_default_output(view){"agent.model.reference-default-output"}else{"agent.model.max-output"},output_limit_display(view)),
    ]
}
fn compact_limits(view:&AgentModelOverview)->Vec<String>{
    [( "agent.model.context-window",limit_display(view.context_window,view.context_source.as_ref())),
        (if reference_default_output(view){"agent.model.reference-default-output"}else{"agent.model.max-output"},output_limit_display(view))]
        .into_iter().filter_map(|(key,value)|Some(format!("{} {}",i18n::compact(key),value?))).collect()
}

fn catalog_capability_key(key:&str)->Option<&'static str>{
    Some(match key{
        "text_input"=>"agent.model.text-input","text_output"=>"agent.model.text-output",
        "image_input"=>"agent.model.image-input","image_output"=>"agent.model.image-output",
        "audio_input"=>"agent.model.audio-input","audio_output"=>"agent.model.audio-output",
        "video_input"=>"agent.model.video-input","pdf_input"=>"agent.model.pdf-input",
        "tool_calling"=>"agent.model.tool-calling","structured_output"=>"agent.model.structured-output",
        "reasoning"=>"agent.model.reasoning","prompt_cache"=>"agent.model.prompt-cache","streaming"=>"agent.model.streaming",
        "web_search"=>"agent.model.web-search",
        "web_fetch"=>"agent.model.web-fetch",
        "code_execution"=>"agent.model.code-execution",
        "asr"=>"agent.model.asr",
        "tts"=>"agent.model.tts",
        "realtime"=>"agent.model.realtime",
        "parallel_tool_calling"=>"agent.model.parallel-tool-calling",
        "cache_read"=>"agent.model.cache-read",
        "cache_write"=>"agent.model.cache-write",
        "embedding"=>"agent.model.embedding",
        "rerank"=>"agent.model.rerank",
        "video_output"=>"agent.model.video-output",
        "pdf_output"=>"agent.model.pdf-output",
        _=>return None,
    })
}
/// Exact reference rate (microcurrency / million tokens), never an
/// estimated current ACP charge. Zero and unknown remain different.
fn reference_rate_display(p:&ModelPriceInfo)->Option<String>{
    let rate=p.rate_micros_per_million_tokens?;let currency=p.currency.as_deref()?;
    let symbol=match currency{"CNY"=>"¥".to_owned(),"USD"=>"$".to_owned(),other=>format!("{other} ")};
    let whole=rate/1_000_000;let fraction=format!("{:06}",rate%1_000_000);
    let trimmed=fraction.trim_end_matches('0');let fraction=format!("{trimmed:0<2}");
    let number=format!("{whole}.{fraction}");
    Some(format!("{symbol}{number} / 1M tokens"))
}
fn reference_price_conditions(p:&ModelPriceInfo)->String{
    let mut conditions=Vec::new();
    if p.context_min_tokens.is_some()||p.context_max_tokens_exclusive.is_some(){
        let lower=p.context_min_tokens.unwrap_or(0);
        conditions.push(match p.context_max_tokens_exclusive{Some(hi)=>format!("{lower} ≤ tokens < {hi}"),None=>format!("tokens ≥ {lower}")});
    }
    if let(Some(start),Some(end))=(p.time_start_minute,p.time_end_minute){
        let clock=|n:u16|format!("{:02}:{:02}",n/60,n%60);
        conditions.push(format!("{}–{} {}{}",clock(start),clock(end),p.timezone.as_deref().unwrap_or(i18n::compact("agent.model.reference-timezone-unknown")),if start>end{format!(" ({})",i18n::compact("agent.model.reference-overnight"))}else{String::new()}));
    }
    if let Some(mask)=p.weekday_mask{
        let days=["Mon","Tue","Wed","Thu","Fri","Sat","Sun"];conditions.push(days.iter().enumerate().filter_map(|(i,day)|(mask&(1_u8<<i)!=0).then_some(*day)).collect::<Vec<_>>().join("/"));
    }
    if let Some(basis)=p.read_basis{conditions.push(i18n::compact(match basis{ReadTokenBasis::Fresh=>"agent.model.reference-fresh",ReadTokenBasis::Inclusive=>"agent.model.reference-inclusive"}).to_owned());}
    conditions.join(" · ")
}
fn render_overview(view:&AgentModelOverview,compact:bool)->Option<Div>{
    let mut body=div().flex().flex_col().min_w_0();
    let mut present=false;
    if let Some(model)=view.model.as_ref().filter(|m|!m.is_empty()){
        present=true;body=body.child(row("agent.settings.model",
            muted(format!("{} ({})",approval_visible(model),source_label(&view.source))),compact));
    }
    for (key,value) in model_overview_limits(view){
        if let Some(value)=value{present=true;body=body.child(row(key,
            div().text_sm().child(value),compact));}
    }
    if let Some(v)=view.catalog_long_decode.as_ref(){present=true;body=body.child(long_decode_detail(v,!reference_default_output(view),compact));}
    if let Some(p)=view.acp_prompt_capabilities.as_ref(){
        let offered=[("agent.model.text-input",p.text),("agent.model.image-input",p.image),
            ("agent.model.audio-input",p.audio),("agent.model.embedded-context",p.embedded_context)]
            .into_iter().map(|(key,yes)|format!("{}: {}",i18n::compact(key),i18n::compact(if yes{"agent.settings.supported"}else{"agent.settings.unsupported"})))
            .collect::<Vec<_>>().join(" / ");
        present=true;body=body.child(row("agent.model.acp-transport",muted(offered),compact));
    }
    if view.capability_source.is_some(){
        let intrinsic=view.capabilities.iter().filter_map(|(key,yes)|catalog_capability_key(key).map(|label|
            format!("{}: {}",i18n::compact(label),i18n::compact(if *yes{"agent.settings.supported"}else{"agent.settings.unsupported"}))))
            .collect::<Vec<_>>().join(" / ");
        if !intrinsic.is_empty(){present=true;body=body.child(row("agent.model.reference-capabilities",muted(intrinsic),compact));}
    }
    if let Some(catalog)=view.catalog_reference.as_ref(){
        present=true;body=body.child(row("agent.model.reference-offers",muted(i18n::text("agent.model.reference-only")),compact));
        if catalog.ambiguous{body=body.child(row("agent.model.reference-offers",muted(i18n::text("agent.model.reference-ambiguous")),compact));}
        else{
            if let Some(v)=catalog.model_vendor.as_ref(){body=body.child(row("agent.model.reference-vendor",muted(approval_visible(v)),compact));}
            if let Some(v)=catalog.model_name.as_ref(){body=body.child(row("agent.model.reference-model",muted(approval_visible(v)),compact));}
            if catalog.offers.is_empty()&&!catalog.truncated{body=body.child(row("agent.model.reference-offers",muted(i18n::text("agent.model.reference-missing")),compact));}
            for offer in &catalog.offers{
                body=body.child(row("agent.model.reference-provider",muted(format!("{} · {}",approval_visible(offer.provider_name.as_deref().unwrap_or(&offer.provider_id)),approval_visible(&offer.api_model_id))),compact));
                if let Some(url)=offer.public_base_url.as_ref(){body=body.child(row("agent.model.reference-endpoint",muted(approval_visible(url)),compact));}
                for (key,n) in [("agent.model.context-window",offer.context_window),("agent.model.max-input",offer.max_input_tokens),(if offer.catalog_long_decode.is_some(){"agent.model.reference-default-output"}else{"agent.model.max-output"},offer.max_output_tokens)]{
                    if let Some(n)=n{body=body.child(row(key,muted(format!("{} tokens",if key=="agent.model.reference-default-output"{exact_reference_tokens(n)}else{model_count(n)})),compact));}
                }
                if let Some(v)=offer.catalog_long_decode.as_ref(){body=body.child(long_decode_detail(v,false,compact));}
                let overrides=offer.capability_overrides.iter().filter_map(|(key,yes)|catalog_capability_key(key).map(|label|
                    format!("{}: {}",i18n::compact(label),i18n::compact(if *yes{"agent.settings.supported"}else{"agent.settings.unsupported"})))).collect::<Vec<_>>().join(" / ");
                if !overrides.is_empty(){body=body.child(row("agent.model.reference-capabilities",muted(overrides),compact));}
                for price in &offer.price_info{
                    let key=match price.meter{PriceMeter::Input=>"agent.model.reference-input",PriceMeter::Output=>"agent.model.reference-output",PriceMeter::CacheRead=>"agent.model.reference-cache-read",PriceMeter::CacheWrite=>"agent.model.reference-cache-write"};
                    let value=reference_rate_display(price).unwrap_or_else(||i18n::text("agent.model.reference-price-unknown").to_owned());
                    let conditions=reference_price_conditions(price);
                    body=body.child(row(key,muted(if conditions.is_empty(){value}else{format!("{value} · {conditions}")}),compact));
                }
                if offer.price_info.is_empty()&&!offer.prices_truncated{body=body.child(row("agent.model.reference-price",muted(i18n::text("agent.model.reference-price-unknown")),compact));}
                if offer.prices_truncated{body=body.child(row("agent.model.reference-price",muted(i18n::text("agent.model.reference-price-partial")),compact));}
            }
            if catalog.truncated{body=body.child(row("agent.model.reference-offers",muted(i18n::text("agent.model.reference-truncated")),compact));}
        }
    }
    present.then(||section("agent.model.overview","layout",body))
}
// The unexpanded catalogue is a whole-row viewport, not a pixel-scrolled
// stack that can leave half a profile at either edge. Expanded details scroll
// inside their own complete card; the header and neighbouring rows stay whole.
const PROFILE_ROW_HEIGHT:f32=70.;
const PROFILE_LIST_GAP:f32=8.;
const PROFILE_LIST_PADDING:f32=32.;
const PROFILE_ADD_HEIGHT:f32=36.;
// Existing native chrome token: soft grey in light mode, neutral charcoal
// in dark mode. Unlike a border, the fill covers the full expanded card.
const PROFILE_CARD_BG:u32=0xF0F1F2;
fn profile_card_surface(height:f32)->Div{
    div().flex_shrink_0().min_w_0().min_h_0().flex().flex_col().overflow_hidden()
        .rounded_md().bg(rgb(PROFILE_CARD_BG)).h(px(height))
}
fn profile_add_surface()->gpui::Stateful<Div>{
    let tip=i18n::text("agent.new");
    div().id("agent-profile-new").tab_index(0).w_full().h(px(PROFILE_ADD_HEIGHT))
        .flex_shrink_0().flex().items_center().justify_center().rounded_md().cursor_pointer()
        .hover(|s|s.bg(rgb(ds::HOVER)))
        .focus(|s|s.border_1().border_color(rgb(ds::ACCENT)))
        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip).build(window,cx))
        .child(ds::icon("agent-profile-add",ds::MUTED,22.))
}

const PROFILE_SEARCH_HEIGHT:f32=36.;
#[derive(Clone,Copy)]
struct ProfileRange{start:usize,end:usize,expanded:Option<f32>,max_start:usize}
#[derive(Default)]
pub(super) struct ProfileListViewport{
    measured:Option<(f32,f32)>, // window height, actual viewport height
    start:usize,
    wheel:f32,
}
impl ProfileListViewport{
    pub(super) fn reset(&mut self){self.start=0;self.wheel=0.;}
    fn available(&self,window_height:f32)->f32{
        // Until the first layout, reserve enough for chrome/search.
        // Shrink immediately on resize; expand only once actual bounds exist.
        self.measured.map_or((window_height-120.).max(0.),|(h,available)|{
            (available+(window_height-h).min(0.)).max(0.)
        })
    }
    fn measure(&mut self,window_height:f32,available:f32)->bool{
        let next=(window_height.floor(),available.floor());
        if self.measured==Some(next){return false;}
        self.measured=Some(next);true
    }
    fn range(&self,available:f32,profiles:usize,add:bool,active:Option<usize>)->ProfileRange{
        let height=(available-PROFILE_LIST_PADDING).max(0.);
        let total=profiles+if add{1}else{0};
        let row_height=|idx:usize|if add&&idx==profiles{PROFILE_ADD_HEIGHT}else{PROFILE_ROW_HEIGHT};
        let mut max_start=total;
        let mut used=0.;
        // Last row may be the shorter + control. Build the last page from
        // the end so both the final profile and the + remain independently
        // reachable without a clipped row or an artificial footer.
        for idx in (0..total).rev(){
            let cost=row_height(idx)+if max_start<total{PROFILE_LIST_GAP}else{0.};
            if used+cost>height{break}
            used+=cost;max_start=idx;
        }
        if max_start==total{return ProfileRange{start:0,end:0,expanded:None,max_start:0};}
        if let Some(active)=active.filter(|n|*n<profiles){
            if height<PROFILE_ROW_HEIGHT{return ProfileRange{start:0,end:0,expanded:None,max_start};}
            // Keep the active card complete, and show at most one adjacent
            // row when at least ~200px of its detail can remain visible.
            let adjacent=if active+1<total&&add&&active+1==profiles{Some(active+1)}
                else if active>0{Some(active-1)}else if active+1<total{Some(active+1)}else{None};
            let adjacent=adjacent.filter(|i|height>=PROFILE_ROW_HEIGHT+row_height(*i)+PROFILE_LIST_GAP+200.);
            let start=adjacent.map_or(active,|i|active.min(i));
            let end=adjacent.map_or(active+1,|i|active.max(i)+1);
            let detail=height-adjacent.map_or(0.,|i|row_height(i)+PROFILE_LIST_GAP);
            return ProfileRange{start,end,expanded:Some(detail),max_start};
        }
        // Extremely constrained panels can still accept the shorter +; do
        // not strand this action behind an invisible clipped model row.
        if add&&height<PROFILE_ROW_HEIGHT{
            return ProfileRange{start:profiles,end:total,expanded:None,max_start};
        }
        let start=self.start.min(max_start);
        let mut end=start;let mut used=0.;
        for idx in start..total{
            let cost=row_height(idx)+if idx>start{PROFILE_LIST_GAP}else{0.};
            if used+cost>height{break}
            used+=cost;end=idx+1;
        }
        ProfileRange{start,end,expanded:None,max_start}
    }
    fn scroll(&mut self,delta:f32,max:usize,start:usize)->bool{
        if !delta.is_finite()||delta==0.{return false;}
        if self.wheel.signum()!=delta.signum(){self.wheel=0.;}
        self.wheel+=delta;
        let n=(self.wheel/24.).trunc() as isize;
        if n==0{return false;}
        self.wheel-=n as f32*24.;
        let next=start.saturating_add_signed(n).min(max);
        self.start=next;
        if next==0||next==max{self.wheel=0.;}
        next!=start
    }
}
struct ProfileListDrag;
struct ProfileListDragView;
impl Render for ProfileListDragView{fn render(&mut self,_:&mut Window,_:&mut Context<Self>)->impl IntoElement{div()}}

impl AgentWindow{
    fn current_probe(&self)->Option<&ProfileProbe>{
        let (id,revision)=self.form.edit.as_ref()?;
        self.profile_probes.get(id).filter(|p|p.revision==*revision)
    }
    fn probe_key(&self)->&'static str{
        match self.current_probe().map(|p|p.phase){
            Some(SessionPhase::Ready)=>"agent.settings.tested",
            Some(SessionPhase::Failed)=>self.current_probe().and_then(|p|p.failure).map(connection_failure_key).unwrap_or("agent.test-failed"),
            Some(SessionPhase::Closed)=>"agent.closed",
            _=>"agent.settings.not-tested",
        }
    }
    pub(super) fn render_config(&self,compact:bool,window:&Window,cx:&mut Context<Self>)->Div{
        if let Some((id,rev,busy))=self.pending_delete.as_ref(){
            let id=id.clone();let rev=*rev;let busy=*busy;
            let name=self.registry.profiles.iter().find(|p|p.id==id&&p.revision==rev).map(|p|approval_visible(&p.name)).unwrap_or_default();
            return div().size_full().flex().items_center().justify_center().bg(rgb(ds::SURFACE))
                .child(div().min_w_0().flex().flex_col().gap_3().p_4()
                    .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(format!("{} · {}",i18n::text("agent.remove"),name)))
                    .child(muted(i18n::text("agent.delete.keep-history")))
                    .child(div().flex().justify_end().gap_2()
                        .child(Button::new("agent-delete-cancel").small().disabled(busy).label(i18n::compact("agent.cancel")).on_click(cx.listener(|this,_,_,cx|{
                            if this.pending_delete.as_ref().is_some_and(|p|!p.2){this.pending_delete=None;cx.notify();}
                        })))
                        .child(Button::new("agent-delete-confirm").small().disabled(busy).label(i18n::compact("agent.remove")).on_click(cx.listener(move|this,_,window,cx|{
                            let result=this.confirm_profile_delete(id.clone(),rev,window,cx);this.report(result,cx);
                        })))));
        }
        let is_compact=compact||self.floating;
        let category=self.settings_category;
        let navigation=div().w(px(if is_compact{128.}else{146.})).flex_shrink_0().min_h_0().flex().flex_col()
            .bg(rgb(ds::SIDEBAR)).border_r_1().border_color(rgb(ds::LINE)).py_4().px_2().gap_1()
            .children(SettingsCategory::ALL.into_iter().enumerate().map(|(i,page)|{
                let active=category==page;
                div().id(("agent-settings-category",i)).tab_index(0).w_full().h(px(PROFILE_SEARCH_HEIGHT)).px_3()
                    .flex().items_center().gap_2().rounded_sm().cursor_pointer()
                    .when(active,|d|d.bg(rgb(ds::SELECTED))).hover(|d|d.bg(rgb(ds::HOVER)))
                    .child(div().min_w_0().text_sm().child(i18n::compact(page.key())))
                    .on_click(cx.listener(move|this,_,window,cx|{let result=this.select_settings_category(page,window,cx);this.report(result,cx);}))
            }));
        let body=match category{
            SettingsCategory::Models|SettingsCategory::Rules=>self.render_profile_list(category==SettingsCategory::Rules,is_compact,window,cx),
            SettingsCategory::Mcp=>self.render_mcp_category(cx),
            SettingsCategory::Skills|SettingsCategory::Workflows=>self.render_global_extensions(cx),
        };
        div().size_full().min_w_0().min_h_0().flex().bg(rgb(ds::SURFACE)).child(navigation)
            .child(div().flex_1().min_w_0().min_h_0().flex().flex_col().child(body))
    }

    fn render_profile_list(&self,rules_only:bool,compact:bool,window:&Window,cx:&mut Context<Self>)->Div{
        let search=self.profile_search.read(cx).value().trim().to_lowercase();
        let edited=self.form.edit.as_ref().map(|(id,_)|id.clone());
        let draft=self.profile_expanded&&edited.is_none()&&!self.form.empty(cx);
        let profiles=self.registry.profiles.iter().enumerate().filter(|(_,profile)|{
            let active=self.profile_expanded&&edited.as_ref()==Some(&profile.id);
            active||search.is_empty()||profile.name.to_lowercase().contains(&search)
        }).collect::<Vec<_>>();
        let profile_count=profiles.len()+if draft{1}else{0};
        let add=!rules_only;let total=profile_count+if add{1}else{0};
        let active_index=if draft{Some(profiles.len())}else if self.profile_expanded{
            profiles.iter().position(|(_,p)|edited.as_ref()==Some(&p.id))
        }else{None};
        let window_h=f32::from(window.viewport_size().height);
        let available=self.profile_list_viewport.available(window_h);
        let ProfileRange{start,end,expanded:expanded_height,max_start:max}=self.profile_list_viewport.range(available,profile_count,add,active_index);
        let mut rows=div().id("agent-settings-profiles").size_full().min_h_0().min_w_0().px_4().py_4().flex().flex_col().gap_2().overflow_hidden();
        for (position,(i,profile)) in profiles.iter().copied().enumerate().skip(start).take(end-start){
            let active=active_index==Some(position);
            let id=profile.id.clone();
            let role_labels=AgentRoles::ALL.into_iter().filter(|role|profile.roles.allows(*role)).map(role_label).collect::<Vec<_>>().join(" / ");
            let caps=self.profile_probes.get(&profile.id).filter(|p|p.revision==profile.revision&&p.phase==SessionPhase::Ready).and_then(|p|p.capabilities.as_deref());
            let overview=self.model_overviews.get(profile);
            let model=if let Some(view)=overview{
                view.model.as_ref().map(|m|format!("{} ({})",approval_visible(m),source_label(&view.source)))
            }else{profile_option_display(profile,caps,"model")};
            let thinking=profile_option_display(profile,caps,"thought_level");
            let limits=overview.map(compact_limits).unwrap_or_default().join("  ");
            let mut tip=format!("{}\n{}",approval_visible(&profile.name),role_labels);
            if let Some(model)=&model{tip.push_str(&format!("\n{}: {}",i18n::compact("agent.settings.model"),model));}
            if let Some(thinking)=&thinking{tip.push_str(&format!("\n{}: {}",i18n::compact("agent.settings.thinking"),thinking));}
            if !limits.is_empty(){tip.push_str(&format!("\n{limits}"));}
            let mut card=profile_card_surface(if active{expanded_height.unwrap_or(PROFILE_ROW_HEIGHT)}else{PROFILE_ROW_HEIGHT});
            card=card.child(div().id(("agent-profile-select",i)).tab_index(0).w_full().h(px(PROFILE_ROW_HEIGHT)).flex_shrink_0().px_3().py_1().flex().items_center().gap_2().cursor_pointer()
                .hover(|s|s.bg(rgb(ds::HOVER)))
                .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
                .child(ds::icon(if active{"chevron-down"}else{"chevron-right"},ds::MUTED,14.))
                .child(div().flex_1().min_w_0().h(px(54.)).flex().flex_col().justify_center()
                    .child(div().h(px(18.)).flex_shrink_0().flex().items_center().gap_2().child(div().text_sm().min_w_0().truncate().child(approval_visible(&profile.name)))
                        .children((!profile.enabled).then(||muted(i18n::compact("agent.settings.off")))))
                    .child(div().h(px(18.)).min_w_0().flex_shrink_0().flex().items_center().truncate().text_xs().text_color(rgb(ds::MUTED)).child(if role_labels.is_empty(){i18n::compact("agent.settings.none").to_owned()}else{role_labels}))
                    .child(div().h(px(18.)).flex_shrink_0().flex().items_center().min_w_0().gap_2().text_xs().text_color(rgb(ds::MUTED))
                        .children(model.map(|model|div().min_w_0().flex_1().truncate().child(format!("{}: {}",i18n::compact("agent.settings.model"),model))))
                        .children(thinking.map(|thinking|div().min_w_0().flex_shrink_0().truncate().max_w(px(120.)).child(format!("{}: {}",i18n::compact("agent.settings.thinking"),thinking))))))
                .children((caps.is_some()||(!compact&&!limits.is_empty())).then(||div().h(px(54.)).min_w_0().max_w(px(if compact{104.}else{230.})).flex_shrink_0().flex().flex_col().items_end().justify_start().text_xs().text_color(rgb(ds::MUTED))
                    .children(caps.map(|c|div().h(px(18.)).flex_shrink_0().flex().items_center().font_family("monospace").child(format!("ACP v{}",c.protocol_version))))
                    .children(caps.map(|c|div().h(px(18.)).flex_shrink_0().flex().items_center().gap_2().children([
                        ("region",c.prompt_capabilities.image),("document",c.prompt_capabilities.embedded_resource),("mic",c.prompt_capabilities.audio),("plug",c.native_research)
                    ].into_iter().filter(|(_,on)|*on).map(|(name,_)|ds::icon(name,ds::MUTED,14.)))))
                    .children((!compact&&!limits.is_empty()).then(||div().h(px(18.)).flex_shrink_0().min_w_0().truncate().text_xs().child(limits)))))
                .on_click(cx.listener(move|this,_,window,cx|{let result=this.toggle_settings_profile(id.clone(),window,cx);this.report(result,cx);})));
            if active{card=card.child(div().id("agent-profile-expanded-scroll").flex_1().min_h_0().min_w_0().overflow_y_scroll()
                    .child(self.render_profile_detail(rules_only,compact,cx)));}
            rows=rows.child(card);
        }
        if draft&&start<=profiles.len()&&end>profiles.len(){rows=rows.child(profile_card_surface(expanded_height.unwrap_or(PROFILE_ROW_HEIGHT))
            .child(div().h(px(PROFILE_ROW_HEIGHT)).flex_shrink_0().px_3().flex().items_center().text_sm().child(i18n::text("agent.settings.new-profile")))
            .child(div().id("agent-new-profile-scroll").flex_1().min_h_0().overflow_y_scroll().child(self.render_profile_detail(rules_only,compact,cx))));}
        if add&&start<=profile_count&&end>profile_count{
            rows=rows.child(profile_add_surface()
                .on_click(cx.listener(|this,_,window,cx|{let r=open_agent_add_owned(this.library_root.clone(),window,cx);this.report(r,cx);})));
        }
        if total==0{rows=rows.child(div().px_2().py_3().child(muted(i18n::text(if self.registry.profiles.is_empty(){"agent.picker.empty"}else{"agent.settings.no-matches"}))));}
        let count=end-start;
        if active_index.is_none()&&max>0&&count>0{
            rows=rows.on_scroll_wheel(cx.listener(move|this,event:&gpui::ScrollWheelEvent,_,cx|{
                let delta=-f32::from(event.delta.pixel_delta(px(24.)).y);
                let current=this.profile_list_viewport.start.min(max);
                if this.profile_list_viewport.scroll(delta,max,current){cx.notify();}
                cx.stop_propagation();
            }));
        }
        // A genuine scrollbar rail only when whole folded rows are hidden.
        // Clicking or dragging the rail selects a whole-row offset.
        let rail=if active_index.is_none()&&max>0&&count>0{
            let track=(available-PROFILE_LIST_PADDING).max(0.);
            let thumb=(track*count as f32/total as f32).max(20.).min(track);
            let travel=(track-thumb).max(0.);
            let before=travel*start as f32/max as f32;
            Some(div().absolute().right_0().top_0().w(px(12.)).h_full().pt_4().pb_4().pr_1().flex_shrink_0()
                .child(div().id("agent-profile-scrollbar").h(px(track)).w(px(6.)).flex().flex_col().bg(rgb(0xF4F4F4)).rounded_sm()
                    .child(div().id("agent-profile-scroll-prev").h(px(before)).flex_shrink_0().cursor_pointer()
                        .on_click(cx.listener(move|this,_,_,cx|{this.profile_list_viewport.start=start.saturating_sub(count);this.profile_list_viewport.wheel=0.;cx.notify();})))
                    .child(div().h(px(thumb)).flex_shrink_0().rounded_sm().bg(rgb(0xBCBCBC)))
                    .child(div().id("agent-profile-scroll-next").flex_1().cursor_pointer()
                        .on_click(cx.listener(move|this,_,_,cx|{this.profile_list_viewport.start=(start+count).min(max);this.profile_list_viewport.wheel=0.;cx.notify();})))
                    .on_drag(ProfileListDrag,|_,_,_,cx|cx.new(|_|ProfileListDragView))
                    .on_drag_move(cx.listener(move|this,event:&gpui::DragMoveEvent<ProfileListDrag>,_,cx|{
                        let y=f32::from(event.event.position.y-event.bounds.top());
                        if travel>0.{
                            let next=(((y-thumb/2.)/travel).clamp(0.,1.)*max as f32).round() as usize;
                            if this.profile_list_viewport.start!=next{this.profile_list_viewport.start=next;this.profile_list_viewport.wheel=0.;cx.notify();}
                        }
                    }))))
        }else{None};
        let weak=cx.weak_entity();
        let viewport=div().relative().flex_1().min_h_0().min_w_0().flex().overflow_hidden()
            .child(div().flex_1().h_full().min_h_0().min_w_0().child(rows))
            .children(rail)
            .on_children_prepainted(move|bounds,_,app|{
                let Some(bounds)=bounds.first()else{return;};
                let actual=f32::from(bounds.size.height);let weak=weak.clone();
                app.defer(move|app|{let _=weak.update(app,|this,cx|{
                    if this.profile_list_viewport.measure(window_h,actual){cx.notify();}
                });});
            });
        div().size_full().flex().flex_col().min_w_0().min_h_0()
            .child(div().pt_4().px_4().flex_shrink_0()
                .child(div().h(px(PROFILE_SEARCH_HEIGHT)).min_w_0().flex().items_center().gap_2()
                    .child(ds::icon("search",ds::MUTED,16.))
                    .child(div().min_w_0().flex_1().child(Input::new(&self.profile_search).with_size(gpui_component::Size::Medium)))))
            .children(rules_only.then(||div().px_4().pt_2().flex().items_center().gap_2()
                .child(Button::new("owner-global-rules").ghost().small().label(i18n::compact("agent.rules.global")).on_click(cx.listener(|this,_,w,cx|{let r=this.open_owner_rules(super::owner_rules_ui::RuleScope::Global,w,cx);this.report(r,cx);})))
                .child(div().flex_1().min_w_0().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text("agent.rules.scoped-hint")))))
            .children(rules_only.then(||div().px_3().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text("agent.settings.profile-rules"))))
            .children(self.registry_error.as_ref().map(|error|div().px_3().text_xs().text_color(rgb(ds::DANGER)).child(error.clone())))
            .child(viewport)
    }
    fn render_profile_detail(&self,rules_only:bool,is_compact:bool,cx:&mut Context<Self>)->Div{
        let edited=self.form.edit.as_ref().map(|(id,_)|id.clone());
        let dirty=self.settings_dirty(cx);
        let test_ready=!dirty&&edited.is_some()&&self.form.enabled&&self.test_return.is_none()&&self.launch_review_job.is_none();
        let has_saved=edited.is_some();
        let tabs=div().flex().flex_wrap().items_center().gap_1().min_w_0().px_2().py_1().border_b_1().border_color(rgb(ds::LINE))
            .children(SettingsPage::ALL.into_iter().enumerate().map(|(i,page)|{
                let active=page==self.settings_page;
                ds::action(("agent-config-tab",i),page.icon(),i18n::selected(i18n::action(page.key()),active),true)
                    .when(active,|d|d.bg(rgb(ds::SELECTED)))
                    .on_click(cx.listener(move|this,_,_,cx|{this.settings_page=page;if page==SettingsPage::Network{this.catalog.open_network();}cx.notify();}))
            }));
        let contents=match if rules_only{SettingsPage::Prompt}else{self.settings_page}{
            SettingsPage::Connection=>self.render_connection(is_compact,cx),
            SettingsPage::Capabilities=>self.render_capabilities(is_compact,cx),
            SettingsPage::Tools=>self.render_tool_policy(is_compact,cx),
            SettingsPage::Prompt=>self.render_prompt_policy(is_compact,cx),
            SettingsPage::Advanced=>self.render_advanced(is_compact,cx),
            SettingsPage::Network=>self.render_agent_network(cx),
            SettingsPage::Logs=>self.render_probe_log(is_compact),
        };
        div().min_w_0().flex().flex_col().border_t_1().border_color(rgb(ds::LINE))
                .child(div().flex().flex_wrap().items_center().gap_2().min_w_0().px_3().py_1()
                    .child(div().flex_1().min_w_0().flex().flex_wrap().items_center().gap_1().child(muted("ACP · stdio"))
                        .child({let key=self.probe_key();div().id("agent-profile-test-status").tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(i18n::text(key)).build(window,cx)).child(status_chip(key))})
                        .children(self.current_probe().and_then(|p|p.transport_observation).map(|caps|status_chip(if caps.native_v1{"agent.transport.observed-native"}else{"agent.transport.observed-xml"}))))
                    .child(ds::action("agent-profile-test","plug",i18n::action("agent.test"),!is_compact)
                        .when(!test_ready,|d|d.opacity(0.45))
                        .on_click(cx.listener(|this,_,window,cx|{
                            let r=(||{anyhow::ensure!(!this.settings_dirty(cx),i18n::text("agent.settings.save-first"));
                                let id=this.form.edit.as_ref().context(i18n::text("agent.settings.unsaved"))?.0.clone();
                                anyhow::ensure!(this.form.enabled,i18n::text("agent.settings.disabled"));
                                this.test_connection(&id,window,cx)})();this.report(r,cx);
                        })))
                    .child(ds::action("agent-profile-duplicate","copy",i18n::action("agent.settings.copy"),false).on_click(cx.listener(|this,_,window,cx|{let r=this.duplicate_profile(window,cx);this.report(r,cx);})))
                    .children(has_saved.then(||ds::action("agent-profile-remove","trash",i18n::action("agent.remove"),false).on_click(cx.listener(|this,_,window,cx|{let r=this.remove_profile(window,cx);this.report(r,cx);})))))
                .children((!rules_only).then_some(tabs))
                .child(div().id("agent-config").min_w_0().p_3().flex().flex_col().gap_3()
                    .children(self.registry_error.as_ref().map(|e|div().text_sm().text_color(rgb(ds::DANGER)).child(e.clone())))
                    .child(contents))
                .child(div().flex().flex_wrap().items_center().gap_2().px_3().py_2().border_t_1().border_color(rgb(ds::LINE))
                    .child(div().flex_1().min_w_0().child(muted(if dirty{i18n::text("agent.settings.unsaved").to_owned()}else{self.settings_notice.clone().unwrap_or_default()})))
                    .child(ds::action("agent-profile-cancel","close",i18n::action("agent.cancel"),true).on_click(cx.listener(|this,_,window,cx|{let r=this.cancel_settings(window,cx);this.report(r,cx);})))
                    .child(ds::action("agent-save-profile","check",i18n::action("agent.save"),true).bg(rgb(0xE3ECFC)).on_click(cx.listener(|this,_,_,cx|{let r=this.save_profile(cx);this.report(r,cx);}))))
    }

    fn current_model_overview(&self,cx:&Context<Self>)->Option<&AgentModelOverview>{
        let (id,revision)=self.form.edit.as_ref()?;
        let profile=self.registry.profiles.iter().find(|p|&p.id==id&&p.revision==*revision)?;
        // Don't carry a previous model's limits into a changed connection or choice.
        if self.settings_dirty(cx){return None;}
        self.model_overviews.get(profile)
    }
    fn render_connection(&self,compact:bool,cx:&mut Context<Self>)->Div{
        let args=div().flex().flex_col().min_w_0().gap_1().px_3().py_2()
            .children(self.form.args.iter().enumerate().map(|(i,field)|{
                div().flex().min_w_0().items_center().gap_1()
                    .child(div().w(px(24.)).text_xs().text_color(rgb(ds::MUTED)).child(format!("{}",i+1)))
                    .child(div().flex_1().min_w_0().child(Input::new(field)))
                    .child(ds::action(("agent-arg-remove",i),"close",i18n::action("agent.remove"),false).on_click(cx.listener(move|this,_,_,cx|{
                        if i<this.form.args.len(){this.form.args.remove(i);this.form.observe(cx);}cx.notify();
                    })))
            }))
            .child(div().flex().justify_end().child(ds::action("agent-arg-add","add",i18n::action("agent.settings.add-arg"),true).on_click(cx.listener(|this,_,window,cx|{
                if this.form.args.len()<128{this.form.args.push(input(window,cx,1,""));this.form.observe(cx);}cx.notify();
            }))));
        let agy_program=self.form.program.read(cx).value().to_string();
        let is_agy=self.form.managed_pin.as_ref().is_some_and(|p|p.kind==litshop_plugins::agent_catalog::AgentKind::Antigravity)
            || litshop_plugins::agent_catalog::is_antigravity_launcher_path(std::path::Path::new(&agy_program));
        let pinned_process=self.form.args.iter().any(|f|f.read(cx).value().as_str()=="--process-per-session");
        let show_agy=is_agy || !self.form.agy.is_default() || !self.form.agy_agent.read(cx).value().trim().is_empty();
        let env=div().flex().flex_col().min_w_0().gap_1().px_3().py_2()
            .children(self.form.env_refs.iter().enumerate().map(|(i,field)|{
                div().flex().items_center().gap_1().min_w_0()
                    .child(div().flex_1().min_w_0().child(Input::new(field)))
                    .child(status_chip("agent.settings.env-reference"))
                    .child(ds::action(("agent-env-remove",i),"close",i18n::action("agent.remove"),false).on_click(cx.listener(move|this,_,_,cx|{
                        if i<this.form.env_refs.len(){this.form.env_refs.remove(i);this.form.observe(cx);}cx.notify();
                    })))
            }))
            .child(div().flex().justify_end().child(ds::action("agent-env-add","add",i18n::action("agent.settings.add-env"),true).on_click(cx.listener(|this,_,window,cx|{
                if this.form.env_refs.len()<32{this.form.env_refs.push(input_hint(window,cx,1,"",i18n::text("agent.settings.env-example")));this.form.observe(cx);}cx.notify();
            }))));
        div().flex().flex_col().gap_3().min_w_0()
            .child(section("agent.settings.basic","agent",div().flex().flex_col()
                .child(input_row("agent.profile-name",&self.form.name,compact))
                .child(row("agent.settings.enabled",onoff("agent-profile-enabled",self.form.enabled).on_click(cx.listener(|this,_,_,cx|{
                    this.form.enabled=!this.form.enabled;cx.notify();
                })),compact))
                .child(row("agent.settings.roles",div().flex().flex_wrap().items_center().gap_2().children(AgentRoles::ALL.into_iter().enumerate().map(|(index,role)|{
                    let checked=self.form.roles.allows(role);
                    // Each role is a single 28px item. Only the outer row may
                    // wrap; the check, pictogram and text share its centerline.
                    // Fixed text line metrics keep CJK and Latin labels level.
                    div().id(("profile-role",index)).tab_index(0).flex_shrink_0().flex().items_center().gap_1().px_1().h(px(28.)).rounded_sm().cursor_pointer().hover(|style|style.bg(rgb(ds::HOVER)))
                        .child(div().size(px(15.)).flex_shrink_0().border_1().rounded_sm().border_color(rgb(if checked{ds::ACCENT}else{ds::LINE})).bg(rgb(if checked{ds::ACCENT}else{ds::SURFACE}))
                            .flex().items_center().justify_center().children(checked.then(||ds::icon("check",0xFFFFFF,12.))))
                        .child(div().size(px(22.)).flex_shrink_0().flex().items_center().justify_center()
                            .child(ds::icon(super::study_agent_roles_ui::profile_role_icon_name(role),ds::MUTED,22.)))
                        .child(div().h(px(22.)).flex_shrink_0().flex().items_center().whitespace_nowrap().line_height(px(18.)).text_xs().child(role_label(role)))
                        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(i18n::text(profile_role_key(role))).build(window,cx))
                        .on_click(cx.listener(move|this,_,_,cx|{let next=!this.form.roles.allows(role);this.form.roles.set(role,next);cx.notify();}))
                })),compact))
                .child(row("agent.settings.protocol",div().flex().child(status_chip("agent.settings.stdio")),compact))))
            .children(self.current_model_overview(cx).and_then(|view|render_overview(view,compact)))
            .child(section("agent.settings.launch","plug",div().flex().flex_col()
                .children(self.form.managed_pin.as_ref().map(|pin|div().flex().flex_col().gap_1().px_3().py_2()
                    .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(format!("{} · {}",i18n::text("agent.catalog.managed"),approval_visible(&pin.version))))
                    .child(muted(i18n::text("agent.catalog.managed-hint")))))
                .child(row("agent.program",div().flex().items_center().gap_1().min_w_0()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.form.program)))
                    .child(ds::action("agent-pick-program","folder",i18n::action("agent.browse"),false).on_click(cx.listener(|this,_,window,cx|{
                        let field=this.form.program.entity_id();
                        let original=this.form.program.read(cx).value().to_string();
                        let result=this.pick_agent_path(crate::file_picker::Request::file(),window,cx,move|this,path,window,cx|{
                            anyhow::ensure!(this.form.program.entity_id()==field&&this.form.program.read(cx).value().to_string()==original,"File picker selection expired; retry");
                            let value=crate::path_display::visible_text(path.to_str().context("Selected path is not valid UTF-8")?);
                            this.form.program_path=Some(path);
                            this.form.program.update(cx,|s,cx|s.set_value(value,window,cx));Ok(())
                        });
                        if let Err(error)=result{this.report(Err(error),cx);}
                    }))),compact))
                .child(row("agent.cwd",div().flex().items_center().gap_1().min_w_0()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.form.cwd)))
                    .child(ds::action("agent-pick-cwd","folder",i18n::action("agent.browse-folder"),false).on_click(cx.listener(|this,_,window,cx|{
                        let field=this.form.cwd.entity_id();
                        let original=this.form.cwd.read(cx).value().to_string();
                        let result=this.pick_agent_path(crate::file_picker::Request::folder(),window,cx,move|this,path,window,cx|{
                            anyhow::ensure!(this.form.cwd.entity_id()==field&&this.form.cwd.read(cx).value().to_string()==original,"File picker selection expired; retry");
                            let value=crate::path_display::visible_text(path.to_str().context("Selected path is not valid UTF-8")?);
                            this.form.cwd_path=Some(path);
                            this.form.cwd.update(cx,|s,cx|s.set_value(value,window,cx));Ok(())
                        });
                        if let Err(error)=result{this.report(Err(error),cx);}
                    })))
                    .child(ds::action("agent-clear-cwd","close",i18n::action("agent.clear"),false).on_click(cx.listener(|this,_,window,cx|{
                        this.form.cwd_path=None;this.form.cwd.update(cx,|s,cx|s.set_value("",window,cx));cx.notify();
                    }))),compact))))
            .children(show_agy.then(||{
                let mut body=div().flex().flex_col().child(input_row("agent.agy.agent",&self.form.agy_agent,compact));
                for (idx,key,on) in [(0usize,"agent.agy.isolate",pinned_process||self.form.agy.isolate_sessions),
                    (1,"agent.agy.sandbox",self.form.agy.sandbox),(2,"agent.agy.telemetry",self.form.agy.disable_telemetry)]{
                    let locked=idx==0&&pinned_process;
                    let btn=Button::new(("agy-switch",idx)).small().ghost().label(i18n::compact(if on{"agent.settings.on"}else{"agent.settings.off"})).disabled(locked)
                        .on_click(cx.listener(move|this,_,_,cx|{if !locked{let a=&mut this.form.agy;match idx{0=>a.isolate_sessions=!a.isolate_sessions,1=>a.sandbox=!a.sandbox,_=>a.disable_telemetry=!a.disable_telemetry}cx.notify();}}));
                    body=body.child(row(key,btn,compact));
                }
                section("agent.agy.heading","plug",body)
            }))
            .child(section("agent.settings.argv","list",args))
            .child(section("agent.settings.env","shield",env))
    }

    fn render_capabilities(&self,compact:bool,cx:&mut Context<Self>)->Div{
        let snapshot=self.current_probe().filter(|p|p.phase==SessionPhase::Ready).and_then(|p|p.capabilities.as_deref());
        let mut body=div().flex().flex_col().min_w_0();
        let no_probe=snapshot.is_none();
        if let Some(view)=snapshot{
            let cap=|yes:bool|status_chip(if yes{"agent.settings.supported"}else{"agent.settings.unsupported"});
            body=body.child(row("agent.settings.protocol",muted(format!("ACP v{}",view.protocol_version)),compact))
                .child(row("agent.settings.native-capability",cap(view.native_research),compact))
                .child(row("agent.settings.system-prompt",cap(view.system_prompt),compact))
                .child(row("agent.settings.load-capability",cap(view.load),compact))
                .child(row("agent.settings.resume-capability",cap(view.resume),compact))
                .child(row("agent.settings.auth-methods",muted(view.auth_method_count.to_string()),compact));
        }else{body=body.child(div().p_3().child(muted(i18n::text("agent.settings.probe-hint"))));}
        let mut defaults=div().flex().flex_col().min_w_0();
        let advertised=snapshot;
        if let Some(view)=snapshot{
            for (i,option) in view.options.iter().enumerate().filter(|(_,o)|o.research_control_allowed()){
                let chosen=self.form.choices.iter().find(|c|c.id==option.id).map(|c|config_label(&c.value));
                let current=config_label(&option.current);
                let id=option.id.clone();let values=option.values.clone();
                let edit=self.form.edit.clone();let weak=cx.weak_entity();
                let label=chosen.clone().unwrap_or_else(||current.clone());
                let menu=Button::new(("agent-option",i)).small().ghost().label(label).dropdown_menu(move|menu,_,_|{
                    let mut menu=menu;let reset_id=id.clone();let reset_edit=edit.clone();let reset_weak=weak.clone();
                    menu=menu.item(PopupMenuItem::new(i18n::text("agent.settings.agent-default")).on_click(move|_,_,cx|{
                        let _=reset_weak.update(cx,|this,cx|{
                            if this.form.edit==reset_edit{this.form.choices.retain(|c|c.id!=reset_id);cx.notify();}
                        });
                    }));
                    for (value,name) in values.clone(){
                        let edit=edit.clone();let option_id=id.clone();let weak=weak.clone();
                        let name=match &value{ConfigValue::Boolean(_)=>config_label(&value),ConfigValue::Select(_)=>approval_visible(&name)};
                        menu=menu.item(PopupMenuItem::new(name).on_click(move|_,_,cx|{
                            let _=weak.update(cx,|this,cx|{
                                if this.form.edit==edit&&this.current_probe().and_then(|p|p.capabilities.as_ref()).is_some_and(|v|v.options.iter().any(|o|o.legacy.is_none()&&o.research_control_allowed()&&o.id==option_id&&o.values.iter().any(|(val,_)|val==&value))){
                                    this.form.choices.retain(|c|c.id!=option_id);this.form.choices.push(ProfileChoice{id:option_id.clone(),value:value.clone()});cx.notify();
                                }
                            });
                        }));
                    }
                    menu
                });
                defaults=defaults.child(div().flex().flex_col().min_w_0().gap_1().px_3().py_2().border_b_1().border_color(rgb(0xEEEEF0))
                    .child(div().flex().items_center().gap_1().flex_wrap()
                        .child(div().text_sm().child(approval_visible(&option.label)))
                        .children(super::session_controls::capacity_choice_key(option).map(|key|muted(i18n::compact(key)))))
                    .child(div().flex().flex_wrap().items_center().gap_1().child(muted(format!("{}: {}",i18n::compact("agent.settings.current"),current)))
                        .children((advertised.is_some()&&option.legacy.is_none()).then_some(menu))));
            }
        }
        // Actual editable choices appear only when the current ACP probe
        // supplies a supported descriptor and its complete values.
        if let Some(view)=advertised{
            for (kind,key) in [
                (litshop_plugins::acp_sessions::ModelCapacityControl::ContextWindow,"agent.settings.acp-context-choice"),
                (litshop_plugins::acp_sessions::ModelCapacityControl::MaxOutput,"agent.settings.acp-output-choice"),
            ]{
                if !view.options.iter().any(|option|option.model_capacity_control()==Some(kind)){
                    defaults=defaults.child(row(key,muted(i18n::text("agent.settings.acp-choice-unavailable")),compact));
                }
            }
        }
        defaults=defaults.child(div().px_3().py_1().child(muted(i18n::text("agent.settings.acp-capacity-note"))));
        // Saved but no longer advertised overrides are removable, never
        // silently reinterpreted as supported. Backend revalidates fresh preflight.
        for (i,choice) in self.form.choices.iter().enumerate(){
            if advertised.is_some_and(|v|v.options.iter().any(|o|o.legacy.is_none()&&o.research_control_allowed()&&o.id==choice.id&&o.values.iter().any(|(v,_)|v==&choice.value))){continue}
            let id=choice.id.clone();
            defaults=defaults.child(div().flex().min_w_0().items_center().gap_2().px_3().py_2()
                // Stale/blocked options can only be removed. Do not expose
                // provider permission/plan/execution names as controls.
                .child(div().flex_1().min_w_0().text_sm().child(format!("{} #{}",i18n::text("agent.settings.unverified"),i+1)))
                .child(status_chip("agent.settings.unverified"))
                .child(ds::action(("agent-option-clear",i),"close",i18n::action("agent.remove"),false).on_click(cx.listener(move|this,_,_,cx|{
                    this.form.choices.retain(|c|c.id!=id);cx.notify();
                }))));
        }
        if snapshot.is_none_or(|s|!s.options.iter().any(|o|o.research_control_allowed()))&&self.form.choices.is_empty(){defaults=defaults.child(div().p_3().child(muted(i18n::text(if no_probe{"agent.settings.probe-hint"}else{"agent.settings.options-none"}))));}
        if snapshot.is_some_and(|s|s.options.iter().any(|o|o.research_control_allowed()&&o.legacy.is_some())){defaults=defaults.child(div().p_3().child(muted(i18n::text("agent.settings.options-readonly"))));}
        div().flex().flex_col().gap_3().min_w_0()
            .children(self.current_model_overview(cx).and_then(|view|render_overview(view,compact)))
            .child(section("agent.settings.negotiated","plug",body))
            .child(section("agent.settings.config-options","layout",defaults))
            .child(section("agent.budget.heading","layout",div().flex().flex_col()
                .child(input_row("agent.budget.label",&self.form.context_budget,compact))
                .child(div().px_3().py_1().child(muted(i18n::text("agent.budget.note"))))))
    }

    fn render_tool_policy(&self,compact:bool,cx:&mut Context<Self>)->Div{
        let weak=cx.weak_entity();let transport_weak=weak.clone();
        let access=Button::new("agent-settings-access").small().ghost().label(i18n::compact(access_key(self.form.access))).dropdown_menu(move|menu,_,_|{
            let mut menu=menu;
            for access in [ResearchAccess::Off,ResearchAccess::Read,ResearchAccess::ReadWrite]{
                let weak=weak.clone();menu=menu.item(PopupMenuItem::new(i18n::text(access_key(access))).on_click(move|_,_,cx|{let _=weak.update(cx,|this,cx|{this.form.access=access;cx.notify();});}));
            }menu
        });
        let transport=Button::new("agent-settings-transport").small().ghost().label(i18n::compact(transport_key(self.form.transport))).dropdown_menu(move|menu,_,_|{
            let mut menu=menu;
            for t in [ResearchTransport::Both,ResearchTransport::Native,ResearchTransport::Xml]{
                let weak=transport_weak.clone();menu=menu.item(PopupMenuItem::new(i18n::text(transport_key(t))).on_click(move|_,_,cx|{let _=weak.update(cx,|this,cx|{this.form.transport=t;cx.notify();});}));
            }menu
        });
        use litshop_plugins::agent_profiles::{PermissionClass,permission_class,readonly_ceiling_tool};
        let mut catalogue=div().flex().flex_col().gap_1();
        // Exact tool ceilings survive migration unchanged. A click is an
        // explicit edit of one finite known category, never a wildcard grant
        // or a change to the scope of an already running session.
        for class in PermissionClass::ALL{
            let key=match class{PermissionClass::ScopedRead=>"agent.permissions.read",PermissionClass::Edit=>"agent.permissions.edit",PermissionClass::Delete=>"agent.permissions.delete",PermissionClass::Execute=>"agent.permissions.execute",PermissionClass::External=>"agent.permissions.external"};
            let all=tool_presentation::TOOLS.iter().filter(|t|permission_class(t.name)==Some(class)).collect::<Vec<_>>();
            let available=all.iter().filter(|t|self.form.access!=ResearchAccess::Off
                &&(readonly_ceiling_tool(t.name)||self.form.access==ResearchAccess::ReadWrite)
                &&(t.name!="add_item"||self.form.whole_library)
                &&(self.form.transport!=ResearchTransport::Xml||litshop_plugins::research_xml::is_xml_research_tool(t.name)))
                .map(|t|t.name).collect::<Vec<_>>();
            let existing=all.iter().filter(|t|self.form.tools.contains(t.name)).map(|t|t.name).collect::<Vec<_>>();
            let selected=!available.is_empty()&&available.iter().all(|n|self.form.tools.contains(*n));
            let selected_count=existing.len();
            let any=!existing.is_empty();
            let enabled=!available.is_empty()||any;
            let icon=match class{PermissionClass::ScopedRead=>"document",PermissionClass::Edit=>"compose",PermissionClass::Delete=>"trash",PermissionClass::Execute=>"play",PermissionClass::External=>"plug"};
            let details=self.tools_group_open==Some(class);
            let count=format!("{selected_count} / {}",all.len());
            let toggle=onoff(gpui::SharedString::from(format!("agent-permission-{key}")),selected).when(!enabled,|d|d.opacity(0.45));
            let control=if enabled{
                let all_names=all.iter().map(|t|t.name).collect::<Vec<_>>();
                toggle.on_click(cx.listener(move|this,_,_,cx|{
                    if selected||available.is_empty(){for n in &all_names{this.form.tools.remove(*n);}}
                    else{for n in &available{this.form.tools.insert((*n).to_owned());}}
                    cx.notify();
                }))
            }else{toggle};
            use litshop_plugins::approval_policy::ApprovalMode;
            let mode_key=|mode:ApprovalMode|match mode{ApprovalMode::Manual=>"agent.approval.manual",ApprovalMode::ScopedAuto=>"agent.approval.auto",ApprovalMode::Reviewer=>"agent.approval.reviewer"};
            let policy_mode=self.form.approval_policies.mode(class);
            let policy=cx.weak_entity();
            let mode_picker=Button::new(gpui::SharedString::from(format!("agent-approval-{key}"))).small().ghost()
                .label(i18n::compact(mode_key(policy_mode))).dropdown_menu(move|mut menu,_,_|{
                    for mode in [ApprovalMode::Manual,ApprovalMode::ScopedAuto,ApprovalMode::Reviewer]{
                        let weak=policy.clone();menu=menu.item(PopupMenuItem::new(i18n::text(mode_key(mode))).on_click(move|_,_,cx|{
                            let _=weak.update(cx,|this,cx|{this.form.approval_policies.set(class,mode);cx.notify();});
                        }));
                    }menu
                });
            catalogue=catalogue.child(div().w_full().flex().items_center().gap_2().px_3().py_2().border_b_1().border_color(rgb(ds::LINE))
                .child(ds::icon(icon,ds::MUTED,16.))
                .child(div().id(gpui::SharedString::from(format!("agent-permission-detail-{key}"))).min_w_0().flex_1().flex().items_center().gap_1().cursor_pointer()
                    .child(div().text_sm().child(i18n::compact(key)))
                    .child(ds::icon(if details{"chevron-down"}else{"chevron-right"},ds::MUTED,12.))
                    .on_click(cx.listener(move|this,_,_,cx|{this.tools_group_open=if this.tools_group_open==Some(class){None}else{Some(class)};cx.notify();})))
                .children((class!=PermissionClass::ScopedRead).then_some(mode_picker))
                .children((class!=PermissionClass::Execute).then(||div().flex().items_center().gap_1().child(muted(count)).child(control))));
            if details{
                // Read-only exact ceiling details, including partial legacy
                // selections. No individual tool checkbox or lifecycle switch.
                for t in all{
                    let present=self.form.tools.contains(t.name);
                    catalogue=catalogue.child(div().px_4().py_1().flex().items_center().gap_2()
                        .child(ds::icon(if present{"check"}else{"close"},ds::MUTED,12.))
                        .child(div().text_xs().child(i18n::text(t.label))));
                }
            }
        }
        // Read-only build state, intentionally not a selectable Agent tool.
        // Merely finding bwrap/PSEC on the host is not runtime acceptance.
        use litshop_research::execution_availability::{ExecutionAvailability,ExecutionBlock};
        let execution=ExecutionAvailability::current_build();
        let execution_key=match execution.block{
            ExecutionBlock::NotPackaged=>"agent.settings.mxc-not-packaged",
            ExecutionBlock::WindowsPsecSecurityHold=>"agent.settings.mxc-security-hold",
            ExecutionBlock::UnsupportedPlatform=>"agent.settings.mxc-unsupported",
        };
        let execution_status=div().id("mxc-execution-status").child(status_chip(execution_key))
            .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(i18n::text(execution_key)).build(window,cx));
        let network_status=div().id("mxc-network-status").child(status_chip("agent.settings.mxc-network-blocked"))
            .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(i18n::text("agent.settings.mxc-network-blocked")).build(window,cx));
        div().flex().flex_col().gap_3().min_w_0()
            .child(section("agent.settings.policy","shield",div().flex().flex_col()
                .child(row("agent.settings.access",access,compact))
                .child(row("agent.settings.transport",transport,compact))
                .child(row("agent.settings.whole-library",onoff("agent-settings-whole-library",self.form.whole_library).on_click(cx.listener(|this,_,_,cx|{this.form.whole_library=!this.form.whole_library;cx.notify();})),compact))
                .child(row("agent.settings.write-approval",status_chip("agent.settings.confirm"),compact))
                .child(row("agent.permissions.execute",execution_status,compact))
                .child(row("agent.settings.mxc-network",network_status,compact))
                ))
            .child(section("agent.settings.catalogue","book",catalogue))
    }
    fn render_prompt_policy(&self,compact:bool,cx:&mut Context<Self>)->Div{
        let weak=cx.weak_entity();let current=self.form.template;
        let selector=Button::new("agent-prompt-template").small().ghost().label(i18n::compact(template_key(current))).dropdown_menu(move|menu,_,_|{
            let mut menu=menu;
            for t in [ResearchTemplate::None,ResearchTemplate::DeepRead,ResearchTemplate::Review,ResearchTemplate::Evidence,ResearchTemplate::Methods,ResearchTemplate::Gaps,ResearchTemplate::Verify,ResearchTemplate::Synthesis,ResearchTemplate::Reproduce]{
                let weak=weak.clone();menu=menu.item(PopupMenuItem::new(i18n::text(template_key(t))).on_click(move|_,_,cx|{let _=weak.update(cx,|this,cx|{this.form.template=t;cx.notify();});}));
            }menu
        });
        div().flex().flex_col().gap_3().min_w_0()
            .child(section("agent.settings.template","note",div().flex().flex_col()
                .child(row("agent.settings.template",selector,compact))
                .children(current.instruction().map(|t|div().px_3().py_2().child(muted(if current==ResearchTemplate::Reproduce{i18n::text("agent.settings.reproduce-preview")}else{t}))))))
            .child(section("agent.settings.custom-prompt","compose",div().flex().flex_col().min_w_0().p_3()
                .child(Input::new(&self.form.custom_prompt))
                .child(div().pt_2().child(muted(i18n::text("agent.settings.prompt-hint"))))))
            .child(section("agent.settings.prompt-delivery","plug",div().flex().flex_col()
                .child(row("agent.settings.system-prompt",status_chip(match self.current_probe().and_then(|p|p.capabilities.as_ref()).map(|n|n.system_prompt){
                    Some(true)=>"agent.settings.append",Some(false)=>"agent.settings.first-send",None=>"agent.settings.not-tested"}),compact))))
    }
    fn render_advanced(&self,compact:bool,_cx:&mut Context<Self>)->Div{
        div().flex().flex_col().gap_3().min_w_0()
            .child(section("agent.settings.process","settings",div().flex().flex_col().child(input_row("agent.timeout",&self.form.timeout,compact))
                .child(row("agent.settings.workspace",status_chip(if self.form.cwd.read(_cx).value().is_empty(){"agent.settings.temp"}else{"agent.settings.fixed"}),compact))))
            .child(section("agent.settings.security","shield",div().flex().flex_col()
                .child(row("agent.settings.launch-consent",status_chip("agent.settings.confirm"),compact))
                .child(row("agent.settings.require-os-isolation",onoff("agent-settings-require-isolation",self.form.require_os_isolation).on_click(_cx.listener(|this,_,_,cx|{
                    this.form.require_os_isolation=!this.form.require_os_isolation;cx.notify();
                })),compact))
                .child(div().px_3().py_2().child(muted(i18n::text(if self.form.require_os_isolation{"agent.settings.strict-unavailable"}else{"agent.settings.trusted-unconfined"}))))
                .child(row("agent.catalog.auth-home",onoff("agent-settings-auth-home",self.form.persistent_auth_home).on_click(_cx.listener(|this,_,_,cx|{
                    this.form.persistent_auth_home=!this.form.persistent_auth_home;cx.notify();
                })),compact))
                .child(div().px_3().py_2().child(muted(i18n::text("agent.catalog.auth-home-hint"))))
                .child(row("agent.settings.secret-storage",status_chip("agent.settings.env-reference"),compact))
                .child(row("agent.settings.reconnect",status_chip("agent.settings.explicit"),compact))))
    }
    fn render_probe_log(&self,compact:bool)->Div{
        let mut body=div().flex().flex_col().min_w_0();
        if let Some(probe)=self.current_probe(){
            body=body.child(row("agent.settings.status",status_chip(self.probe_key()),compact))
                .child(row("agent.review-revision",muted(probe.revision.to_string()),compact));
            if let Some(failure)=probe.failure{body=body.child(div().px_3().py_2().child(muted(i18n::text(connection_failure_key(failure)))));}
            if let Some(caps)=&probe.capabilities{body=body.child(row("agent.settings.protocol",muted(format!("ACP v{}",caps.protocol_version)),compact));}
        }else{body=body.child(div().p_3().child(muted(i18n::text("agent.settings.no-log"))));}
        div().flex().flex_col().gap_3().min_w_0().child(section("agent.settings.test-log","history",body))
    }
}

#[cfg(test)]
mod profile_viewport_tests{
    use super::*;
    #[test]fn profile_cards_are_filled_and_add_is_an_unfilled_svg_row(){
        for height in [PROFILE_ROW_HEIGHT,340.]{
            let mut card=profile_card_surface(height);
            let style=card.style();
            assert_eq!(style.size.height,Some(px(height).into()));
            assert!(style.background.is_some());
            assert!(style.border_color.is_none());
        }
        let mut add=profile_add_surface();
        let style=add.style();
        assert_eq!(style.size.height,Some(px(PROFILE_ADD_HEIGHT).into()));
        assert_eq!(style.align_items,Some(gpui::AlignItems::Center));
        assert!(style.background.is_none()&&style.border_color.is_none());
        for dark in [false,true]{
            let c=crate::native_palette::chrome(PROFILE_CARD_BG,dark);
            assert_ne!(c,crate::native_palette::chrome(ds::SURFACE,dark));
            assert_ne!(c,crate::native_palette::chrome(ds::HOVER,dark));
        }
        let bytes=gpui::AssetSource::load(&ds::DesignAssets,"lit/icons/agent-profile-add.svg").unwrap().unwrap();
        let glyph=std::str::from_utf8(&bytes).unwrap();
        assert!(glyph.contains("viewBox=\"0 0 24 24\"")&&glyph.contains("stroke=\"currentColor\""));
        assert!(glyph.contains("M12 5v14M5 12h14"));
    }

    fn used(range:ProfileRange,profiles:usize,add:bool)->f32{
        let count=range.end-range.start;
        PROFILE_LIST_PADDING+(range.start..range.end).map(|i|if add&&i==profiles{PROFILE_ADD_HEIGHT}else{PROFILE_ROW_HEIGHT}).sum::<f32>()
            +count.saturating_sub(1) as f32*PROFILE_LIST_GAP
    }
    #[test]fn collapsed_catalogue_never_allocates_partial_rows_and_add_is_last(){
        let mut viewport=ProfileListViewport::default();
        for height in [80.,130.,170.,239.,315.,480.,1000.] {
            for profiles in [0,1,5,64]{
                let r=viewport.range(height,profiles,true,None);
                assert!(r.expanded.is_none()&&r.end<=profiles+1);
                assert_eq!(r.start,if height-PROFILE_LIST_PADDING<PROFILE_ROW_HEIGHT{profiles}else{0});
                assert!(used(r,profiles,true)<=height);
                viewport.start=profiles+1;
                let last=viewport.range(height,profiles,true,None);
                assert_eq!(last.end,profiles+1,"+ is reachable at list end");
                assert!(used(last,profiles,true)<=height);
                viewport.reset();
            }
        }
        let r=viewport.range(300.,0,true,None);
        assert_eq!((r.start,r.end),(0,1),"+ available with no profiles");
        let r=viewport.range(300.,0,false,None);
        assert_eq!(r.end,0,"Rules has no add");
    }
    #[test]fn expansion_preserves_complete_headers_and_uses_remaining_height(){
        let viewport=ProfileListViewport::default();
        for active in [0,1,5,63]{
            for height in [130.,200.,365.,460.]{
                let r=viewport.range(height,64,true,Some(active));
                assert!(r.start<=active&&active<r.end);
                let occupied=used(r,64,true)-PROFILE_ROW_HEIGHT+r.expanded.unwrap();
                assert_eq!(occupied,height);
            }
        }
    }
    #[test]fn measurement_shrinks_immediately_and_whole_row_wheel_clamps(){
        let mut viewport=ProfileListViewport::default();
        assert!(viewport.measure(560.,440.));
        assert_eq!(viewport.available(520.),400.);
        assert_eq!(viewport.available(600.),440.);
        assert!(!viewport.measure(560.,440.));
        assert!(!viewport.scroll(12.,10,0));
        assert!(viewport.scroll(12.,10,0));
        assert_eq!(viewport.start,1);
        assert!(viewport.scroll(400.,10,1));
        assert_eq!(viewport.start,10);
        assert!(!viewport.scroll(24.,10,10));
    }
}

#[cfg(test)]
mod native_model_overview_tests{
    #[test]
    fn exact_tariff_rate_and_unrounded_context_boundaries(){
        assert_eq!(exact_reference_tokens(65_536),"65,536");
        assert_eq!(exact_reference_tokens(1_048_576),"1,048,576");
        let p=ModelPriceInfo{meter:PriceMeter::Input,rate_micros_per_million_tokens:Some(1_234_567),currency:Some("CNY".into()),timezone:Some("UTC".into()),
            read_basis:Some(ReadTokenBasis::Fresh),context_min_tokens:Some(100_001),context_max_tokens_exclusive:Some(200_000),
            time_start_minute:Some(1320),time_end_minute:Some(360),weekday_mask:None,source:ModelInformationSource::CatalogReference};
        assert_eq!(reference_rate_display(&p).as_deref(),Some("¥1.234567 / 1M tokens"));
        let conditions=reference_price_conditions(&p);assert!(conditions.contains("100001 ≤ tokens < 200000")&&conditions.contains("22:00–06:00 UTC"));
        assert_eq!(reference_rate_display(&ModelPriceInfo{rate_micros_per_million_tokens:Some(0),..p.clone()}).as_deref(),Some("¥0.00 / 1M tokens"));
        assert!(reference_rate_display(&ModelPriceInfo{rate_micros_per_million_tokens:None,..p}).is_none());
    }

    use super::*;
    #[test]
    fn limits_require_positive_observed_values_and_explicit_sources(){
        assert!(limit_display(None,Some(&ModelInformationSource::Acp)).is_none());
        assert!(limit_display(Some(200_000),None).is_none());
        assert!(limit_display(Some(0),Some(&ModelInformationSource::CatalogReference)).is_none());
        let actual=limit_display(Some(200_000),Some(&ModelInformationSource::Acp)).unwrap();
        let reference=limit_display(Some(200_000),Some(&ModelInformationSource::CatalogReference)).unwrap();
        assert!(actual.starts_with("200.00k")&&reference.starts_with("200.00k"));
        assert_ne!(actual,reference);
        assert_eq!(model_count(1_000_000),"1.00M");
        assert_eq!(model_count(1_000_000_000),"1.00B");
    }
    #[test]
    fn only_exact_public_catalog_capabilities_are_presented(){
        assert_eq!(catalog_capability_key("tool_calling"),Some("agent.model.tool-calling"));
        assert_eq!(catalog_capability_key("image_input"),Some("agent.model.image-input"));
        assert_eq!(catalog_capability_key("arbitrary_provider_field"),None);
    }
    #[test]
    fn profile_has_no_model_or_limit_without_a_real_declared_model(){
        let profile=AgentProfile::new("Example profile".into(),std::env::current_dir().unwrap().join("agent")).unwrap();
        assert!(profile_option_display(&profile,None,"model").is_none());
        assert!(profile_option_display(&profile,None,"thought_level").is_none());
        let cache=NativeModelOverviewCache::default();
        assert!(cache.get(&profile).is_none());
    }
}
