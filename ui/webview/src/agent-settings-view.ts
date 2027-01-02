import {agentRoles,settingsModules,modelCapabilityKeys,decodeAgentSettings,matchSettingsIntent,type AgentSettingsHost,type SettingsSnapshot,type SettingsIntent,type SettingsCommand,type AgentProfileRow,type AgentModelOverview,type ModelInformationSource,type ModelCapabilityKey,type ModelPriceInfo,type ResourceModule,type AgentRole,type PolicyOperation,type PolicyMode,type SettingsModule} from './agent-settings-contract.js';

type Lang='zh-CN'|'en-US';
const profileTabs=['connection','capabilities','tools','prompt','advanced','network','logs'] as const;
type ProfileTab=typeof profileTabs[number];
const labels={
  'zh-CN':{models:'模型配置',skills:'Skills',workflows:'Workflows',mcp:'MCP',rules:'Rules',profile:'模型配置',search:'搜索模型配置',noResults:'未找到配置',prompt:'提示',network:'网络',logs:'日志',roles:'角色',connection:'连接',provider:'Agent 类型',installKind:'来源',capabilities:'能力',tools:'工具',advanced:'高级',policy:'权限',add:'添加',edit:'编辑',delete:'删除',global:'全局',workspace:'工作区',task:'任务',inside:'项目内',outside:'项目外',effective:'有效',applied:'已应用',available:'可用',unavailable:'不可用',unconfigured:'未配置',enabled:'启用',disabled:'禁用',hostBudget:'宿主预算（估算）',selected:'已选',preferred:'首选',review:'授权',mode:'审批',model:'模型',thinking:'思考',transport:'协议',configured:'已配置',managed:'托管',custom:'自定义',timeout:'超时',cwd:'工作目录',temporary:'临时',env:'环境变量引用',persistentAuth:'持久认证',isolationRequired:'要求隔离',isolationAvailable:'可用隔离',template:'科研模板',customPrompt:'自定义提示',none:'无',networkMode:'代理模式',networkSource:'配置来源'},
  'en-US':{models:'Model settings',skills:'Skills',workflows:'Workflows',mcp:'MCP',rules:'Rules',profile:'Model settings',search:'Search model settings',noResults:'No matching profiles',prompt:'Prompt',network:'Network',logs:'Logs',roles:'Roles',connection:'Connection',provider:'Agent type',installKind:'Source',capabilities:'Capabilities',tools:'Tools',advanced:'Advanced',policy:'Permissions',add:'Add',edit:'Edit',delete:'Delete',global:'Global',workspace:'Workspace',task:'Task',inside:'Inside',outside:'Outside',effective:'Effective',applied:'Applied',available:'Available',unavailable:'Unavailable',unconfigured:'Not configured',enabled:'Enabled',disabled:'Disabled',hostBudget:'Host budget (estimate)',selected:'Selected',preferred:'Preferred',review:'Review',mode:'Approval',model:'Model',thinking:'Thinking',transport:'Transport',configured:'Configured',managed:'Managed',custom:'Custom',timeout:'Timeout',cwd:'Working directory',temporary:'Temporary',env:'Environment references',persistentAuth:'Persistent auth',isolationRequired:'Isolation required',isolationAvailable:'Isolation available',template:'Research template',customPrompt:'Custom prompt',none:'None',networkMode:'Proxy mode',networkSource:'Configuration source'},
} as const;
const templateNames={ 'zh-CN':{none:'无',deep_read:'精读',review:'综述',evidence:'证据',methods:'方法',gaps:'研究缺口',verify:'验证',synthesis:'综合',reproduce:'复现'},'en-US':{none:'None',deep_read:'Deep read',review:'Review',evidence:'Evidence',methods:'Methods',gaps:'Research gaps',verify:'Verify',synthesis:'Synthesis',reproduce:'Reproduce'}} as const;
const networkNames={'zh-CN':{direct:'直连',system:'系统',explicit:'指定',profile:'模型配置',agent_default:'Agent 默认',application_default:'应用默认',default:'默认'},'en-US':{direct:'Direct',system:'System',explicit:'Explicit',profile:'Profile',agent_default:'Agent default',application_default:'Application default',default:'Default'}} as const;
const roleNames:Record<Lang,Record<AgentRole,string>>={'zh-CN':{coordinator:'协调',executor:'执行',verifier:'验证',writer:'写作',reviewer:'审查',translator:'翻译',assistant:'助手',researcher:'研究'},'en-US':{coordinator:'Coordinator',executor:'Executor',verifier:'Verifier',writer:'Writer',reviewer:'Reviewer',translator:'Translator',assistant:'Assistant',researcher:'Researcher'}};
const fullRoleName=(lang:Lang,role:AgentRole)=>lang==='zh-CN'&&role==='researcher'?'研究器':roleNames[lang][role];
const operationNames:Record<Lang,Record<PolicyOperation,string>>={'zh-CN':{read:'读取',edit:'写入',delete:'删除',execute:'执行',external:'外部',network:'联网'},'en-US':{read:'Read',edit:'Write',delete:'Delete',execute:'Run',external:'External',network:'Network'}};
const modeNames:Record<Lang,Record<PolicyMode,string>>={'zh-CN':{manual:'人工',scoped_auto:'范围内自动',reviewer:'审查器'},'en-US':{manual:'Manual',scoped_auto:'Scoped auto',reviewer:'Reviewer'}};
function el<K extends keyof HTMLElementTagNameMap>(name:K,cls='',text?:string):HTMLElementTagNameMap[K]{const e=document.createElement(name);if(cls)e.className=cls;if(text!==undefined){e.textContent=text;if(/[A-Za-z0-9]/.test(text)&&/^[\x20-\x7e]+$/.test(text))e.classList.add('agent-settings-mono')}return e;}
function btn(text:string,fn:(event:MouseEvent)=>void,disabled=false):HTMLButtonElement{const b=el('button','agent-settings-button',text);b.type='button';b.disabled=disabled;b.addEventListener('click',fn);return b;}
const compact=(n:number)=>n>=1000000000?(n/1e9).toFixed(2)+'B':n>=1000000?(n/1e6).toFixed(2)+'M':n>=1000?(n/1e3).toFixed(2)+'k':String(n);
function metric(label:string,value:string){const row=el('div','agent-setting-metric');row.append(el('span','',label),el('span','',value));return row}
const overviewLabels={
  'zh-CN':{context:'上下文',maxInput:'最大输入',maxOutput:'最大输出',acp:'ACP 报告',catalog_reference:'目录参考',acp_with_catalog_reference:'ACP / 目录参考',reference:'参考',intrinsic:'模型能力',channels:'ACP 输入通道',yes:'支持',no:'不支持',text:'文本',image:'图像',audio:'音频',embedded:'资源',pricing:'价格参考',fresh:'非缓存输入',inclusive:'含缓存输入',input:'输入',output:'输出',cache_read:'缓存读取',cache_write:'缓存写入',hostNote:'保守估算：报告占用 + 待发送 UTF-8 字节；不是模型 token 限制。'},
  'en-US':{context:'Context window',maxInput:'Max input',maxOutput:'Max output',acp:'ACP reported',catalog_reference:'Catalog reference',acp_with_catalog_reference:'ACP / Catalog reference',reference:'Ref',intrinsic:'Model capabilities',channels:'ACP input channels',yes:'Supported',no:'Unsupported',text:'Text',image:'Image',audio:'Audio',embedded:'Resource',pricing:'Price reference',fresh:'Fresh input',inclusive:'Inclusive input',input:'Input',output:'Output',cache_read:'Cache read',cache_write:'Cache write',hostNote:'Conservative estimate: reported usage plus pending UTF-8 bytes; not a model token limit.'},
} as const;
const capabilityNames:Record<Lang,Record<ModelCapabilityKey,string>>={
 'zh-CN':{text_input:'文本输入',text_output:'文本输出',image_input:'图像输入',image_output:'图像输出',audio_input:'音频输入',audio_output:'音频输出',video_input:'视频输入',pdf_input:'PDF 输入',tool_calling:'工具调用',structured_output:'结构化输出',reasoning:'推理',prompt_cache:'提示缓存',streaming:'流式输出',web_fetch:'网页获取',web_search:'网页搜索',asr:'语音识别',tts:'语音合成',code_execution:'代码执行',realtime:'实时交互',parallel_tool_calling:'并行工具调用',cache_read:'缓存读取',cache_write:'缓存写入',embedding:'向量嵌入',rerank:'重排',video_output:'视频输出',pdf_output:'PDF 输出'},
 'en-US':{text_input:'Text input',text_output:'Text output',image_input:'Image input',image_output:'Image output',audio_input:'Audio input',audio_output:'Audio output',video_input:'Video input',pdf_input:'PDF input',tool_calling:'Tool calling',structured_output:'Structured output',reasoning:'Reasoning',prompt_cache:'Prompt cache',streaming:'Streaming',web_fetch:'Web fetch',web_search:'Web search',asr:'Speech recognition',tts:'Speech synthesis',code_execution:'Code execution',realtime:'Realtime',parallel_tool_calling:'Parallel tool calling',cache_read:'Cache read',cache_write:'Cache write',embedding:'Embedding',rerank:'Rerank',video_output:'Video output',pdf_output:'PDF output'}
};
const shortCapabilityNames:Record<Lang,Partial<Record<ModelCapabilityKey,string>>>={
 'zh-CN':{image_input:'图像',image_output:'图像输出',audio_input:'音频',audio_output:'音频输出',video_input:'视频',pdf_input:'PDF',tool_calling:'工具',structured_output:'结构化',reasoning:'推理',prompt_cache:'缓存',streaming:'流式',web_fetch:'网页获取',web_search:'搜索',asr:'ASR',tts:'TTS',code_execution:'代码执行',realtime:'实时',parallel_tool_calling:'并行工具',cache_read:'缓存读取',cache_write:'缓存写入',embedding:'向量',rerank:'重排',video_output:'视频输出',pdf_output:'PDF 输出'},
 'en-US':{image_input:'Image',image_output:'Image out',audio_input:'Audio',audio_output:'Audio out',video_input:'Video',pdf_input:'PDF',tool_calling:'Tools',structured_output:'Structured',reasoning:'Reasoning',prompt_cache:'Cache',streaming:'Stream',web_fetch:'Web fetch',web_search:'Search',asr:'ASR',tts:'TTS',code_execution:'Code exec',realtime:'Realtime',parallel_tool_calling:'Parallel tools',cache_read:'Cache read',cache_write:'Cache write',embedding:'Embed',rerank:'Rerank',video_output:'Video out',pdf_output:'PDF out'}
};
function sourcedMetric(label:string,value:string,lang:Lang,source?:ModelInformationSource){
  const row=el('div','agent-setting-metric'),end=el('div','agent-setting-sourced-value');end.append(el('span','',value));
  if(source)end.append(el('small','agent-model-source',overviewLabels[lang][source]));row.append(el('span','',label),end);return row;
}
/** Explicit ACP channel evidence overrides the equivalent intrinsic reference
 * in the condensed list. Other catalog positives remain visibly reference
 * only. Missing/false never turns into a positive badge. */
