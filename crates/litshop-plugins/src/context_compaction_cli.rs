//! Interactive owner entry. It can write a reviewed checkpoint of archived
//! research turns, never swap a running UI actor or send a continuation.
use crate::{agent_profiles::{default_registry_path,AgentRegistry},context_compaction::ManualCompactionPlan,turn_transcript::TurnTranscriptStore};
use anyhow::{ensure,Context,Result};
use std::{collections::BTreeSet,io::{BufRead,Write}};
fn answer(input:&mut impl BufRead)->Result<String>{
    let mut s=String::new();let n=std::io::Read::take(&mut *input,256).read_line(&mut s)?;
    ensure!(n<256,"Input too long");Ok(s.trim().to_owned())
}
fn safe(s:&str)->String{s.chars().filter(|c|!c.is_control()&&!matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')).collect()}
fn choose(input:&mut impl BufRead,m:usize)->Result<usize>{
    let i:usize=answer(input)?.parse().context("需要选择列表中的编号")?;
    ensure!((1..=m).contains(&i),"无效编号");Ok(i-1)
}
pub fn run(input:&mut impl BufRead,out:&mut impl Write,keep:usize)->Result<()>{
    let store=TurnTranscriptStore::device_existing()?.context("暂无对话归档")?;
    let mut seen=BTreeSet::new();
    let recent=store.list_recent(512)?;
    let rows=recent.into_iter().filter(|r|r.scope.project_id.is_some()&&seen.insert(r.session_epoch.clone())).collect::<Vec<_>>();
    ensure!(!rows.is_empty(),"暂无可选研究对话");
    writeln!(out,"选择研究对话（最近的会话）：")?;
    for(i,r)in rows.iter().enumerate(){writeln!(out,"{}  {}  {}",i+1,if r.scope.task_id.is_some(){"子任务"}else{"协调器"},safe(&r.request_preview))?;}
    out.flush()?;let row=&rows[choose(input,rows.len())?];
    let plan=ManualCompactionPlan::capture(&store,&row.local_id,&row.session_epoch,&row.scope,row.turn,keep)?;
    let registry=AgentRegistry::load(&default_registry_path()?)?;
    let profiles=registry.profiles.iter().filter(|p|p.enabled&&p.cwd.is_none()).collect::<Vec<_>>();
    ensure!(!profiles.is_empty(),"请先配置支持空工作目录的 ACP 摘要模型");
    writeln!(out,"选择摘要配置：")?;
    for(i,p)in profiles.iter().enumerate(){writeln!(out,"{}  {}",i+1,safe(&p.name))?;}
    out.flush()?;let review=profiles[choose(input,profiles.len())?].review()?;
    writeln!(out,"向 {} 发送较早 {} 轮的可见对话；最近 {} 轮保留原文。不会发送原始附件或工具载荷。\n程序：{}\n网络：{}\n输入“压缩”继续，其他输入取消。",
        safe(&review.profile().name),plan.covered_turns(),plan.retained_turns(),safe(&review.program().display().to_string()),safe(&review.network_summary()))?;
    out.flush()?;if answer(input)?!="压缩"{writeln!(out,"已取消")?;return Ok(())}
    let proposal=plan.run(&store,&review,true)?;
    writeln!(out,"{}\n\n摘要调用：{} 次。输入“应用”保存，其他输入取消。",proposal.text(),proposal.passes().len())?;
    out.flush()?;if answer(input)?!="应用"{writeln!(out,"未保存；原对话不变")?;return Ok(())}
    let digest=proposal.digest();let r=proposal.accept(&store,&digest,true)?;
    writeln!(out,"已保存摘要回执 {}；原会话未更改。",r.receipt())?;Ok(())
}
