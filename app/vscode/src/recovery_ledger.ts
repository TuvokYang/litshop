// Local, bounded recovery index. NEVER persist proposals, owner/session tokens,
// library paths, a review token, item titles or API credentials here.
import { createHash } from 'node:crypto';
import { create, toBinary } from '@bufbuild/protobuf';
import { ReviewMetadataMutationSchema, MutationDisposition, type MutationReceipt } from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import type { MutationOperation, Scope } from './rpc';
export const LEDGER_KEY='litshop.metadataRecovery.v1';
export const MAX_LEDGER=128;
export type LedgerDisposition=
  'dispatching'|'committed'|'already-committed'|'projection-pending'|'observed-equivalent'|'in-doubt'|'no-journal-inspected';
export interface LedgerEntry{
  operationId:string; scopeFingerprint:string; requestSha256:string;
  reviewSha256:string; disposition:LedgerDisposition; createdAtMs:number; updatedAtMs:number;
  recoveryStateSha256?:string;
  recoveryRequired?:true;
}
type Snapshot={version:1;entries:LedgerEntry[]};
export interface LedgerStorage{
  read():unknown;
  write(snapshot:Snapshot):Promise<void>;
}
const hex=(s:unknown):s is string=>typeof s==='string'&&/^[a-f0-9]{64}$/.test(s);
const uuid=(s:unknown):s is string=>typeof s==='string'&&/^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$/.test(s);
const timestamp=(v:unknown):v is number=>typeof v==='number'&&Number.isSafeInteger(v)&&v>=0;
const dispositions:Set<LedgerDisposition>=new Set(['dispatching','committed','already-committed','projection-pending','observed-equivalent','in-doubt','no-journal-inspected']);
const keys=['operationId','scopeFingerprint','requestSha256','reviewSha256','disposition','createdAtMs','updatedAtMs'].sort();
function requireCondition(ok:unknown,description:string):asserts ok{if(!ok)throw new Error(description);}
const hash=(domain:string,value:Uint8Array|string)=>createHash('sha256').update(domain).update('\0').update(value).digest('hex');
export function scopeFingerprint(scope:Scope):string{
  // Caller supplies canonicalScope()'s absolute local reviewed scope. Do not
  // persist these strings; exact fingerprint drift always blocks reconciliation.
  return hash('litshop-vscode-recovery-scope-v1',JSON.stringify([scope.executable,scope.library,scope.researchBase??null,scope.metadataWrites===true]));
}
export function proposalFingerprint(op:MutationOperation):string{
  requireCondition(uuid(op.operationId),'Invalid operation ID');
  const operation=op.kind==='create'?{case:'create' as const,value:{after:op.after}}:(()=>{
    requireCondition(op.detail.summary&&hex(op.detail.manifestSha256),'Exact edit manifest required');
    return {case:'edit' as const,value:{itemId:op.detail.summary.id,expectedRevision:op.detail.summary.revision,expectedManifestSha256:op.detail.manifestSha256,after:op.after}};
  })();
  // This is the local typed proposal digest, not the daemon's review digest.
  // Owner/session tokens are deliberately excluded. Optional field presence
  // and list ordering are incorporated by the formal protobuf encoding.
  return hash('litshop-vscode-recovery-proposal-v1',toBinary(ReviewMetadataMutationSchema,create(ReviewMetadataMutationSchema,{operationId:op.operationId,operation})));
}
function unresolvedReceipt(entry:LedgerEntry):boolean{return entry.disposition==='dispatching'||entry.disposition==='projection-pending'||entry.disposition==='in-doubt';}
export function unresolved(entry:LedgerEntry):boolean{return unresolvedReceipt(entry)||entry.recoveryRequired===true;}
function validateEntry(value:unknown):LedgerEntry{
  requireCondition(value&&typeof value==='object'&&!Array.isArray(value),'Invalid recovery record');
  const v=value as Record<string,unknown>;
  const actual=Object.keys(v).sort();
  const expected=[...keys,...(v.recoveryStateSha256===undefined?[]:['recoveryStateSha256']),...(v.recoveryRequired===undefined?[]:['recoveryRequired'])].sort();
  requireCondition(JSON.stringify(actual)===JSON.stringify(expected),'Unexpected recovery record fields');
  requireCondition(v.recoveryStateSha256===undefined||hex(v.recoveryStateSha256),'Invalid recovery state digest');
  requireCondition(v.recoveryRequired===undefined||v.recoveryRequired===true&&hex(v.recoveryStateSha256),'Invalid recovery action flag');
  requireCondition(uuid(v.operationId)&&hex(v.scopeFingerprint)&&hex(v.requestSha256)&&hex(v.reviewSha256),'Invalid recovery record digest');
  requireCondition(typeof v.disposition==='string'&&dispositions.has(v.disposition as LedgerDisposition),'Invalid recovery disposition');
  requireCondition(timestamp(v.createdAtMs)&&timestamp(v.updatedAtMs)&&v.createdAtMs<=v.updatedAtMs,'Invalid recovery timestamps');
  return {operationId:v.operationId,scopeFingerprint:v.scopeFingerprint,requestSha256:v.requestSha256,reviewSha256:v.reviewSha256,disposition:v.disposition as LedgerDisposition,createdAtMs:v.createdAtMs,updatedAtMs:v.updatedAtMs,...(v.recoveryStateSha256===undefined?{}:{recoveryStateSha256:v.recoveryStateSha256}),...(v.recoveryRequired===true?{recoveryRequired:true as const}:{})};
}
function load(value:unknown):Map<string,LedgerEntry>{
  if(value===undefined)return new Map();
  requireCondition(value&&typeof value==='object'&&!Array.isArray(value),'Invalid recovery index');
  const snapshot=value as Record<string,unknown>;
  requireCondition(snapshot.version===1&&JSON.stringify(Object.keys(snapshot).sort())===JSON.stringify(['entries','version'])&&Array.isArray(snapshot.entries)&&snapshot.entries.length<=MAX_LEDGER,'Invalid recovery index version or size');
  const map=new Map<string,LedgerEntry>();
  for(const item of snapshot.entries){
    const record=validateEntry(item);
    requireCondition(!map.has(record.operationId),'Duplicate recovery operation ID');
    map.set(record.operationId,record);
  }
  return map;
}
function toDisposition(disposition:MutationDisposition):LedgerDisposition{
  switch(disposition){
    case MutationDisposition.COMMITTED:return 'committed';
    case MutationDisposition.ALREADY_COMMITTED:return 'already-committed';
    case MutationDisposition.AUTHORITY_PROJECTION_PENDING:return 'projection-pending';
    case MutationDisposition.OBSERVED_EQUIVALENT:return 'observed-equivalent';
    case MutationDisposition.IN_DOUBT:return 'in-doubt';
    default:throw new Error('Invalid recovery receipt disposition');
  }
}
/** Writes are serialized and published in memory only after storage succeeds.
 * Validation failures never overwrite corrupted data. Terminal records can be
 * pruned at the fixed limit, but unresolved records can never be silently evicted. */
