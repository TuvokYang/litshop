import {WebviewRequestSequence} from './webview_request_sequence';
import {decodeLibraryHostMessage,matchLibraryIntent,type LibrarySnapshot,type LibraryHostMessage,type LibraryCommand,type Locale} from '../../../ui/webview/src/library-contracts';
import type {ItemDetail,ItemSummary} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {projectVerification} from './research_evidence_model';
import {projectResearchResult} from './research_result_model';
import type {ApplicationClient} from './rpc';
export type FieldReview=Extract<LibraryCommand,{kind:'review_field'}>;
type Reader=Pick<ApplicationClient,'get'|'isClosed'|'canWrite'>;
const summary=(s:ItemSummary)=>({id:s.id,title:s.title,revision:s.revision.toString()});
export function librarySnapshot(detail:ItemDetail,revision:number,locale:Locale,writer:boolean,canReview:boolean):LibrarySnapshot{
  if(!detail.summary)throw Error('Library item identity unavailable');
  const s=detail.summary,researchResult=projectResearchResult(detail);
  const editable=writer&&detail.editable&&/^[a-f0-9]{64}$/.test(detail.manifestSha256)?{
    title:detail.editable.title,creators:[...detail.editable.creators],tags:[...detail.editable.tags],collections:[...detail.editable.collections],
    doi:detail.editable.doi?.value,date:detail.editable.date?.value,publication:detail.editable.publication?.value,itemType:detail.editable.itemType?.value,url:detail.editable.url?.value,abstractText:detail.editable.abstractText?.value,
  }:undefined;
  const snapshot:LibrarySnapshot={viewRevision:revision,locale,mode:'detail',items:[],selectedItemId:s.id,detail:{
    summary:summary(s),creators:[...detail.creators],doi:detail.doi?.value,date:detail.date?.value,publication:detail.publication?.value,itemType:detail.itemType?.value,
    attachments:detail.attachments,notes:detail.notes,annotations:detail.annotations,...(detail.verification?{verification:projectVerification(detail.verification,s.revision,true)}:{}),...(researchResult?{researchResult}:{}),...(editable?{editable,manifestSha256:detail.manifestSha256}:{}),
  },canSelect:false,canSearch:false,hasMore:false,canReviewMetadata:!!editable&&canReview};
  if(!decodeLibraryHostMessage({version:1,type:'library.snapshot',snapshot}))throw Error('Library presentation is not an exact validated item');
  return snapshot;
}
/** Native tree supplies the only initial selection. Fetch exact detail; later
 * refresh refers only to that same item under the same live local client. */
export class LibraryInspectorModel{
  private active?:{client:Reader;itemId:string;sealed?:ItemSummary};
  private current?:LibrarySnapshot;
  private generation=0;
  private viewRevision=0;
  get snapshot(){return this.current;}
  clear(){++this.generation;this.active=undefined;this.current=undefined;}
  private nextRevision(){if(this.viewRevision>=Number.MAX_SAFE_INTEGER)throw Error('Library view revision exhausted');return ++this.viewRevision;}
  async select(client:Reader,item:ItemSummary,locale:Locale,canReview:boolean,requireSealed=false){
    const ticket=++this.generation;this.current=undefined;this.active={client,itemId:item.id,...(requireSealed?{sealed:item}:{})};
    try{
      const detail=await client.get(item.id);
      if(ticket!==this.generation||client.isClosed)return undefined;
      if(!detail.summary||detail.summary.id!==item.id||detail.summary.revision!==item.revision||detail.summary.title!==item.title||requireSealed&&!detail.researchResult)throw Error('Selected item changed; refresh the literature tree');
      this.current=librarySnapshot(detail,this.nextRevision(),locale,client.canWrite,canReview);return this.current;
    }catch(e){if(ticket!==this.generation)return undefined;this.clear();throw e;}
  }
  async refresh(client:Reader,locale:Locale,canReview:boolean){
    const active=this.active;
    if(!active||active.client!==client||client.isClosed){this.clear();return undefined;}
    const ticket=++this.generation;this.current=undefined;
    try{
      const detail=await client.get(active.itemId);
      if(ticket!==this.generation||client.isClosed)return undefined;
      if(detail.summary?.id!==active.itemId||active.sealed&&(!detail.researchResult||detail.summary.revision!==active.sealed.revision||detail.summary.title!==active.sealed.title))throw Error('Selected item changed');
      this.current=librarySnapshot(detail,this.nextRevision(),locale,client.canWrite,canReview);return this.current;
    }catch(e){if(ticket!==this.generation)return undefined;this.clear();throw e;}
  }
  matches(client:Reader,viewRevision:number,command:FieldReview){
    const s=this.current;
    return this.active?.client===client&&!client.isClosed&&client.canWrite&&!!s&&s.viewRevision===viewRevision&&!!matchLibraryIntent(s,{version:1,type:'library.intent',expectedViewRevision:viewRevision,requestId:'host-check',command});
  }
}
const record=(v:unknown):v is Record<string,unknown>=>!!v&&typeof v==='object'&&!Array.isArray(v);
const keys=(r:Record<string,unknown>,expected:string[])=>Object.keys(r).sort().join('|')===[...expected].sort().join('|');
/** Detail-only Webview bridge. Shared validator checks exact current field
 * presence/digest/revision; native host independently re-fetches and reviews.
 * No direct mutation, file, URL, search or fabricated list intent is accepted. */
export class LibraryInspectorBridge{
  private ready=false;
  private snapshot?:LibrarySnapshot;
  private accepted=new WebviewRequestSequence('library-');
  private disposed=false;
  constructor(private readonly send:(message:LibraryHostMessage)=>void,private readonly review:(command:FieldReview,viewRevision:number)=>void){}
  publish(snapshot:LibrarySnapshot){
    if(this.disposed)return false;
    const decoded=decodeLibraryHostMessage({version:1,type:'library.snapshot',snapshot:structuredClone(snapshot)});
    if(!decoded||decoded.type!=='library.snapshot'||decoded.snapshot.mode!=='detail'){this.clear();return false;}
    this.snapshot=decoded.snapshot;if(this.ready)this.send(decoded);return true;
  }
  receive(raw:unknown){
    if(this.disposed)return false;
    if(record(raw)&&keys(raw,['version','type'])&&raw.version===1&&raw.type==='library.ready'&&!this.ready){
      this.ready=true;this.send(this.snapshot?{version:1,type:'library.snapshot',snapshot:this.snapshot}:{version:1,type:'library.clear'});return true;
    }
    if(!this.ready||!this.snapshot||!record(raw)||!keys(raw,['version','type','expectedViewRevision','requestId','command'])||typeof raw.requestId!=='string'||!record(raw.command)||
      !keys(raw.command,['kind','itemId','expectedRevision','expectedManifestSha256','field','action'])||raw.command.kind!=='review_field')return false;
    const command=matchLibraryIntent(this.snapshot,raw);
    if(!command||command.kind!=='review_field'||!this.accepted.admit(raw.requestId))return false;
    this.review(command,this.snapshot.viewRevision);return true;
  }
  clear(){this.snapshot=undefined;if(this.ready)this.send({version:1,type:'library.clear'});}
  dispose(){this.ready=false;this.snapshot=undefined;this.disposed=true;}
}
