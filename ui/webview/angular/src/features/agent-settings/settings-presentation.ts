import {agentRoles,settingsModules,modelCapabilityKeys,decodeAgentSettings,matchSettingsIntent,type AgentSettingsHost,type SettingsSnapshot,type SettingsIntent,type SettingsCommand,type AgentProfileRow,type AgentModelOverview,type ModelInformationSource,type ModelCapabilityKey,type ModelPriceInfo,type ResourceModule,type AgentRole,type PolicyOperation,type PolicyMode,type SettingsModule} from '../../../../src/agent-settings-contract.js';

export type Lang='zh-CN'|'en-US';
export const profileTabs=['connection','capabilities','tools','prompt','advanced','network','logs'] as const;
export type ProfileTab=typeof profileTabs[number];
export const labels={
  'zh-CN':{models:'模型配置',skills:'Skills',workflows:'Workflows',mcp:'MCP',rules:'Rules',profile:'模型配置',search:'搜索模型配置',noResults:'未找到配置',prompt:'提示',network:'网络',logs:'日志',roles:'角色',connection:'连接',provider:'Agent 类型',installKind:'来源',capabilities:'能力',tools:'工具',advanced:'高级',policy:'权限',add:'添加',edit:'编辑',delete:'删除',global:'全局',workspace:'工作区',task:'任务',inside:'项目内',outside:'项目外',effective:'有效',applied:'已应用',available:'可用',unavailable:'不可用',unconfigured:'未配置',enabled:'启用',disabled:'禁用',hostBudget:'宿主预算（估算）',selected:'已选',preferred:'首选',review:'授权',mode:'审批',model:'模型',thinking:'思考',transport:'协议',configured:'已配置',managed:'托管',custom:'自定义',timeout:'超时',cwd:'工作目录',temporary:'临时',env:'环境变量引用',persistentAuth:'持久认证',isolationRequired:'要求隔离',isolationAvailable:'可用隔离',template:'科研模板',customPrompt:'自定义提示',none:'无',networkMode:'代理模式',networkSource:'配置来源'},
  'en-US':{models:'Model settings',skills:'Skills',workflows:'Workflows',mcp:'MCP',rules:'Rules',profile:'Model settings',search:'Search model settings',noResults:'No matching profiles',prompt:'Prompt',network:'Network',logs:'Logs',roles:'Roles',connection:'Connection',provider:'Agent type',installKind:'Source',capabilities:'Capabilities',tools:'Tools',advanced:'Advanced',policy:'Permissions',add:'Add',edit:'Edit',delete:'Delete',global:'Global',workspace:'Workspace',task:'Task',inside:'Inside',outside:'Outside',effective:'Effective',applied:'Applied',available:'Available',unavailable:'Unavailable',unconfigured:'Not configured',enabled:'Enabled',disabled:'Disabled',hostBudget:'Host budget (estimate)',selected:'Selected',preferred:'Preferred',review:'Review',mode:'Approval',model:'Model',thinking:'Thinking',transport:'Transport',configured:'Configured',managed:'Managed',custom:'Custom',timeout:'Timeout',cwd:'Working directory',temporary:'Temporary',env:'Environment references',persistentAuth:'Persistent auth',isolationRequired:'Isolation required',isolationAvailable:'Isolation available',template:'Research template',customPrompt:'Custom prompt',none:'None',networkMode:'Proxy mode',networkSource:'Configuration source'},
} as const;
const templateNames={ 'zh-CN':{none:'无',deep_read:'精读',review:'综述',evidence:'证据',methods:'方法',gaps:'研究缺口',verify:'验证',synthesis:'综合',reproduce:'复现'},'en-US':{none:'None',deep_read:'Deep read',review:'Review',evidence:'Evidence',methods:'Methods',gaps:'Research gaps',verify:'Verify',synthesis:'Synthesis',reproduce:'Reproduce'}} as const;
const networkNames={'zh-CN':{direct:'直连',system:'系统',explicit:'指定',profile:'模型配置',agent_default:'Agent 默认',application_default:'应用默认',default:'默认'},'en-US':{direct:'Direct',system:'System',explicit:'Explicit',profile:'Profile',agent_default:'Agent default',application_default:'Application default',default:'Default'}} as const;
const roleNames:Record<Lang,Record<AgentRole,string>>={'zh-CN':{coordinator:'协调',executor:'执行',verifier:'验证',writer:'写作',reviewer:'审查',translator:'翻译',assistant:'助手',researcher:'研究'},'en-US':{coordinator:'Coordinator',executor:'Executor',verifier:'Verifier',writer:'Writer',reviewer:'Reviewer',translator:'Translator',assistant:'Assistant',researcher:'Researcher'}};
const fullRoleName=(lang:Lang,role:AgentRole)=>lang==='zh-CN'&&role==='researcher'?'研究器':roleNames[lang][role];
const operationNames:Record<Lang,Record<PolicyOperation,string>>={'zh-CN':{read:'读取',edit:'写入',delete:'删除',execute:'执行',external:'外部',network:'联网'},'en-US':{read:'Read',edit:'Write',delete:'Delete',execute:'Run',external:'External',network:'Network'}};
const modeNames:Record<Lang,Record<PolicyMode,string>>={'zh-CN':{manual:'人工',scoped_auto:'范围内自动',reviewer:'审查器'},'en-US':{manual:'Manual',scoped_auto:'Scoped auto',reviewer:'Reviewer'}};
export interface Fact {cls:string; label?:string; value?:string; source?:string; text?:string; title?:string}
export interface BadgeGroup {source:string; title:string; names:string[]; overflow?:string; extraTitle?:string}
const metric=(label:string,value:string):Fact=>({cls:'agent-setting-metric',label,value});
function el(_name:string,cls:string,text:string):Fact {return {cls,text}}
const compact=(n:number)=>n>=1000000000?(n/1e9).toFixed(2)+'B':n>=1000000?(n/1e6).toFixed(2)+'M':n>=1000?(n/1e3).toFixed(2)+'k':String(n);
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

