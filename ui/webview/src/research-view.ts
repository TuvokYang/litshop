import {decodeHostMessage,formatTokens,formatBalance,toolbarStatistics,progressLabels,isWorkspaceFileRef,visibleArtifactActions,type ArtifactRef,type Command,type ResearchHost,type ResearchSnapshot,type ChoiceGroup,type TodoRow,type Statistics,type Role,type TaskState,type ProgressCounts,type ProgressTimes,type EffectiveWork,type RecordedTurn,type ActualAgent,type ProgressTaskRow,type ToolCounts} from './contracts.js';
import {ArtifactTabPanel,validateArtifactDocument} from './artifact-tab-panel.js';
const el=<K extends keyof HTMLElementTagNameMap>(tag:K,cls='',text?:string):HTMLElementTagNameMap[K]=>{
  const n=document.createElement(tag);if(cls)n.className=cls;if(text!==undefined)n.textContent=text;return n;
};
const button=(text:string,cls='ghost',action?:()=>void)=>{const b=el('button',cls,text);b.type='button';if(action)b.onclick=action;return b};
const roleNames:Record<Role,string>={coordinator:'协调',executor:'执行',verifier:'验证',writer:'写作',reviewer:'审查'};
const operations={read:'读取',edit:'编辑',delete:'删除',execute:'执行',external:'外部连接',network:'联网'} as const;
const modeLabels={manual:'手动',scoped_auto:'自动授权',reviewer:'审查'} as const;
const stateLabels={pending:'等待',running:'进行中',done:'完成',invalidated:'失效',failed:'失败'} as const;
const taskStates:Record<TaskState,string>={pending:'等待',claimed:'已领取',running:'进行中',completed:'完成',failed:'失败',cancelled:'取消',interrupted:'中断',invalidated:'失效'};
const fullTime=(ms:number)=>new Date(ms).toLocaleString('zh-CN',{hour12:false});
const time=(ms?:number)=>ms===undefined||ms>8.64e15?'—':new Intl.DateTimeFormat('zh-CN',{hour:'2-digit',minute:'2-digit',second:'2-digit',hour12:false}).format(ms);
const duration=(ms?:number)=>ms===undefined?'—':ms>=3_600_000?Math.floor(ms/3_600_000)+'h '+Math.floor(ms/60_000%60)+'m':Math.floor(ms/60_000)+'m '+Math.floor(ms/1000%60).toString().padStart(2,'0')+'s';
const formatDecimal=(v:number)=>v.toFixed(2);
export class ResearchView {
  private snapshot?:ResearchSnapshot;
  private documentPanel?:ArtifactTabPanel;
  private overlay?:'progress'|'task';
  private panel?:'policy'|'usage'|'agent'|'model'|'thinking'|'queue'|'context'|'quota'|'balance';
  private drafts=new Map<string,string>();
  private request=0;
  private pendingSubmissions=new Map<string,{requestId:string;text:string}>();
  constructor(private readonly root:HTMLElement,private readonly host:ResearchHost,private readonly iconBase=new URL('icons/',import.meta.url)){}
  applyHostMessage(raw:unknown):boolean {
    const m=decodeHostMessage(raw);if(!m)return false;
    if(m.type==='research.clear'){this.documentPanel?.clear();this.snapshot=undefined;this.overlay=undefined;this.panel=undefined;this.root.replaceChildren();return true}
    const old=this.snapshot,s=m.snapshot;
    if(old&&old.projectId===s.projectId&&old.taskId===s.taskId&&s.revision<=old.revision)return false;
    if(!old||old.projectId!==s.projectId||old.taskId!==s.taskId){this.overlay=undefined;this.panel=undefined}
    const key=this.key(s),pending=this.pendingSubmissions.get(key);
    if(pending&&s.submissionResult?.requestId===pending.requestId){
      if(s.submissionResult.accepted&&this.drafts.get(key)===pending.text)this.drafts.delete(key);
      this.pendingSubmissions.delete(key);
    }
    this.snapshot=s;this.documentPanel?.retain(s);this.render();return true;
  }
  // A trusted owner host may provide a separately verified, exact artifact.
  // The ordinary read-only HTTP/VSCode projection never issues such grants.
  async applyArtifactDocument(value:unknown):Promise<boolean>{
    const snapshot=this.snapshot;if(!snapshot)return false;const doc=await validateArtifactDocument(snapshot,value);
    if(!doc||this.snapshot!==snapshot)return false;
    this.documentPanel??=new ArtifactTabPanel(()=>this.render(),this.iconBase);
    return this.documentPanel.show(doc,snapshot);
  }
  private mountArtifactView(view:HTMLElement){
    if(this.documentPanel?.available){const workspace=el('div','research-with-artifact-panel');workspace.append(view,this.documentPanel.element);this.root.replaceChildren(workspace)}else this.root.replaceChildren(view);
  }
  private key(s=this.snapshot){return s?s.projectId+'/'+s.taskId:''}
  private intent(command:Command,beforeSend?:(id:string)=>void){const s=this.snapshot;if(!s)return;
    const requestId='webview-'+(++this.request);beforeSend?.(requestId);
    this.host.send({version:1,type:'research.intent',projectId:s.projectId,taskId:s.taskId,expectedRevision:s.revision,requestId,command});
  }
  private glyph(name:string){const img=el('img','glyph');img.alt='';img.setAttribute('aria-hidden','true');img.src=new URL(name+'.svg',this.iconBase).href;return img}
  private iconButton(name:string,label:string,action:()=>void,disabled=false){const b=button('','iconbtn',action);b.title=label;b.setAttribute('aria-label',label);b.disabled=disabled;b.append(this.glyph(name));return b}
  private toggle(panel:typeof this.panel){this.panel=this.panel===panel?undefined:panel;this.render()}
  private switchOverlay(overlay:typeof this.overlay){this.overlay=this.overlay===overlay?undefined:overlay;this.render()}
  private ring(used:number,total:number,mini=true){const r=el('span',mini?'ring mini-ring':'ring');r.style.setProperty('--used',Math.max(0,Math.min(100,total?used/total*100:0))+'%');return r}
  private todoOverlay(s:ResearchSnapshot,inline=false){
    const box=el('div',inline?'todo-content progress-inline':'todo-content progress-overlay');box.setAttribute('role','region');box.setAttribute('aria-label','研究进度');
    const table=el('table','progress-table');const head=el('thead');const tr=el('tr');
    const l=progressLabels(s.locale);for(const h of [l.item,l.start,l.end,...(s.progress?[l.invalidated,l.elapsed,l.work]:[l.duration]),l.turns,l.tools])tr.append(el('th','',h));head.append(tr);table.append(head);
    const body=el('tbody');
    for(const item of s.todos){
      const row=el('tr','todo-'+item.status);const title=el('td');const label=el('span','progress-label');
      if(item.status==='done')label.append(this.glyph('check'));else label.append(el('span','todo-dot '+(item.status==='pending'?'waiting':'')));
      label.append(el('span','progress-text',item.title));label.title=stateLabels[item.status];title.append(label);
      if(item.reason)title.append(el('small','invalid-reason',item.reason));row.append(title);
      const vals=[time(item.startMs),time(item.endMs),...(s.progress?[time(item.invalidatedMs),duration(item.elapsedMs),this.workText(item.effectiveWork)]:[duration(item.elapsedMs)]),item.rounds?.toString()??'—',item.toolCalls?.toString()??'—'];
      vals.forEach((v,i)=>{const cell=el('td','active-time',v);const timestamp=i===0?item.startMs:i===1?item.endMs:s.progress&&i===2?item.invalidatedMs:undefined;if(timestamp!==undefined)cell.title=fullTime(timestamp);row.append(cell)});body.append(row);
    }table.append(body);box.append(table);if(s.progress?.hasMoreTodos)box.append(el('small','projection-more','仅显示已加载事项'));return box;
  }
  private workText(work?:EffectiveWork){return work?.measuredMs===undefined?'—':duration(work.measuredMs)+(work.coverage==='partial'?'（部分）':'')}
  private countLabel(counts:ProgressCounts){const cap=el('span','projection-count');cap.append(this.ring(counts.done,counts.total),el('span','',counts.done+'/'+counts.total));return cap}
  private appendMetric(where:HTMLElement,label:string,value:string|undefined){if(value!==undefined){const row=el('span','projection-metric');row.append(el('span','projection-label',label),el('span','',value));where.append(row)}}
  private taskMeta(status:TaskState,times?:ProgressTimes,agent?:ActualAgent,work?:EffectiveWork,resultUsable?:boolean){
    const box=el('div','projection-meta');box.append(el('span','projection-status status-'+status,taskStates[status]));
    if(agent){if(agent.role){const g=this.glyph('agent-'+agent.role);g.title=roleNames[agent.role];box.append(g)}this.appendMetric(box,'',agent.name+(agent.roleName?' · '+agent.roleName:''))}
    if(times){for(const [k,label] of [['claimedMs','领取'],['startedMs','开始'],['endedMs','结束'],['invalidatedMs','失效']] as const){const ms=times[k];if(ms!==undefined)this.appendMetric(box,label,fullTime(ms))}if(times.attemptCount!==undefined)this.appendMetric(box,'尝试',String(times.attemptCount))}
    if(work?.measuredMs!==undefined){const row=el('span','projection-metric');row.title='已观测的本地工具区间之并集，不含未测得的 Agent 时间';row.append(el('span','projection-label',progressLabels(this.snapshot?.locale).work),el('span','',this.workText(work)));box.append(row)}
    if(resultUsable!==undefined)this.appendMetric(box,'结果',resultUsable?'可用':'不可用');return box;
  }
  private turnMeta(turn?:RecordedTurn){
    if(!turn)return undefined;const box=el('div','projection-turn');const top=el('div','projection-meta');
    const statuses={completed:'完成',cancelled:'取消',failed:'失败',interrupted:'中断'};const bases={provider_turn:'供应商单轮',observed_model_calls:'观测模型调用',legacy_response_unknown_scope:'旧记录（范围未知）',unreported:'未报告'};
    top.append(el('span','projection-label','最近记录轮次 '+turn.turn+' · '+statuses[turn.outcome]));this.appendMetric(top,'开始',fullTime(turn.startedMs));this.appendMetric(top,'结束',fullTime(turn.endedMs));this.appendMetric(top,progressLabels(this.snapshot?.locale).elapsed,duration(turn.elapsedMs));this.appendMetric(top,'模型调用',String(turn.observedModelCalls));box.append(top);
    const metrics=el('div','projection-meta');const st=turn.stats;
    this.appendMetric(metrics,'Token 口径',bases[turn.tokenBasis]);
    if(turn.inputTotal!==undefined)this.appendMetric(metrics,'Input',formatTokens(turn.inputTotal));
    if(st){for(const [k,label] of [['read','Read'],['write','Write'],['readCache','Read cache'],['writeCache','Write cache']] as const)if(st[k]!==undefined)this.appendMetric(metrics,label,formatTokens(st[k]!));
      for(const [k,label] of [['rounds','工具轮次'],['toolCalls','工具调用']] as const)if(st[k]!==undefined)this.appendMetric(metrics,label,String(st[k]));
      for(const [k,label] of [['averageTps','TPS'],['peakTps','最高 TPS'],['rpm','RPM'],['cacheHitPercent','缓存命中']] as const)if(st[k]!==undefined)this.appendMetric(metrics,label,formatDecimal(st[k]!)+(k==='cacheHitPercent'?'%':''));}
    const tool=(title:string,counts?:ToolCounts)=>{if(!counts)return;this.appendMetric(metrics,title,counts.started+' / '+counts.completed+' / '+counts.failed+' / '+counts.denied+' / '+counts.unresolved)};tool('Provider 工具（始/完/败/拒/未决）',turn.providerTools);tool('Native 工具（始/完/败/拒/未决）',turn.nativeTools);if(turn.toolCountsTruncated)metrics.append(el('small','projection-label','工具记录不完整'));box.append(metrics);return box;
  }
  private progressView(s:ResearchSnapshot){
    const p=s.progress!;const section=el('section','recorded-progress');section.setAttribute('aria-label','研究记录');
    if(p.selection==='project'){
      const overall=el('div','projection-section-title');overall.append(el('span','','研究进度'),this.countLabel(p.taskCounts));section.append(overall);
      const tasks=p.tasks??[];const byId=new Map(tasks.map(t=>[t.id,t]));const ancestors=(task:ProgressTaskRow)=>{const seen=new Set([task.id]);let depth=0,id=task.parentId;while(id&&byId.has(id)&&!seen.has(id)&&depth<16){seen.add(id);depth++;id=byId.get(id)?.parentId}return depth};
      const tree=el('div','projection-task-tree');tree.setAttribute('role','list');const emitted=new Set<string>();
      const emit=(task:ProgressTaskRow)=>{if(emitted.has(task.id))return;emitted.add(task.id);const row=el('div','projection-record');row.setAttribute('role','listitem');row.style.paddingInlineStart=Math.min(ancestors(task)*16,64)+'px';
       const heading=el('div','projection-section-title');heading.append(p.canSelectTask?button(task.title,'task-text-trigger',()=>this.intent({kind:'select_task',taskId:task.id})):el('span','',task.title),this.countLabel(task.todoCounts));row.append(heading,this.taskMeta(task.status,task.times,task.actualAgent,task.effectiveWork,task.resultUsable));
       if(task.blockedBy?.length){const labels=task.blockedBy.map(id=>byId.get(id)?.title??id);row.append(el('small','projection-label','等待 '+labels.join('，')))}const t=this.turnMeta(task.latestTurn);if(t)row.append(t);tree.append(row);for(const child of tasks.filter(t=>t.parentId===task.id))emit(child)};
      for(const task of tasks)if(!task.parentId||!byId.has(task.parentId))emit(task);for(const task of tasks)emit(task);section.append(tree);if(p.hasMoreTasks)section.append(el('small','projection-more','仅显示已加载任务'));
    }else section.append(this.taskMeta(s.status,p.times,p.actualAgent,p.effectiveWork));
    const todo=el('div','projection-section-title');todo.append(el('span','',progressLabels(s.locale).table),this.countLabel(p.todoCounts));section.append(todo);if(s.todos.length)section.append(this.todoOverlay(s,true));
    if(!s.todos.length&&p.hasMoreTodos)section.append(el('small','projection-more','事项未加载'));
    if(p.selection==='task'){
      const top=this.turnMeta(p.latestTurn);if(top)section.append(top);
      if(p.attempts?.length){section.append(el('div','projection-section-title','尝试记录'));for(const attempt of p.attempts){const row=el('div','projection-record');row.append(el('small','projection-label',attempt.id),this.taskMeta(attempt.status,attempt.times,attempt.actualAgent,attempt.effectiveWork));const turn=this.turnMeta(attempt.latestTurn);if(turn&&attempt.latestTurn?.attemptId!==p.latestTurn?.attemptId)row.append(turn);section.append(row)}}
      if(p.hasMoreAttempts)section.append(el('small','projection-more','仅显示已加载尝试'));
    }const artifacts=this.artifacts(s);if(artifacts)section.append(artifacts);return section;
  }
  private taskOverlay(s:ResearchSnapshot){const box=el('div','task-detail');const meta=el('div','task-detail-meta');meta.append(el('b','',s.taskId),el('span','',s.status));if(s.stats?.rounds!==undefined)meta.append(el('span','','轮次 '+s.stats.rounds));if(s.stats?.toolCalls!==undefined)meta.append(el('span','','工具 '+s.stats.toolCalls));box.append(meta,el('div','task-fulltext',s.taskPrompt??s.taskTitle));return box}
  private choiceControl(field:'agent'|'model'|'thinking',group:ChoiceGroup,iconName:string,label:string){
    const b=button('','meta-control menu-trigger',()=>this.toggle(field));b.title=label;b.setAttribute('aria-label',label);b.setAttribute('aria-expanded',String(this.panel===field));const current=group.choices.find(c=>c.id===group.currentId);
    b.append(el('span','wide-value',current?.label??label));const narrow=el('span','narrow-value');narrow.append(this.glyph(iconName));b.append(narrow);
    const wrap=el('div','dropdown up');wrap.append(b);if(this.panel===field){const menu=el('div','popup');menu.setAttribute('role','menu');for(const c of group.choices)menu.append(button(c.label,'ghost',()=>{this.panel=undefined;this.intent({kind:'choose',field,id:c.id});this.render()}));wrap.append(menu)}return wrap;
  }
  private usagePanel(stats:Statistics){
    const wrap=el('div','popup usage-panel align-right');const breakdown=el('dl');const usage=el('dl');
    const row=(list:HTMLElement,k:string,v:number|undefined,formatter=formatTokens)=>{if(v!==undefined)list.append(el('dt','',k),el('dd','',formatter(v)))};
    if(stats.context){const c=stats.context;wrap.append(el('b','',formatTokens(c.used)+' / '+formatTokens(c.size)));
      const bar=el('div','usagebar'),fill=el('span');fill.style.width=Math.max(0,Math.min(100,c.used/c.size*100))+'%';bar.append(fill);wrap.append(bar);
      row(breakdown,'系统提示词',c.systemPrompt);row(breakdown,'对话',c.conversation);row(breakdown,'工具',c.tools);row(breakdown,'MCP',c.mcp);if(breakdown.childElementCount)wrap.append(breakdown)
    }
    row(usage,'Read',stats.read);row(usage,'Write',stats.write);row(usage,'Read cache',stats.readCache);row(usage,'Write cache',stats.writeCache);
    if(stats.averageTps!==undefined&&stats.peakTps!==undefined)usage.append(el('dt','','平均 / 最高 TPS'),el('dd','',formatDecimal(stats.averageTps)+' / '+formatDecimal(stats.peakTps)));
    else {row(usage,'平均 TPS',stats.averageTps,formatDecimal);row(usage,'最高 TPS',stats.peakTps,formatDecimal)}
    row(usage,'工具轮次',stats.rounds,v=>String(v));row(usage,'工具调用',stats.toolCalls,v=>String(v));row(usage,'RPM',stats.rpm,formatDecimal);row(usage,'缓存命中率',stats.cacheHitPercent,v=>v.toFixed(2)+'%');
    if(usage.childElementCount){if(stats.context)wrap.append(el('hr'));wrap.append(usage)}return wrap;
  }
  private policyPanel(s:ResearchSnapshot){
    const p=s.policy;if(!p)return undefined;const pop=el('div','popup policy-panel');pop.setAttribute('role','group');pop.setAttribute('aria-label','项目授权');
    const mode=el('div','policy-modes');
    for(const m of p.allowedModes){const b=button(modeLabels[m],'flat',()=>this.intent({kind:'set_mode',mode:m}));b.setAttribute('aria-pressed',String(m===p.mode));mode.append(b)}
    pop.append(mode);const grid=el('div','policy-scope-grid');for(const label of ['操作','项目内','项目外'])grid.append(el('span','policy-scope-caption',label));
    for(const row of p.rows){grid.append(el('div','policy-kind',operations[row.operation]));for(const scope of ['inside','outside'] as const){const label=el('label');const input=el('input');input.type='checkbox';input.checked=row[scope];input.disabled=!row.editable;input.setAttribute('aria-label',operations[row.operation]+' '+(scope==='inside'?'项目内':'项目外'));input.onchange=()=>{const enabled=input.checked;input.checked=row[scope];this.intent({kind:'set_policy',operation:row.operation,scope,enabled})};label.append(input);grid.append(label)}}
    pop.append(grid);return pop;
  }
  private permissionCard(s:ResearchSnapshot){const p=s.pendingPermission;if(!p)return undefined;
    const card=el('section','permission-card');card.setAttribute('role','group');card.setAttribute('aria-label',p.title);card.append(el('strong','',p.title));if(p.description)card.append(el('p','',p.description));const actions=el('div','inline');for(const o of p.options)actions.append(button(o.label,'flat',()=>this.intent({kind:'answer_permission',requestId:p.id,optionId:o.id})));card.append(actions);return card;
  }
  private artifactRow(s:ResearchSnapshot,artifact:ArtifactRef){
    const row=el('div','artifact-receipt-row');const actions=visibleArtifactActions(s,artifact);
    const preferred=artifact.kind==='source'?'open':'preview';
    const mode=actions.includes(preferred)?preferred:actions[0];
    const label=artifact.file.relativePath;
    if(mode){
      const link=button(label,'artifact-link',()=>{if(this.snapshot===s)this.intent({kind:'open_artifact',artifact,mode})});
      link.title=label;row.append(link);
    }else{const path=el('span','artifact-relative',label);path.title=label;row.append(path)}
    return row;
  }
  private artifacts(s:ResearchSnapshot){
    if(!s.artifacts?.length)return undefined;
    const list=el('div','artifact-receipts');list.setAttribute('aria-label','成果');for(const artifact of s.artifacts)list.append(this.artifactRow(s,artifact));return list;
  }
  private miniUsage(kind:'quota'|'balance',value:string,iconName:string,label:string){
    const wrap=el('div','dropdown up');const trigger=button('','meta-control quota-control menu-trigger',()=>this.toggle(kind));
    trigger.title=label+' '+value;trigger.setAttribute('aria-label',trigger.title);trigger.setAttribute('aria-expanded',String(this.panel===kind));
    trigger.append(el('span','wide-value',value));const narrow=el('span','narrow-value');narrow.append(this.glyph(iconName));trigger.append(narrow);wrap.append(trigger);
    if(this.panel===kind){const pop=el('div','popup align-right mini-usage',label+' '+value);wrap.append(pop)}return wrap;
  }
  private composer(s:ResearchSnapshot){
    const shell=el('div','composer-shell');const authority=el('div','composer-authority');
    if(s.policy){
      const drop=el('div','dropdown up');const b=button('','meta-control menu-trigger',()=>this.toggle('policy'));b.title='项目权限';b.setAttribute('aria-label',modeLabels[s.policy.mode]);b.setAttribute('aria-expanded',String(this.panel==='policy'));
      const shield=el('span','policy-shield');shield.append(this.glyph('shield'));const chevron=el('span','policy-chevron');chevron.append(this.glyph('chevron-down'));b.append(shield,el('span','wide-value',modeLabels[s.policy.mode]),chevron);drop.append(b);if(this.panel==='policy'){const p=this.policyPanel(s);if(p)drop.append(p)}authority.append(drop);shell.append(authority);
    }
    const comp=el('div','composer');const key=this.key(s);
    if(s.attachments.length){const attachments=el('div','attachments');for(const file of s.attachments){const chip=el('div','chip');const name=el('span','artifact-relative',file.relativePath);name.title=file.relativePath;chip.append(name,this.iconButton('close','移除附件',()=>this.intent({kind:'remove_attachment',file})));attachments.append(chip)}comp.append(attachments)}
    if(s.contexts?.length){const chips=el('div','context-chips');for(const context of s.contexts){const chip=el('div','chip');chip.append(el('span','',context.label),this.iconButton('close','移除上下文',()=>this.intent({kind:'remove_context',id:context.id})));chips.append(chip)}comp.append(chips)}
    const input=el('textarea');input.value=this.drafts.get(key)??'';input.rows=3;input.maxLength=65536;input.placeholder='输入消息';input.setAttribute('aria-label','研究输入');
    const resize=()=>{input.style.height='auto';input.style.height=Math.min(144,Math.max(72,input.scrollHeight))+'px'};
    const actions=el('div','composer-input-actions');
    if(s.contextChoices?.length||s.canAttach)actions.append(el('div','composer-hint',s.contextChoices?.length?(s.canAttach?'输入 @ 添加上下文，添加文件或图片':'输入 @ 添加上下文'):'添加文件或图片'));
    actions.append(el('span','spacer'));
    const submit=(when?:'next_turn'|'after_completion')=>{const text=input.value;if(!text.trim()||this.pendingSubmissions.has(key)||(!when&&!s.canSend)||(when&&!s.queueModes.includes(when)))return;
      this.drafts.set(key,text);this.panel=undefined;
      this.intent({kind:'submit',text,...(when?{when}:{})},requestId=>this.pendingSubmissions.set(key,{requestId,text}));send.disabled=!s.canStop;if(queueWrap)queueWrap.hidden=true;
    };
    let queueWrap:HTMLDivElement|undefined;
    if(s.queueModes.length){
      queueWrap=el('div','dropdown up');queueWrap.hidden=!input.value.trim()||this.pendingSubmissions.has(key);
      const q=this.iconButton('list','排队',()=>this.toggle('queue'));q.setAttribute('aria-expanded',String(this.panel==='queue'));queueWrap.append(q);
      if(this.panel==='queue'){const menu=el('div','popup align-right');menu.setAttribute('role','menu');for(const mode of s.queueModes){const item=button(mode==='next_turn'?'下一轮发送':'完成后发送','ghost',()=>submit(mode));item.setAttribute('role','menuitem');menu.append(item)}queueWrap.append(menu)}actions.append(queueWrap);
    }
    if(s.canVoice&&s.voiceActive)actions.append(el('span','voice-status recording','录音中'));
    if(s.canVoice)actions.append(this.iconButton(s.voiceActive?'stop':'mic',s.voiceActive?'停止录音':'语音输入',()=>this.intent({kind:'voice_input'})));
    const send=this.iconButton(s.canStop?'stop':'send',s.canStop?'暂停':'发送',()=>s.canStop?this.intent({kind:'stop'}):submit(),s.canStop?false:(!s.canSend||!input.value.trim()||this.pendingSubmissions.has(key)));actions.append(send);
    input.disabled=!s.canSend&&!s.canStop&&s.queueModes.length===0;
    input.oninput=()=>{this.drafts.set(key,input.value);resize();send.disabled=s.canStop?false:(!s.canSend||!input.value.trim()||this.pendingSubmissions.has(key));if(queueWrap)queueWrap.hidden=!input.value.trim()||this.pendingSubmissions.has(key);
      if(s.contextChoices?.length&&input.value.endsWith('@')&&this.panel!=='context'){this.panel='context';this.render()}
    };
    input.onkeydown=e=>{if((e.ctrlKey||e.metaKey)&&e.key==='Enter'&&s.canSend){e.preventDefault();submit()}if(e.key==='Escape'&&this.panel){this.panel=undefined;this.render()}};
    comp.append(input,actions);shell.append(comp);
    const bar=el('div','composer-toolbar');
    if(s.contextChoices?.length){
      const drop=el('div','dropdown up');const at=this.iconButton('at-sign','添加上下文',()=>this.toggle('context'));at.setAttribute('aria-expanded',String(this.panel==='context'));drop.append(at);
      if(this.panel==='context'){const menu=el('div','popup');menu.setAttribute('role','menu');for(const choice of s.contextChoices){const option=button(choice.label,'ghost',()=>{this.panel=undefined;this.intent({kind:'add_context',id:choice.id});this.render()});option.setAttribute('role','menuitem');menu.append(option)}drop.append(menu)}bar.append(drop)
    }
    if(s.canAttach)bar.append(this.iconButton('add','添加附件',()=>this.intent({kind:'pick_attachment'})));
    if(s.agents)bar.append(this.choiceControl('agent',s.agents,'agent','Agent'));if(s.models)bar.append(this.choiceControl('model',s.models,'agent','模型'));if(s.thinking)bar.append(this.choiceControl('thinking',s.thinking,'settings','思考'));
    bar.append(el('span','spacer'));
    if(s.stats){const stat=s.stats;const summary=toolbarStatistics(stat,s.locale);if(summary){const info=el('span','toolbar-stats',summary);info.title=summary;bar.append(info)}
      bar.append(el('span','spacer'));const right=el('div','toolbar-right');
      if(stat.quotaRemainingPercent!==undefined)right.append(this.miniUsage('quota',Math.round(stat.quotaRemainingPercent)+'%','clock','剩余额度'));
      if(stat.balance){const balance=formatBalance(stat.balance.amount,stat.balance.currency);if(balance!==undefined)right.append(this.miniUsage('balance',balance,'document','余额'))}
      if(stat.context||stat.read!==undefined||stat.write!==undefined||stat.readCache!==undefined||stat.writeCache!==undefined||stat.rounds!==undefined||stat.toolCalls!==undefined||stat.averageTps!==undefined||stat.peakTps!==undefined||stat.rpm!==undefined||stat.cacheHitPercent!==undefined){
        const usage=button('','meta-control ring-button',()=>this.toggle('usage'));usage.title='上下文和统计';usage.setAttribute('aria-label','上下文和统计');usage.setAttribute('aria-expanded',String(this.panel==='usage'));usage.append(stat.context?this.ring(stat.context.used,stat.context.size,false):this.glyph('info'));const wrap=el('div','dropdown up');wrap.append(usage);if(this.panel==='usage')wrap.append(this.usagePanel(stat));right.append(wrap)
      }bar.append(right)
    }
    shell.append(bar);requestAnimationFrame(resize);return shell;
  }
  private render(){
    const s=this.snapshot;if(!s)return;
    const oldInput=this.root.querySelector('textarea');const wasFocused=document.activeElement===oldInput;
    const caret=wasFocused?oldInput?.selectionStart:undefined;const oldScroll=this.root.querySelector('.conversation');const bottom=!oldScroll||oldScroll.scrollHeight-oldScroll.scrollTop-oldScroll.clientHeight<64;
    const view=el('div','mock-chat research-view');const head=el('div','task-head');const title=el('div','task-title');if(s.role){const g=this.glyph('agent-'+s.role);g.title=roleNames[s.role];title.append(g)}
    const task=s.progress&&!s.progress.transcriptAvailable?el('span','task-title-text',s.summary?.title??s.taskTitle):button(s.summary?.title??s.taskTitle,'task-text-trigger',()=>this.switchOverlay('task'));if(task instanceof HTMLButtonElement)task.setAttribute('aria-expanded',String(this.overlay==='task'));title.append(task,el('span','spacer'));
    if(s.progress?.transcriptAvailable!==false&&s.todos.length){const done=s.todos.filter(t=>t.status==='done').length,total=s.todos.filter(t=>t.status!=='invalidated').length;const todo=button('','ghost',()=>this.switchOverlay('progress'));todo.setAttribute('aria-expanded',String(this.overlay==='progress'));todo.setAttribute('aria-label','研究进度');todo.append(this.ring(done,total),el('span','',done+'/'+total),this.glyph('chevron-down'));title.append(todo)}
    head.append(title);if(s.summary?.overview)head.append(el('div','summary-overview',s.summary.overview));view.append(head);
    const pane=el('div','conversation-pane');
    if(s.progress&&!s.progress.transcriptAvailable){const read=el('div','conversation progress-scroll');read.append(this.progressView(s));pane.append(read);view.append(pane);this.mountArtifactView(view);read.scrollTop=oldScroll?.scrollTop??0;return}
    const conversation=el('div','conversation');conversation.setAttribute('role','log');
    for(const m of s.messages){const text=el('div','message-text',m.text);const klass=m.kind==='user'||m.kind==='coordinator_input'?'message human':m.kind==='api_result'?'message api-result':'message agent';
      const bubble=el('article',klass);bubble.dataset.kind=m.kind;if(m.role&&klass==='message agent'){const g=this.glyph('agent-'+m.role);g.title=roleNames[m.role];bubble.append(g)}
      const body=el('div','message-body');body.append(text);if(m.file&&isWorkspaceFileRef(m.file)&&!m.artifacts?.some(a=>a.file.relativePath===m.file!.relativePath&&a.file.workspaceId===m.file!.workspaceId&&a.file.generation===m.file!.generation)){const path=el('span','artifact-legacy',m.file.relativePath);path.title=m.file.relativePath;body.append(path)}for(const artifact of m.artifacts??[])body.append(this.artifactRow(s,artifact));bubble.append(body);conversation.append(bubble)}
    const artifacts=this.artifacts(s);if(artifacts)conversation.append(artifacts);const permission=this.permissionCard(s);if(permission)conversation.append(permission);
    pane.append(conversation);if(this.overlay==='progress'&&s.todos.length)pane.append(this.todoOverlay(s));if(this.overlay==='task')pane.append(this.taskOverlay(s));view.append(pane);
    if(s.queue.length){const queue=el('div','queuepanel');for(const q of s.queue){const row=el('div','queue-row');row.append(el('small','',q.when==='next_turn'?'下一轮':'完成后'),el('span','queued-text',q.text),this.iconButton('close','移除排队',()=>this.intent({kind:'remove_queue',entryId:q.id})));queue.append(row)}view.append(queue)}
    view.append(this.composer(s));this.mountArtifactView(view);requestAnimationFrame(()=>{conversation.scrollTop=bottom?conversation.scrollHeight:oldScroll?.scrollTop??0;if(wasFocused){const input=this.root.querySelector('textarea');input?.focus();if(caret!==undefined&&caret!==null)input?.setSelectionRange(caret,caret)}})
  }
}
