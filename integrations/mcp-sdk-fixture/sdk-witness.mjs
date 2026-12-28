import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import { Client, StreamableHTTPClientTransport, UnauthorizedError } from '@modelcontextprotocol/client';
import { Client as LegacyClient } from '@modelcontextprotocol/sdk/client/index.js';
import { StreamableHTTPClientTransport as LegacyTransport } from '@modelcontextprotocol/sdk/client/streamableHttp.js';
const [resource,itemId,revisionText,manifestUri,secondId]=process.argv.slice(2);
const server=new URL(resource);
const revision=Number(revisionText);
const callbackUrl=new URL('http://127.0.0.1:48881/callback');
assert.equal(server.hostname,'127.0.0.1');
assert.equal(server.protocol,'http:');
assert.equal(server.pathname,'/mcp');
const trace=[];
const authScopes=[];
const observations=[];
const warnings=[];
const safeFetch=async (input,init)=>{
  const u=new URL(input instanceof Request?input.url:input);
  assert.equal(u.origin,server.origin,'fixture never contacts any other service');
  const h=new Headers(init?.headers??(input instanceof Request?input.headers:undefined));
  const method=init?.method??(input instanceof Request?input.method:'GET');
  const response=await fetch(input,init);
  trace.push({method,path:u.pathname,status:response.status,version:h.get('mcp-protocol-version'),mcpMethod:h.get('mcp-method'),hasBearer:h.has('authorization')});
  return response;
};
class OwnedOAuthProvider{
  constructor(){this.clients=new Map();this.tokenSets=new Map();}
  get redirectUrl(){return callbackUrl;}
  get clientMetadata(){return {client_name:'litshop SDK witness',application_type:'native',redirect_uris:[callbackUrl.href],grant_types:['authorization_code'],response_types:['code'],token_endpoint_auth_method:'none'};}
  state(){this.expectedState=crypto.randomBytes(32).toString('base64url');return this.expectedState;}
  clientInformation(ctx){return this.clients.get(ctx?.issuer??server.origin);}
  saveClientInformation(info,ctx){
    assert.equal(ctx?.issuer??info.issuer,server.origin);
    this.clients.set(server.origin,info);
  }
  tokens(ctx){return this.tokenSets.get(ctx?.issuer??server.origin);}
  saveTokens(tokens,ctx){
    assert.equal(ctx?.issuer??tokens.issuer,server.origin);
    this.tokenSets.set(server.origin,tokens);
  }
  saveCodeVerifier(verifier){this.verifier=verifier;}
  codeVerifier(){assert(this.verifier);return this.verifier;}
  discoveryState(){return this.discovery;}
  saveDiscoveryState(value){this.discovery=value;}
  invalidateCredentials(scope){
    if(scope==='all'||scope==='client')this.clients.clear();
    if(scope==='all'||scope==='tokens')this.tokenSets.clear();
    if(scope==='all'||scope==='verifier')this.verifier=undefined;
    if(scope==='all'||scope==='discovery')this.discovery=undefined;
  }
  redirectToAuthorization(url){
    assert.equal(url.origin,server.origin);
    assert.equal(url.pathname,'/oauth/authorize');
    assert.equal(url.searchParams.get('resource'),resource);
    assert.equal(url.searchParams.get('code_challenge_method'),'S256');
    assert.equal(url.searchParams.get('state'),this.expectedState);
    this.pending=new URL(url);
    authScopes.push(url.searchParams.get('scope'));
  }
  get sdkLogger(){return {warn:()=>warnings.push('sdk warning'),error:()=>warnings.push('sdk error')};}
  async complete(transport){
    const authUrl=this.pending;assert(authUrl,'official SDK did not initiate auth');
    this.pending=undefined;
    let response=await safeFetch(authUrl,{redirect:'manual'});
    assert.equal(response.status,302,'authorization starts a native review');
    let pending=new URL(response.headers.get('location'),server);
    assert.equal(pending.origin,server.origin);
    assert.equal(pending.pathname,'/oauth/pending');
    let callback;
    for(let i=0;i<100;i++){
      response=await safeFetch(pending,{redirect:'manual'});
      if(response.status===302){callback=new URL(response.headers.get('location'));break;}
      assert.equal(response.status,200);
      await new Promise(r=>setTimeout(r,30));
    }
    assert(callback,'native fixture decision was not received');
    assert.equal(callback.origin,callbackUrl.origin);
    assert.equal(callback.pathname,callbackUrl.pathname);
    assert.equal(callback.searchParams.get('state'),this.expectedState);
    assert.equal(callback.searchParams.get('iss'),server.origin);
    assert(callback.searchParams.has('code'));
    // RFC 9207 issuer-aware finishAuth; actual code/PKCE exchange by SDK.
    await transport.finishAuth(callback.searchParams);
    assert(this.tokens()?.access_token);
  }
}
function textPayload(result){
  assert.equal(result.isError??false,false,'SDK tool returned error');
  assert.equal(result.content[0].type,'text');
  return JSON.parse(result.content[0].text);
}
async function runCatalog(client,tag){
  const tools=await client.listTools();
  assert(tools.tools.some(t=>t.name==='search_library'));
  const excerptTool=tools.tools.find(t=>t.name==='get_verified_excerpt');
  assert(excerptTool&&excerptTool.inputSchema.properties.locator.oneOf.length===5&&excerptTool.annotations.readOnlyHint===true);
  const detailTool=tools.tools.find(t=>t.name==='get_item_details');
  assert(detailTool&&detailTool.inputSchema.properties.limit.maximum===32&&detailTool.annotations.readOnlyHint===true);
  const textTool=tools.tools.find(t=>t.name==="get_item_text");
  assert(textTool&&textTool.inputSchema.properties.limit.maximum===8192&&textTool.annotations.readOnlyHint===true);
  const prompts=await client.listPrompts();
  assert.equal(prompts.prompts.length,10);
  for(const descriptor of prompts.prompts){
    const p=await client.getPrompt({name:descriptor.name,arguments:{topic:'Owned synthetic research question',language:'en'}});
    assert.equal(p.messages[0].role,'user');
    assert(p.messages[0].content.text.includes('Owned synthetic research question'));
  }
  const search=textPayload(await client.callTool({name:'search_library',arguments:{query:'Owned SDK interoperability witness'}}));
  const found=Array.isArray(search)?search:search.items??search.results;
  assert(found?.some(i=>i.id===itemId),'search exact synthetic item missing');
  const item=textPayload(await client.callTool({name:'get_item',arguments:{id:itemId}}));
  assert.equal(item.id,itemId);
  assert.equal(item.title,'Owned SDK interoperability witness');
  const detail=textPayload(await client.callTool({name:'get_item_details',arguments:{id:itemId,revision:item.revision,kind:'attachments',limit:1}}));
  assert.equal(detail.total,item.attachments_count);
  assert.equal(detail.items[0].id,item.attachments[0].id);
  assert(!JSON.stringify(detail).includes('relative_path'));
  const titleBytes=Buffer.from(item.title,'utf8');
  const excerpt=textPayload(await client.callTool({name:'get_verified_excerpt',arguments:{id:itemId,revision:item.revision,locator:{kind:'title'},offset:0,length:titleBytes.length}}));
  assert.equal(excerpt.text,item.title);
  assert.equal(excerpt.text_sha256,crypto.createHash('sha256').update(titleBytes).digest('hex'));
  assert.equal(excerpt.selection.revision,item.revision);
  assert.match(excerpt.manifest_fingerprint,/^[0-9a-f]{64}$/);
  assert.equal(excerpt.offset_unit,'utf8_bytes');
  assert.equal((await client.listResources()).resources.length,0);
  observations.push({tag,tools:tools.tools.map(t=>t.name),prompts:prompts.prompts.length,itemFound:true,verifiedTitleExcerpt:true});
  return item;
}
async function requireStepUp(provider,transport,action){
  let failed;
  try{await action();}catch(error){failed=error;}
  assert(failed,'operation performed without an explicit scope step-up');
  assert(provider.pending,'SDK did not start the OAuth step-up');
  await provider.complete(transport);
  return await action();
}
async function main(){
  const provider=new OwnedOAuthProvider();
  let transport=new StreamableHTTPClientTransport(server,{authProvider:provider,fetch:safeFetch});
  let client=new Client({name:'Official v2 auto witness',version:'2.6.0'},{versionNegotiation:{mode:'auto'},capabilities:{}});
  // An unauthenticated connect must initiate actual DCR and PKCE discovery.
  let firstError;
  try{await client.connect(transport);}catch(error){firstError=error;}
  assert(firstError&&provider.pending,'initial connect did not require native consent');
  assert(firstError instanceof UnauthorizedError||firstError.cause instanceof UnauthorizedError||firstError.name==='UnauthorizedError','SDK did not return typed unauthorized');
  await provider.complete(transport);
  await client.close();
  transport=new StreamableHTTPClientTransport(server,{authProvider:provider,fetch:safeFetch});
  client=new Client({name:'Official v2 auto witness',version:'2.6.0'},{versionNegotiation:{mode:'auto'},capabilities:{}});
  await client.connect(transport);
  assert.equal(transport.sessionId,undefined,'modern stateless negotiation unexpectedly used session');
  assert(trace.some(t=>t.mcpMethod==='server/discover'&&t.version==='2026-07-28'&&t.status===200));
  assert.equal(provider.tokens().scope,'library:read');
  const initialBearer=provider.tokens().access_token;
  const item=await runCatalog(client,'v2-auto-read-only');
  assert(!observations.at(-1).tools.includes('add_note'));
  assert.equal((await client.listResourceTemplates()).resourceTemplates.length,0);
  // Reading an attachment with the old scope must challenge; official v2 SDK
  // computes a scope union and performs another genuine native approval flow.
  const manifest=await requireStepUp(provider,transport,()=>client.readResource({uri:manifestUri}));
  assert.equal(manifest.contents[0].mimeType,'application/json');
  const desc=JSON.parse(manifest.contents[0].text).attachments[0];
  const uri=desc.range_uri_template.replace('{offset}','0').replace('{length}',String(desc.size));
  const original=await client.readResource({uri});
  assert.equal(Buffer.from(original.contents[0].blob,'base64').toString(),'OWNED_SYNTHETIC_SDK_ATTACHMENT_V1\n');
  const excerptBytes=Buffer.from(original.contents[0].blob,'base64');
  const exactAttachment=textPayload(await client.callTool({name:'get_verified_excerpt',arguments:{
    id:itemId,revision,locator:{kind:'attachment_utf8',attachment_id:desc.attachment_id,version:desc.version,sha256:desc.sha256},
    offset:0,length:excerptBytes.length}}));
  assert.equal(exactAttachment.text,excerptBytes.toString('utf8'));
  assert.equal(exactAttachment.text_sha256,crypto.createHash('sha256').update(excerptBytes).digest('hex'));
  assert.equal(exactAttachment.selection.locator.sha256,desc.sha256);
  assert.equal((await client.listResourceTemplates()).resourceTemplates.length,2);
  assert(provider.tokens().scope.split(' ').includes('attachment:read'));
  observations.push({tag:'v2-read-resource-stepup',templates:2,exactOriginalBytes:true,verifiedAttachmentExcerpt:true});
  const note=()=>client.callTool({name:'add_note',arguments:{id:itemId,expected_revision:revision,text:'Owned SDK native-confirmed note'}});
  const written=textPayload(await requireStepUp(provider,transport,note));
  assert.equal(written.revision,revision+1);
  assert.equal(written.operation,'add_note');
  assert(provider.tokens().scope.split(' ').includes('item:write:notes'));
  assert(provider.tokens().scope.split(' ').includes('attachment:read'));
  observations.push({tag:'v2-native-write-stepup',exactRevision:true});
  const stagePayload=Buffer.from(Array.from({length:512*1024+73},(_,n)=>n%251));
  const hash=(data)=>crypto.createHash('sha256').update(data).digest('hex');
  const stageSpec={id:itemId,expected_revision:revision+1,operation_id:'b53c1db0-1735-4b3b-9968-1b5016a5cf22',
    file_name:'sdk-staged-original.bin',size:stagePayload.length,sha256:hash(stagePayload)};
  const begin=()=>client.callTool({name:'attachment_stage_begin',arguments:stageSpec});
  const stage=textPayload(await requireStepUp(provider,transport,begin)).stage;
  assert.equal(stage.received,0);assert.equal(stage.spec.size,stagePayload.length);
  const stageTools=(await client.listTools()).tools.map(t=>t.name);
  assert(stageTools.includes('attachment_stage_chunk')&&stageTools.includes('attachment_stage_commit')&&!stageTools.includes('metadata_batch_apply'));
  const first=stagePayload.subarray(0,512*1024),last=stagePayload.subarray(512*1024);
  const chunk=(offset,bytes)=>client.callTool({name:'attachment_stage_chunk',arguments:{stage_id:stage.stage_id,offset,data_base64:bytes.toString('base64'),sha256:hash(bytes)}});
  assert.equal(textPayload(await chunk(0,first)).stage.received,first.length);
  assert.equal(textPayload(await chunk(0,first)).stage.received,first.length);
  assert.equal(textPayload(await chunk(first.length,last)).stage.received,stagePayload.length);
  const before=textPayload(await client.callTool({name:'get_item',arguments:{id:itemId}}));
  assert.equal(before.attachments_count,1);assert.equal(before.revision,revision+1);
  const commit=()=>client.callTool({name:'attachment_stage_commit',arguments:{stage_id:stage.stage_id}});
  const firstCommit=textPayload(await commit());
  assert.equal(firstCommit.revision,revision+2);assert.equal(firstCommit.attachment.already_committed,false);
  const repeat=textPayload(await commit());
  assert.equal(repeat.attachment.already_committed,true);assert.equal(repeat.revision,firstCommit.revision);
  assert.equal(textPayload(await begin()).stage.stage_id,stage.stage_id);
  assert.equal(textPayload(await client.callTool({name:'attachment_stage_abort',arguments:{stage_id:stage.stage_id}})).discarded,true);
  observations.push({tag:'v2-staged-attachment-stepup',bytes:stagePayload.length,chunks:2,exactRetry:true});
  const batchOp='bc0239f5-30de-4efd-8b54-fefe5a992312';
  const applyBatch=()=>client.callTool({name:'metadata_batch_apply',arguments:{operation_id:batchOp,items:[
    {id:itemId,expected_revision:revision+2,add_tags:['sdk-reviewed']},
    {id:secondId,expected_revision:1,fields:{publication:'Owned SDK journal'}}
  ]}});
  const batch=textPayload(await requireStepUp(provider,transport,applyBatch));
  assert.equal(batch.operation_id,batchOp);assert.equal(batch.terminal,'completed');
  assert.deepEqual(batch.entries.map(e=>e.state),['committed','committed']);
  const receipt=textPayload(await client.callTool({name:'metadata_batch_status',arguments:{operation_id:batchOp}}));
  assert.deepEqual(receipt,batch);
  const newTools=(await client.listTools()).tools.map(t=>t.name);
  assert(newTools.includes('attachment_stage_commit')&&newTools.includes('metadata_batch_status'));
  observations.push({tag:'v2-batch-metadata-stepup',documents:2,exactReceipts:true});
  for(const scope of ['library:read','attachment:read','item:write:notes','item:write:attachments:staged','item:write:batch_metadata'])
    assert(provider.tokens().scope.split(' ').includes(scope));

  const pageArgs={id:itemId,revision:revision+3,kind:'attachments',limit:1};
  const page1=textPayload(await client.callTool({name:'get_item_details',arguments:pageArgs}));
  assert.equal(page1.total,2);assert.equal(page1.items.length,1);assert.match(page1.next_cursor,/^[A-Za-z0-9_-]{54}$/);
  const page2=textPayload(await client.callTool({name:'get_item_details',arguments:{...pageArgs,cursor:page1.next_cursor}}));
  assert.equal(page2.items.length,1);assert.equal(page2.next_cursor,null);assert.notEqual(page1.items[0].id,page2.items[0].id);
  assert.equal((await client.callTool({name:'get_item_details',arguments:{...pageArgs,kind:'notes',cursor:page1.next_cursor}})).isError,true);
  observations.push({tag:'v2-exact-detail-pagination',pages:2,opaqueCursor:true});
  const notes=textPayload(await client.callTool({name:'get_item_details',arguments:{id:itemId,revision:revision+3,kind:'notes'}}));
  const noteDetail=notes.items.find(n=>n.text==='Owned SDK native-confirmed note');
  assert(noteDetail);
  const textArgs={id:itemId,revision:revision+3,detail_id:noteDetail.id,field:'note_text',limit:16};
  const text1=textPayload(await client.callTool({name:'get_item_text',arguments:textArgs}));
  assert.equal(text1.offset_unit,'unicode_scalar');
  assert.match(text1.next_cursor,/^[A-Za-z0-9_-]{54}$/);
  const text2=textPayload(await client.callTool({name:'get_item_text',arguments:{...textArgs,cursor:text1.next_cursor}}));
  assert.equal(text1.text+text2.text,noteDetail.text);
  assert.equal(text2.next_cursor,null);
  const bearer=provider.tokens().access_token;
  await client.close();
  const oldTransport=new StreamableHTTPClientTransport(server,{authProvider:{token:async()=>initialBearer},fetch:safeFetch});
  const oldClient=new Client({name:'Original read-only grant witness',version:'2.6.0'},{versionNegotiation:{mode:{pin:'2026-07-28'}},capabilities:{}});
  await oldClient.connect(oldTransport);
  const oldTools=(await oldClient.listTools()).tools.map(t=>t.name);
  assert(!oldTools.includes('add_note')&&!oldTools.includes('attachment_stage_begin')&&!oldTools.includes('metadata_batch_status'));
  assert.equal((await oldClient.listResourceTemplates()).resourceTemplates.length,0);
  let oldDenied=false;
  try{await oldClient.callTool({name:'metadata_batch_status',arguments:{operation_id:batchOp}});}catch{oldDenied=true;}
  assert(oldDenied,'original bearer must not see privileged tool');
  let oldExcerptDenied=false;
  try{await oldClient.callTool({name:'get_verified_excerpt',arguments:{id:itemId,revision:revision+3,locator:{kind:'attachment_utf8',attachment_id:desc.attachment_id,version:desc.version,sha256:desc.sha256},offset:0,length:1}});}catch{oldExcerptDenied=true;}
  assert(oldExcerptDenied,'original bearer must not acquire attachment excerpt permission');
  assert.equal((await oldClient.callTool({name:'get_item_details',arguments:{...pageArgs,cursor:page1.next_cursor}})).isError,true,'another grant cannot continue this page');
  assert.equal((await oldClient.callTool({name:'get_item_text',arguments:{...textArgs,cursor:text1.next_cursor}})).isError,true,'old grant cannot continue text page');
  observations.push({tag:'v2-exact-text-pagination',pages:2,opaqueCursor:true});
  await oldClient.close();
  observations.push({tag:'v2-original-grant-not-widened',denied:true});
  // Explicit modern pin with actual official v2 SDK, same authorized fixture.
  const pinnedTransport=new StreamableHTTPClientTransport(server,{authProvider:{token:async()=>bearer},fetch:safeFetch});
  const pinnedClient=new Client({name:'Official v2 modern pin',version:'2.6.0'},{versionNegotiation:{mode:{pin:'2026-07-28'}},capabilities:{}});
  await pinnedClient.connect(pinnedTransport);
  assert.equal(pinnedTransport.sessionId,undefined);
  await runCatalog(pinnedClient,'v2-explicit-modern-pin');
  await pinnedClient.close();
  // Separate official v1 Streamable HTTP client exercises actual legacy init
  // and session headers. The token was issued by the genuine SDK OAuth flow.
  const legacyTransport=new LegacyTransport(server,{requestInit:{headers:{Authorization:'Bearer '+bearer}},fetch:safeFetch});
  const legacy=new LegacyClient({name:'Official v1 legacy witness',version:'1.32.3'},{capabilities:{}});
  await legacy.connect(legacyTransport);
  assert(legacyTransport.sessionId,'legacy initialize missing transport session');
  await runCatalog(legacy,'v1-legacy-initialize');
  await legacyTransport.terminateSession();
  await legacy.close();
  assert(trace.some(t=>t.path==='/oauth/register'&&t.status===201));
  assert(trace.some(t=>t.path==='/.well-known/oauth-protected-resource/mcp'&&t.status===200));
  assert(trace.some(t=>t.path==='/.well-known/oauth-authorization-server'&&t.status===200));
  assert.equal(trace.filter(t=>t.path==='/oauth/token'&&t.status===200).length,5);
  assert.equal(authScopes.length,5);
  assert(trace.some(t=>t.path==='/mcp'&&t.method==='POST'&&t.version==='2025-11-25'&&t.status===200));
  console.log(JSON.stringify({passed:true,officialSDKs:['@modelcontextprotocol/client@2.6.0','@modelcontextprotocol/sdk@1.32.3'],authScopes,observations,trace,warnings},null,2));
}
const watchdog=setTimeout(()=>{console.error('SDK fixture watchdog expired');process.exit(2);},90000);
try{await main();}catch(error){
  // Never include SDK error payloads, callback URLs, tokens or PKCE material.
  console.error(JSON.stringify({errorName:error.name,errorMessage:String(error.message).replaceAll(/(?:access_token|refresh_token|code|code_verifier|state)=[^\s&]+/g,'[redacted]').slice(0,500),authScopes,observations,trace,warnings},null,2));
  process.exitCode=1;
}finally{clearTimeout(watchdog);}
