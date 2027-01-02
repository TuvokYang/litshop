// Development-only read-only bridge, not a production HTTP RPC service.
import http,{type IncomingMessage,type ServerResponse} from 'node:http';
import {lstat,readFile} from 'node:fs/promises';
import path from 'node:path';
import {randomUUID} from 'node:crypto';
import {ApplicationClient,canonicalScope} from '../../vscode/src/rpc';
import {hostProbe} from '../../vscode/src/host';
import {localPreviewOrigin} from './launch_options';
import {metadataLookupQuery} from './metadata_search';
import {LiveAssets,plainPath,type WatchSource} from './assets';
import {LiveAngularAssets} from './angular_assets';
import {LibraryInspectorModel} from '../../vscode/src/library_inspector_model';
import {ResearchProgressModel} from '../../vscode/src/research_progress_model';
import {readTaskHistorySnapshot,readCoordinatorHistorySnapshot} from '../../vscode/src/coordinator_history_model';
import {readHandoffSnapshot,readHandoffDetailSnapshot,projectSignalRoute} from '../../vscode/src/handoff_history_model';
import {decodeHandoffQuery,matchHandoffDetail,type HandoffHistory} from '../../../ui/webview/src/handoff-presentation';
import {readCoordinatorSnapshot} from '../../vscode/src/coordinator_progress_model';
import {decodeEvidenceQuery} from '../../../ui/webview/src/research-evidence-presentation';
import {decodeHostMessage} from '../../../ui/webview/src/contracts';
import {decodeTaskCardDetailQuery} from '../../../ui/webview/src/task-card-details';
import {boardSequence,decodeBoardEventBatch,type BoardEventBatch,type BoardEvent,type BoardSignal} from '../../../ui/webview/src/research-board-events';
import {ResearchEvidenceSelection,IndependentWorkspaceState,type ItemCursor,type SealedResultCursor,type IndependentChatSummary,type ItemSummary,type ResearchSummary} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';

