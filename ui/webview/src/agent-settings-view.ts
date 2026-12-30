import {agentRoles,settingsModules,decodeAgentSettings,matchSettingsIntent,type AgentSettingsHost,type SettingsSnapshot,type SettingsIntent,type SettingsCommand,type AgentProfileRow,type ResourceModule,type WorkspacePolicyRow,type AgentRole,type PolicyOperation,type PolicyMode,type SettingsModule} from './agent-settings-contract.js';

type Lang='zh-CN'|'en-US';
const labels={
  'zh-CN':{models:'模型',skills:'Skills',workflows:'Workflows',mcp:'MCP',profile:'模型配置',roles:'角色',connection:'连接',capabilities:'能力',tools:'工具',advanced:'高级',policy:'权限',add:'添加',edit:'编辑',delete:'删除',global:'全局',workspace:'工作区',task:'任务',inside:'项目内',outside:'项目外',effective:'有效',applied:'已应用',available:'可用',unavailable:'不可用',unconfigured:'未配置',enabled:'启用',disabled:'禁用',hostBudget:'上下文预算',selected:'已选',preferred:'首选',review:'授权',mode:'审批',model:'模型',thinking:'思考',transport:'协议'},
  'en-US':{models:'Models',skills:'Skills',workflows:'Workflows',mcp:'MCP',profile:'Model settings',roles:'Roles',connection:'Connection',capabilities:'Capabilities',tools:'Tools',advanced:'Advanced',policy:'Permissions',add:'Add',edit:'Edit',delete:'Delete',global:'Global',workspace:'Workspace',task:'Task',inside:'Inside',outside:'Outside',effective:'Effective',applied:'Applied',available:'Available',unavailable:'Unavailable',unconfigured:'Not configured',enabled:'Enabled',disabled:'Disabled',hostBudget:'Context budget',selected:'Selected',preferred:'Preferred',review:'Review',mode:'Approval',model:'Model',thinking:'Thinking',transport:'Transport'},
} as const;
const roleNames:Record<Lang,Record<AgentRole,string>>={'zh-CN':{coordinator:'协调',executor:'执行',verifier:'验证',writer:'写作',reviewer:'审查'},'en-US':{coordinator:'Coordinator',executor:'Executor',verifier:'Verifier',writer:'Writer',reviewer:'Reviewer'}};
const operationNames:Record<Lang,Record<PolicyOperation,string>>={'zh-CN':{read:'读取',edit:'写入',delete:'删除',execute:'执行',external:'外部',network:'联网'},'en-US':{read:'Read',edit:'Write',delete:'Delete',execute:'Run',external:'External',network:'Network'}};
const modeNames:Record<Lang,Record<PolicyMode,string>>={'zh-CN':{manual:'人工',scoped_auto:'范围内自动',reviewer:'审查器'},'en-US':{manual:'Manual',scoped_auto:'Scoped auto',reviewer:'Reviewer'}};
function el<K extends keyof HTMLElementTagNameMap>(name:K,cls='',text?:string):HTMLElementTagNameMap[K]{const e=document.createElement(name);if(cls)e.className=cls;if(text!==undefined)e.textContent=text;return e;}
function btn(text:string,fn:()=>void,disabled=false):HTMLButtonElement{const b=el('button','agent-settings-button',text);b.type='button';b.disabled=disabled;b.addEventListener('click',fn);return b;}
const compact=(n:number)=>n>=1000000000?(n/1e9).toFixed(2)+'B':n>=1000000?(n/1e6).toFixed(2)+'M':n>=1000?(n/1e3).toFixed(2)+'k':String(n);
function metric(label:string,value:string){const row=el('div','agent-setting-metric');row.append(el('span','',label),el('span','',value));return row}
function checkbox(name:string,value:boolean,editable:boolean,onChange:()=>void){const input=el('input');input.type='checkbox';input.checked=value;input.disabled=!editable;input.setAttribute('aria-label',name);input.addEventListener('click',e=>{e.preventDefault();onChange()});return input}
function section(title:string,children:Node[]):HTMLDetailsElement {const d=el('details','agent-settings-section');d.append(el('summary','',title),...children);return d;}

/** Mount independently beside an existing right-hand workspace panel.
 * This view never reads local files, launches a provider, calls a network
 * endpoint or mutates its own snapshot. The local native owner host is the
 * only authority for the snapshot, review request, effect and refresh.
 * Read-only browser configurations use ownerChannel=false and no host; an
 * absent source renders unavailable, never invented global/model entries. */
