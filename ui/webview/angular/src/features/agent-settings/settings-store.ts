import { computed, Injectable, signal } from '@angular/core';
import { Subject } from 'rxjs';
import { decodeAgentSettings, decodeNativeAgentSettingsReadOnlySnapshot, decodeNativeAgentSettingsOwnerSnapshot, matchSettingsIntent, settingsModules, type SettingsSnapshot, type SettingsIntent, type SettingsModule, type PolicyMode } from '../../../../src/agent-settings-contract.js';
import { action, btn, fullRoleName, labels, modeNames, operationNames, projectProfile, settingsScopeKey, type Action, type ProfileTab, type ProfileView } from './settings-presentation';

@Injectable()
export class AgentSettingsStore {
  private owner=false;
  private readOnly=false;
  private nativeForm=false;
  private readonly state=signal<SettingsSnapshot|null>(null);
  private readonly expanded=signal<ReadonlySet<string>>(new Set());
  private readonly tabs=signal<ReadonlyMap<string,ProfileTab>>(new Map());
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
    const bindings=s?.roleBindings?.map(r=>({id:r.id,role:fullRoleName(lang,r.role),name:r.name,preferred:r.preferred?t.preferred:undefined,unavailable:r.available?undefined:t.unavailable}));
    const groups=module==='models'||!s?[]:module==='rules'&&this.owner?[]:
     (['global','workspace','task'] as const).filter(level=>level==='global'||level==='workspace'&&s.scope?.workspaceId||level==='task'&&s.scope?.taskId)
      .map(level=>({key:level,label:t[level],rows:(s.resources??[]).filter(r=>r.module===module&&r.level===level).map(r=>({
        key:r.id,label:r.name,checked:r.selected,disabled:busy||!r.editable||!s.capabilities.editResource,effective:r.effective?t.available:undefined,applied:r.applied?t.applied:undefined,
        action:action(s,{kind:'set_resource',resourceId:r.id,resourceRevision:r.revision,level,enabled:!r.selected})}))}));
    // Outbound presets are saved names only. Duplicate names are legitimate;
    // do not invent IDs, connections, availability or authorization.
    const mcpPresets=module==='mcp'&&s?.mcpPresets!==undefined?{
      rows:s.mcpPresets.map(p=>({name:p.name,status:lang==='zh-CN'?'已保存（外部）':'Saved (outbound)'})),
      empty:t.unconfigured,
    }:undefined;
    const rules=s&&module==='rules'&&this.owner?(['global','research','task'] as const).map(level=>{
      const layer=s.ownerRules?.find(r=>r.level===level),zh=lang==='zh-CN';
      return {key:level,label:(level==='research'?(zh?'研究':'Research'):t[level])+ (layer?.title?' · '+layer.title:''),
        info:layer?(zh?'已保存版本 ':'Saved revision ')+layer.savedRevision+' · '+(zh?'只读':'Read only'):(zh?'未选中或不可读':'Not selected or unavailable'),rules:layer?.rules??[]};
    }):undefined;
    const policy=s?.scope?.workspaceId&&s.workspacePolicy!==undefined?s.workspacePolicy.map(row=>({
      key:row.operation,label:operationNames[lang][row.operation],
      cells:(['inside','outside'] as const).map(scope=>({scope,label:operationNames[lang][row.operation]+' · '+t[scope],checked:row[scope],disabled:busy||!s.capabilities.editWorkspacePolicy||!(scope==='inside'?row.insideEditable:row.outsideEditable),effective:scope==='inside'?row.effectiveInside:row.effectiveOutside,action:action(s,{kind:'set_workspace_policy',operation:row.operation,scope,enabled:!row[scope]})})),
      mode:row.mode?{value:row.mode,label:operationNames[lang][row.operation]+' · '+t.mode,disabled:busy||!s.capabilities.editWorkspacePolicy||!row.allowedModes?.length,
       options:[...new Set([...(row.allowedModes??[]),row.mode])].map(value=>({value,label:modeNames[lang][value],disabled:value==='reviewer'&&row.reviewerAvailable!==true})),source:s,operation:row.operation}:undefined,
    })):undefined;
    const pending=s?.pending?{title:s.pending.title,target:s.pending.target,description:s.pending.description,category:operationNames[lang][s.pending.operation]+' · '+t[s.pending.scope],options:s.pending.options.map(o=>btn(o.label,s,{kind:'answer_permission',reviewId:s.pending!.id,reviewRevision:s.pending!.revision,optionId:o.id},busy||!s.capabilities.reviewPending))}:undefined;
    return {lang,t,module,nav,profiles,empty,add,bindings,groups,mcpPresets,rules,policy,searchIcon:'icons/search.svg',addIcon:'icons/model-add.svg',showPolicy:!!s?.scope?.workspaceId,pending};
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
    this.busy.set(false);this.state.set(n);return true;
  }
  clear():void{this.state.set(null);this.expanded.set(new Set());this.tabs.set(new Map());this.search.set('');this.busy.set(false);}
  reviewEnded():void{this.busy.set(false);}
  selectModule(module:SettingsModule):void{this.module.set(module);}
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
    const intent:SettingsIntent={version:1,type:'agent.settings.review',viewId:s.viewId,expectedRevision:s.revision,scope:s.scope,requestId:crypto.randomUUID(),command:a.command};
    const command=matchSettingsIntent(s,intent,true);if(!command)return;
    this.busy.set(true);
    if(this.nativeForm)this.nativeSent.next({intent:{...intent,command},activation:activation!});
    else this.sent.next({...intent,command});
  }
  setPolicyMode(mode:{source:SettingsSnapshot;operation:NonNullable<SettingsSnapshot['workspacePolicy']>[number]['operation']},value:string):void{
    this.dispatch(action(mode.source,{kind:'set_policy_mode',operation:mode.operation,mode:value as PolicyMode}));
  }
}
