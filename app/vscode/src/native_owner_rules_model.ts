//! Exact owner-only saved Rules projection. This text is never a tool result,
//! browser HTTP payload, authority token or active-prompt applied claim.
import {toBinary} from '@bufbuild/protobuf';
import {NativeOwnerRuleScopeSchema,NativeOwnerRuleLevel,NativeResearchScopeSchema,NativeResearchTarget,type NativeResearchScope,type NativeResearchStatus,type NativeOwnerRuleScope,type NativeOwnerRulesView} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {validOwnerRuleText,type OwnerRuleLayer} from '../../../ui/webview/src/agent-settings-contract';
const levels={ [NativeOwnerRuleLevel.GLOBAL]:'global',[NativeOwnerRuleLevel.RESEARCH]:'research',[NativeOwnerRuleLevel.TASK]:'task'} as const;
const uuid=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(v);
const pos=(n:unknown):n is bigint=>typeof n==='bigint'&&n>0n&&n<=18446744073709551615n;
export function projectNativeOwnerRules(expected:NativeOwnerRuleScope,v:NativeOwnerRulesView,title?:string):OwnerRuleLayer{
 const level=levels[expected.level as 1|2|3],hasProject=uuid(expected.projectId)&&pos(expected.projectGeneration),noProject=expected.projectId===undefined&&expected.projectGeneration===undefined,hasTask=uuid(expected.taskId)&&pos(expected.taskRevision),noTask=expected.taskId===undefined&&expected.taskRevision===undefined;
 if(!level||!uuid(expected.ownerSession)||(level==='global'?!noProject||!noTask:level==='research'?!hasProject||!noTask:!hasProject||!hasTask)||!v.scope||!Buffer.from(toBinary(NativeOwnerRuleScopeSchema,expected)).equals(Buffer.from(toBinary(NativeOwnerRuleScopeSchema,v.scope)))||v.savedRevision<0n||v.savedRevision>18446744073709551615n||v.rules.length>8||!v.rules.every(validOwnerRuleText)||v.savedRevision===0n&&v.rules.length)throw Error('Exact owner Rules projection changed');
 // A native already-selected title is orientation only, not identity. Keep
 // raw UUIDs or owner tokens entirely out of the rendered projection.
 const safeTitle=title&&title!==expected.projectId&&title!==expected.taskId&&title.trim()&&Buffer.byteLength(title)<=256&&!/[\p{Cc}\p{Cs}]/u.test(title)?title:undefined;
 return {level,savedRevision:v.savedRevision.toString(),...(level!=='global'&&safeTitle?{title:safeTitle}:{}),rules:[...v.rules]};
}

/** Coordinator task identity comes only from the exact native status when a
 * retained Coordinator progress row exists. The disconnected schedule
 * revision alone has no task identity. Never reuse a manual chat revision. */
export function mainTaskRulesWitness(expected:NativeResearchScope,status:NativeResearchStatus|undefined):{taskId:string;taskRevision:bigint}|undefined{
 if(expected.target!==NativeResearchTarget.MAIN||expected.taskId!==undefined||expected.taskRevision!==undefined||!uuid(expected.ownerSession)||!uuid(expected.projectId)||!pos(expected.projectGeneration)||!status?.scope||!Buffer.from(toBinary(NativeResearchScopeSchema,expected)).equals(Buffer.from(toBinary(NativeResearchScopeSchema,status.scope)))||!uuid(status.conversationId)||!pos(status.revision))return;
 return {taskId:status.conversationId,taskRevision:status.revision};
}