export class AgentSettingsView {
  private snapshot?:SettingsSnapshot;
  private module:SettingsModule='models';
  private expanded=new Set<string>();
  private busy=false;
  constructor(private readonly root:HTMLElement,private readonly host?:AgentSettingsHost,private readonly ownerChannel=false){this.render()}
  update(value:unknown):boolean {
    const next=decodeAgentSettings(value,this.ownerChannel&&!!this.host);
    if(!next){this.snapshot=undefined;this.busy=false;this.render();return false;}
    if(this.snapshot?.viewId===next.viewId&&next.revision<this.snapshot.revision)return false;
    if(this.snapshot?.viewId!==next.viewId)this.expanded.clear();
    if(this.snapshot?.revision!==next.revision||this.snapshot?.viewId!==next.viewId)this.busy=false;
    this.snapshot=next;this.render();return true;
  }
  clear(){this.snapshot=undefined;this.busy=false;this.expanded.clear();this.render()}
  private request(command:SettingsCommand){
    const s=this.snapshot;if(!s||!this.host||!this.ownerChannel||this.busy)return;
    const intent:SettingsIntent={version:1,type:'agent.settings.review',viewId:s.viewId,expectedRevision:s.revision,scope:s.scope,requestId:crypto.randomUUID(),command};
    if(!matchSettingsIntent(s,intent,true))return;
    this.busy=true;this.render();this.host.send(intent);
  }
  /** The host can report failure/cancellation of a review without modifying
   * any preference locally. An accepted mutation must arrive via update. */
  reviewEnded(){this.busy=false;this.render()}
  private profile(p:AgentProfileRow,lang:Lang) {
    const t=labels[lang],s=this.snapshot!,cap=s.capabilities;
    const d=el('details','agent-profile-row');d.open=this.expanded.has(p.id);d.addEventListener('toggle',()=>{if(d.open)this.expanded.add(p.id);else this.expanded.delete(p.id)});
    const summary=el('summary','agent-profile-heading'),left=el('div','agent-profile-description');
    left.append(el('div','agent-profile-name',p.name));const parts=[p.provider,p.model,p.thinking!==undefined?t.thinking+': '+p.thinking:undefined].filter(Boolean);
    if(parts.length)left.append(el('small','agent-profile-subtitle',parts.join(' · ')));
    const right=el('div','agent-profile-tags');for(const role of p.roles)right.append(el('span','agent-role-tag',roleNames[lang][role]));
    for(const badge of p.capabilities??[])right.append(el('span','agent-cap-tag',badge));
    if(!p.enabled)right.append(el('span','agent-cap-tag muted',t.disabled));
    summary.append(left,right);d.append(summary);
    const content=el('div','agent-profile-details');
    const connection:Node[]=[];if(p.provider)connection.push(metric(t.connection,p.provider));if(p.transport)connection.push(metric(t.transport,p.transport));connection.push(metric(t.enabled,p.enabled?'✓':'—'));content.append(section(t.connection,connection));
    const abilities:Node[]=[];if(p.model)abilities.push(metric(t.model,p.model));if(p.thinking)abilities.push(metric(t.thinking,p.thinking));if(p.contextBudget!==undefined)abilities.push(metric(t.hostBudget,compact(p.contextBudget)));if(abilities.length)content.append(section(t.capabilities,abilities));
    if(p.toolCount!==undefined)content.append(section(t.tools,[metric(t.tools,String(p.toolCount))]));
    if(p.policies){const rows=Object.entries(p.policies).map(([op,m])=>metric(operationNames[lang][op as PolicyOperation],modeNames[lang][m]));if(rows.length)content.append(section(t.advanced,rows))}
    const roles=el('div','agent-settings-role-grid');for(const r of agentRoles){const l=el('label','agent-settings-check',roleNames[lang][r]);l.prepend(checkbox(roleNames[lang][r],p.roles.includes(r),cap.editRoles&&!this.busy,()=>this.request({kind:'set_role',profileId:p.id,profileRevision:p.revision,role:r,enabled:!p.roles.includes(r)})));roles.append(l)}content.append(section(t.roles,[roles]));
    const actions=el('div','agent-settings-actions');
    if(cap.editProfile)actions.append(btn(t.edit,()=>this.request({kind:'edit_profile',profileId:p.id,profileRevision:p.revision}),this.busy));
    if(cap.deleteProfile)actions.append(btn(t.delete,()=>this.request({kind:'delete_profile',profileId:p.id,profileRevision:p.revision}),this.busy));
    if(actions.childElementCount)content.append(actions);d.append(content);return d;
  }
  private policy(s:SettingsSnapshot,lang:Lang) {
    const t=labels[lang],body=el('div','agent-policy-body');
    if(s.workspacePolicy===undefined){body.append(el('small','agent-settings-muted',t.unavailable));return body;}
    const table=el('table','agent-policy-table'),head=el('tr');for(const value of ['',t.inside,t.outside,t.mode])head.append(el('th','',value));table.append(head);
    for(const row of s.workspacePolicy){const tr=el('tr');tr.append(el('td','',operationNames[lang][row.operation]));for(const scope of ['inside','outside'] as const) {
      const enabled=row[scope],editable=scope==='inside'?row.insideEditable:row.outsideEditable,effective=scope==='inside'?row.effectiveInside:row.effectiveOutside,cell=el('td');
      const check=checkbox(operationNames[lang][row.operation]+' · '+t[scope],enabled,editable&&s.capabilities.editWorkspacePolicy&&!this.busy,()=>this.request({kind:'set_workspace_policy',operation:row.operation,scope,enabled:!enabled}));
      cell.append(check);if(effective!==undefined){const tag=el('span',effective?'effective-mark':'agent-settings-muted',effective?'●':'○');tag.title=t.effective;cell.append(tag)}tr.append(cell);
    }
    const mode=el('td');if(row.mode){const select=el('select','agent-policy-mode');const available=new Set(row.allowedModes??[]);available.add(row.mode);for(const value of available){const option=el('option','',modeNames[lang][value]);option.value=value;option.selected=value===row.mode;option.disabled=value==='reviewer'&&row.reviewerAvailable!==true;select.append(option)}
      select.disabled=!s.capabilities.editWorkspacePolicy||!row.allowedModes?.length||this.busy;select.setAttribute('aria-label',operationNames[lang][row.operation]+' · '+t.mode);select.addEventListener('change',()=>{const value=select.value as PolicyMode;select.value=row.mode!;this.request({kind:'set_policy_mode',operation:row.operation,mode:value})});mode.append(select)}tr.append(mode);table.append(tr)}
    body.append(table);return body;
  }
  private resources(s:SettingsSnapshot,lang:Lang,module:ResourceModule){
    const t=labels[lang],body=el('div','agent-resource-list');
    if(s.resources===undefined){body.append(el('small','agent-settings-muted',t.unavailable));return body;}
    for(const level of ['global','workspace','task'] as const){
      if(level==='workspace'&&!s.scope?.workspaceId||level==='task'&&!s.scope?.taskId)continue;
      const group=el('section','agent-resource-group');group.append(el('h4','',t[level]));
      const selected=s.resources.filter(r=>r.module===module&&r.level===level);
      if(!selected.length)group.append(el('small','agent-settings-muted',t.unconfigured));
      for(const row of selected){const line=el('div','agent-resource-row'),label=el('label','agent-settings-check',row.name);label.prepend(checkbox(row.name,row.selected,row.editable&&s.capabilities.editResource&&!this.busy,()=>this.request({kind:'set_resource',resourceId:row.id,resourceRevision:row.revision,level,enabled:!row.selected})));line.append(label);if(row.effective)line.append(el('small','effective-mark',t.available));if(row.applied===true)line.append(el('small','agent-settings-muted',t.applied));group.append(line)}body.append(group);
    }return body;
  }
  private pending(s:SettingsSnapshot,lang:Lang){
    const p=s.pending,t=labels[lang];if(!p)return undefined;const card=el('section','agent-review-card');card.setAttribute('role','group');card.setAttribute('aria-label',t.review);
    const header=el('header','agent-review-heading');header.append(el('strong','',p.title),el('span','agent-role-tag',operationNames[lang][p.operation]+' · '+t[p.scope]));card.append(header);
    if(p.target)card.append(el('div','agent-review-target',p.target));
    if(p.description)card.append(el('div','agent-review-description',p.description));
    const actions=el('div','agent-settings-actions');for(const option of p.options)actions.append(btn(option.label,()=>this.request({kind:'answer_permission',reviewId:p.id,reviewRevision:p.revision,optionId:option.id}),!s.capabilities.reviewPending||this.busy));card.append(actions);return card;
  }
  private render(){
    const s=this.snapshot,lang=s?.locale??'zh-CN',t=labels[lang],surface=el('section','agent-settings-surface');
    const nav=el('nav','agent-settings-nav');nav.setAttribute('aria-label',t.profile);
    for(const name of settingsModules){const b=btn(t[name],()=>{this.module=name;this.render()});b.classList.toggle('selected',this.module===name);b.setAttribute('aria-current',this.module===name?'page':'false');nav.append(b)}
    const detail=el('div','agent-settings-detail'),header=el('header','agent-settings-heading');header.append(el('h3','',this.module==='models'?t.profile:t[this.module]));if(this.module==='models'&&s?.capabilities.addProfile)header.append(btn(t.add,()=>this.request({kind:'add_profile'}),this.busy));detail.append(header);
    if(!s)detail.append(el('small','agent-settings-muted',t.unavailable));
    else if(this.module==='models'){
      if(s.profiles===undefined)detail.append(el('small','agent-settings-muted',t.unavailable));else if(!s.profiles.length)detail.append(el('small','agent-settings-muted',t.unconfigured));else for(const p of s.profiles)detail.append(this.profile(p,lang));
      if(s.roleBindings){const b=el('div','agent-binding-list');for(const r of s.roleBindings){const row=el('div','agent-binding-row');row.append(el('span','agent-role-tag',roleNames[lang][r.role]),el('span','',r.name));if(r.preferred)row.append(el('small','',t.preferred));if(!r.available)row.append(el('small','agent-settings-muted',t.unavailable));b.append(row)}detail.append(section(t.roles,[b]))}
      if(s.scope?.workspaceId)detail.append(section(t.policy,[this.policy(s,lang)]));
    }else detail.append(this.resources(s,lang,this.module));
    if(s){const card=this.pending(s,lang);if(card)detail.append(card)}
    surface.append(nav,detail);this.root.replaceChildren(surface);
  }
}
