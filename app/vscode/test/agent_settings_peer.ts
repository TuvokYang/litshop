// Synthetic framed peer for transport regression only; not production model
// execution, not packaged in VSIX, and never used by the browser preview.
import {readFileSync} from 'node:fs';
import path from 'node:path';
import {create,toBinary} from '@bufbuild/protobuf';
import {AgentSettingsProfilesSchema,ChangeAgentSettingsRoleSchema,AgentSettingsRole,AgentSettingsTransport,AgentSettingsApprovalMode,AgentModelInformationSource,type ChangeAgentSettingsRole,type Frame} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {encode,FrameDecoder,MAX_FRAME} from '../src/rpc';
const session='11111111-1111-4111-8111-111111111111',reviewId='22222222-2222-4222-8222-222222222222';
const configIndex=process.argv.indexOf('--agent-settings-root'),root=configIndex>=0?process.argv[configIndex+1]:undefined;
const mode=root?readFileSync(path.join(root,'fixture-mode'),'utf8'):'ordinary';
const allow=process.argv.includes('--agent-role-writes');
let view=0,revision=1n,hostId=0n;
const roles=new Set([AgentSettingsRole.COORDINATOR,AgentSettingsRole.EXECUTOR,AgentSettingsRole.VERIFIER,AgentSettingsRole.WRITER,AgentSettingsRole.REVIEWER,AgentSettingsRole.TRANSLATOR,AgentSettingsRole.ASSISTANT,AgentSettingsRole.RESEARCHER]);
let pending:{id:bigint;request:ChangeAgentSettingsRole}|undefined;
const same=(a:ChangeAgentSettingsRole,b:ChangeAgentSettingsRole)=>Buffer.from(toBinary(ChangeAgentSettingsRoleSchema,a)).equals(Buffer.from(toBinary(ChangeAgentSettingsRoleSchema,b)));
const rows=()=>create(AgentSettingsProfilesSchema,{settingsSession:session,viewId:'33333333-3333-4333-8333-'+String(++view).padStart(12,'0'),roleReviewAvailable:allow,profiles:[{id:'synthetic',revision,name:'Synthetic native profile',enabled:true,roles:[...roles],contextBudget:128000,modelOverview:{source:AgentModelInformationSource.CATALOG_REFERENCE,model:"gpt-5",contextWindow:200000n,contextSource:AgentModelInformationSource.CATALOG_REFERENCE,maxOutputTokens:32000n,maxOutputSource:AgentModelInformationSource.CATALOG_REFERENCE,capabilities:{image_input:true,audio_input:false,web_search:true,video_output:false},capabilitySource:AgentModelInformationSource.CATALOG_REFERENCE},transport:AgentSettingsTransport.NATIVE,toolCount:0,edit:AgentSettingsApprovalMode.MANUAL,delete:AgentSettingsApprovalMode.MANUAL,execute:AgentSettingsApprovalMode.MANUAL,external:AgentSettingsApprovalMode.MANUAL}]});
let current=rows();
function handle(frame:Frame){
 if(frame.direction.case==='applicationRequest'){
  const {requestId,method}=frame.direction.value;
  if(method.case==='initialize')process.stdout.write(encode({direction:{case:'applicationResponse',value:{requestId,result:{case:'capabilities',value:{protocolVersion:1,libraryRead:true,maxFrameBytes:MAX_FRAME,maxPage:64,agentSettingsOwner:true,agentSettingsSession:session,agentRoleReview:allow}}}}}));
  else if(method.case==='listAgentSettingsProfiles'){current=rows();process.stdout.write(encode({direction:{case:'applicationResponse',value:{requestId,result:{case:'agentSettingsProfiles',value:current}}}}))}
  else if(method.case==='changeAgentSettingsRole'){
   pending={id:requestId,request:method.value};
   const echoed=mode==='forged'?{...method.value,role:AgentSettingsRole.REVIEWER}:method.value;
   process.stdout.write(encode({direction:{case:'hostRequest',value:{requestId:++hostId,method:{case:'reviewAgentSettingsRole',value:{reviewId,requested:echoed,profileName:'Synthetic native profile',oldEnabled:roles.has(method.value.role)}}}}}));
  }else throw Error('Unexpected synthetic request');
 } else if(frame.direction.case==='hostResponse'&&pending){
  const value=frame.direction.value.result;
  if(value.case!=='agentSettingsRoleDecision'||!value.value.requested||value.value.reviewId!==reviewId||!same(value.value.requested,pending.request))throw Error('Wrong synthetic owner decision');
  if(value.value.approved){revision++;if(pending.request.enabled)roles.add(pending.request.role);else roles.delete(pending.request.role)}
  current=rows();process.stdout.write(encode({direction:{case:'applicationResponse',value:{requestId:pending.id,result:{case:'agentSettingsRoleResult',value:{applied:value.value.approved,snapshot:current}}}}}));pending=undefined;
 }else throw Error('Unexpected synthetic direction');
}
const decoder=new FrameDecoder(handle);process.stdin.on('data',c=>decoder.feed(c));process.stdin.once('end',()=>process.exit(0));
