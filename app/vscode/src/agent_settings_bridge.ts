import {decodeAgentSettings,matchSettingsIntent,type SettingsSnapshot,type OwnerRuleLayer} from '../../../ui/webview/src/agent-settings-contract';
import {settingsProjection,type NativeAgentSettingsClient} from './agent_settings_native';
import type {AgentSettingsProfiles} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
/** A distinct local native panel protocol; never attached to the ordinary
 * research Webview or preview HTTP host. Only Role edits have an actual
 * native owner RPC in this revision. All other menus remain unavailable. */
export type AgentSettingsPanelMessage=
 |{version:1;type:'agent.settings.snapshot';snapshot:SettingsSnapshot}
 |{version:1;type:'agent.settings.clear'}
 |{version:1;type:'agent.settings.review-ended'};
const record=(x:unknown):x is Record<string,unknown>=>!!x&&typeof x==='object'&&!Array.isArray(x);
const ready=(v:unknown)=>record(v)&&Object.keys(v).sort().join('|')==='type|version'&&v.type==='agent.settings.ready'&&v.version===1;
export class NativeAgentSettingsBridge{
  private snapshot?:SettingsSnapshot;
  private issued?:AgentSettingsProfiles;
  private revision=0;
  private busy=false;
  private closed=false;
  private ready=false;
  private requests=new Set<string>();
  private scopedGeneration=0;
  constructor(private readonly client:Pick<NativeAgentSettingsClient,'list'|'changeRole'|'isClosed'|'canReview'>&Partial<Pick<NativeAgentSettingsClient,'readOwnerRules'>>,
      private readonly locale:'zh-CN'|'en-US',private readonly post:(value:AgentSettingsPanelMessage)=>void,private readonly notify:(message:'unavailable'|'committed-refresh-failed'|'review-failed')=>void,private readonly readScopedRules?:()=>Promise<OwnerRuleLayer[]>){}
  private async publish(value:AgentSettingsProfiles){
    if(this.closed||this.client.isClosed)return;
    const projected=settingsProjection(value,value.settingsSession,this.client.canReview,++this.revision,this.locale);
    // The local private owner lanes can read saved Rules. Failure/absence of
    // a scoped reader is not an empty saved layer or an edit grant.
    const ownerRules:OwnerRuleLayer[]=[];
    try{const global=await this.client.readOwnerRules?.();if(global)ownerRules.push(global)}catch{/* unavailable */}
    if(this.closed||this.client.isClosed)return;
    const scopedGeneration=this.scopedGeneration;
    try{const scoped=await this.readScopedRules?.();if(scoped&&scopedGeneration===this.scopedGeneration)ownerRules.push(...scoped.filter(r=>r.level!=='global'))}catch{/* unavailable */}
    if(this.closed||this.client.isClosed)return;
    if(ownerRules.length)projected.ownerRules=ownerRules;

    const validated=decodeAgentSettings(projected,true);
    if(!validated)throw Error('Invalid owner settings projection');
    this.issued=value;this.snapshot=validated;this.post({version:1,type:'agent.settings.snapshot',snapshot:validated});
  }
  async receive(raw:unknown):Promise<boolean>{
    if(this.closed||this.client.isClosed||this.busy)return false;
    if(ready(raw)&&!this.ready){
      this.ready=true;this.busy=true;
      try{await this.publish(await this.client.list());return true;}catch{this.clear();if(!this.closed)this.notify('unavailable');return false;}finally{this.busy=false}
    }
    const s=this.snapshot,view=this.issued;
    if(!s||!view||!record(raw)||typeof raw.requestId!=='string'||this.requests.has(raw.requestId)||this.requests.size>=512)return false;
    const command=matchSettingsIntent(s,raw,true);
    if(!command||command.kind!=='set_role')return false;
    this.requests.add(raw.requestId);this.busy=true;this.snapshot=undefined;this.issued=undefined;
    let committed=false;
    try{
      const result=await this.client.changeRole(view,command.profileId,command.profileRevision,command.role,command.enabled);
      committed=result.applied;
      if(!this.closed){
        // Refresh only read metadata if post-commit view unavailable. Never
        // repeat a mutation after denial, timeout, disconnect or ambiguity.
        await this.publish(result.snapshot??await this.client.list());
      }
      return true;
    }catch{
      if(!this.closed&& !this.client.isClosed){
        try{await this.publish(await this.client.list());}
        catch{this.clear()}
      }else this.clear();
      if(!this.closed)this.notify(committed?'committed-refresh-failed':'review-failed');return false;
    }finally{this.busy=false;if(!this.closed)this.post({version:1,type:'agent.settings.review-ended'})}
  }
  /** Switching/closing a research actor clears its saved-scope snapshot.
   * An independent global owner view and exact role-review witness remain. */
  invalidateScopedRules(){
    this.scopedGeneration++;
    const s=this.snapshot;if(this.closed||!s?.ownerRules?.some(r=>r.level!=='global'))return;
    const next=decodeAgentSettings({...s,ownerRules:s.ownerRules.filter(r=>r.level==='global')},true);
    if(next){this.snapshot=next;this.post({version:1,type:'agent.settings.snapshot',snapshot:next})}
  }
  async refreshScopedRules(){
    const s=this.snapshot;if(this.closed||this.busy||!s||!this.readScopedRules)return;
    const generation=++this.scopedGeneration;
    try{
      const scoped=await this.readScopedRules();
      if(this.closed||this.busy||this.snapshot!==s||this.scopedGeneration!==generation)return;
      const ownerRules=[...(s.ownerRules??[]).filter(r=>r.level==='global'),...scoped.filter(r=>r.level!=='global')];
      const next=decodeAgentSettings({...s,ownerRules},true);
      if(next){this.snapshot=next;this.post({version:1,type:'agent.settings.snapshot',snapshot:next})}
    }catch{/* retain no new scope proof; never substitute a different layer */}
  }
  private clear(){this.snapshot=undefined;this.issued=undefined;if(!this.closed)this.post({version:1,type:'agent.settings.clear'})}
  dispose(){this.clear();this.closed=true;this.requests.clear()}
}