export class RecoveryLedger{
  private entries=new Map<string,LedgerEntry>();
  private fault?:Error;
  private tail:Promise<unknown>=Promise.resolve();
  constructor(private readonly storage:LedgerStorage){
    try{this.entries=load(storage.read());}catch{this.fault=new Error('Recovery index invalid; metadata commits are disabled to protect unresolved operations');}
  }
  get valid(){return this.fault===undefined;}
  private ensureValid(){if(this.fault)throw this.fault;}
  all():LedgerEntry[]{this.ensureValid();return [...this.entries.values()].sort((a,b)=>b.updatedAtMs-a.updatedAtMs||a.operationId.localeCompare(b.operationId)).map(e=>({...e}));}
  forScope(fingerprint:string):LedgerEntry[]{requireCondition(hex(fingerprint),'Invalid recovery scope');return this.all().filter(e=>e.scopeFingerprint===fingerprint);}
  find(operationId:string,fingerprint:string):LedgerEntry|undefined{
    this.ensureValid();requireCondition(uuid(operationId)&&hex(fingerprint),'Invalid recovery identity');
    const entry=this.entries.get(operationId);
    if(entry){requireCondition(entry.scopeFingerprint===fingerprint,'Operation belongs to another reviewed scope');return {...entry};}
    return undefined;
  }
  matchesProposal(entry:LedgerEntry,scope:Scope,op:MutationOperation){
    return entry.operationId===op.operationId&&entry.scopeFingerprint===scopeFingerprint(scope)&&entry.requestSha256===proposalFingerprint(op);
  }
  private serial<T>(operation:()=>Promise<T>):Promise<T>{
    const result=this.tail.then(operation);
    this.tail=result.catch(()=>undefined);
    return result;
  }
  private async persist(next:Map<string,LedgerEntry>){
    const entries=[...next.values()].map(validateEntry);
    requireCondition(entries.length<=MAX_LEDGER,'Recovery index full');
    await this.storage.write({version:1,entries});
    this.entries=next;
  }
  /** Call only after explicit Commit confirmation, and await durable recording
   * before any commit transport. An existing unresolved operation must match
   * all hashes and exact scope; a resolved operation cannot be redispatched. */
  dispatch(record:Pick<LedgerEntry,'operationId'|'scopeFingerprint'|'requestSha256'|'reviewSha256'>,at=Date.now()):Promise<LedgerEntry>{
    return this.serial(async()=>{
      this.ensureValid();requireCondition(timestamp(at),'Invalid recovery timestamp');
      const previous=this.entries.get(record.operationId);
      if(previous){
        requireCondition(previous.scopeFingerprint===record.scopeFingerprint&&previous.requestSha256===record.requestSha256&&previous.reviewSha256===record.reviewSha256,'Operation recovery binding changed');
        requireCondition(!previous.recoveryRequired&&unresolvedReceipt(previous),'Operation is already terminal or requires native recovery; inspect the existing receipt');
      }
      const entry=validateEntry({...record,disposition:'dispatching',createdAtMs:previous?.createdAtMs??at,updatedAtMs:Math.max(previous?.updatedAtMs??0,at),...(previous?.recoveryStateSha256?{recoveryStateSha256:previous.recoveryStateSha256}:{})});
      const next=new Map(this.entries);
      if(!previous&&next.size===MAX_LEDGER){
        const candidate=[...next.values()].filter(e=>!unresolved(e)).sort((a,b)=>a.updatedAtMs-b.updatedAtMs||a.operationId.localeCompare(b.operationId))[0];
        requireCondition(candidate,'Recovery index full of unresolved operations; inspect an existing operation first');
        next.delete(candidate.operationId);
      }
      next.set(entry.operationId,entry);await this.persist(next);
      return {...entry};
    });
  }
  /** Native inspection is read-only but can reveal an outstanding action
   * even when the existing receipt says authority was committed. Preserve
   * that receipt disposition and keep the exact operation unresolved. */
  noteActionable(original:LedgerEntry,stateSha256:string,at=Date.now()):Promise<LedgerEntry>{
    return this.serial(async()=>{
      this.ensureValid();requireCondition(hex(stateSha256)&&timestamp(at),'Invalid recovery state digest');
      const previous=this.find(original.operationId,original.scopeFingerprint);
      requireCondition(previous&&previous.requestSha256===original.requestSha256&&previous.reviewSha256===original.reviewSha256,'Original recovery binding changed');
      const entry=validateEntry({...previous,recoveryStateSha256:stateSha256,recoveryRequired:true,updatedAtMs:Math.max(previous.updatedAtMs,at)});
      const next=new Map(this.entries);next.set(entry.operationId,entry);await this.persist(next);return {...entry};
    });
  }
  /** Bind a separately reviewed native recovery state before the recovery
   * request is dispatched. Original proposal/review digests are immutable. */
  recoveryDispatch(original:LedgerEntry,stateSha256:string,at=Date.now()):Promise<LedgerEntry>{
    return this.serial(async()=>{
      this.ensureValid();requireCondition(hex(stateSha256)&&timestamp(at),'Invalid recovery state digest');
      const previous=this.find(original.operationId,original.scopeFingerprint);
      requireCondition(previous&&unresolved(previous)&&previous.requestSha256===original.requestSha256&&previous.reviewSha256===original.reviewSha256,'Original recovery binding changed');
      const entry=validateEntry({...previous,recoveryStateSha256:stateSha256,recoveryRequired:true,updatedAtMs:Math.max(previous.updatedAtMs,at)});
      const next=new Map(this.entries);next.set(entry.operationId,entry);await this.persist(next);return {...entry};
    });
  }
  /** Owner explicitly acknowledges a verified inspection with no journal.
   * This is not a successful commit; retain evidence and never replay the UUID. */
  acknowledgeNoJournal(original:LedgerEntry,stateSha256:string,at=Date.now()):Promise<LedgerEntry>{
    return this.serial(async()=>{
      this.ensureValid();requireCondition(hex(stateSha256)&&timestamp(at),'Invalid inspected state digest');
      const previous=this.find(original.operationId,original.scopeFingerprint);
      requireCondition(previous&&unresolved(previous)&&previous.reviewSha256===original.reviewSha256&&previous.requestSha256===original.requestSha256,'Original recovery binding changed');
      const {recoveryRequired:_removed,...base}=previous;
      const entry=validateEntry({...base,recoveryStateSha256:stateSha256,disposition:'no-journal-inspected',updatedAtMs:Math.max(previous.updatedAtMs,at)});
      const next=new Map(this.entries);next.set(entry.operationId,entry);await this.persist(next);return {...entry};
    });
  }
  /** Only receipts for a tracked original operation update its minimal status.
   * Receipt fields other than operation ID, review digest, disposition are ignored. */
  observe(fingerprint:string,receipt:MutationReceipt,at=Date.now(),verifiedNoRecoveryAction=false):Promise<LedgerEntry|undefined>{
    return this.serial(async()=>{
      this.ensureValid();
      const previous=this.find(receipt.operationId,fingerprint);
      if(!previous)return undefined;
      requireCondition(previous.reviewSha256===receipt.reviewSha256&&timestamp(at),'Receipt recovery binding differs');
      const disposition=toDisposition(receipt.disposition);
      // A delayed uncertain observation must not replace terminal evidence.
      const preserveVerified=previous.disposition==='committed'||previous.disposition==='already-committed';
      if(!verifiedNoRecoveryAction&&!unresolved(previous)&&(preserveVerified||disposition==='in-doubt'||disposition==='projection-pending'))return previous;
      const {recoveryRequired,...base}=previous;
      const entry=validateEntry({...base,...(!verifiedNoRecoveryAction&&recoveryRequired?{recoveryRequired:true}:{}),disposition:preserveVerified?previous.disposition:disposition,updatedAtMs:Math.max(previous.updatedAtMs,at)});
      const next=new Map(this.entries);next.set(entry.operationId,entry);await this.persist(next);return {...entry};
    });
  }
}
