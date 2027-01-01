// Native typed page validation. The candidate cursor is internal read-only
// state, not a sealed result identity or additional permission.
import type {SealedResearchResultsPage,SealedResultCursor} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
export const RESULT_CANDIDATE_LIMIT=12;
const uuid=(v:unknown):v is string=>typeof v==='string'&&v!=='00000000-0000-0000-0000-000000000000'&&/^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/.test(v);
const uint=(v:number)=>Number.isSafeInteger(v)&&v>=0;
export function validSealedResultPage(p:SealedResearchResultsPage,after?:SealedResultCursor,limit=RESULT_CANDIDATE_LIMIT):boolean{
 if(!uuid(p.generation)||!uint(limit)||limit<1||limit>RESULT_CANDIDATE_LIMIT||!uint(p.examined)||p.examined>limit||!uint(p.unverified)||p.unverified+p.items.length>p.examined)return false;
 if(after&&(!uuid(after.token)||p.generation!==after.generation))return false;
 if(p.next&&(!uuid(p.next.token)||p.next.generation!==p.generation||p.next.token===after?.token||p.examined!==limit))return false;
 let prev='';
 for(const row of p.items){
  if(!uuid(row.id)||row.id<=prev||row.revision<=1n||row.revision>18446744073709551615n||typeof row.title!=='string'||!row.title.trim()||row.title.trim()!==row.title||Buffer.byteLength(row.title,'utf8')>8192||/[\p{Cc}]/u.test(row.title))return false;
  prev=row.id;
 }
 return true;
}
