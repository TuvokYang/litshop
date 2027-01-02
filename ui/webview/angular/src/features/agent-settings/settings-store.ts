import { computed, Injectable, signal } from '@angular/core';
import { Subject } from 'rxjs';
import { decodeAgentSettings, decodeNativeAgentSettingsReadOnlySnapshot, decodeNativeAgentSettingsOwnerSnapshot, matchSettingsIntent, settingsModules, type SettingsSnapshot, type SettingsIntent, type SettingsModule, type PolicyMode } from '../../../../src/agent-settings-contract.js';
import type { AddAgentModalView } from './add-agent-modal';
import { action, btn, fullRoleName, labels, modeNames, operationNames, projectProfile, settingsScopeKey, type Action, type ProfileTab, type ProfileView } from './settings-presentation';

@Injectable()
export class AgentSettingsStore {
  private owner=false;
  private readOnly=false;
  private nativeForm=false;
  private readonly state=signal<SettingsSnapshot|null>(null);
  private readonly expanded=signal<ReadonlySet<string>>(new Set());
  private readonly tabs=signal<ReadonlyMap<string,ProfileTab>>(new Map());
  private readonly adding=signal<SettingsSnapshot|null>(null);
  private readonly module=signal<SettingsModule>('models');
  private readonly busy=signal(false);
  private readonly sent=new Subject<SettingsIntent>();
  readonly requests=this.sent.asObservable();
  private readonly nativeSent=new Subject<{intent:SettingsIntent;activation:Event}>();
  readonly nativeRequests=this.nativeSent.asObservable();
  readonly search=signal('');
  readonly view=computed(()=>{
    const s=this.state(),lang=s?.locale??'zh-CN',t=labels[lang],module=this.module(),busy=this.busy();
    const query=this.search().trim().toLocaleLowerCase(lang);
    const profiles=module==='models'?(s?.profiles??[]).filter(p=>[p.name,p.provider,p.model,p.thinking,...p.roles.map(r=>fullRoleName(lang,r))].some(v=>v?.toLocaleLowerCase(lang).includes(query))).map(p=>projectProfile(s!,p,this.tabs().get(p.id)??'connection',this.expanded().has(p.id),busy)):[];
    const nav=settingsModules.map(key=>({key,label:t[key],active:key===module}));
    const empty=!profiles.length?(s?.profiles===undefined?t.unavailable:s.profiles.length?t.noResults:t.unconfigured):undefined;
    const add=s?.capabilities.addProfile?btn(t.add,s,{kind:'add_profile'},busy):undefined;
    const picker=this.adding(),en=lang==='en-US';
    const names={codex:'Codex',antigravity:'Google Antigravity',gemini:'Gemini CLI',opencode:'OpenCode',custom:en?'Custom program':'手动指定程序'};
    const statuses={found:en?'Detected locally':'本机已发现',missing:en?'Not detected':'未发现',scanning:en?'Detecting…':'检测中…',unsupported:en?'Unsupported':'暂不支持',unavailable:en?'Detection unavailable':'检测不可用',manual:en?'Browse or enter path':'浏览或输入路径'};
    const addAgent:AddAgentModalView|undefined=picker&&picker===s&&s.addAgentChoices?{title:en?'Add Agent':'添加 Agent',cancel:en?'Cancel':'取消',
      rows:s.addAgentChoices.map(row=>({key:row.preset,name:names[row.preset],status:statuses[row.status],action:action(s,{kind:'add_profile_preset',preset:row.preset})}))}:undefined;
    const bindings=s?.roleBindings?.map(r=>({id:r.id,role:fullRoleName(lang,r.role),name:r.name,preferred:r.preferred?t.preferred:undefined,unavailable:r.available?undefined:t.unavailable}));
    const groups=module==='models'||!s?[]:module==='rules'&&this.owner?[]:
     (['global','workspace','task'] as const).filter(level=>level==='global'||level==='workspace'&&s.scope?.workspaceId||level==='task'&&s.scope?.taskId)
      .map(level=>({key:level,label:t[level],rows:(s.resources??[]).filter(r=>r.module===module&&r.level===level).map(r=>{
        const nativeBuiltin=this.owner&&this.nativeForm&&!this.readOnly&&s.nativeGlobalBuiltin===true&&level==='global'&&(module==='skills'||module==='workflows');
        return {key:r.id,label:r.name,checked:r.selected,disabled:busy||(!nativeBuiltin&&(!r.editable||!s.capabilities.editResource)),
          effective:r.effective?t.available:undefined,applied:r.applied?t.applied:undefined,
          action:action(s,nativeBuiltin?{kind:'review_global_builtin',resourceId:r.id,resourceRevision:r.revision,enabled:!r.selected}:
            {kind:'set_resource',resourceId:r.id,resourceRevision:r.revision,level,enabled:!r.selected})};
      })}));
    // Outbound presets are saved names only. Duplicate names are legitimate;
    // do not invent IDs, connections, availability or authorization.
    const mcpManager=module==='mcp'&&this.owner&&this.nativeForm&&!this.readOnly&&s?.nativeMcpManager===true?btn(lang==='zh-CN'?'管理连接':'Manage connections',s,{kind:'open_mcp_manager'},busy):undefined;
    const mcpPresets=module==='mcp'&&s?.mcpPresets!==undefined?{
      rows:s.mcpPresets.map(p=>({name:p.name,status:lang==='zh-CN'?'已保存（外部）':'Saved (outbound)'})),
      empty:t.unconfigured,
    }:undefined;
    const rules=s&&module==='rules'&&this.owner?(['global','research','task'] as const).map(level=>{
      const layer=s.ownerRules?.find(r=>r.level===level),zh=lang==='zh-CN';
      const edit=level==='global'&&layer&&this.nativeForm&&!this.readOnly&&s.nativeGlobalRules===true?
        btn(zh?'编辑':'Edit',s,{kind:'review_global_rules',savedRevision:layer.savedRevision},busy):undefined;
      return {key:level,edit,label:(level==='research'?(zh?'研究':'Research'):t[level])+ (layer?.title?' · '+layer.title:''),
        info:layer?(zh?'已保存版本 ':'Saved revision ')+layer.savedRevision+' · '+(edit?(zh?'全局默认':'Global default'):(zh?'只读':'Read only')):(zh?'未选中或不可读':'Not selected or unavailable'),rules:layer?.rules??[]};
    }):undefined;
    const policy=s?.scope?.workspaceId&&s.workspacePolicy!==undefined?s.workspacePolicy.map(row=>({
      key:row.operation,label:operationNames[lang][row.operation],
      cells:(['inside','outside'] as const).map(scope=>({scope,label:operationNames[lang][row.operation]+' · '+t[scope],checked:row[scope],disabled:busy||!s.capabilities.editWorkspacePolicy||!(scope==='inside'?row.insideEditable:row.outsideEditable),effective:scope==='inside'?row.effectiveInside:row.effectiveOutside,action:action(s,{kind:'set_workspace_policy',operation:row.operation,scope,enabled:!row[scope]})})),
      mode:row.mode?{value:row.mode,label:operationNames[lang][row.operation]+' · '+t.mode,disabled:busy||!s.capabilities.editWorkspacePolicy||!row.allowedModes?.length,
       options:[...new Set([...(row.allowedModes??[]),row.mode])].map(value=>({value,label:modeNames[lang][value],disabled:value==='reviewer'&&row.reviewerAvailable!==true})),source:s,operation:row.operation}:undefined,
    })):undefined;
    const pending=s?.pending?{title:s.pending.title,target:s.pending.target,description:s.pending.description,category:operationNames[lang][s.pending.operation]+' · '+t[s.pending.scope],options:s.pending.options.map(o=>btn(o.label,s,{kind:'answer_permission',reviewId:s.pending!.id,reviewRevision:s.pending!.revision,optionId:o.id},busy||!s.capabilities.reviewPending))}:undefined;
    return {lang,t,module,nav,profiles,empty,add,addAgent,bindings,groups,mcpPresets,mcpManager,rules,policy,searchIcon:'icons/search.svg',addIcon:'icons/model-add.svg',showPolicy:!!s?.scope?.workspaceId,pending};
  });
  setOwner(trusted:boolean,readOnly=false,nativeForm=false):void{
    if(trusted!==this.owner||readOnly!==this.readOnly||nativeForm!==this.nativeForm){this.owner=trusted;this.readOnly=readOnly;this.nativeForm=nativeForm;this.clear();}
  }
  accept(raw:unknown):boolean{
    const n=this.readOnly?(this.owner?decodeNativeAgentSettingsReadOnlySnapshot(raw):undefined):this.nativeForm?(this.owner?decodeNativeAgentSettingsOwnerSnapshot(raw):undefined):decodeAgentSettings(raw,this.owner),p=this.state();
    if(!n){this.clear();return false;}
    if(p?.viewId===n.viewId&&n.revision<=p.revision)return false;
    if(p&&settingsScopeKey(p)!==settingsScopeKey(n))this.clear();
    const ids=new Set(n.profiles?.map(profile=>profile.id));
    this.expanded.update(values=>new Set([...values].filter(id=>ids.has(id))));
    this.tabs.update(values=>new Map([...values].filter(([id])=>ids.has(id))));
    this.adding.set(null);this.busy.set(false);this.state.set(n);return true;
  }
  clear():void{this.adding.set(null);this.state.set(null);this.expanded.set(new Set());this.tabs.set(new Map());this.search.set('');this.busy.set(false);}
  reviewEnded():void{this.busy.set(false);}
  selectModule(module:SettingsModule):void{this.adding.set(null);this.module.set(module);}
  openAdd(a:Action,activation:Event):void{
    const s=this.state();if(!s||a.source!==s||!this.owner||this.readOnly||this.busy()||!s.capabilities.addProfile)return;
    if(this.nativeForm&&s.addAgentChoices){this.adding.set(s);return;}
    this.dispatch(a,activation);
  }
  dismissAdd():void{this.adding.set(null);}
  chooseAdd(row:{action:Action;activation:Event}):void{
    if(!this.nativeForm||this.adding()!==this.state()||row.action.command.kind!=='add_profile_preset')return;
    this.dispatch(row.action,row.activation);
    if(this.busy())this.adding.set(null);
  }
  toggle(profile:ProfileView,open:boolean):void{
    if(profile.source!==this.state())return;
    this.expanded.update(values=>{const next=new Set(values);if(open)next.add(profile.id);else next.delete(profile.id);return next;});
  }
  selectTab(profile:ProfileView,tab:ProfileTab):void{if(profile.source===this.state())this.tabs.update(values=>new Map(values).set(profile.id,tab));}
  navigateTabs(profile:ProfileView,event:KeyboardEvent,controls:readonly HTMLButtonElement[]):void {
    if(profile.source!==this.state())return;
    const at=controls.findIndex(control=>control===event.target);
    if(at<0)return;
    let next:number;
    switch(event.key){
      case 'ArrowLeft':next=(at+controls.length-1)%controls.length;break;
      case 'ArrowRight':next=(at+1)%controls.length;break;
      case 'Home':next=0;break;
      case 'End':next=controls.length-1;break;
      default:return;
    }
    const tab=profile.tabs[next];if(!tab)return;
    event.preventDefault();
    this.selectTab(profile,tab.key);controls[next]?.focus();
  }
  dispatch(a:Action,activation?:Event):void{
    const s=this.state();if(!s||!this.owner||this.readOnly||this.busy()||a.source!==s)return;
    // Native form opening may only originate in an actual trusted UI
    // activation. The ordinary VS Code settings review output is unchanged.
    if(this.nativeForm&&!(activation instanceof Event&&activation.type==='click'&&activation.isTrusted===true))return;
    if(a.command.kind==='add_profile_preset'&&(!this.nativeForm||this.adding()!==s))return;
    const intent:SettingsIntent={version:1,type:'agent.settings.review',viewId:s.viewId,expectedRevision:s.revision,scope:s.scope,requestId:crypto.randomUUID(),command:a.command};
    const command=matchSettingsIntent(s,intent,true,this.nativeForm);if(!command)return;
    this.busy.set(true);
    if(this.nativeForm)this.nativeSent.next({intent:{...intent,command},activation:activation!});
    else this.sent.next({...intent,command});
  }
  setPolicyMode(mode:{source:SettingsSnapshot;operation:NonNullable<SettingsSnapshot['workspacePolicy']>[number]['operation']},value:string):void{
    this.dispatch(action(mode.source,{kind:'set_policy_mode',operation:mode.operation,mode:value as PolicyMode}));
  }
}
