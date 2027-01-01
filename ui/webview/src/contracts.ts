// Presentation/intent contract, not an RPC or a grant. Host is authoritative.
export type Role='coordinator'|'executor'|'verifier'|'writer'|'reviewer'|'researcher';
export type TodoState='pending'|'running'|'done'|'invalidated'|'failed';
export type QueueWhen='next_turn'|'after_completion';
export type PermissionMode='manual'|'scoped_auto'|'reviewer';
export type Operation='read'|'edit'|'delete'|'execute'|'external'|'network';
export interface WorkspaceFileRef { workspaceId:string; generation:number; relativePath:string; sha256?:string }
// Verified committed mutation receipt plus a scoped presentation capability.
// This is neither a local path nor a provider-supplied link; native host owns
// opening/displaying the exact bytes. Action "open" is always read-only.
export type ArtifactKind='source'|'pdf'|'image'|'svg'|'html';
export type ArtifactAction='open'|'preview';
export interface ArtifactRef {projectId:string;receiptId:string;file:WorkspaceFileRef&{sha256:string};kind:ArtifactKind;documentHandle?:string;actions:ArtifactAction[]}
export type ArtifactCapabilities=Partial<Record<ArtifactKind,ArtifactAction[]>>;
export type TaskState='pending'|'claimed'|'running'|'completed'|'failed'|'cancelled'|'interrupted'|'invalidated';
export interface ProgressCounts {done:number;total:number}
export interface EffectiveWork {coverage:'unknown'|'partial';measuredMs?:number;observedIntervals:number;clockEpochs:number;agentTimeUnknown:boolean}
export interface ProgressTimes {createdMs?:number;updatedMs?:number;claimedMs?:number;startedMs?:number;endedMs?:number;invalidatedMs?:number;attemptCount?:number}
/** Cumulative recorded evidence, not full provider/Agent totals. */
export interface ObservedExecution {
  coverage:'observed_only'; startedAttempts:number; recordedAttempts:number;
  archivedPhysicalStarts:number; linkedPhysicalTurns:number;
  providerTurns:number; observedCallTurns:number; unreportedTurns:number;
  read?:number;write?:number;readCache?:number;writeCache?:number;inputTotal?:number;
  observedModelCalls?:number;providerToolCalls?:number;nativeToolCalls?:number;distinctObservedToolCalls?:number;toolRounds?:number;
  linkedWallMs?:number;averageWallTps?:number;peakReportedTps?:number;observedWallRpm?:number;cacheHitPercent?:number;
}
export interface RecordedTurn {attemptId:string;turn:number;startedMs:number;endedMs:number;outcome:'completed'|'cancelled'|'failed'|'interrupted'|'cancelled_before_dispatch';tokenBasis:'provider_turn'|'observed_model_calls'|'legacy_response_unknown_scope'|'unreported';observedModelCalls:number;elapsedMs:number;stats?:Statistics;inputTotal?:number;providerTools?:ToolCounts;nativeTools?:ToolCounts;toolCountsTruncated?:boolean}
export interface ToolCounts {started:number;completed:number;failed:number;denied:number;unresolved:number}
export interface ActualAgent {name:string;role?:Role;roleName?:string;graphRevision?:string}
export interface GraphPinSummary {projectGeneration:string;graphRevision:string}
export interface GraphProposalSummary {sequence:string;sourceTurn:string;baseRevision:string;editCount:number;pinCount:number}
export interface GraphControlSummary {savedRevision?:string;savedGeneration?:string;savedGrant:boolean;topology:boolean;taskRules:boolean;roleTemplate:boolean;maxPins?:number;childRoles:Role[];pendingProposals:GraphProposalSummary[]}
/** Display-only exact owner assignment, never a launch or profile grant.
 * All provenance revisions remain canonical uint64 decimal strings. */
export interface AssignedRole {projectId:string;projectGeneration:string;taskId:string;taskRevision:string;bindingId:string;bindingRevision:string;profileId:string;profileRevision:string;role:Role;name:string}
export interface CommittedSummarySource {projectId:string;projectGeneration:string;taskId:string;taskRevision:string;sourceRevision:string;attemptId:string}
export interface CommittedSummary {source:CommittedSummarySource;profile:{profileId:string;profileRevision:string};title:string;overview:string;committedAtMs:number;legacyText:boolean}
/** Only a replay-proven first committed descriptor establishes a permanent
 * display title. A fresh or legacy overview alone is never that receipt.
 * The authored task title remains intact even across retries. */
export function validPermanentTaskTitle(title:unknown):title is string{
  return typeof title==='string'&&title.trim()===title&&Array.from(title).length>0&&Array.from(title).length<=16&&!/[\p{Cc}\p{Cs}]/u.test(title);
}
export function taskDisplayTitle(authored:string,permanentTitle?:string):string{
  return validPermanentTaskTitle(permanentTitle)?permanentTitle:authored;
}
interface TaskMetadata {permanentTitle?:string;graphPin?:GraphPinSummary;taskRevision?:string;lastAttemptId?:string;assignedRole?:AssignedRole;committedSummary?:CommittedSummary}