function sourcedMetric(label:string,value:string,lang:Lang,source?:ModelInformationSource):Fact {
 return {...metric(label,value),source:source?overviewLabels[lang][source]:undefined};
}
function modelBadges(o:AgentModelOverview,lang:Lang):BadgeGroup[]{
 const labels=overviewLabels[lang],acp=o.acpPromptCapabilities;
 const bySource={acp:[] as string[],catalog_reference:[] as string[]};
 if(acp?.image)bySource.acp.push(labels.image);
 if(acp?.audio)bySource.acp.push(labels.audio);
 if(acp?.embeddedContext)bySource.acp.push(labels.embedded);
 for(const key of modelCapabilityKeys){const name=shortCapabilityNames[lang][key];
  if(!name||o.capabilities[key]!==true)continue;
  if(acp&&(key==='image_input'||key==='audio_input'||key==='pdf_input'&&!acp.embeddedContext))continue;
  bySource.catalog_reference.push(name);
 }
 return (['acp','catalog_reference'] as const).flatMap(source=>{
  const names=bySource[source];return !names.length?[]:[{source:source==='acp'?'ACP':labels.reference,title:labels[source],
   names:names.slice(0,6),overflow:names.length>6?'+'+(names.length-6):undefined,extraTitle:labels[source]+': '+names.slice(6).join(' · ')}]
 });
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
function longDecodeRows(v:NonNullable<AgentModelOverview['catalogLongDecode']>,lang:Lang,showDefault:boolean):Fact[]{
 const zh=lang==='zh-CN',rows:Fact[]=[];
 if(showDefault)rows.push(metric(zh?'常规输出 · 目录参考':'Ordinary output · Catalog reference',v.defaultMaxOutputTokens.toLocaleString(lang)+' tokens'));
 rows.push(metric(zh?'长解码条件上限 · 目录参考':'Long-decode conditional ceiling · Catalog reference',v.conditionalMaxOutputTokens.toLocaleString(lang)+' tokens'));
 rows.push(el('small','agent-settings-muted agent-price-condition',v.sharedContextTokens!==undefined
   ?(zh?'输入与生成（含推理消耗）共享 '+v.sharedContextTokens.toLocaleString(lang)+' token 预算；非独立输出配额，ACP 长解码支持未核验。':'Input and generation (including reasoning use) share '+v.sharedContextTokens.toLocaleString(lang)+' tokens; not an independent output allowance. ACP long-decode support unverified.')
   :(zh?'仅为条件上限，ACP 长解码支持未核验。':'Conditional upper bound only; ACP long-decode support unverified.')));
 return rows;
}
function modelOverviewRows(o:AgentModelOverview,lang:Lang):Fact[]{
  const label=overviewLabels[lang],rows:Fact[]=[];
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
export interface Action {source:SettingsSnapshot;command:SettingsCommand}
export interface Choice {label:string;checked:boolean;disabled:boolean;action:Action}
const action=(source:SettingsSnapshot,command:SettingsCommand):Action=>({source,command});
const btn=(label:string, source:SettingsSnapshot, command:SettingsCommand, disabled=false)=>({label,action:action(source,command),disabled});
export function projectProfile(s:SettingsSnapshot,p:AgentProfileRow,selected:ProfileTab,expanded:boolean,busy:boolean){
 const lang=s.locale,t=labels[lang],cap=s.capabilities;
 const overview=p.modelOverview;
 const output=overview?.catalogLongDecode&&overview.maxOutputTokens!==undefined?
 ((overview.maxOutputSource==='catalog_reference'?(lang==='zh-CN'?'默认输出 ':'Default output '):(lang==='zh-CN'?'ACP 输出 ':'ACP output '))+overview.maxOutputTokens.toLocaleString(lang)+(overview.maxOutputSource==='catalog_reference'?(lang==='zh-CN'?'（参考）':' (ref)'):'')):undefined;
 const subtitle=[p.provider,overview?.model??p.model??(p.modelConfigured?t.model+': '+t.configured:undefined),output,p.thinking!==undefined?t.thinking+': '+p.thinking:p.thinkingConfigured?t.thinking+': '+t.configured:undefined].filter(Boolean).join(' · ');
 const roles:Choice[]=[];let facts:Fact[]=[];
 const profile={profileId:p.id,profileRevision:p.revision};
 switch(selected){
 case 'connection':
   if(p.provider)facts.push(metric(t.provider,p.provider));
   if(p.transport)facts.push(metric(t.transport,p.transport));
   facts.push(metric(t.enabled,p.enabled?'✓':'—'));
   if(p.connection){const c=p.connection;facts.push(metric(t.installKind,c.kind==='managed'?t.managed:t.custom),metric(t.timeout,c.timeoutSeconds+' s'),metric(t.cwd,c.workingDirectory==='temporary'?t.temporary:t.configured),metric(t.env,String(c.environmentRefCount)),metric(t.persistentAuth,c.persistentAuth?'✓':'—'));}
   for(const role of agentRoles)roles.push({label:fullRoleName(lang,role),checked:p.roles.includes(role),disabled:!cap.editRoles||busy,
   action:action(s,{kind:'set_role',...profile,role,enabled:!p.roles.includes(role)})});
   break;
 case 'capabilities':
   if(!overview?.model&&(p.model||p.modelConfigured))facts.push(metric(t.model,p.model??t.configured));
   if(p.thinking||p.thinkingConfigured)facts.push(metric(t.thinking,p.thinking??t.configured));
   if(p.contextBudget!==undefined)facts.push({...metric(t.hostBudget,compact(p.contextBudget)),title:overviewLabels[lang].hostNote});
   if(overview)facts.push(...modelOverviewRows(overview,lang));
   facts.push(el('small','agent-settings-muted',lang==='zh-CN'?'目录容量仅供参考；可编辑档位由实际模型提供。':'Reference capacity is read only; available choices come from the active provider.'));
   for(const badge of p.capabilities??[])facts.push(metric(badge,t.available));break;
 case 'tools':if(p.toolCount!==undefined)facts.push(metric(t.tools,String(p.toolCount)));break;
 case 'prompt':if(p.prompt)facts.push(metric(t.template,templateNames[lang][p.prompt.template]),metric(t.customPrompt,p.prompt.customConfigured?t.configured:t.unconfigured));break;
 case 'advanced':
   if(p.policies)facts.push(...Object.entries(p.policies).map(([op,m])=>metric(operationNames[lang][op as PolicyOperation],modeNames[lang][m])));
   if(p.connection)facts.push(metric(t.isolationRequired,p.connection.requireOsIsolation?'✓':'—'),metric(t.isolationAvailable,p.connection.osIsolationAvailable?'✓':'—'));break;
 case 'network':if(p.network)facts.push(metric(t.networkMode,networkNames[lang][p.network.mode]),metric(t.networkSource,networkNames[lang][p.network.source]));break;
 }
 if(!facts.length&&!roles.length)facts=[el('small','agent-settings-muted',t.unavailable)];
 return {source:s,id:p.id,revision:p.revision,name:p.name,subtitle,roleLabel:t.roles,expanded,
  roleNames:p.roles.map(r=>roleNames[lang][r]),badges:(p.capabilities??[]).filter(b=>!(b==='ACP'&&overview?.acpPromptCapabilities)),
  groups:overview?modelBadges(overview,lang):[],disabledText:p.enabled?undefined:t.disabled,tabs:profileTabs.map(key=>({key,label:t[key],active:key===selected})),panelLabel:t[selected],facts,roles,
  buttons:[...(cap.editProfile?[btn(t.edit,s,{kind:'edit_profile',...profile},busy)]:[]),...(cap.deleteProfile?[btn(t.delete,s,{kind:'delete_profile',...profile},busy)]:[])]};
}
export type ProfileView=ReturnType<typeof projectProfile>;
export {fullRoleName,operationNames,modeNames,action,btn};

export function settingsScopeKey(s:SettingsSnapshot):string {
 const v=s.scope;return v?JSON.stringify([v.projectId,v.generation,v.workspaceId??null,v.taskId??null,v.taskRevision??null]):'null';
}
