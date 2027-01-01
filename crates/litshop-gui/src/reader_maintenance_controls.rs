//! Reader-dialog scoped owner controls. No model settings, persistent global
//! preference, network action, or automatic timer. A chosen strategy is not
//! a grant; until exact route/price/cache/ledger evidence exists the
//! shared policy can only project a local Stop recommendation.
use super::*;
use litshop_plugins::agent_settings_projection::{Catalog,reader_maintenance::{self,Strategy,ReaderRole,Reason,Plan,Decision}};
use litshop_research::reader_assistant_runtime::{ReaderMaintenanceObservation,ReaderMaintenanceStamp,ReaderUsageScope};

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(super) enum BudgetChoice{Disabled,Usd01,Usd10,Usd100,Cny1,Cny10}
impl BudgetChoice{
    const ALL:[Self;6]=[Self::Disabled,Self::Usd01,Self::Usd10,Self::Usd100,Self::Cny1,Self::Cny10];
    fn label(self)->&'static str{match self{
        Self::Disabled=>tr("No spend","不支出"),Self::Usd01=>"$0.01",Self::Usd10=>"$0.10",Self::Usd100=>"$1.00",Self::Cny1=>"¥1",Self::Cny10=>"¥10",
    }}
    pub(super) fn amount(self)->Option<(&'static str,u128)>{match self{
        Self::Disabled=>None,Self::Usd01=>Some(("USD",10_000_000_000)),Self::Usd10=>Some(("USD",100_000_000_000)),
        Self::Usd100=>Some(("USD",1_000_000_000_000)),Self::Cny1=>Some(("CNY",1_000_000_000_000)),Self::Cny10=>Some(("CNY",10_000_000_000_000)),
    }}
}
fn tr(en:&'static str,zh:&'static str)->&'static str{if i18n::locale()==i18n::Locale::ZhCn{zh}else{en}}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct Reference{
    version:u64,bundled:bool,ambiguous:bool,truncated:bool,offers:usize,sources:Vec<String>,
}
fn ordinary(path:&Path,directory:bool)->Result<bool>{
    use std::io::ErrorKind;
    let m=match std::fs::symlink_metadata(path){Ok(m)=>m,Err(e) if e.kind()==ErrorKind::NotFound=>return Ok(false),Err(e)=>return Err(e.into())};
    anyhow::ensure!(!m.file_type().is_symlink()&&if directory{m.is_dir()}else{m.is_file()},"Unsafe device catalog reference");
    #[cfg(windows)] {use std::os::windows::fs::MetadataExt;anyhow::ensure!(m.file_attributes()&0x400==0,"Unsafe device catalog reference");}
    Ok(true)
}
fn public_source(url:&str,guard:&ResultGuard)->bool{
    ["https://developers.openai.com/","https://aistudio.google.com/","https://platform.claude.com/","https://api-docs.deepseek.com/"]
        .iter().any(|prefix|url.starts_with(*prefix))&&url.len()<=2048&&guard.check_bytes(url.as_bytes()).is_ok()
}
/// Actual local read only, once on each exact config observation. The
/// fallback is allowed only when all device catalog files truly absent;
/// malformed/unavailable catalogs never become a bundled quote.
pub(super) fn reference(registry:&Path,model:&str,guard:&ResultGuard)->Option<Reference>{
    (||->Result<Option<Reference>>{
        let parent=registry.parent().context("Device catalog root unavailable")?;
        anyhow::ensure!(ordinary(parent,true)?,"Device catalog root unavailable");
        let root_identity=parent.canonicalize()?;
        let names=["model-catalog.sqlite3","model-catalog.sqlite3-wal","model-catalog.sqlite3-shm","model-catalog.sqlite3-journal"];
        let observe=||->Result<Vec<bool>>{names.iter().map(|name|ordinary(&parent.join(name),false)).collect()};
        let before=observe()?;let bundled=before.iter().all(|v|!*v);
        let catalog=if bundled{Catalog::bundled_reference()?}else{
            anyhow::ensure!(before[0],"Device catalog absent with recovery sidecars");Catalog::open_existing(parent.join(names[0]))?
        };
        let Some(page)=catalog.reference_candidates(model,64)?else{return Ok(None)};
        anyhow::ensure!(root_identity==parent.canonicalize()?&&observe()?==before,"Device catalog changed during lookup");
        let mut sources=std::collections::BTreeSet::new();
        for url in page.model.iter().flat_map(|m|m.source_url.iter()).chain(page.offers.iter().flat_map(|o|
            o.provider.source_url.iter().chain(o.offer.source_url.iter()).chain(o.prices.iter().flat_map(|p|p.source_url.iter())))){
            if public_source(url,guard){sources.insert(url.clone());}
        }
        Ok(Some(Reference{version:page.catalog_version,bundled,ambiguous:page.ambiguous,truncated:page.truncated,offers:page.offers.len(),
            sources:sources.into_iter().take(3).collect()}))
    })().ok().flatten()
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct Observation{
    pub actual:ReaderMaintenanceObservation,pub reference:Option<Reference>,
}
pub(super) struct Controls{
    pub strategy:Strategy,pub budget:BudgetChoice,
    pub observation:Option<Observation>,
    pub stopping:bool,pub stopped:bool,
}
impl Default for Controls{
    fn default()->Self{Self{strategy:Strategy::Optimal,budget:BudgetChoice::Disabled,observation:None,stopping:false,stopped:false}}
}
impl Controls{
    pub fn replace_observation(&mut self,observation:Option<Observation>){
        self.observation=observation;
    }
    /// Current ACP exposes no exact accepted commercial offer/actual
    /// max-input/max-output/cache billing, TTL or durable spend reservation.
    /// Display the actual reason through the pure policy's unavailable
    /// decision instead of creating a fake Input or quoting candidate prices.
    pub fn decision(&self)->Decision{
        let reason=if self.observation.is_none(){Reason::MissingUsage}
            else if self.budget.amount().is_none(){Reason::CurrencyOrBudgetInvalid}
            else{Reason::RouteOrCapacityUnknown};
        reader_maintenance::unavailable(ReaderRole::Assistant,self.strategy,reason)
    }
    pub fn idle_stamp(&self)->Option<ReaderMaintenanceStamp>{
        self.observation.as_ref().filter(|v|v.actual.idle_ready&&!self.stopping&&!self.stopped).map(|v|v.actual.stamp.clone())
    }
    fn strategy_label(s:Strategy)->&'static str{match s{
        Strategy::Optimal=>tr("Auto","自动"),Strategy::HotHold=>"HotHold",
        Strategy::AutoCompact=>"AutoCompact",Strategy::Stop=>"Stop",
    }}
    fn unavailable()->&'static str{tr("Unavailable","不可用")}
    fn count(value:Option<u64>)->String{value.map(|n|n.to_string()).unwrap_or_else(||Self::unavailable().into())}
    pub fn render(&self,enabled:bool,cx:&mut Context<Dialog>)->Div{
        let decision=self.decision();
        let mut panel=div().w_full().min_w_0().flex_shrink_0().flex().flex_col().gap_1().pt_2()
            .child(assistant_muted(tr("Assistant session · idle strategy","阅读助手会话 · 空闲策略")));
        let selected=self.strategy;
        let strategies=[Strategy::Optimal,Strategy::HotHold,Strategy::AutoCompact,Strategy::Stop];
        let mut row=div().w_full().min_w_0().flex().flex_wrap().items_center().gap_1();
        for (i,strategy) in strategies.into_iter().enumerate(){
            let can_select=enabled&&(strategy!=Strategy::Stop||self.idle_stamp().is_some());
            row=row.child(div().id(("reader-maintenance-strategy",i)).h(px(25.)).px_2().rounded_sm().flex().items_center().text_xs().flex_shrink_0()
                .bg(rgb(if selected==strategy{ds::SELECTED}else{ds::SURFACE}))
                .text_color(rgb(if can_select{ds::INK}else{ds::MUTED}))
                .when(can_select,|d|d.cursor_pointer().hover(|d|d.bg(rgb(ds::HOVER))).on_click(cx.listener(move|this,_,_,cx|this.select_maintenance_strategy(strategy,cx))))
                .child(Self::strategy_label(strategy)));
        }
        panel=panel.child(row).child(assistant_muted(tr("Session spend ceiling · planning only","本会话预算上限 · 仅用于规划")));
        let mut budget=div().w_full().min_w_0().flex().flex_wrap().gap_1();
        for (i,choice) in BudgetChoice::ALL.into_iter().enumerate(){
            budget=budget.child(div().id(("reader-maintenance-budget",i)).h(px(25.)).px_2().flex().items_center().text_xs().rounded_sm().flex_shrink_0()
                .bg(rgb(if self.budget==choice{ds::SELECTED}else{ds::SURFACE})).text_color(rgb(if enabled{ds::INK}else{ds::MUTED}))
                .when(enabled,|d|d.cursor_pointer().hover(|d|d.bg(rgb(ds::HOVER))).on_click(cx.listener(move|this,_,_,cx|this.select_maintenance_budget(choice,cx))))
                .child(choice.label()));
        }
        panel=panel.child(budget);
        if let Some(obs)=self.observation.as_ref(){
            let a=&obs.actual;
            panel=panel.child(assistant_muted(format!("{}: {}",tr("Actual ACP model","ACP 实际模型"),a.model.as_deref().unwrap_or(Self::unavailable()))));
            panel=panel.child(assistant_muted(format!("{}: {}",tr("Current ACP context","ACP 当前上下文"),
                a.context.map(|(used,size)|format!("{used} / {size}")).unwrap_or_else(||Self::unavailable().into()))));
            let scope=match a.usage_scope{Some(ReaderUsageScope::ProviderTurn)=>tr("Last exact provider turn","上次实际模型轮"),
                Some(ReaderUsageScope::ObservedModelCalls)=>tr("Last turn observed calls only","上轮已观察调用（非全部）"),None=>tr("Last turn usage","上轮用量")};
            panel=panel.child(assistant_muted(format!("{scope}: {} {} · {} {} · {} {} · {} {}",
                tr("Input total","总输入"),Self::count(a.input_total),tr("Cache read","缓存读"),Self::count(a.cache_read),
                tr("Cache write","缓存写"),Self::count(a.cache_write),tr("Output","输出"),Self::count(a.output))));
            let hit=a.cache_hit_basis_points.map(|b|format!("{}.{:02}%",b/100,b%100)).unwrap_or_else(||Self::unavailable().into());
            let cost=a.reported_cost.as_ref().map(|(n,c)|format!("{n} {c}")).unwrap_or_else(||Self::unavailable().into());
            panel=panel.child(assistant_muted(format!("{}: {hit} · {}: {cost}",tr("Observed cache hit","观察缓存命中"),tr("ACP reported cost (not ledger)","ACP 报告费用（非预算账本）"))));
            if let Some(reference)=obs.reference.as_ref(){
                panel=panel.child(assistant_muted(format!("{} · v{} · {}{}",
                    if reference.bundled{tr("Bundled model catalog reference","内置模型目录参考")}else{tr("Device model catalog reference","设备模型目录参考")},
                    reference.version,format!("{} {}",reference.offers,tr("candidate offers","候选报价")),
                    if reference.ambiguous||reference.truncated{tr(" (ambiguous / limited)","（歧义或有截断）")}else{""})));
                panel=panel.children(reference.sources.iter().map(|s|assistant_muted(approval_visible(s))));
            }else{panel=panel.child(assistant_muted(format!("{}: {}",tr("Model catalog reference","模型目录参考"),Self::unavailable())));}
        }else{
            panel=panel.child(assistant_muted(format!("{}: {}",tr("Actual context / usage / cache / catalog","实际上下文、用量、缓存及目录"),Self::unavailable())));
        }
        let reason=if self.stopping{tr("Closing Assistant; awaiting worker reap.","正在关闭助手，等待进程回收。")}
            else if self.stopped{tr("Assistant stopped. Reopen the saved conversation explicitly.","助手已停止，请显式打开保存的对话继续。")}
            else if decision.reason==Reason::CurrencyOrBudgetInvalid{tr("No priced maintenance budget selected; no automatic action.","尚无计费维护预算；不执行自动操作。")}
            else if decision.selected==Plan::Stop{tr("Exact provider offer, capacity, cache TTL and spend ledger unavailable. No automatic maintenance.","实际服务报价、容量、缓存时限和支出账本不可用，不执行自动维护。")}
            else{tr("Maintenance transport not enabled.","维护通道尚未启用。")};
        panel.child(assistant_muted(reason))
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn unknown_route_never_becomes_a_quote_and_budgets_are_exact(){
        let mut c=Controls::default();assert!(c.decision().quote.is_none());assert_eq!(c.decision().selected,Plan::Stop);
        c.strategy=Strategy::HotHold;c.budget=BudgetChoice::Usd10;
        assert_eq!(c.budget.amount(),Some(("USD",100_000_000_000)));assert!(c.decision().quote.is_none());
        c.strategy=Strategy::AutoCompact;assert!(c.decision().quote.is_none());
        c.strategy=Strategy::Stop;assert_eq!(c.decision().reason,Reason::ExplicitStop);
        assert!(c.idle_stamp().is_none());assert_eq!(BudgetChoice::Disabled.amount(),None);
    }
}