export interface ProgressTaskRow extends TaskMetadata {id:string;title:string;status:TaskState;parentId?:string;todoCounts:ProgressCounts;times?:ProgressTimes;effectiveWork?:EffectiveWork;execution?:ObservedExecution;latestTurn?:RecordedTurn;actualAgent?:ActualAgent;dependencies?:string[];blockedBy?:string[];resultUsable?:boolean}
export interface ProgressAttemptRow {id:string;status:TaskState;times:ProgressTimes;actualAgent?:ActualAgent;effectiveWork?:EffectiveWork;execution?:ObservedExecution;latestTurn?:RecordedTurn}
export interface ReadProgress extends TaskMetadata {canReadEvidence?:boolean;graphControl?:GraphControlSummary;projectGeneration?:string;selection:'project'|'task';projectTitle:string;taskCounts:ProgressCounts;todoCounts:ProgressCounts;transcriptAvailable:boolean;tasks?:ProgressTaskRow[];attempts?:ProgressAttemptRow[];canSelectTask?:boolean;hasMoreTodos?:boolean;hasMoreTasks?:boolean;hasMoreAttempts?:boolean;times?:ProgressTimes;effectiveWork?:EffectiveWork;execution?:ObservedExecution;latestTurn?:RecordedTurn;actualAgent?:ActualAgent}
export interface TodoRow { id:string; title:string; status:TodoState; startMs?:number; endMs?:number; invalidatedMs?:number; effectiveWork?:EffectiveWork; elapsedMs?:number; toolCalls?:number; rounds?:number; reason?:string }
export interface ConversationItem { id:string; kind:'user'|'coordinator_input'|'assistant'|'api_result'|'report'|'tool'; text:string; role?:Role; file?:WorkspaceFileRef; artifacts?:ArtifactRef[] }
export interface ContextUsage { used:number; size:number; systemPrompt?:number; conversation?:number; tools?:number; mcp?:number }
export interface Statistics { read?:number; write?:number; readCache?:number; writeCache?:number; rounds?:number; toolCalls?:number; averageTps?:number; currentTps?:number; peakTps?:number; cacheHitPercent?:number; rpm?:number; context?:ContextUsage; quotaRemainingPercent?:number; balance?:{amount:number; currency:string} }
export interface Choice { id:string; label:string }
export interface ChoiceGroup { currentId?:string; choices:Choice[]; selectable?:boolean }
export interface PermissionPolicy { mode:PermissionMode; allowedModes:PermissionMode[]; rows:{ operation:Operation; inside:boolean; outside:boolean; editable:boolean }[] }
export interface PendingPermission { id:string; title:string; description?:string; options:{id:string; label:string}[] }
export interface QueueEntry { id:string; text:string; when:QueueWhen }
export interface ResearchSnapshot {
  projectId:string; taskId:string; revision:number; locale?:'zh-CN'|'en-US'; taskTitle:string; taskPrompt?:string; summary?:{title:string;overview:string;committedAtMs:number};
  role?:Role; status:TaskState; progress?:ReadProgress; todos:TodoRow[]; messages:ConversationItem[];
  canSend:boolean; canStop:boolean; canAttach:boolean; canVoice?:boolean; voiceActive?:boolean; contextChoices?:Choice[]; contexts?:Choice[]; queueModes:QueueWhen[]; queue:QueueEntry[]; attachments:WorkspaceFileRef[];
  agents?:ChoiceGroup; models?:ChoiceGroup; thinking?:ChoiceGroup; policy?:PermissionPolicy; pendingPermission?:PendingPermission; stats?:Statistics;
  submissionResult?:{requestId:string; accepted:boolean};
  artifacts?:ArtifactRef[]; artifactCapabilities?:ArtifactCapabilities;
}
export type Command=
 | {kind:'submit'; text:string; when?:QueueWhen}
 | {kind:'select_task';taskId:string}
 | {kind:'stop'}
 | {kind:'pick_attachment'}
 | {kind:'voice_input'}
 | {kind:'add_context';id:string}
 | {kind:'remove_context';id:string}
 | {kind:'remove_attachment'; file:WorkspaceFileRef}
 | {kind:'open_artifact'; artifact:ArtifactRef; mode:ArtifactAction}
 | {kind:'choose'; field:'agent'|'model'|'thinking'; id:string}
 | {kind:'set_mode'; mode:PermissionMode}
 | {kind:'set_policy'; operation:Operation; scope:'inside'|'outside'; enabled:boolean}
 | {kind:'answer_permission'; requestId:string; optionId:string}
 | {kind:'remove_queue'; entryId:string};
export interface CommandEnvelope { version:1; type:'research.intent'; projectId:string; taskId:string; expectedRevision:number; requestId:string; command:Command }
export interface ResearchHost { send(intent:CommandEnvelope):void }
export type HostMessage={version:1;type:'research.snapshot';snapshot:ResearchSnapshot}|{version:1;type:'research.clear'};
const isRecord=(v:unknown):v is Record<string,unknown> => !!v&&typeof v==='object'&&!Array.isArray(v);
const validText=(v:unknown,limit=65536):v is string=>typeof v==='string'&&v.length<=limit&&!v.includes('\0');
const id=(v:unknown):v is string=>typeof v==='string'&&/^[A-Za-z0-9_.:-]{1,128}$/.test(v);
// New durable metadata uses exact canonical project/task/attempt/binding UUIDs.
// Existing generic presentation ids remain compatible elsewhere.
export const metadataUuid=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(v);
export const metadataProfileId=(v:unknown):v is string=>typeof v==='string'&&/^[A-Za-z0-9_-]{1,64}$/.test(v);
export const metadataRevision=(v:unknown):v is string=>typeof v==='string'&&/^[1-9][0-9]{0,19}$/.test(v)&&BigInt(v)<=18446744073709551615n;
export function metadataText(v:unknown,maxBytes:number,multiline=false):v is string{
  if(typeof v!=='string'||!v.trim()||v.length>maxBytes||/[\uD800-\uDFFF]/u.test(v))return false;
  // Match the existing Rust journal's UTF-8 bounds/control-character rules.
  if(/\p{Cc}/u.test(multiline?v.replace(/\n/g,''):v))return false;
  return new TextEncoder().encode(v).length<=maxBytes;
}
/** Older legal summaries have wider byte limits than new 16/128-scalar
 * generation. Mark them, preserving the exact historical text. */