const marker={version:1,purpose:'litshop-dev-preview'};
const MAX_BODY=2048,MAX_WAITING=8,MAX_JSON=1024*1024;
const isUuid=(s:unknown):s is string=>typeof s==='string'&&s!=='00000000-0000-0000-0000-000000000000'&&/^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$/.test(s);
const decimal=(s:unknown):s is string=>typeof s==='string'&&/^[1-9][0-9]{0,19}$/.test(s)&&BigInt(s)<=18446744073709551615n;
const safeObject=(x:unknown):x is Record<string,unknown>=>!!x&&typeof x==='object'&&!Array.isArray(x);
const exact=(x:unknown,keys:string[]):x is Record<string,unknown>=>safeObject(x)&&Object.keys(x).sort().join('|')===[...keys].sort().join('|');
class Problem extends Error{constructor(readonly status:number,readonly code:string){super(code);}}
const bad=()=>new Problem(400,'invalid_request');
const stale=()=>new Problem(409,'stale_selection');
const unavailable=()=>new Problem(503,'unavailable');
export type IndependentPreviewMode='read'|'create';
export async function previewScope(root:string,daemon:string,history=false,independent?:IndependentPreviewMode){
  await plainPath(root,'directory');
  // Marker is explicit, opt-in development use only. No discovery or user's default library.
  const markerPath=await plainPath(path.join(root,'.litshop-preview.json'),'file');
  if((await lstat(markerPath)).size>1024)throw Error('Invalid preview fixture marker');
  const actual=JSON.parse(await readFile(markerPath,'utf8'));
  if(!exact(actual,['version','purpose'])||actual.version!==marker.version||actual.purpose!==marker.purpose)throw Error('Missing explicit development preview marker');
  const library=await plainPath(path.join(root,'library'),'directory');
  let researchBase:string|undefined;
  try{await lstat(path.join(root,'studies'));researchBase=await plainPath(path.join(root,'studies'),'directory');}catch(e){if((e as NodeJS.ErrnoException).code!=='ENOENT')throw e;}
  await plainPath(daemon,'file');
  const progressArchiveBase=history?await plainPath(path.join(root,'config','litshop'),'directory'):undefined;
  const independentChatRoot=independent?await plainPath(path.join(root,'config','litshop'),'directory'):undefined;
  const independentChatWorkspaceBase=independent==='create'?await plainPath(path.join(root,'chats'),'directory'):undefined;
  const scope=await canonicalScope({executable:daemon,library,researchBase,...(progressArchiveBase?{progressArchiveBase}:{}),...(independentChatRoot?{independentChatRoot}:{}),...(independentChatWorkspaceBase?{independentChatWorkspaceBase}:{})});
  if(scope.executable!==daemon||scope.library!==library||scope.researchBase!==researchBase||scope.progressArchiveBase!==progressArchiveBase||scope.independentChatRoot!==independentChatRoot||scope.independentChatWorkspaceBase!==independentChatWorkspaceBase||scope.metadataWrites)throw Error('Preview reviewed scope mismatch');
  return scope;
}
const headers=(res:ServerResponse)=>{
  res.setHeader('Cache-Control','no-store');res.setHeader('X-Content-Type-Options','nosniff');res.setHeader('Referrer-Policy','no-referrer');res.setHeader('X-Frame-Options','DENY');
  res.setHeader('Content-Security-Policy',"default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; font-src 'self'; form-action 'none'; frame-ancestors 'none'; base-uri 'none'; object-src 'none'");
  res.setHeader('Cross-Origin-Resource-Policy','same-origin');
};
const json=(res:ServerResponse,status:number,body:unknown)=>{const b=Buffer.from(JSON.stringify(body));if(b.length>MAX_JSON)throw unavailable();res.writeHead(status,{'Content-Type':'application/json; charset=utf-8','Content-Length':b.length});res.end(b);};
async function body(req:IncomingMessage,maxBody=MAX_BODY){
  if(!/^application\/json(?:;\s*charset=utf-8)?$/i.test(req.headers['content-type']??''))throw bad();
  if(req.headers['content-length']&&(!/^\d+$/.test(req.headers['content-length'])||Number(req.headers['content-length'])>maxBody))throw bad();
  const chunks:Buffer[]=[];let count=0;
  for await(const b of req){const chunk=Buffer.isBuffer(b)?b:Buffer.from(b);count+=chunk.length;if(count>maxBody)throw bad();chunks.push(chunk);}
  let text:string,value:unknown;try{text=new TextDecoder('utf-8',{fatal:true}).decode(Buffer.concat(chunks));value=JSON.parse(text);}catch{throw bad();}
  if(!safeObject(value)||Object.keys(value).length!==(text.match(/"(?:[^"\\]|\\.)*"\s*:/g)??[]).length)throw bad(); // Flat selected IDs only; reject duplicate keys.
  return value;
}
function exactRows<T extends {id:string}>(rows:T[]){if(rows.length>64||rows.some(r=>!isUuid(r.id))||new Set(rows.map(r=>r.id)).size!==rows.length)throw unavailable();return new Map(rows.map(r=>[r.id,r]));}

export async function openPreview(options:{root:string;daemon:string;assets:string;port:number;locale?:'en-US'|'zh-CN';visibleOrigin?:string;diagnostics?:boolean;watchSource?:WatchSource;history?:boolean;independent?:IndependentPreviewMode;angularAssets?:string}){
  const visibleOrigin=localPreviewOrigin(options.visibleOrigin),visibleHost=visibleOrigin?.slice('http://'.length);
  const angular=options.angularAssets?await LiveAngularAssets.open(options.angularAssets):undefined;
  const scope=await previewScope(options.root,options.daemon,options.history===true,options.independent),files=angular?undefined:await LiveAssets.open(options.assets,options.watchSource);
  let client:ApplicationClient;
  try{client=await ApplicationClient.connect(scope,hostProbe([],false),undefined,15000);}catch(e){await files?.close();throw e;}
  let port=0,closed=false,pending=0,diagnosticCount=0;
  function denied(reason:'transport'|'host'|'fetch-site'|'origin'|'api-header'|'post-origin'):never{
    if(options.diagnostics&&diagnosticCount++<20)process.stderr.write('Preview rejected: '+reason+'\n');
    throw new Problem(403,'forbidden');
  }
  let library=new Map<string,ItemSummary>(),projects=new Map<string,ResearchSummary>(),chats=new Map<string,IndependentChatSummary>();
  let chatCursor:bigint|undefined;
  let ordinaryCursor:{token:string;cursor:ItemCursor;query?:string}|undefined;
  // Only the current ordinary page has a one-use reload anchor. Keep its
  // start key and query in the preview owner, never in browser storage.
  let ordinaryRestore:{token:string;cursor?:ItemCursor;query?:string}|undefined;
  let libraryResultScope=false,resultCursor:{token:string;cursor:SealedResultCursor}|undefined;
  const safeChat=(r:IndependentChatSummary)=>({id:r.chatId,title:r.title,revision:r.revision.toString(),messageCount:r.messageCount,workspaceReady:r.workspaceState===IndependentWorkspaceState.READY});
  async function chatPage(before?:bigint){
    if(!client.canReadIndependentChats)throw unavailable();
    if(before===undefined){chats.clear();chatCursor=undefined;}else if(chatCursor!==before||chats.size>=256)throw stale();
    const page=await client.independentChats(before),rows=page.chats;
    for(const row of rows){if(!isUuid(row.chatId)||chats.has(row.chatId))throw stale();chats.set(row.chatId,row);}
    chatCursor=chats.size<256?page.nextBefore:undefined;
    return {chats:rows.map(safeChat),...(chatCursor?{nextBefore:chatCursor.toString()}:{}),hasMore:!!page.nextBefore};
  }
  const literature=new LibraryInspectorModel(),progress=new ResearchProgressModel();
  let handoffIssued:HandoffHistory|undefined;
  let journalCheckpoint:{projectId:string;generation:string;watermark:string;includesCoordinator:boolean;includesSignals:boolean}|undefined;
  const locale=options.locale??'zh-CN';
  // Single explicit local preview owner, serial selection state, bounded admission.
  let tail:Promise<unknown>=Promise.resolve();
  async function ordinaryPage(token?:string,newQuery?:string,restoreToken?:string){
    if(token!==undefined&&(libraryResultScope||ordinaryCursor?.token!==token))throw stale();
    if(restoreToken!==undefined&&(libraryResultScope||ordinaryRestore?.token!==restoreToken))throw stale();
    const cursor=restoreToken!==undefined?ordinaryRestore?.cursor:token===undefined?undefined:ordinaryCursor?.cursor;
    const query=restoreToken!==undefined?ordinaryRestore?.query:token===undefined?newQuery:ordinaryCursor?.query;
    // The actual RPC keyset cursor stays private. Each new page replaces the
    // preceding selection scope and consumes the opaque token exactly once.
    ordinaryCursor=undefined;ordinaryRestore=undefined;resultCursor=undefined;library.clear();literature.clear();libraryResultScope=false;
    try{
      const page=query===undefined?await client.list(cursor):await client.search(metadataLookupQuery(query),cursor);const rows=exactRows(page.items);
      if(page.next){
        const last=page.items.at(-1);
        if(page.items.length!==64||!last||last.id!==page.next.id||last.title!==page.next.title||cursor&&cursor.id===page.next.id&&cursor.title===page.next.title)throw stale();
        ordinaryCursor={token:randomUUID(),cursor:page.next,query};
      }
      library=rows;ordinaryRestore={token:randomUUID(),cursor,query};
      return {items:page.items.map(i=>({id:i.id,title:i.title,revision:i.revision.toString()})),restoreToken:ordinaryRestore.token,hasMore:!!ordinaryCursor,...(ordinaryCursor?{nextToken:ordinaryCursor.token}:{}),...(query!==undefined?{query}:{})};
    }catch{ordinaryCursor=undefined;ordinaryRestore=undefined;library.clear();throw token===undefined&&restoreToken===undefined?unavailable():stale()}
  }
  async function resultPage(token?:string){
    if(!client.canReadSealedResults)throw unavailable();
    if(token!==undefined&&(!libraryResultScope||resultCursor?.token!==token))throw stale();
    const cursor=token===undefined?undefined:resultCursor?.cursor;
    // Only the host retains the actual generation/candidate cursor. A browser
    // token is single-use, tied to this currently displayed result root.
    ordinaryCursor=undefined;ordinaryRestore=undefined;resultCursor=undefined;library.clear();literature.clear();libraryResultScope=true;
    try{
      const page=await client.sealedResults(cursor);library=exactRows(page.items);
      if(page.next)resultCursor={token:randomUUID(),cursor:page.next};
      return {items:page.items.map(i=>({id:i.id,title:i.title,revision:i.revision.toString()})),examined:page.examined,unverified:page.unverified,hasMore:!!resultCursor,...(resultCursor?{nextToken:resultCursor.token}:{})};
    }catch{library.clear();throw token===undefined?unavailable():stale()}
  }
  async function api(req:IncomingMessage,url:string){
    if(client.isClosed)throw unavailable();
    const method=req.method;
    if(method==='GET'&&url==='/api/preview/capabilities')return {version:1,readOnly:true,library:true,libraryMetadataSearch:true,libraryPageRestore:true,researchProgress:client.canReadProgress,...(client.canReadSealedResults?{sealedResearchResultList:true}:{}),...(client.canReadIndependentChats?{independentChatRead:true}:{}),...(client.canCreateIndependentChat?{independentChatCreate:true}:{}),...(client.canReadProgress?{researchTaskDetails:true}:{}),...(client.canReadProgressEvents?{researchProgressEvents:true}:{}),...(client.canReadCoordinatorProgress?{researchCoordinatorProgress:true}:{}),...(client.canReadCoordinatorHistory?{researchCoordinatorHistory:true}:{}),...(client.canReadTaskHistory?{researchTaskHistory:true}:{}),...(client.canReadHandoffHistory?{researchHandoffHistory:true}:{}),...(client.canReadBoardSignals&&client.canReadProgressEvents?{researchBoardSignals:true}:{}),...(client.canReadResearchEvidence?{researchEvidence:true}:{}),...(client.canReadCoordinatorEvents?{researchProgressCoordinatorEvents:true}:{})};
    if(method==='GET'&&url==='/api/preview/library')return ordinaryPage();
    if(method==='GET'&&url==='/api/preview/library/results')return resultPage();
    if(method==='GET'&&url==='/api/preview/research'){
      projects.clear();if(!client.capabilities.researchRead)return {projects:[],hasMore:false};
      const page=await client.studies();projects=exactRows(page.projects);
      return {projects:page.projects.map(p=>({id:p.id,name:p.name,generation:p.generation.toString()})),hasMore:!!page.next};
    }
    if(method==='GET'&&url==='/api/preview/chats')return chatPage();
    if(method!=='POST')throw new Problem(404,'not_found');
    if(!['/api/preview/library/search','/api/preview/library/page','/api/preview/library/restore','/api/preview/library/results/page','/api/preview/library/select','/api/preview/research/select','/api/preview/research/task','/api/preview/research/task-details','/api/preview/research/evidence','/api/preview/research/events','/api/preview/research/coordinator','/api/preview/research/coordinator-history','/api/preview/research/task-history','/api/preview/research/handoffs','/api/preview/research/handoff-detail','/api/preview/chats/page','/api/preview/chats/read','/api/preview/chats/create','/api/preview/clear'].includes(url))throw new Problem(404,'not_found');
    const data=await body(req,url==='/api/preview/library/search'?24576:MAX_BODY);
    if(url==='/api/preview/library/search'){if(!exact(data,['query'])||typeof data.query!=='string'||!data.query.trim()||data.query!==data.query.trim()||data.query.includes('\0')||Buffer.byteLength(data.query,'utf8')>4096)throw bad();return ordinaryPage(undefined,data.query);}
    if(url==='/api/preview/library/restore'){if(!exact(data,['token'])||!isUuid(data.token))throw bad();return ordinaryPage(undefined,undefined,data.token);}
    if(url==='/api/preview/library/page'){if(!exact(data,['token'])||!isUuid(data.token))throw bad();return ordinaryPage(data.token);}
    if(url==='/api/preview/library/results/page'){if(!exact(data,['token'])||!isUuid(data.token))throw bad();return resultPage(data.token);}
    if(url==='/api/preview/chats/page'){
      if(!exact(data,['before'])||!decimal(data.before))throw bad();
      return chatPage(BigInt(data.before));
    }
    if(url==='/api/preview/chats/read'){
      if(!client.canReadIndependentChats)throw unavailable();
      if(!exact(data,['chatId','revision','messageIndex','byteOffset'])||!isUuid(data.chatId)||!decimal(data.revision)||typeof data.messageIndex!=='number'||!Number.isInteger(data.messageIndex)||data.messageIndex<0||data.messageIndex>8192||typeof data.byteOffset!=='number'||!Number.isInteger(data.byteOffset)||data.byteOffset<0||data.byteOffset>2*1024*1024)throw bad();
      const row=chats.get(data.chatId);if(!row||row.revision.toString()!==data.revision)throw stale();
      try{
        const page=await client.readIndependentChat(row,{messageIndex:data.messageIndex,byteOffset:data.byteOffset});
        return {summary:safeChat(page.summary!),chunks:page.chunks.map(c=>({messageIndex:c.messageIndex,byteOffset:c.byteOffset,human:c.human,text:c.text,messageComplete:c.messageComplete})),...(page.next?{next:{messageIndex:page.next.messageIndex,byteOffset:page.next.byteOffset}}:{})};
      }catch{throw stale()}
    }
    if(url==='/api/preview/chats/create'){
      if(!client.canCreateIndependentChat)throw unavailable();
      if(!exact(data,['chatId'])||!isUuid(data.chatId)||data.chatId[14]!=='4'||!/[89ab]/.test(data.chatId[19]))throw bad();
      // Only an explicitly chosen private preview owner workspace base;
      // no data paths, runtime attach, prompt or execution commands.
      if(chats.size>=256&&!chats.has(data.chatId))throw unavailable();
      try{const row=await client.createIndependentChat(data.chatId);chats.set(row.chatId,row);return safeChat(row);}catch{throw stale()}
    }
    if(url==='/api/preview/library/select'){
      if(!exact(data,['itemId','revision'])||!isUuid(data.itemId)||!decimal(data.revision))throw bad();
      const row=library.get(data.itemId);if(!row||row.revision.toString()!==data.revision)throw stale();
      try{const snapshot=await literature.select(client,row,locale,false,libraryResultScope);if(!snapshot)throw stale();return {version:1,type:'library.snapshot',snapshot};}catch{literature.clear();throw stale();}
    }
    if(url==='/api/preview/research/select'){
      if(!exact(data,['projectId','generation'])||!isUuid(data.projectId)||!decimal(data.generation))throw bad();
      if(!client.canReadProgress)throw unavailable();
      const row=projects.get(data.projectId);if(!row||row.generation.toString()!==data.generation)throw stale();
      try{handoffIssued=undefined;const snapshot=await progress.selectProject(client,row);const message=decodeHostMessage({version:1,type:'research.snapshot',snapshot});if(!message||message.type!=='research.snapshot')throw stale();return message;}catch{await progress.clear();throw stale();}
    }
    if(url==='/api/preview/research/task'){
      if(!exact(data,['projectId','taskId','revision'])||!isUuid(data.projectId)||!isUuid(data.taskId)||typeof data.revision!=='number'||!Number.isSafeInteger(data.revision)||data.revision<=0)throw bad();
      if(!client.canReadProgress)throw unavailable();
      try{handoffIssued=undefined;const snapshot=await progress.selectTask(data.projectId,data.revision,data.taskId);const message=decodeHostMessage({version:1,type:'research.snapshot',snapshot});if(!message||message.type!=='research.snapshot')throw stale();return message;}catch{await progress.clear();throw stale();}
    }
    if(url==='/api/preview/research/coordinator'){
      if(!client.canReadCoordinatorProgress)throw unavailable();
      if(!exact(data,['projectId','generation','revision'])||!isUuid(data.projectId)||!decimal(data.generation)||typeof data.revision!=='number'||!Number.isSafeInteger(data.revision)||data.revision<1)throw bad();
      const held=progress.reviewedBoardProject(data.projectId,data.revision);if(!held||held.header.scope?.projectGeneration.toString()!==data.generation)throw stale();
      try{return await readCoordinatorSnapshot(client,held.header,data.revision)}catch{throw stale()}
    }
    if(url==='/api/preview/research/evidence'){
      const q=decodeEvidenceQuery(data);if(!q)throw bad();if(!client.canReadResearchEvidence)throw unavailable();
      const held=progress.reviewedBoardProject(q.projectId,q.viewRevision);if(!held||held.header.scope?.projectGeneration.toString()!==q.generation)throw stale();
      try{const page=await client.readResearchEvidence(held.header,q.selection==='references'?ResearchEvidenceSelection.REFERENCES:ResearchEvidenceSelection.CLAIMS,q.offset);if(progress.snapshot!==held.snapshot)throw stale();return page}catch{throw stale()}
    }
    if(url==='/api/preview/research/task-details'){
      const q=decodeTaskCardDetailQuery(data);if(!q)throw bad();if(!client.canReadProgress)throw unavailable();
      // An inspection failure cannot clear/rebind the actual visible selection.
      // The model verifies exact held project identity, generation and task.
      try{const detail=await progress.inspectTaskCard(q);if(!detail)throw stale();return detail;}catch{throw stale();}
    }
    if(url==='/api/preview/research/coordinator-history'){
      if(!client.canReadCoordinatorHistory)throw unavailable();
      if(!exact(data,['projectId','generation','revision','conversationId','mainRevision'])||!isUuid(data.projectId)||!decimal(data.generation)||typeof data.revision!=='number'||!Number.isSafeInteger(data.revision)||data.revision<1||!isUuid(data.conversationId)||!decimal(data.mainRevision))throw bad();
      const held=progress.reviewedBoardProject(data.projectId,data.revision);if(!held||held.header.scope?.projectGeneration.toString()!==data.generation)throw stale();
      try{const coord=await readCoordinatorSnapshot(client,held.header,data.revision);if(coord.main?.conversationId!==data.conversationId||coord.main.revision!==data.mainRevision)throw stale();return await readCoordinatorHistorySnapshot(client,held.header,coord)}catch{throw stale()}
    }
    if(url==='/api/preview/research/task-history'){
      if(!client.canReadTaskHistory)throw unavailable();
      if(!exact(data,['projectId','generation','revision','taskId','attemptId'])||!isUuid(data.projectId)||!decimal(data.generation)||typeof data.revision!=='number'||!Number.isSafeInteger(data.revision)||data.revision<1||!isUuid(data.taskId)||!isUuid(data.attemptId))throw bad();
      const held=progress.reviewedTaskHistory(data.projectId,data.generation,data.revision,data.taskId,data.attemptId);if(!held)throw stale();
      try{return await readTaskHistorySnapshot(client,held.header,data.taskId,data.attemptId,held.claimRevision,data.revision)}catch{throw stale()}
    }
    if(url==='/api/preview/research/handoffs'||url==='/api/preview/research/handoff-detail'){
      if(!client.canReadHandoffHistory)throw unavailable();
      const detail=url.endsWith('/handoff-detail');if(!exact(data,['projectId','generation','revision','participantId','participantKind',...(detail?['eventId']:[])]))throw bad();
      const q=decodeHandoffQuery({projectId:data.projectId,generation:data.generation,viewRevision:data.revision,participant:{id:data.participantId,kind:data.participantKind}});
      if(!q)throw bad();const held=progress.reviewedHandoffScope(q);if(!held)throw stale();
      try{
        if(detail){
          const issued=handoffIssued,request=issued&&matchHandoffDetail(issued,{...q,eventId:data.eventId}),row=request&&issued?.rows.find(r=>r.eventId===request.eventId);
          if(!request||!row)throw stale();const result=await readHandoffDetailSnapshot(client,held.header,request,row);
          if(handoffIssued!==issued||progress.snapshot!==held.snapshot)throw stale();return result;
        }
        handoffIssued=undefined;
        const main=client.canReadCoordinatorProgress?await readCoordinatorSnapshot(client,held.header,q.viewRevision):undefined;
        if(progress.snapshot!==held.snapshot)throw stale();
        const history=await readHandoffSnapshot(client,held.header,q,held.tasks,main);
        if(progress.snapshot!==held.snapshot)throw stale();handoffIssued=history;return history;
      }catch(e){if(e instanceof Problem)throw e;throw stale()}
    }
    if(url==='/api/preview/research/events'){
      if(!exact(data,['projectId','generation','revision','afterSequence'])||!isUuid(data.projectId)||!decimal(data.generation)||typeof data.revision!=='number'||!Number.isSafeInteger(data.revision)||data.revision<=0||!boardSequence(data.afterSequence))throw bad();
      if(!client.canReadProgressEvents)throw unavailable();const held=progress.reviewedBoardProject(data.projectId,data.revision),scope=held?.header.scope;
      if(!held||!scope||scope.projectId!==data.projectId||scope.projectGeneration.toString()!==data.generation)throw stale();const generation=scope.projectGeneration.toString(),after=data.afterSequence,includeCoordinator=client.canReadCoordinatorEvents,includeSignals=client.canReadBoardSignals;
      if(after!=='0'&&(!journalCheckpoint||journalCheckpoint.projectId!==data.projectId||journalCheckpoint.generation!==generation||journalCheckpoint.watermark!==after||journalCheckpoint.includesCoordinator!==includeCoordinator||journalCheckpoint.includesSignals!==includeSignals))throw stale();
      const events:BoardEvent[]=[],initial=BigInt(after),high=scope.scheduleRevision??0n;let cursor=initial,discarded:bigint|undefined,gap=false,ended=false;
      // Every page belongs to the same held exact view. Do not publish or
      // advance high-water until the full bounded retained suffix is drained.
      try{for(let i=0;i<128;i++){const page=await client.readResearchProgressEvents(held.header,cursor,undefined,includeCoordinator);if(page.includeCoordinatorEvents!==includeCoordinator||page.highWaterSequence!==high||page.afterSequence!==cursor||discarded!==undefined&&discarded!==page.discardedThrough)throw stale();if(discarded===undefined){discarded=page.discardedThrough;gap=page.historyGap}
       for(const event of page.events){const timeMs=Number(event.timeMs);if(!Number.isSafeInteger(timeMs)||timeMs<=0||events.length>=4096)throw unavailable();events.push({sequence:event.sequence.toString(),timeMs,kind:event.kind,taskId:event.taskId,...(event.attemptId?{attemptId:event.attemptId}:{}),...(event.parentTaskId?{parentTaskId:event.parentTaskId}:{}),...(event.parentAttemptId?{parentAttemptId:event.parentAttemptId}:{}),...(event.todoId?{todoId:event.todoId}:{}),...(event.taskStatus!==undefined?{taskStatus:event.taskStatus}:{}),...(event.todoStatus!==undefined?{todoStatus:event.todoStatus}:{}),...(event.coordinatorConversationId?{coordinatorConversationId:event.coordinatorConversationId}:{}),...(event.childTaskId?{childTaskId:event.childTaskId}:{}),...(event.coordinatorOwner!==undefined?{coordinatorOwner:event.coordinatorOwner}:{})});}
       if(page.nextAfterSequence===undefined){ended=true;break}if(page.nextAfterSequence<=cursor||page.nextAfterSequence>high)throw stale();cursor=page.nextAfterSequence;
      }if(!ended||discarded===undefined)throw unavailable();
      const signals:BoardSignal[]=[];
      if(includeSignals){let next=initial,complete=false;for(let i=0;i<128;i++){const page=await client.readBoardSignals(held.header,next);if(page.afterSequence!==next||page.highWaterSequence!==high||progress.snapshot!==held.snapshot)throw stale();for(const row of page.rows){const source=row.source!,target=row.target!,route=projectSignalRoute(row),timeMs=Number(row.createdMs);if(!route||!Number.isSafeInteger(timeMs)||signals.length+events.length>=4096)throw unavailable();signals.push({eventId:row.eventId,sequence:row.sequence.toString(),generation:row.projectGeneration.toString(),timeMs,sourceTaskId:source.participantId,sourceTaskRevision:source.revision.toString(),sourceAttemptId:source.attemptId!,targetTaskId:target.participantId,targetTaskRevision:target.revision.toString(),...(row.receiveAttemptId?{receiveAttemptId:row.receiveAttemptId}:{}),summary:row.summary,route})}if(page.nextAfterSequence===undefined){complete=true;break}if(page.nextAfterSequence<=next||page.nextAfterSequence>high)throw stale();next=page.nextAfterSequence;}if(!complete)throw unavailable();}
      const batch:BoardEventBatch={projectId:data.projectId,generation,revision:data.revision,afterSequence:after,highWaterSequence:high.toString(),discardedThrough:discarded.toString(),historyGap:gap,events,...(includeCoordinator?{includesCoordinator:true as const}:{}),...(includeSignals?{signals}:{})};
       if(Buffer.byteLength(JSON.stringify(batch))>MAX_JSON||!decodeBoardEventBatch(batch))throw unavailable();journalCheckpoint={projectId:data.projectId,generation,watermark:batch.highWaterSequence,includesCoordinator:includeCoordinator,includesSignals:includeSignals};return batch;
      }catch(e){journalCheckpoint=undefined;if(e instanceof Problem)throw e;throw stale()}
    }
    if(!exact(data,['view'])||(data.view!=='library'&&data.view!=='research'))throw bad();
    if(data.view==='library'){literature.clear();library.clear();libraryResultScope=false;ordinaryCursor=undefined;ordinaryRestore=undefined;resultCursor=undefined;}else{handoffIssued=undefined;journalCheckpoint=undefined;chats.clear();chatCursor=undefined;await progress.clear()}return {ok:true};
  }
  const server=http.createServer({maxHeaderSize:8192,requestTimeout:25000},(req,res)=>{
    headers(res);const reject=(e:unknown)=>{if(res.headersSent){res.destroy();return;}const p=e instanceof Problem?e:unavailable();json(res,p.status,{error:p.code});};
    try{
      const host=req.headers.host,url=req.url??'';
      if(req.socket.remoteAddress!=='127.0.0.1')denied('transport');
      if(!host||!['127.0.0.1:'+port,'localhost:'+port,visibleHost].includes(host))denied('host');
      if(req.headers['sec-fetch-site']==='cross-site'||req.headers['sec-fetch-site']==='same-site')denied('fetch-site');
      const origin=req.headers.origin,allowedOrigin=origin!==undefined&&(origin==='http://'+host||origin===visibleOrigin);
      if(origin!==undefined&&!allowedOrigin)denied('origin');
      if(!url.startsWith('/api/preview/')){
        if(angular&&req.method==='GET'&&url==='/'){res.writeHead(302,{'Location':'/angular/'});res.end();return;}
        // Angular opt-in is a single renderer; do not mix old page scripts
        // into this real-backend preview. The legacy-only build stays separate.
        const file=angular?angular.get(url):files?.get(url);if(req.method!=='GET'||!file)throw new Problem(404,'not_found');
        res.writeHead(200,{'Content-Type':file.type,'Content-Length':file.body.length});res.end(file.body);return;
      }
      if(req.headers['x-litshop-preview']!=='1')denied('api-header');
      if(req.method==='POST'&&!allowedOrigin)denied('post-origin');
      if(req.method==='GET'&&url==='/api/preview/assets-version'){if(angular){void angular.refresh().then(()=>json(res,200,angular.version)).catch(reject);}else if(files)json(res,200,files.version);else throw unavailable();return;}
      if(closed||pending>=MAX_WAITING)throw unavailable();pending++;
      const run=tail.then(async()=>{if(closed||req.destroyed&&!req.complete)throw unavailable();json(res,200,await api(req,url));});tail=run.catch(()=>undefined);
      void run.catch(reject).finally(()=>{pending--;});
    }catch(e){reject(e);}
  });
  server.maxConnections=16;server.keepAliveTimeout=1500;server.headersTimeout=5000;server.maxHeadersCount=64;
  async function close(){if(closed)return;closed=true;server.closeAllConnections();await new Promise<void>(resolve=>server.close(()=>resolve()));await client.dispose();await tail.catch(()=>undefined);await files?.close();}
  try{await new Promise<void>((resolve,reject)=>{server.once('error',reject);server.listen(options.port,'127.0.0.1',()=>{server.removeListener('error',reject);resolve();});});const address=server.address();if(!address||typeof address==='string')throw Error('Invalid local preview listener');port=address.port;return {port,close};}
  catch(e){await close();throw e;}
}