function modelBadges(o:AgentModelOverview,lang:Lang):HTMLElement[]{
  const labels=overviewLabels[lang],nodes:HTMLElement[]=[];
  const acp=o.acpPromptCapabilities;
  const bySource={acp:[] as string[],catalog_reference:[] as string[]};
  if(acp?.image)bySource.acp.push(labels.image);
  if(acp?.audio)bySource.acp.push(labels.audio);
  if(acp?.embeddedContext)bySource.acp.push(labels.embedded);
  for(const key of modelCapabilityKeys){
    const name=shortCapabilityNames[lang][key];if(!name||o.capabilities[key]!==true)continue;
    if(acp&&(key==='image_input'||key==='audio_input'||key==='pdf_input'&&!acp.embeddedContext))continue;
    bySource.catalog_reference.push(name);
  }
  for(const source of ['acp','catalog_reference'] as const){
    if(!bySource[source].length)continue;
    const group=el('div','agent-model-badge-group');
    group.title=labels[source];group.setAttribute('aria-label',labels[source]);
    group.append(el('small','agent-model-source',source==='acp'?'ACP':labels.reference));
    const names=bySource[source];
    for(const text of names.slice(0,6)){const b=el('span','agent-cap-tag agent-model-capability',text);b.title=labels[source];group.append(b)}
    if(names.length>6){const more=el('span','agent-cap-tag agent-model-capability','+'+(names.length-6));more.title=labels[source]+': '+names.slice(6).join(' · ');more.setAttribute('aria-label',more.title);group.append(more)}
    nodes.push(group);
  }
  return nodes;
}
function priceValue(p:ModelPriceInfo){
  if(p.rateMicrosPerMillionTokens===undefined||p.currency===undefined)return undefined;
  // Catalog micro-currency units are exact; don't round a nonzero price
  // to zero. This is a rate, not a balance, invoice or current charge.
  const whole=Math.floor(p.rateMicrosPerMillionTokens/1_000_000);
  const fraction=String(p.rateMicrosPerMillionTokens%1_000_000).padStart(6,'0').replace(/0+$/,'').padEnd(2,'0');
  const number=whole+'.'+fraction;
  const symbol=p.currency==='CNY'?'¥':p.currency==='USD'?'$':p.currency+' ';
  return symbol+number+' / 1M tokens';
}
function priceConditions(p:ModelPriceInfo,lang:Lang){
  const fragments:string[]=[];if(p.readBasis)fragments.push(overviewLabels[lang][p.readBasis]);
  if(p.contextMinTokens!==undefined||p.contextMaxTokensExclusive!==undefined)fragments.push((lang==='zh-CN'?'上下文 ':'Context ')+(p.contextMaxTokensExclusive===undefined?'tokens ≥ '+(p.contextMinTokens??0):(p.contextMinTokens??0)+' ≤ tokens < '+p.contextMaxTokensExclusive));
  const minute=(v:number)=>String(Math.floor(v/60)).padStart(2,'0')+':'+String(v%60).padStart(2,'0');
  if(p.timeStartMinute!==undefined&&p.timeEndMinute!==undefined)fragments.push(minute(p.timeStartMinute)+'–'+minute(p.timeEndMinute)+(p.timezone?' '+p.timezone:'')+(p.timeStartMinute>p.timeEndMinute?(lang==='zh-CN'?'（跨午夜）':' (overnight)'):''));
  if(p.weekdayMask!==undefined){const days=lang==='zh-CN'?['一','二','三','四','五','六','日']:['Mon','Tue','Wed','Thu','Fri','Sat','Sun'];fragments.push(days.filter((_,i)=>!!(p.weekdayMask!&(1<<i))).join('/'));}
  return fragments.join(' · ');
}
function longDecodeRows(v:NonNullable<AgentModelOverview['catalogLongDecode']>,lang:Lang,showDefault:boolean):HTMLElement[]{
 const zh=lang==='zh-CN',rows:HTMLElement[]=[];
 if(showDefault)rows.push(metric(zh?'常规输出 · 目录参考':'Ordinary output · Catalog reference',v.defaultMaxOutputTokens.toLocaleString(lang)+' tokens'));
 rows.push(metric(zh?'长解码条件上限 · 目录参考':'Long-decode conditional ceiling · Catalog reference',v.conditionalMaxOutputTokens.toLocaleString(lang)+' tokens'));
 rows.push(el('small','agent-settings-muted agent-price-condition',v.sharedContextTokens!==undefined
   ?(zh?'输入与生成（含推理消耗）共享 '+v.sharedContextTokens.toLocaleString(lang)+' token 预算；非独立输出配额，ACP 长解码支持未核验。':'Input and generation (including reasoning use) share '+v.sharedContextTokens.toLocaleString(lang)+' tokens; not an independent output allowance. ACP long-decode support unverified.')
   :(zh?'仅为条件上限，ACP 长解码支持未核验。':'Conditional upper bound only; ACP long-decode support unverified.')));
 return rows;
}
function modelOverviewRows(o:AgentModelOverview,lang:Lang):HTMLElement[]{
  const label=overviewLabels[lang],rows:HTMLElement[]=[];
  if(o.model)rows.push(sourcedMetric(labels[lang].model,o.model,lang,o.source));
  for(const [key,value,source] of [[label.context,o.contextWindow,o.contextSource],[label.maxInput,o.maxInputTokens,o.maxInputSource],[o.catalogLongDecode&&o.maxOutputSource==='catalog_reference'?(lang==='zh-CN'?'默认最大输出':'Ordinary max output'):label.maxOutput,o.maxOutputTokens,o.maxOutputSource]] as const){
    if(value!==undefined&&source)rows.push(sourcedMetric(key,(o.catalogLongDecode&&source==='catalog_reference'&&key===(lang==='zh-CN'?'默认最大输出':'Ordinary max output')?value.toLocaleString(lang):compact(value))+' tokens',lang,source));
  }
  if(o.catalogLongDecode)rows.push(...longDecodeRows(o.catalogLongDecode,lang,o.maxOutputSource!=='catalog_reference'));
  const known=modelCapabilityKeys.filter(k=>o.capabilities[k]!==undefined);
  if(known.length&&o.capabilitySource){
    rows.push(el('div','agent-setting-label',label.intrinsic+' · '+label[o.capabilitySource]));
    for(const key of known)rows.push(metric(capabilityNames[lang][key],o.capabilities[key]?label.yes:label.no));
  }
  if(o.acpPromptCapabilities){
    rows.push(el('div','agent-setting-label',label.channels+' · '+label.acp));
    for(const [key,value] of [[label.text,o.acpPromptCapabilities.text],[label.image,o.acpPromptCapabilities.image],[label.audio,o.acpPromptCapabilities.audio],[label.embedded,o.acpPromptCapabilities.embeddedContext]] as const)rows.push(metric(key,value?label.yes:label.no));
  }
  // Prices are never merged from an arbitrary provider's similarly named
  // model. Only an exact reviewed offer with a known rate can display.
  const prices=o.offerId?o.priceInfo.filter(p=>priceValue(p)!==undefined):[];
  if(prices.length){
    rows.push(el('div','agent-setting-label',label.pricing+' · '+label.catalog_reference));
    for(const p of prices){const info=priceConditions(p,lang);const row=metric(label[p.meter],priceValue(p)!);if(info)row.title=info;rows.push(row);if(info)rows.push(el('small','agent-settings-muted agent-price-condition',info));}
  }
  // Separate candidate deployments from the actual ACP identity. Never
  // choose a current provider, invoke the reference URL, or calculate a charge.
  const catalog=o.catalogReference,zh=lang==='zh-CN';
  if(catalog){
    rows.push(el('div','agent-setting-label',zh?'服务报价 · 目录参考（非当前 ACP）':'Service tariffs · Catalog reference (not current ACP)'));
    if(catalog.ambiguous)rows.push(el('small','agent-settings-muted',zh?'同名模型对应多个目录身份，未选择报价。':'Ambiguous model identity; no tariff selected.'));
    else{
      if(catalog.modelVendor)rows.push(metric(zh?'模型厂商':'Model vendor',catalog.modelVendor));
      if(catalog.modelName)rows.push(metric(zh?'目录模型':'Catalog model',catalog.modelName));
      if(!catalog.offers.length&&!catalog.truncated)rows.push(el('small','agent-settings-muted',zh?'无精确服务报价':'No exact matching service tariff'));
      for(const candidate of catalog.offers){
        rows.push(el('div','agent-setting-label',(candidate.providerName??candidate.providerId)+' · '+candidate.apiModelId));
        if(candidate.publicBaseUrl)rows.push(metric(zh?'公开服务地址':'Public service URL',candidate.publicBaseUrl));
        for(const [key,value] of [[label.context,candidate.contextWindow],[label.maxInput,candidate.maxInputTokens],[candidate.catalogLongDecode?(zh?'默认最大输出':'Ordinary max output'):label.maxOutput,candidate.maxOutputTokens]] as const)
          if(value!==undefined)rows.push(metric(key,(candidate.catalogLongDecode&&key===(zh?'默认最大输出':'Ordinary max output')?value.toLocaleString(lang):compact(value))+' tokens'));
        if(candidate.catalogLongDecode)rows.push(...longDecodeRows(candidate.catalogLongDecode,lang,false));
        for(const key of modelCapabilityKeys.filter(k=>candidate.capabilityOverrides[k]!==undefined))
          rows.push(metric(capabilityNames[lang][key],candidate.capabilityOverrides[key]?label.yes:label.no));
        for(const p of candidate.priceInfo){
          const conditions=priceConditions(p,lang),row=metric(label[p.meter],priceValue(p)??(zh?'未知':'Unknown'));if(conditions)row.title=conditions;rows.push(row);
          if(conditions)rows.push(el('small','agent-settings-muted agent-price-condition',conditions));
        }
        if(!candidate.priceInfo.length&&!candidate.pricesTruncated)rows.push(el('small','agent-settings-muted',zh?'价格未知':'Tariff unavailable'));
        if(candidate.pricesTruncated)rows.push(el('small','agent-settings-muted',zh?'仅显示部分价格阶梯，不用于计费':'Partial tariff list; not a billing quote'));
      }
      if(catalog.truncated)rows.push(el('small','agent-settings-muted',zh?'目录参考列表已达到展示上限':'Catalog reference display is capped'));
    }
  }
  return rows;
}
function checkbox(name:string,value:boolean,editable:boolean,onChange:(event:MouseEvent)=>void){const input=el('input');input.type='checkbox';input.checked=value;input.disabled=!editable;input.setAttribute('aria-label',name);input.addEventListener('click',e=>{e.preventDefault();onChange(e)});return input}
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
  private profileTabs=new Map<string,ProfileTab>();
  private search='';
  private busy=false;
  private releaseRowViewport?:()=>void;
  private disposed=false;
  constructor(private readonly root:HTMLElement,private readonly host?:AgentSettingsHost,private readonly ownerChannel=false,private readonly trustedNativeGesture=false){this.render()}
  update(value:unknown):boolean {
    if(this.disposed)return false;
    const next=decodeAgentSettings(value,this.ownerChannel);
    // A real explicitly bound native read-only owner may render saved rows
    // without exposing a command host. No host means absolutely no action
    // capability, even if a malformed projection advertises one.
    if(!next||!this.host&&Object.values(next.capabilities).some(Boolean)){this.clear();return false;}
    if(this.snapshot?.viewId===next.viewId&&next.revision<this.snapshot.revision)return false;
    // The owner transport issues fresh view IDs for new catalogs. Preserve only
    // local presentation state for still-present profile IDs; intent authority
    // always comes from the newly validated snapshot. clear() resets a session.
    const ids=new Set(next.profiles?.map(p=>p.id)??[]);
    for(const id of this.expanded)if(!ids.has(id))this.expanded.delete(id);
    for(const id of this.profileTabs.keys())if(!ids.has(id))this.profileTabs.delete(id);
    if(this.snapshot?.revision!==next.revision||this.snapshot?.viewId!==next.viewId)this.busy=false;
    this.snapshot=next;this.render();return true;
  }
  clear(){if(this.disposed)return;this.snapshot=undefined;this.busy=false;this.expanded.clear();this.profileTabs.clear();this.search='';this.render()}
  dispose(){if(this.disposed)return;this.disposed=true;this.releaseRowViewport?.();this.releaseRowViewport=undefined;this.snapshot=undefined;this.root.replaceChildren()}
  private request(command:SettingsCommand,event?:Event){
    const s=this.snapshot;if(this.disposed||!s||!this.host||!this.ownerChannel||this.busy||this.trustedNativeGesture&&event?.isTrusted!==true)return;
    const intent:SettingsIntent={version:1,type:'agent.settings.review',viewId:s.viewId,expectedRevision:s.revision,scope:s.scope,requestId:crypto.randomUUID(),command};
    if(!matchSettingsIntent(s,intent,true))return;
    this.busy=true;this.render();this.host.send(intent);
  }
  /** The host can report failure/cancellation of a review without modifying
   * any preference locally. An accepted mutation must arrive via update. */
  reviewEnded(){if(this.disposed)return;this.busy=false;this.render()}
  private profile(p:AgentProfileRow,lang:Lang) {
    const t=labels[lang],s=this.snapshot!,cap=s.capabilities;
    const d=el('details','agent-profile-row');d.open=this.expanded.has(p.id);d.addEventListener('toggle',()=>{if(!d.isConnected)return;if(d.open)this.expanded.add(p.id);else this.expanded.delete(p.id)});
    const summary=el('summary','agent-profile-heading'),left=el('div','agent-profile-description');
    left.append(el('div','agent-profile-name',p.name));
    const roleLine=el('div','agent-profile-roles');for(const role of p.roles)roleLine.append(el('span','agent-role-tag',roleNames[lang][role]));
    if(roleLine.children.length)left.append(roleLine);
    const overview=p.modelOverview;
    const defaultOutput=overview?.catalogLongDecode&&overview.maxOutputTokens!==undefined?
      ((overview.maxOutputSource==='catalog_reference'?(lang==='zh-CN'?'默认输出 ':'Default output '):(lang==='zh-CN'?'ACP 输出 ':'ACP output '))+overview.maxOutputTokens.toLocaleString(lang)+(overview.maxOutputSource==='catalog_reference'?(lang==='zh-CN'?'（参考）':' (ref)'):''))
      :undefined;
    const parts=[p.provider,overview?.model??p.model??(p.modelConfigured?t.model+': '+t.configured:undefined),defaultOutput,p.thinking!==undefined?t.thinking+': '+p.thinking:p.thinkingConfigured?t.thinking+': '+t.configured:undefined].filter(Boolean);
    if(parts.length)left.append(el('small','agent-profile-subtitle',parts.join(' · ')));
    const right=el('div','agent-profile-tags');
    for(const badge of p.capabilities??[])if(!(badge==='ACP'&&p.modelOverview?.acpPromptCapabilities))right.append(el('span','agent-cap-tag',badge));
    if(p.modelOverview)right.append(...modelBadges(p.modelOverview,lang));
    if(!p.enabled)right.append(el('span','agent-cap-tag muted',t.disabled));
    summary.append(left,right);d.append(summary);
    const content=el('div','agent-profile-details');
    const tabs=el('div','agent-profile-tabs'),panel=el('div','agent-profile-tab-panel');tabs.setAttribute('role','tablist');tabs.setAttribute('aria-label',p.name);
    const selectTab=(selected:ProfileTab)=>{
      this.profileTabs.set(p.id,selected);
      for(const b of tabs.querySelectorAll<HTMLButtonElement>('button')){const active=b.dataset.tab===selected;b.setAttribute('aria-selected',String(active));b.tabIndex=active?0:-1;}
      panel.setAttribute('aria-label',t[selected]);panel.replaceChildren();
      const rows:Node[]=[];
      switch(selected){
        case 'connection': {
          if(p.provider)rows.push(metric(t.provider,p.provider));
          if(p.transport)rows.push(metric(t.transport,p.transport));
          rows.push(metric(t.enabled,p.enabled?'✓':'—'));
          if(p.connection){const c=p.connection;rows.push(metric(t.installKind,c.kind==='managed'?t.managed:t.custom),metric(t.timeout,c.timeoutSeconds+' s'),metric(t.cwd,c.workingDirectory==='temporary'?t.temporary:t.configured),metric(t.env,String(c.environmentRefCount)),metric(t.persistentAuth,c.persistentAuth?'✓':'—'));}
          const roles=el('div','agent-settings-role-grid');
          for(const r of agentRoles){const name=fullRoleName(lang,r);const l=el('label','agent-settings-check',name);l.prepend(checkbox(name,p.roles.includes(r),cap.editRoles&&!this.busy,event=>this.request({kind:'set_role',profileId:p.id,profileRevision:p.revision,role:r,enabled:!p.roles.includes(r)},event)));roles.append(l)}
          rows.push(el('div','agent-setting-label',t.roles),roles);break;
        }
        case 'capabilities':
          if(!p.modelOverview?.model&&(p.model||p.modelConfigured))rows.push(metric(t.model,p.model??t.configured));
          if(p.thinking||p.thinkingConfigured)rows.push(metric(t.thinking,p.thinking??t.configured));
          if(p.contextBudget!==undefined){const budget=metric(t.hostBudget,compact(p.contextBudget));budget.title=overviewLabels[lang].hostNote;rows.push(budget);}
          if(p.modelOverview)rows.push(...modelOverviewRows(p.modelOverview,lang));
          // This projection has no provider option-write capability. Do not
          // derive editable token input from catalog or reported capacity.
          rows.push(el('small','agent-settings-muted',lang==='zh-CN'?
            '提供方档位：此处仅显示参考/报告容量；只有 ACP 实际报告支持的可编辑档位时，原生设置才可选择。':
            'Provider choices: capacities here are read-only; native settings offer only actual ACP advertised editable choices.'));
          for(const badge of p.capabilities??[])rows.push(metric(badge,t.available));break;
        case 'tools':if(p.toolCount!==undefined)rows.push(metric(t.tools,String(p.toolCount)));break;
        case 'prompt':if(p.prompt)rows.push(metric(t.template,templateNames[lang][p.prompt.template]),metric(t.customPrompt,p.prompt.customConfigured?t.configured:t.unconfigured));break;
        case 'advanced':
          if(p.policies)rows.push(...Object.entries(p.policies).map(([op,m])=>metric(operationNames[lang][op as PolicyOperation],modeNames[lang][m])));
          if(p.connection)rows.push(metric(t.isolationRequired,p.connection.requireOsIsolation?'✓':'—'),metric(t.isolationAvailable,p.connection.osIsolationAvailable?'✓':'—'));break;
        case 'network':if(p.network)rows.push(metric(t.networkMode,networkNames[lang][p.network.mode]),metric(t.networkSource,networkNames[lang][p.network.source]));break;
      }
      panel.append(...(rows.length?rows:[el('small','agent-settings-muted',t.unavailable)]));
    };
    panel.setAttribute('role','tabpanel');
    for(const tab of profileTabs){const b=btn(t[tab],()=>selectTab(tab));b.classList.add('agent-profile-tab');b.dataset.tab=tab;b.setAttribute('role','tab');tabs.append(b)}
    tabs.addEventListener('keydown',event=>{const buttons=Array.from(tabs.querySelectorAll('button'));const index=buttons.indexOf(document.activeElement as HTMLButtonElement);if(index<0)return;let next:number;
      if(event.key==='ArrowLeft')next=(index+buttons.length-1)%buttons.length;else if(event.key==='ArrowRight')next=(index+1)%buttons.length;else if(event.key==='Home')next=0;else if(event.key==='End')next=buttons.length-1;else return;
      event.preventDefault();selectTab(profileTabs[next]!);buttons[next]!.focus();
    });
    selectTab(this.profileTabs.get(p.id)??'connection');
    content.append(tabs,panel);
    const actions=el('div','agent-settings-actions');
    if(cap.editProfile)actions.append(btn(t.edit,event=>this.request({kind:'edit_profile',profileId:p.id,profileRevision:p.revision},event),this.busy));
    if(cap.deleteProfile)actions.append(btn(t.delete,event=>this.request({kind:'delete_profile',profileId:p.id,profileRevision:p.revision},event),this.busy));
    if(actions.childElementCount)content.append(actions);d.append(content);return d;
  }
  private policy(s:SettingsSnapshot,lang:Lang) {
    const t=labels[lang],body=el('div','agent-policy-body');
    if(s.workspacePolicy===undefined){body.append(el('small','agent-settings-muted',t.unavailable));return body;}
    const table=el('table','agent-policy-table'),head=el('tr');for(const value of ['',t.inside,t.outside,t.mode])head.append(el('th','',value));table.append(head);
    for(const row of s.workspacePolicy){const tr=el('tr');tr.append(el('td','',operationNames[lang][row.operation]));for(const scope of ['inside','outside'] as const) {
      const enabled=row[scope],editable=scope==='inside'?row.insideEditable:row.outsideEditable,effective=scope==='inside'?row.effectiveInside:row.effectiveOutside,cell=el('td');
      const check=checkbox(operationNames[lang][row.operation]+' · '+t[scope],enabled,editable&&s.capabilities.editWorkspacePolicy&&!this.busy,event=>this.request({kind:'set_workspace_policy',operation:row.operation,scope,enabled:!enabled},event));
      cell.append(check);if(effective!==undefined){const tag=el('span',effective?'effective-mark':'agent-settings-muted',effective?'●':'○');tag.title=t.effective;cell.append(tag)}tr.append(cell);
    }
    const mode=el('td');if(row.mode){const select=el('select','agent-policy-mode');const available=new Set(row.allowedModes??[]);available.add(row.mode);for(const value of available){const option=el('option','',modeNames[lang][value]);option.value=value;option.selected=value===row.mode;option.disabled=value==='reviewer'&&row.reviewerAvailable!==true;select.append(option)}
      select.disabled=!s.capabilities.editWorkspacePolicy||!row.allowedModes?.length||this.busy;select.setAttribute('aria-label',operationNames[lang][row.operation]+' · '+t.mode);select.addEventListener('change',event=>{const value=select.value as PolicyMode;select.value=row.mode!;this.request({kind:'set_policy_mode',operation:row.operation,mode:value},event)});mode.append(select)}tr.append(mode);table.append(tr)}
    body.append(table);return body;
  }
  private ownerRules(s:SettingsSnapshot,lang:Lang){
    const zh=lang==='zh-CN',body=el('div','agent-resource-list');
    body.append(el('small','agent-settings-muted',zh?'已读取的 Rules 快照 · 仅用于后续启动，不更新运行中会话':'Saved Rules snapshot · future launches only; active sessions unchanged'));
    for(const level of ['global','research','task'] as const){
      const layer=s.ownerRules?.find(r=>r.level===level),group=el('section','agent-resource-group');
      const label=level==='global'?(zh?'全局':'Global'):level==='research'?(zh?'研究':'Research'):(zh?'任务':'Task');
      group.append(el('h4','',label+(layer?.title?' · '+layer.title:'')));
      if(!layer)group.append(el('small','agent-settings-muted',zh?'未选中或不可读':'Not selected or unavailable'));
      else{
        group.append(el('small','agent-settings-muted',(zh?'已保存版本 ':'Saved revision ')+layer.savedRevision+' · '+(zh?'只读':'Read only')));
        if(!layer.rules.length)group.append(el('small','agent-settings-muted',zh?'未设置规则':'No saved rules'));
        for(const rule of layer.rules){
          const line=el('div','agent-resource-row'),content=el('div','agent-rule-text',rule);
          content.style.whiteSpace='pre-wrap';content.style.overflowWrap='anywhere';content.style.minWidth='0';
          line.append(content);group.append(line);
        }
      }
      body.append(group);
    }
    return body;
  }
  private savedMcpPresets(s:SettingsSnapshot,lang:Lang){
    const t=labels[lang],body=el('div','agent-resource-list');
    // This section lists only actual saved outbound presets; it does not
    // imply a running client, selected tool, grant, checkbox or connection.
    if(!s.mcpPresets?.length){body.append(el('small','agent-settings-muted',s.mcpPresets===undefined?t.unavailable:t.unconfigured));return body;}
    for(const preset of s.mcpPresets){
      const row=el('div','agent-resource-row');
      row.append(el('span','',preset.name),el('small','agent-settings-muted',lang==='zh-CN'?'已保存（外部）':'Saved (outbound)'));
      body.append(row);
    }
    return body;
  }
  private resources(s:SettingsSnapshot,lang:Lang,module:ResourceModule){
    const t=labels[lang],body=el('div','agent-resource-list');
    if(s.resources===undefined||!s.resources.some(r=>r.module===module)){body.append(el('small','agent-settings-muted',t.unavailable));return body;}
    for(const level of ['global','workspace','task'] as const){
      if(level==='workspace'&&!s.scope?.workspaceId||level==='task'&&!s.scope?.taskId)continue;
      const group=el('section','agent-resource-group');group.append(el('h4','',t[level]));
      const selected=s.resources.filter(r=>r.module===module&&r.level===level);
      if(!selected.length)group.append(el('small','agent-settings-muted',t.unavailable));
      for(const row of selected){const line=el('div','agent-resource-row'),label=el('label','agent-settings-check',row.name);label.prepend(checkbox(row.name,row.selected,row.editable&&s.capabilities.editResource&&!this.busy,event=>this.request({kind:'set_resource',resourceId:row.id,resourceRevision:row.revision,level,enabled:!row.selected},event)));line.append(label);if(row.effective)line.append(el('small','effective-mark',t.available));if(row.applied===true)line.append(el('small','agent-settings-muted',t.applied));group.append(line)}body.append(group);
    }return body;
  }
  private pending(s:SettingsSnapshot,lang:Lang){
    const p=s.pending,t=labels[lang];if(!p)return undefined;const card=el('section','agent-review-card');card.setAttribute('role','group');card.setAttribute('aria-label',t.review);
    const header=el('header','agent-review-heading');header.append(el('strong','',p.title),el('span','agent-role-tag',operationNames[lang][p.operation]+' · '+t[p.scope]));card.append(header);
    if(p.target)card.append(el('div','agent-review-target',p.target));
    if(p.description)card.append(el('div','agent-review-description',p.description));
    const actions=el('div','agent-settings-actions');for(const option of p.options)actions.append(btn(option.label,event=>this.request({kind:'answer_permission',reviewId:p.id,reviewRevision:p.revision,optionId:option.id},event),!s.capabilities.reviewPending||this.busy));card.append(actions);return card;
  }
  /** Closed profile headings should never appear as a clipped half-row.
   * Keep the scroll track and layout stable while suppressing only incomplete
   * rows. Expanded details remain normally scrollable even on short screens.
   * Opacity keeps keyboard/assistive traversal intact; focus reveals and
   * scrolls the full row into the actual viewport. */
  private bindWholeRows(list:HTMLElement){
    const rows=Array.from(list.querySelectorAll<HTMLElement>('.agent-profile-row,.agent-settings-add'));
    if(!rows.length)return ()=>{};
    const update=()=>{
      // At the natural bottom of a long collapsed list, leave only the
      // fractional row's remainder as scrollable bottom padding. This lets
      // the first complete row line up at the viewport top without hiding
      // a partial top row and leaving a gap there. No extra element, scroll
      // command, or fixed action; short lists and tall details get no padding.
      const visible=rows.filter(row=>!row.hidden&&row.getBoundingClientRect().height>0);
      const end=visible.at(-1);let tail=0;
      if(end===list.lastElementChild&&end?.classList.contains('agent-settings-add')&&visible.every(row=>!row.hasAttribute('open'))){
        const last=end.getBoundingClientRect().bottom,first=visible[0]!.getBoundingClientRect().top,capacity=list.clientHeight;
        if(last-first>capacity+.5){
          let i=visible.length-1;
          while(i>0&&last-visible[i-1]!.getBoundingClientRect().top<=capacity+.1)i--;
          tail=Math.max(0,capacity-(last-visible[i]!.getBoundingClientRect().top));
        }
      }
      const padding=tail.toFixed(2)+'px';
      if(list.style.getPropertyValue('--agent-list-tail')!==padding)list.style.setProperty('--agent-list-tail',padding);
      const bounds=list.getBoundingClientRect(),top=bounds.top+list.clientTop,bottom=top+list.clientHeight;
      const clipped=rows.map(row=>{
        if(row.hidden||row.hasAttribute('open')||row.contains(document.activeElement))return false;
        const r=row.getBoundingClientRect();
        return r.height>0&&r.height<=list.clientHeight+1&&(r.top<top-0.5||r.bottom>bottom+0.5);
      });
      rows.forEach((row,i)=>row.toggleAttribute('data-clipped',clipped[i]!));
    };
    const focus=(event:FocusEvent)=>{
      const row=(event.target as HTMLElement|null)?.closest<HTMLElement>('.agent-profile-row,.agent-settings-add');
      if(row&&!row.hasAttribute('open')&&row.hasAttribute('data-clipped'))row.scrollIntoView({block:'nearest'});
      update();
    };
    // Recheck scrolling/filter/expansion and viewport resizes. The observer
    // only changes paint state, never heights or scroll geometry.
    list.addEventListener('scroll',update,{passive:true});
    list.addEventListener('toggle',update,true);
    list.addEventListener('focusin',focus);
    list.addEventListener('focusout',update);
    const observer=new ResizeObserver(update);observer.observe(list);rows.forEach(row=>observer.observe(row));
    update();
    return ()=>{observer.disconnect();list.removeEventListener('scroll',update);list.removeEventListener('toggle',update,true);
      list.removeEventListener('focusin',focus);list.removeEventListener('focusout',update);};
  }
  private render(){
    const s=this.snapshot,lang=s?.locale??'zh-CN',t=labels[lang],surface=el('section','agent-settings-surface');
    surface.lang=lang;
    const previousList=this.root.querySelector<HTMLElement>('.agent-settings-list');
    const previousScroll=previousList?.dataset.module===this.module?previousList.scrollTop:0;
    this.releaseRowViewport?.();this.releaseRowViewport=undefined;
    const hadSearchFocus=this.root.querySelector('.agent-settings-search input')===document.activeElement;
    const nav=el('nav','agent-settings-nav');nav.setAttribute('aria-label',t.profile);
    for(const name of settingsModules){const b=btn(t[name],()=>{this.module=name;this.render()});b.classList.toggle('selected',this.module===name);b.setAttribute('aria-current',this.module===name?'page':'false');nav.append(b)}
    const detail=el('div','agent-settings-detail'),list=el('div','agent-settings-list');
    list.setAttribute('aria-label',t[this.module]);list.dataset.module=this.module;
    let searchInput:HTMLInputElement|undefined;
    if(this.module==='models'){
      const search=el('label','agent-settings-search');const icon=el('img','agent-settings-icon');icon.src=new URL('icons/search.svg',import.meta.url).href;icon.alt='';icon.setAttribute('aria-hidden','true');
      const input=el('input');input.type='search';input.setAttribute('aria-label',t.search);input.placeholder=t.search;input.value=this.search;search.append(icon,input);detail.append(search);searchInput=input;
      if(s?.profiles!==undefined){
        const entries=s.profiles.map(p=>({profile:p,row:this.profile(p,lang)}));list.append(...entries.map(e=>e.row));
        const empty=el('p','agent-settings-muted agent-settings-empty');
        const filter=()=>{
          this.search=input.value;const query=this.search.trim().toLocaleLowerCase(lang);
          let visible=0;
          for(const {profile,row} of entries){
            const fields=[profile.name,profile.provider,profile.model,profile.thinking,...profile.roles.flatMap(r=>[roleNames[lang][r],fullRoleName(lang,r)])];
            row.hidden=!!query&&!fields.some(v=>v?.toLocaleLowerCase(lang).includes(query));if(!row.hidden)visible++;
          }
          empty.hidden=visible>0;empty.textContent=entries.length?t.noResults:t.unconfigured;
        };input.addEventListener('input',()=>{filter();list.scrollTop=0;});list.append(empty);filter();
      }else list.append(el('p','agent-settings-muted agent-settings-empty',t.unavailable));
      if(s?.capabilities.addProfile){
        const add=btn('',event=>this.request({kind:'add_profile'},event),this.busy);
        add.classList.add('agent-settings-add');add.setAttribute('aria-label',t.add);add.title=t.add;
        const icon=el('img','agent-settings-icon');icon.src=new URL('icons/model-add.svg',import.meta.url).href;icon.alt='';icon.setAttribute('aria-hidden','true');add.append(icon);
        // A normal last model row. It scrolls with its profiles, with no
        // fixed/sticky footer or artificial spacer when a list is short.
        list.append(add);
      }
      if(s?.roleBindings){const b=el('div','agent-binding-list');for(const r of s.roleBindings){const row=el('div','agent-binding-row');row.append(el('span','agent-role-tag',fullRoleName(lang,r.role)),el('span','',r.name));if(r.preferred)row.append(el('small','',t.preferred));if(!r.available)row.append(el('small','agent-settings-muted',t.unavailable));b.append(row)}list.append(section(t.roles,[b]))}
      if(s?.scope?.workspaceId)list.append(section(t.policy,[this.policy(s,lang)]));
    }else if(!s)list.append(el('p','agent-settings-muted agent-settings-empty',t.unavailable));
    else if(this.module==='rules'&&this.ownerChannel)list.append(this.ownerRules(s,lang));
    else if(this.module==='mcp'&&s.mcpPresets!==undefined)list.append(this.savedMcpPresets(s,lang));
    else list.append(this.resources(s,lang,this.module));
    if(s){const card=this.pending(s,lang);if(card)list.append(card)}
    detail.append(list);
    surface.append(nav,detail);this.root.replaceChildren(surface);list.scrollTop=previousScroll;
    if(this.module==='models')this.releaseRowViewport=this.bindWholeRows(list);
    if(hadSearchFocus)searchInput?.focus({preventScroll:true});
  }
}