export const legacySummaryText=(title:string,overview:string)=>[...title].length>16||[...overview].length>128;

const uint=(v:unknown):v is number=>typeof v==='number'&&Number.isSafeInteger(v)&&v>=0;
const finite=(v:unknown):v is number=>typeof v==='number'&&Number.isFinite(v)&&v>=0;
const opt=(v:unknown,test:(x:unknown)=>boolean)=>v===undefined||test(v);
const enums=<T extends string>(choices:readonly T[],v:unknown):v is T=>typeof v==='string'&&(choices as readonly string[]).includes(v);
const roles=['coordinator','executor','verifier','writer','reviewer','researcher'] as const;
const modes=['manual','scoped_auto','reviewer'] as const;
const operations=['read','edit','delete','execute','external','network'] as const;
const queueModes=['next_turn','after_completion'] as const;
const array=(v:unknown,cap:number,test:(x:unknown)=>boolean):v is unknown[]=>Array.isArray(v)&&v.length<=cap&&v.every(test);
const optionalNumber=(obj:Record<string,unknown>,fields:string[],test:(v:unknown)=>boolean=uint)=>fields.every(k=>opt(obj[k],test));
const choices=(v:unknown):v is ChoiceGroup=>isRecord(v)&&opt(v.currentId,id)&&opt(v.selectable,x=>typeof x==='boolean')&&array(v.choices,128,c=>isRecord(c)&&id(c.id)&&validText(c.label,256));
// A portable relative identifier, never a URL or resolved absolute path.
// NFC/NFKC are validation fences only: do not rewrite opaque file spellings.
export function isWorkspaceRelativePath(path:unknown):path is string{
  if(typeof path!=='string'||!path||path.length>1024||new TextEncoder().encode(path).length>1024)return false;
  const parts=path.split('/');
  if(parts.length>32)return false;
  const safe=(p:string)=>!!p&&p!=='.'&&p!=='..'&&!/[^\S ]|[\\:\u0000-\u001f\u007f<>"|?*]/.test(p)&&!/[ .]$/.test(p)
    &&!p.includes('/')&&!/%(?:2e|2f|5c|3a|00)/i.test(p)&&p.toLowerCase()!=='.litshop-workspace'
    &&!/^(?:CON|PRN|AUX|NUL|CONIN\$|CONOUT\$|(?:COM|LPT)[1-9¹²³])(?:\.|$)/i.test(p)
    &&new TextEncoder().encode(p).length<=255;
  return parts.every(p=>safe(p)&&safe(p.normalize('NFKC')));
}
export function isWorkspaceFileRef(v:unknown):v is WorkspaceFileRef{
  return isRecord(v)&&Object.keys(v).every(k=>['workspaceId','generation','relativePath','sha256'].includes(k))&&typeof v.workspaceId==="string"&&/^[A-Za-z0-9_-]{1,128}$/.test(v.workspaceId)&&uint(v.generation)&&v.generation>0&&isWorkspaceRelativePath(v.relativePath)&&opt(v.sha256,x=>typeof x==='string'&&/^[0-9a-f]{64}$/.test(x));
}
const artifactKinds=['source','pdf','image','svg','html'] as const;
const artifactActions=['open','preview'] as const;
const uniqueActions=(v:unknown):v is ArtifactAction[]=>array(v,2,x=>enums(artifactActions,x))&&new Set(v).size===v.length;
const opaqueHandle=(x:unknown):x is string=>typeof x==='string'&&/^[A-Za-z0-9_-]{16,128}$/.test(x);
const uuid=(x:unknown):x is string=>typeof x==='string'&&/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/.test(x)&&x!=='00000000-0000-0000-0000-000000000000';
export function isArtifactRef(x:unknown):x is ArtifactRef{
  return isRecord(x)&&Object.keys(x).every(k=>['projectId','receiptId','file','kind','documentHandle','actions'].includes(k))&&id(x.projectId)&&uuid(x.receiptId)&&isWorkspaceFileRef(x.file)&&typeof x.file.sha256==='string'&&enums(artifactKinds,x.kind)&&uniqueActions(x.actions)&&opt(x.documentHandle,opaqueHandle)&&(x.actions.length===0||opaqueHandle(x.documentHandle));
}
const artifactCapabilities=(x:unknown)=>isRecord(x)&&Object.entries(x).every(([k,v])=>enums(artifactKinds,k)&&uniqueActions(v));
// A capability must be declared globally by the host and on this exact
// current row. HTML/JS preview is not inferred from a filename or text.
export function visibleArtifactActions(snapshot:ResearchSnapshot,artifact:ArtifactRef):ArtifactAction[]{
  if(artifact.projectId!==snapshot.projectId||!artifact.documentHandle)return [];
  const declared=snapshot.artifactCapabilities?.[artifact.kind]??[];
  return artifact.actions.filter(mode=>declared.includes(mode));
}
const sameArtifact=(a:ArtifactRef,b:ArtifactRef)=>a.projectId===b.projectId&&a.receiptId===b.receiptId&&a.kind===b.kind&&a.documentHandle===b.documentHandle&&a.file.workspaceId===b.file.workspaceId&&a.file.generation===b.file.generation&&a.file.relativePath===b.file.relativePath&&a.file.sha256===b.file.sha256&&a.actions.length===b.actions.length&&a.actions.every(mode=>b.actions.includes(mode));
// Native host can reuse this first-layer exact-current-row check. This does
// NOT grant access or verify the durable receipt/hash; the native owner must
// still revalidate the independently held ticket, workspace lease and bytes.
export function matchArtifactIntent(snapshot:ResearchSnapshot,value:unknown):{artifact:ArtifactRef;mode:ArtifactAction}|undefined{
  if(!isRecord(value)||value.version!==1||value.type!=='research.intent'||value.projectId!==snapshot.projectId||value.taskId!==snapshot.taskId||value.expectedRevision!==snapshot.revision||!id(value.requestId)||!isRecord(value.command))return undefined;
  const c=value.command;if(c.kind!=='open_artifact'||!isArtifactRef(c.artifact)||!enums(artifactActions,c.mode))return undefined;
  const requested=c.artifact,mode=c.mode;const published=[...(snapshot.artifacts??[]),...snapshot.messages.flatMap(m=>m.artifacts??[])];
  const matches=published.filter(a=>sameArtifact(a,requested)&&visibleArtifactActions(snapshot,a).includes(mode));
  // Duplicate rows can refer to the same receipt; conflicting identities for
  // one opaque handle are rejected by decodeHostMessage below.
  return matches[0]?{artifact:matches[0],mode}:undefined;
}
const taskStates=['pending','claimed','running','completed','failed','cancelled','interrupted','invalidated'] as const;
const counts=(x:unknown)=>isRecord(x)&&uint(x.done)&&uint(x.total)&&x.done<=x.total;
const effective=(x:unknown)=>isRecord(x)&&enums(['unknown','partial'],x.coverage)&&opt(x.measuredMs,uint)&&uint(x.observedIntervals)&&uint(x.clockEpochs)&&typeof x.agentTimeUnknown==='boolean'&&(x.coverage!=='unknown'||x.measuredMs===undefined);
const progressTimes=(x:unknown)=>isRecord(x)&&optionalNumber(x,['createdMs','updatedMs','claimedMs','startedMs','endedMs','invalidatedMs','attemptCount']);
const boolean=(x:unknown)=>typeof x==='boolean';
const toolCounts=(x:unknown)=>isRecord(x)&&['started','completed','failed','denied','unresolved'].every(k=>uint(x[k]));
const actualAgent=(x:unknown)=>isRecord(x)&&validText(x.name,256)&&opt(x.role,y=>enums(roles,y))&&opt(x.roleName,y=>validText(y,256))&&opt(x.graphRevision,metadataRevision);
const metadataOnly=(x:unknown,keys:readonly string[])=>isRecord(x)&&Object.keys(x).every(k=>keys.includes(k));
const assignedRole=(x:unknown)=>isRecord(x)&&metadataOnly(x,['projectId','projectGeneration','taskId','taskRevision','bindingId','bindingRevision','profileId','profileRevision','role','name'])
  &&metadataUuid(x.projectId)&&metadataRevision(x.projectGeneration)&&metadataUuid(x.taskId)&&metadataRevision(x.taskRevision)
  &&metadataUuid(x.bindingId)&&metadataRevision(x.bindingRevision)&&metadataProfileId(x.profileId)&&metadataRevision(x.profileRevision)
  &&enums(roles,x.role)&&metadataText(x.name,128)&&x.name.trim()===x.name;
const summarySource=(x:unknown)=>isRecord(x)&&metadataOnly(x,['projectId','projectGeneration','taskId','taskRevision','sourceRevision','attemptId'])
  &&metadataUuid(x.projectId)&&metadataRevision(x.projectGeneration)&&metadataUuid(x.taskId)&&metadataRevision(x.taskRevision)&&metadataRevision(x.sourceRevision)&&metadataUuid(x.attemptId);
const summaryProfile=(x:unknown)=>isRecord(x)&&metadataOnly(x,['profileId','profileRevision'])&&metadataProfileId(x.profileId)&&metadataRevision(x.profileRevision);
const committedSummary=(x:unknown)=>isRecord(x)&&metadataOnly(x,['source','profile','title','overview','committedAtMs','legacyText'])
  &&summarySource(x.source)&&summaryProfile(x.profile)&&metadataText(x.title,128)&&metadataText(x.overview,2048,true)
  &&uint(x.committedAtMs)&&x.committedAtMs>0&&x.committedAtMs<=8.64e15&&typeof x.legacyText==='boolean'
  &&x.legacyText===legacySummaryText(x.title,x.overview);
const graphPin=(x:unknown)=>isRecord(x)&&metadataOnly(x,['projectGeneration','graphRevision'])&&metadataRevision(x.projectGeneration)&&metadataRevision(x.graphRevision);
const graphProposal=(x:unknown)=>isRecord(x)&&metadataOnly(x,['sequence','sourceTurn','baseRevision','editCount','pinCount'])&&metadataRevision(x.sequence)&&metadataRevision(x.sourceTurn)&&(x.baseRevision==='0'||metadataRevision(x.baseRevision))&&uint(x.editCount)&&Number(x.editCount)>0&&Number(x.editCount)<=64&&uint(x.pinCount)&&Number(x.pinCount)<=32;
const graphControl=(x:unknown)=>isRecord(x)&&metadataOnly(x,['savedRevision','savedGeneration','savedGrant','topology','taskRules','roleTemplate','maxPins','childRoles','pendingProposals'])
  &&opt(x.savedRevision,metadataRevision)&&opt(x.savedGeneration,metadataRevision)&&(x.savedRevision===undefined)===(x.savedGeneration===undefined)
  &&[x.savedGrant,x.topology,x.taskRules,x.roleTemplate].every(boolean)&&array(x.childRoles,32,r=>enums(roles.filter(v=>v!=='coordinator'),r))
  &&array(x.pendingProposals,128,graphProposal)
  &&(x.savedGrant===true?x.savedRevision!==undefined&&x.childRoles.length>0&&uint(x.maxPins)&&Number(x.maxPins)>0&&Number(x.maxPins)<=32&&(x.topology===true||x.taskRules===true||x.roleTemplate===true):!x.topology&&!x.taskRules&&!x.roleTemplate&&x.maxPins===undefined&&x.childRoles.length===0);
const taskMetadata=(x:Record<string,unknown>)=>opt(x.permanentTitle,validPermanentTaskTitle)&&opt(x.graphPin,graphPin)&&opt(x.taskRevision,metadataRevision)&&opt(x.lastAttemptId,metadataUuid)
  &&opt(x.assignedRole,assignedRole)&&opt(x.committedSummary,committedSummary);

const executionCounters=['read','write','readCache','writeCache','inputTotal','observedModelCalls','providerToolCalls','nativeToolCalls','distinctObservedToolCalls','toolRounds','linkedWallMs'] as const;
const executionRates=['averageWallTps','peakReportedTps','observedWallRpm','cacheHitPercent'] as const;
export const observedExecution=(x:unknown):x is ObservedExecution=>isRecord(x)&&metadataOnly(x,['coverage','startedAttempts','recordedAttempts','archivedPhysicalStarts','linkedPhysicalTurns','providerTurns','observedCallTurns','unreportedTurns',...executionCounters,...executionRates])
  &&x.coverage==='observed_only'&&uint(x.startedAttempts)&&x.startedAttempts>0&&uint(x.recordedAttempts)&&x.recordedAttempts>0&&x.recordedAttempts<=x.startedAttempts
  &&uint(x.archivedPhysicalStarts)&&x.archivedPhysicalStarts>=x.recordedAttempts&&uint(x.linkedPhysicalTurns)&&x.linkedPhysicalTurns<=x.archivedPhysicalStarts
  &&uint(x.providerTurns)&&uint(x.observedCallTurns)&&uint(x.unreportedTurns)&&x.providerTurns+x.observedCallTurns+x.unreportedTurns===x.linkedPhysicalTurns
  &&executionCounters.every(k=>opt(x[k],uint))&&executionRates.every(k=>opt(x[k],finite))
  &&(x.cacheHitPercent===undefined||Number(x.cacheHitPercent)<=100)
  &&(x.linkedPhysicalTurns>0||[...executionCounters,...executionRates].every(k=>x[k]===undefined))
  &&(x.providerTurns+x.observedCallTurns===x.linkedPhysicalTurns||['read','write','readCache','writeCache','inputTotal','cacheHitPercent','averageWallTps'].every(k=>x[k]===undefined))
  &&(x.distinctObservedToolCalls===undefined||(typeof x.providerToolCalls==='number'&&typeof x.nativeToolCalls==='number'&&x.distinctObservedToolCalls===x.providerToolCalls+x.nativeToolCalls));
const recordedTurn=(x:unknown)=>isRecord(x)&&id(x.attemptId)&&uint(x.turn)&&uint(x.startedMs)&&uint(x.endedMs)&&enums(['completed','cancelled','failed','interrupted','cancelled_before_dispatch'],x.outcome)&&enums(['provider_turn','observed_model_calls','legacy_response_unknown_scope','unreported'],x.tokenBasis)&&uint(x.observedModelCalls)&&uint(x.elapsedMs)&&opt(x.stats,stats)&&opt(x.inputTotal,uint)&&opt(x.providerTools,toolCounts)&&opt(x.nativeTools,toolCounts)&&opt(x.toolCountsTruncated,boolean);
const taskRow=(x:unknown)=>isRecord(x)&&id(x.id)&&validText(x.title,4096)&&enums(taskStates,x.status)&&opt(x.parentId,id)&&counts(x.todoCounts)&&opt(x.times,progressTimes)&&opt(x.effectiveWork,effective)&&opt(x.execution,observedExecution)&&opt(x.latestTurn,recordedTurn)&&opt(x.actualAgent,actualAgent)&&opt(x.dependencies,y=>array(y,256,id))&&opt(x.blockedBy,y=>array(y,256,id))&&opt(x.resultUsable,boolean)&&taskMetadata(x);
const attemptRow=(x:unknown)=>isRecord(x)&&id(x.id)&&enums(taskStates,x.status)&&progressTimes(x.times)&&opt(x.effectiveWork,effective)&&opt(x.execution,observedExecution)&&opt(x.latestTurn,recordedTurn)&&opt(x.actualAgent,actualAgent);
const progress=(x:unknown)=>isRecord(x)&&enums(['project','task'],x.selection)&&validText(x.projectTitle,4096)&&counts(x.taskCounts)&&counts(x.todoCounts)&&typeof x.transcriptAvailable==='boolean'&&opt(x.tasks,y=>array(y,256,taskRow))&&opt(x.attempts,y=>array(y,256,attemptRow))&&['canSelectTask','canReadEvidence','hasMoreTodos','hasMoreTasks','hasMoreAttempts'].every(k=>opt(x[k],boolean))&&opt(x.times,progressTimes)&&opt(x.effectiveWork,effective)&&opt(x.execution,observedExecution)&&opt(x.latestTurn,recordedTurn)&&opt(x.actualAgent,actualAgent)&&opt(x.projectGeneration,metadataRevision)&&opt(x.graphControl,graphControl)&&taskMetadata(x);
const todo=(x:unknown)=>isRecord(x)&&id(x.id)&&validText(x.title,4096)&&enums(['pending','running','done','invalidated','failed'],x.status)&&optionalNumber(x,['startMs','endMs','invalidatedMs','elapsedMs','toolCalls','rounds'])&&opt(x.effectiveWork,effective)&&opt(x.reason,y=>validText(y,4096));
const item=(x:unknown)=>isRecord(x)&&id(x.id)&&enums(['user','coordinator_input','assistant','api_result','report','tool'],x.kind)&&validText(x.text)&&opt(x.role,y=>enums(roles,y))&&opt(x.file,isWorkspaceFileRef)&&opt(x.artifacts,y=>array(y,16,isArtifactRef));
const stats=(x:unknown)=>isRecord(x)&&optionalNumber(x,['read','write','readCache','writeCache','rounds','toolCalls'])&&optionalNumber(x,['averageTps','currentTps','peakTps','cacheHitPercent','rpm','quotaRemainingPercent'],finite)
 &&opt(x.balance,y=>isRecord(y)&&finite(y.amount)&&typeof y.currency==='string'&&/^[A-Z]{3}$/.test(y.currency))
 &&opt(x.context,y=>isRecord(y)&&uint(y.used)&&uint(y.size)&&y.size>0&&optionalNumber(y,['systemPrompt','conversation','tools','mcp']));
const policy=(x:unknown)=>isRecord(x)&&enums(modes,x.mode)&&array(x.allowedModes,3,y=>enums(modes,y))&&array(x.rows,6,y=>isRecord(y)&&enums(operations,y.operation)&&typeof y.inside==='boolean'&&typeof y.outside==='boolean'&&typeof y.editable==='boolean');
/** The ordinary progress RPC is a redacted metadata projection, not a
 * conversation/history or artifact capability. In addition to validating
 * field values below, reject fields not explicitly projected by this lane.
 * Otherwise a newly added raw field silently crosses the Host/HTTP boundary
 * when the decoded object is returned unchanged, even if no DOM renders it.
 * Authorized future summary/event capabilities need their own explicit DTO. */
function isReadOnlyProgressShape(s:ResearchSnapshot):boolean{
  const only=(v:unknown,keys:readonly string[])=>isRecord(v)&&Object.keys(v).every(k=>keys.includes(k));
  const countShape=(v:unknown)=>only(v,['done','total']);
  const timeShape=(v:unknown)=>only(v,['createdMs','updatedMs','claimedMs','startedMs','endedMs','invalidatedMs','attemptCount']);
  const workShape=(v:unknown)=>only(v,['coverage','measuredMs','observedIntervals','clockEpochs','agentTimeUnknown']);
  const agentShape=(v:unknown)=>only(v,['name','role','roleName','graphRevision']);
  const toolShape=(v:unknown)=>only(v,['started','completed','failed','denied','unresolved']);
  // Archived progress supplies only these observed numeric statistics.
  // Account balance, quotas, context, provider payloads and live config
  // belong to a separately authorized session projection.
  const statsShape=(v:unknown)=>only(v,['read','write','readCache','writeCache','rounds','toolCalls','averageTps','currentTps','peakTps','cacheHitPercent','rpm']);
  const turnShape=(v:RecordedTurn)=>only(v,['attemptId','turn','startedMs','endedMs','outcome','tokenBasis','observedModelCalls','elapsedMs','stats','inputTotal','providerTools','nativeTools','toolCountsTruncated'])
    &&opt(v.stats,statsShape)&&opt(v.providerTools,toolShape)&&opt(v.nativeTools,toolShape);
  const metadataShape=(v:Pick<ReadProgress,'times'|'effectiveWork'|'latestTurn'|'actualAgent'|'execution'>)=>
    opt(v.times,timeShape)&&opt(v.effectiveWork,workShape)
    &&opt(v.execution,observedExecution)&&(v.latestTurn===undefined||turnShape(v.latestTurn))&&opt(v.actualAgent,agentShape);
  const taskShape=(v:ProgressTaskRow)=>only(v,['id','title','status','parentId','todoCounts','times','effectiveWork','execution','latestTurn','actualAgent','dependencies','blockedBy','resultUsable','taskRevision','lastAttemptId','assignedRole','committedSummary','graphPin','permanentTitle'])
    &&countShape(v.todoCounts)&&metadataShape(v);
  const attemptShape=(v:ProgressAttemptRow)=>only(v,['id','status','times','actualAgent','effectiveWork','execution','latestTurn'])&&metadataShape(v);
  // TODO invalidation reason is an explicit field of the existing authorized
  // RPC projection. Do not confuse it with a raw lifecycle report or event.
  const todoShape=(v:TodoRow)=>only(v,['id','title','status','startMs','endMs','invalidatedMs','effectiveWork','elapsedMs','toolCalls','rounds','reason'])
    &&opt(v.effectiveWork,workShape);
  const p=s.progress;
  return !!p&&only(s,['projectId','taskId','revision','locale','taskTitle','role','status','progress','todos','messages','canSend','canStop','canAttach','canVoice','voiceActive','queueModes','queue','attachments'])
    &&only(p,['selection','projectTitle','taskCounts','todoCounts','transcriptAvailable','tasks','attempts','canSelectTask','canReadEvidence','hasMoreTodos','hasMoreTasks','hasMoreAttempts','times','effectiveWork','execution','latestTurn','actualAgent','projectGeneration','taskRevision','lastAttemptId','assignedRole','committedSummary','graphPin','graphControl','permanentTitle'])
    &&countShape(p.taskCounts)&&countShape(p.todoCounts)&&metadataShape(p)
    &&(p.tasks===undefined||p.tasks.every(taskShape))&&(p.attempts===undefined||p.attempts.every(attemptShape))
    &&s.todos.every(todoShape);
}
/** A valid nested DTO must also belong to this exact displayed scope and
 * task. Recheck at the browser boundary, not just inside the RPC adapter. */
function exactProgressMetadata(s:ResearchSnapshot):boolean{
  const p=s.progress;
  if(!p)return true;
  const head=BigInt(s.revision);
  if(p.graphControl&&p.graphControl.pendingProposals.some((r,i,a)=>BigInt(r.sequence)>head||(i>0&&BigInt(a[i-1]!.sequence)>=BigInt(r.sequence))))return false;
  if(p.graphControl&&(p.graphControl.savedRevision!==undefined&&(BigInt(p.graphControl.savedRevision)>head||!p.projectGeneration||BigInt(p.graphControl.savedGeneration!)>BigInt(p.projectGeneration))))return false;
  const check=(row:TaskMetadata,taskId:string,status:TaskState)=>{
    if(row.graphPin&&(!p.projectGeneration||BigInt(row.graphPin.projectGeneration)>BigInt(p.projectGeneration)))return false;
    if(row.taskRevision!==undefined&&BigInt(row.taskRevision)>head)return false;
    if(!row.assignedRole&&!row.committedSummary&&row.permanentTitle===undefined)return true;
    if(!metadataUuid(s.projectId)||!metadataUuid(taskId)||!p.projectGeneration||!row.taskRevision||head<=0n)return false;
    const exact=(source:{projectId:string;projectGeneration:string;taskId:string;taskRevision:string})=>
      source.projectId===s.projectId&&source.projectGeneration===p.projectGeneration&&source.taskId===taskId&&source.taskRevision===row.taskRevision;
    if(row.assignedRole&&!exact(row.assignedRole))return false;
    if(row.committedSummary){
      const source=row.committedSummary.source;
      if(!exact(source)||!row.lastAttemptId||source.attemptId!==row.lastAttemptId
        ||BigInt(source.sourceRevision)<BigInt(row.taskRevision)||BigInt(source.sourceRevision)>head
        ||!['running','completed','failed'].includes(status))return false;
    }
    return true;
  };
  if(p.canReadEvidence===true&&p.selection!=='project')return false;
  if(p.selection==='project'&&(p.permanentTitle!==undefined||p.graphPin!==undefined||p.assignedRole!==undefined||p.committedSummary!==undefined||p.taskRevision!==undefined||p.lastAttemptId!==undefined))return false;
  if(p.selection==='task'&&!check(p,s.taskId,s.status))return false;
  return p.tasks===undefined||p.tasks.every(row=>check(row,row.id,row.status));
}
export function decodeHostMessage(value:unknown):HostMessage|undefined{
  if(!isRecord(value)||value.version!==1)return undefined;
  if(value.type==='research.clear')return {version:1,type:'research.clear'};
  if(value.type!=='research.snapshot'||!isRecord(value.snapshot))return undefined;
  const s=value.snapshot;
  if(!id(s.projectId)||!id(s.taskId)||!uint(s.revision)||!opt(s.locale,x=>enums(['zh-CN','en-US'],x))||!validText(s.taskTitle,4096)||!opt(s.taskPrompt,x=>validText(x))
    ||!opt(s.role,x=>enums(roles,x))||!enums(taskStates,s.status)||!opt(s.progress,progress)
    ||!opt(s.summary,x=>isRecord(x)&&validText(x.title,4096)&&validText(x.overview,8192)&&uint(x.committedAtMs))
    ||!array(s.todos,256,todo)||!array(s.messages,1024,item)||typeof s.canSend!=='boolean'||typeof s.canStop!=='boolean'||typeof s.canAttach!=='boolean'
    ||!opt(s.canVoice,boolean)||!opt(s.voiceActive,boolean)||(!s.canVoice&&s.voiceActive===true)||!opt(s.contextChoices,x=>array(x,128,y=>isRecord(y)&&id(y.id)&&validText(y.label,256)))||!opt(s.contexts,x=>array(x,128,y=>isRecord(y)&&id(y.id)&&validText(y.label,256)))
    ||!array(s.queueModes,2,x=>enums(queueModes,x))||!array(s.queue,64,x=>isRecord(x)&&id(x.id)&&validText(x.text)&&enums(queueModes,x.when))||!array(s.attachments,16,isWorkspaceFileRef)
    ||!opt(s.artifacts,x=>array(x,256,isArtifactRef))||!opt(s.artifactCapabilities,artifactCapabilities)
    ||!opt(s.agents,choices)||!opt(s.models,choices)||!opt(s.thinking,choices)||!opt(s.policy,policy)||!opt(s.stats,stats)
    ||!opt(s.submissionResult,x=>isRecord(x)&&id(x.requestId)&&typeof x.accepted==='boolean')||!opt(s.pendingPermission,x=>isRecord(x)&&id(x.id)&&validText(x.title,4096)&&opt(x.description,y=>validText(y,8192))&&array(x.options,16,y=>isRecord(y)&&id(y.id)&&validText(y.label,128))))return undefined;
  const typed=s as unknown as ResearchSnapshot;
  if(!exactProgressMetadata(typed))return undefined;
  // A read projection is not an Agent session. Reject inconsistent payloads
  // rather than showing actionable controls or a fabricated transcript.
  if(typed.progress&&!typed.progress.transcriptAvailable&&(!isReadOnlyProgressShape(typed)||typed.messages.length||typed.canSend||typed.canStop||typed.canAttach||typed.canVoice||typed.voiceActive||typed.queueModes.length||typed.queue.length||typed.attachments.length))return undefined;
  const publishedArtifacts=[...(typed.artifacts??[]),...typed.messages.flatMap(m=>m.artifacts??[])];
  if(publishedArtifacts.length>256||publishedArtifacts.some(a=>a.projectId!==typed.projectId))return undefined;
  const handles=new Map<string,ArtifactRef>();
  for(const artifact of publishedArtifacts){if(artifact.documentHandle){const prior=handles.get(artifact.documentHandle);if(prior&&!sameArtifact(prior,artifact))return undefined;handles.set(artifact.documentHandle,artifact)}}
  if(typed.messages.reduce((n,m)=>n+m.text.length,0)+typed.queue.reduce((n,m)=>n+m.text.length,0)>4*1024*1024)return undefined;
  return {version:1,type:'research.snapshot',snapshot:typed};
}
export function formatTokens(v:number):string{const [n,suffix]=v>=1_000_000_000?[v/1_000_000_000,'B']:v>=1_000_000?[v/1_000_000,'M']:v>=1000?[v/1000,'k']:[v,''];return n.toFixed(2)+suffix}

export function formatBalance(amount:number,currency:string):string|undefined{
  if(currency==='CNY')return '￥'+amount.toFixed(2);if(currency==='USD')return '$'+amount.toFixed(2);
  const supported=typeof Intl.supportedValuesOf==='function'?Intl.supportedValuesOf('currency'):['EUR','JPY','GBP','HKD','CAD','AUD','CHF','SGD','KRW','INR','NZD','RUB','BRL','MXN','TWD','THB','SEK','NOK','DKK','PLN','ZAR','AED','SAR'];
  return supported.includes(currency)?currency+' '+amount.toFixed(2):undefined;
}
// Top-level stats is the active conversation's own cumulative counters;
// latest recorded physical turn uses the separate RecordedTurn shape.
export function toolbarStatistics(stats:Statistics,locale:'zh-CN'|'en-US'='zh-CN'):string{
  const bits:string[]=[];const en=locale==='en-US';
  if(stats.rounds!==undefined)bits.push((en?'Turns ':'轮次 ')+stats.rounds);
  if(stats.toolCalls!==undefined)bits.push((en?'Tools ':'工具 ')+stats.toolCalls);
  if(stats.currentTps!==undefined)bits.push((en?'Speed ':'速度 ')+stats.currentTps.toFixed(2)+' TPS');
  return bits.join(' · ');
}

// Display terms only; elapsed wall duration remains distinct from measured
// effective work. Unknown work is never inferred from elapsed duration.
export function progressLabels(locale:'zh-CN'|'en-US'='zh-CN'){
 return locale==='en-US'
  ? {table:'Progress table',item:'Item',start:'Start',end:'End',invalidated:'Invalidated',elapsed:'Elapsed',work:'Work time',duration:'Duration',turns:'Turns',tools:'Tools'}
  : {table:'进度表',item:'事项',start:'开始',end:'结束',invalidated:'失效',elapsed:'历时',work:'工作时间',duration:'耗时',turns:'轮次',tools:'工具'};
}
