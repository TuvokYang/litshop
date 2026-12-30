import {decodeHostMessage,formatTokens,isWorkspaceFileRef,type Command,type ResearchHost,type ResearchSnapshot,type ChoiceGroup,type TodoRow,type Statistics,type Role} from './contracts.js';
const el=<K extends keyof HTMLElementTagNameMap>(tag:K,cls='',text?:string):HTMLElementTagNameMap[K]=>{
  const n=document.createElement(tag);if(cls)n.className=cls;if(text!==undefined)n.textContent=text;return n;
};
const button=(text:string,cls='ghost',action?:()=>void)=>{const b=el('button',cls,text);b.type='button';if(action)b.onclick=action;return b};
const roleNames:Record<Role,string>={coordinator:'协调',executor:'执行',verifier:'验证',writer:'写作',reviewer:'审查'};
const operations={read:'读取',edit:'编辑',delete:'删除',execute:'执行',external:'外部连接',network:'联网'} as const;
const modeLabels={manual:'手动',scoped_auto:'自动授权',reviewer:'审查'} as const;
const stateLabels={pending:'等待',running:'进行中',done:'完成',invalidated:'失效',failed:'失败'} as const;
const time=(ms?:number)=>ms===undefined?'—':new Intl.DateTimeFormat('zh-CN',{hour:'2-digit',minute:'2-digit',second:'2-digit',hour12:false}).format(ms);
const duration=(ms?:number)=>ms===undefined?'—':ms>=3_600_000?Math.floor(ms/3_600_000)+'h '+Math.floor(ms/60_000%60)+'m':Math.floor(ms/60_000)+'m '+Math.floor(ms/1000%60).toString().padStart(2,'0')+'s';
const formatDecimal=(v:number)=>v.toFixed(2);
export class ResearchView {
  private snapshot?:ResearchSnapshot;
  private overlay?:'progress'|'task';
  private panel?:'policy'|'usage'|'agent'|'model'|'thinking';
  private drafts=new Map<string,string>();
  private request=0;
  private pendingSubmissions=new Map<string,{requestId:string;text:string}>();
  constructor(private readonly root:HTMLElement,private readonly host:ResearchHost,private readonly iconBase=new URL('icons/',import.meta.url)){}
  applyHostMessage(raw:unknown):boolean {
    const m=decodeHostMessage(raw);if(!m)return false;
    if(m.type==='research.clear'){this.snapshot=undefined;this.overlay=undefined;this.panel=undefined;this.root.replaceChildren();return true}
    const old=this.snapshot,s=m.snapshot;
    if(old&&old.projectId===s.projectId&&old.taskId===s.taskId&&s.revision<=old.revision)return false;
    if(!old||old.projectId!==s.projectId||old.taskId!==s.taskId){this.overlay=undefined;this.panel=undefined}
    const key=this.key(s),pending=this.pendingSubmissions.get(key);
    if(pending&&s.submissionResult?.requestId===pending.requestId){
      if(s.submissionResult.accepted&&this.drafts.get(key)===pending.text)this.drafts.delete(key);
      this.pendingSubmissions.delete(key);
    }
    this.snapshot=s;this.render();return true;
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
  private ring(used:number,total:number){const r=el('span','ring mini-ring');r.style.setProperty('--used',Math.max(0,Math.min(100,total?used/total*100:0))+'%');return r}
  private todoOverlay(s:ResearchSnapshot){
    const box=el('div','todo-content progress-overlay');box.setAttribute('role','region');box.setAttribute('aria-label','研究进度');
    const table=el('table','progress-table');const head=el('thead');const tr=el('tr');
    for(const h of ['事项','开始','结束','耗时','轮次','工具'])tr.append(el('th','',h));head.append(tr);table.append(head);
    const body=el('tbody');
    for(const item of s.todos){
      const row=el('tr','todo-'+item.status);const title=el('td');const label=el('span','progress-label');
      if(item.status==='done')label.append(this.glyph('check'));else label.append(el('span','todo-dot '+(item.status==='pending'?'waiting':'')));
      label.append(el('span','progress-text',item.title));label.title=stateLabels[item.status];title.append(label);
      if(item.reason)title.append(el('small','invalid-reason',item.reason));row.append(title);
      for(const x of [time(item.startMs),time(item.endMs),duration(item.elapsedMs),item.rounds?.toString()??'—',item.toolCalls?.toString()??'—'])row.append(el('td','active-time',x));body.append(row);
    }table.append(body);box.append(table);return box;
  }
  private taskOverlay(s:ResearchSnapshot){const box=el('div','task-detail');const meta=el('div','task-detail-meta');meta.append(el('b','',s.taskId),el('span','',s.status));if(s.stats?.rounds!==undefined)meta.append(el('span','','轮次 '+s.stats.rounds));if(s.stats?.toolCalls!==undefined)meta.append(el('span','','工具 '+s.stats.toolCalls));box.append(meta,el('div','task-fulltext',s.taskPrompt??s.taskTitle));return box}
  private choiceControl(field:'agent'|'model'|'thinking',group:ChoiceGroup,iconName:string,label:string){
    const b=button('','meta-control menu-trigger',()=>this.toggle(field));b.title=label;b.setAttribute('aria-label',label);b.setAttribute('aria-expanded',String(this.panel===field));const current=group.choices.find(c=>c.id===group.currentId);
    b.append(el('span','wide-value',current?.label??label));const narrow=el('span','narrow-value');narrow.append(this.glyph(iconName));b.append(narrow);
    const wrap=el('div','dropdown up');wrap.append(b);if(this.panel===field){const menu=el('div','popup');menu.setAttribute('role','menu');for(const c of group.choices)menu.append(button(c.label,'ghost',()=>{this.panel=undefined;this.intent({kind:'choose',field,id:c.id});this.render()}));wrap.append(menu)}return wrap;
  }
  private usagePanel(stats:Statistics){
    const wrap=el('div','popup usage-panel align-right');const list=el('dl');const row=(k:string,v:number|undefined,formatter=formatTokens)=>{if(v!==undefined)list.append(el('dt','',k),el('dd','',formatter(v)))};
    if(stats.context){const c=stats.context;wrap.append(el('b','',formatTokens(c.used)+' / '+formatTokens(c.size)));row('系统提示词',c.systemPrompt);row('对话',c.conversation);row('工具',c.tools);row('MCP',c.mcp)}
    row('Read',stats.read);row('Write',stats.write);row('Read cache',stats.readCache);row('Write cache',stats.writeCache);row('轮次',stats.rounds,v=>String(v));row('工具调用',stats.toolCalls,v=>String(v));row('平均 TPS',stats.averageTps,formatDecimal);row('最高 TPS',stats.peakTps,formatDecimal);row('RPM',stats.rpm,formatDecimal);row('缓存命中',stats.cacheHitPercent,v=>v.toFixed(2)+'%');wrap.append(list);return wrap;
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
  private composer(s:ResearchSnapshot){
    const shell=el('div','composer-shell');const authority=el('div','composer-authority');if(s.policy){const b=button('','meta-control menu-trigger',()=>this.toggle('policy'));b.title='项目权限';b.setAttribute('aria-expanded',String(this.panel==='policy'));b.append(this.glyph('shield'),el('span','wide-value',modeLabels[s.policy.mode]),this.glyph('chevron-down'));authority.append(b);if(this.panel==='policy'){const p=this.policyPanel(s);if(p)authority.append(p)}shell.append(authority)}
    const comp=el('div','composer');const key=this.key(s);if(s.attachments.length){const attachments=el('div','attachments');for(const file of s.attachments){const chip=el('div','chip');const open=button(file.relativePath,'ghost',()=>this.intent({kind:'open_file',file}));open.title=file.relativePath;chip.append(open,this.iconButton('close','移除附件',()=>this.intent({kind:'remove_attachment',file})));attachments.append(chip)}comp.append(attachments)}
    const input=el('textarea');input.value=this.drafts.get(key)??'';input.rows=3;input.maxLength=65536;input.placeholder='输入研究内容';input.setAttribute('aria-label','研究输入');
    const resize=()=>{input.style.height='auto';input.style.height=Math.min(144,Math.max(72,input.scrollHeight))+'px'};
    input.oninput=()=>{this.drafts.set(key,input.value);resize();send.disabled=s.canStop?false:(!s.canSend||!input.value.trim()||this.pendingSubmissions.has(key))};input.disabled=!s.canSend&&!s.canStop&&s.queueModes.length===0;
    const actions=el('div','composer-input-actions');actions.append(el('span','spacer'));
    const submit=(when?:'next_turn'|'after_completion')=>{const text=input.value;if(!text.trim()||this.pendingSubmissions.has(key)||(!when&&!s.canSend)||(when&&!s.queueModes.includes(when)))return;
      this.drafts.set(key,text);
      this.intent({kind:'submit',text,...(when?{when}:{})},requestId=>this.pendingSubmissions.set(key,{requestId,text}));
      send.disabled=!s.canStop;};
    if(s.queueModes.length){const q=el('select','queue-select');q.setAttribute('aria-label','排队输入');q.append(new Option('排队',''));for(const mode of s.queueModes)q.append(new Option(mode==='next_turn'?'下一轮':'完成后',mode));q.onchange=()=>{if(q.value==='next_turn'||q.value==='after_completion')submit(q.value);q.value=''};actions.append(q)}
    const send=this.iconButton(s.canStop?'stop':'send',s.canStop?'暂停':'发送',()=>s.canStop?this.intent({kind:'stop'}):submit(),s.canStop?false:(!s.canSend||!input.value.trim()||this.pendingSubmissions.has(key)));actions.append(send);input.onkeydown=e=>{if((e.ctrlKey||e.metaKey)&&e.key==='Enter'&&s.canSend){e.preventDefault();submit()}};comp.append(input,actions);shell.append(comp);
    const bar=el('div','composer-toolbar');if(s.canAttach)bar.append(this.iconButton('attachment','添加附件',()=>this.intent({kind:'pick_attachment'})));
    if(s.agents)bar.append(this.choiceControl('agent',s.agents,'agent','Agent'));if(s.models)bar.append(this.choiceControl('model',s.models,'code-file','模型'));if(s.thinking)bar.append(this.choiceControl('thinking',s.thinking,'clock','思考'));
    bar.append(el('span','spacer'));if(s.stats){const stat=s.stats;const bits:string[]=[];if(stat.rounds!==undefined)bits.push(String(stat.rounds));if(stat.averageTps!==undefined)bits.push(stat.averageTps.toFixed(2)+' TPS');if(bits.length)bar.append(el('span','toolbar-stats',bits.join(' · ')));bar.append(el('span','spacer'));const right=el('div','toolbar-right');if(stat.quotaRemainingPercent!==undefined)right.append(el('span','quota-text',Math.round(stat.quotaRemainingPercent)+'%'));if(stat.balance)right.append(el('span','quota-text',stat.balance.currency+' '+stat.balance.amount.toFixed(2)));if(stat.context||Object.keys(stat).length){const usage=button('','meta-control ring-button',()=>this.toggle('usage'));usage.title='上下文和统计';usage.setAttribute('aria-label','上下文和统计');usage.setAttribute('aria-expanded',String(this.panel==='usage'));usage.append(stat.context?this.ring(stat.context.used,stat.context.size):this.glyph('info'));const wrap=el('div','dropdown up');wrap.append(usage);if(this.panel==='usage')wrap.append(this.usagePanel(stat));right.append(wrap)}bar.append(right)}shell.append(bar);requestAnimationFrame(resize);return shell;
  }
  private render(){
    const s=this.snapshot;if(!s)return;
    const oldInput=this.root.querySelector('textarea');const wasFocused=document.activeElement===oldInput;
    const caret=wasFocused?oldInput?.selectionStart:undefined;const oldScroll=this.root.querySelector('.conversation');const bottom=!oldScroll||oldScroll.scrollHeight-oldScroll.scrollTop-oldScroll.clientHeight<64;
    const view=el('div','mock-chat research-view');const head=el('div','task-head');const title=el('div','task-title');if(s.role){const g=this.glyph('agent-'+s.role);g.title=roleNames[s.role];title.append(g)}
    const task=button(s.summary?.title??s.taskTitle,'task-text-trigger',()=>this.switchOverlay('task'));task.setAttribute('aria-expanded',String(this.overlay==='task'));title.append(task,el('span','spacer'));
    if(s.todos.length){const done=s.todos.filter(t=>t.status==='done').length,total=s.todos.filter(t=>t.status!=='invalidated').length;const todo=button('','ghost',()=>this.switchOverlay('progress'));todo.setAttribute('aria-expanded',String(this.overlay==='progress'));todo.setAttribute('aria-label','研究进度');todo.append(this.ring(done,total),el('span','',done+'/'+total),this.glyph('chevron-down'));title.append(todo)}
    head.append(title);if(s.summary?.overview)head.append(el('div','summary-overview',s.summary.overview));view.append(head);
    const pane=el('div','conversation-pane');const conversation=el('div','conversation');conversation.setAttribute('role','log');
    for(const m of s.messages){const text=el('div','message-text',m.text);const klass=m.kind==='user'||m.kind==='coordinator_input'?'message human':m.kind==='api_result'?'message api-result':'message agent';
      const bubble=el('article',klass);bubble.dataset.kind=m.kind;if(m.role&&klass==='message agent'){const g=this.glyph('agent-'+m.role);g.title=roleNames[m.role];bubble.append(g)}
      const body=el('div','message-body');body.append(text);if(m.file&&isWorkspaceFileRef(m.file)){const file=m.file;body.append(button(file.relativePath,'artifact-file',()=>this.intent({kind:'open_file',file})))}bubble.append(body);conversation.append(bubble)}
    const permission=this.permissionCard(s);if(permission)conversation.append(permission);
    pane.append(conversation);if(this.overlay==='progress'&&s.todos.length)pane.append(this.todoOverlay(s));if(this.overlay==='task')pane.append(this.taskOverlay(s));view.append(pane);
    if(s.queue.length){const queue=el('div','queuepanel');for(const q of s.queue){const row=el('div','queue-row');row.append(el('small','',q.when==='next_turn'?'下一轮':'完成后'),el('span','queued-text',q.text),this.iconButton('close','移除排队',()=>this.intent({kind:'remove_queue',entryId:q.id})));queue.append(row)}view.append(queue)}
    view.append(this.composer(s));this.root.replaceChildren(view);requestAnimationFrame(()=>{conversation.scrollTop=bottom?conversation.scrollHeight:oldScroll?.scrollTop??0;if(wasFocused){const input=this.root.querySelector('textarea');input?.focus();if(caret!==undefined&&caret!==null)input?.setSelectionRange(caret,caret)}})
  }
}
