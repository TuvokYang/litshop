'use strict';
// Real production popup command handlers + actual authenticated native HTTP
// connector. Browser-specific tabs/activeTab/scripting/storage are an explicit
// host double; the real DOM collector is tested separately in sandboxed
// Chromium. No claim of installed toolbar/extension permissions.
const assert=require('node:assert/strict');
const {spawn,execFileSync}=require('node:child_process');
const fs=require('node:fs');
const os=require('node:os');
const path=require('node:path');
const vm=require('node:vm');
const net=require('node:net');
const crypto=require('node:crypto');
const {once}=require('node:events');

const exe=process.argv[2];
if(!exe){console.error('Usage: node test_popup_command_path.js /path/to/litshop');process.exit(2);}
const root=fs.mkdtempSync(path.join(os.tmpdir(),'lit-popup-command-'));
const library=path.join(root,'library');
const binary=path.join(root,process.platform==='win32'?'litshop.exe':'litshop');
fs.copyFileSync(exe,binary);if(process.platform!=='win32')fs.chmodSync(binary,0o700);
const token=crypto.randomBytes(32).toString('base64url');
const fixtureOrigin='chrome-extension://abcdefghijklmnopqrstuvwxyzabcdef';
const pendingKey='lit_pending_capture_v1';
const store={};
const code=fs.readFileSync(path.join(__dirname,'popup.js'),'utf8');
let posts=0,scripts=0,mode='ok',proc,completed=false,firstPayload=null;
let activeTab=17,storageReadDenied=false,holdArrival,holdRelease;
const running=()=>proc&&proc.exitCode===null&&proc.signalCode===null;
process.once('beforeExit',()=>{if(!completed){console.error('Popup lifecycle did not complete');process.exitCode=1;}});
const sha=p=>crypto.createHash('sha256').update(fs.readFileSync(p)).digest('hex');
const cli=(...args)=>execFileSync(binary,['--library',library,...args],{encoding:'utf8'});
const rows=()=>cli('list').split('\n').filter(x=>x.includes('\t')).map(x=>x.split('\t',2));
const sleep=ms=>new Promise(ok=>setTimeout(ok,ms));
const portPromise=()=>new Promise((ok,no)=>{
  const s=net.createServer();s.on('error',no);s.listen(0,'127.0.0.1',()=>{const port=s.address().port;s.close(()=>ok(port));});
});
async function start(port){
  proc=spawn(binary,['--library',library,'connector','--port',String(port)],{env:{...process.env,LIT_CONNECTOR_TOKEN:token},stdio:['ignore','ignore','pipe']});
  proc.stderr.on('data',()=>{}); // never print local credentials or verbose errors
  for(let i=0;i<100;i++){
    try{const r=await fetch(`http://127.0.0.1:${port}/v1/status`,{headers:{Authorization:`Bearer ${token}`}});const j=await r.json();if(r.ok&&j.idempotent_capture===true)return j;}catch{}
    if(!running())throw Error('native connector exited');
    await sleep(50);
  }
  throw Error('native connector not ready');
}
async function stop(){
  if(!running())return;
  const exited=once(proc,'exit');
  proc.kill();
  await Promise.race([exited,sleep(3000)]);
  if(running()){proc.kill('SIGKILL');await exited;}
}
const pdfBytes=Buffer.from('%PDF-1.7\nself-authored capture fixture\n%%EOF\n');
const fixturePdf=(title,selection)=>({...fixture(title,selection),pdf:{mime:'application/pdf',sha256:crypto.createHash('sha256').update(pdfBytes).digest('hex'),data_base64:pdfBytes.toString('base64')}});
const fixture=(title,selection)=>({api_version:1,title,url:'https://example.invalid/synthetic',metadata:{title,type:'article-journal',author:[{family:'Doe',given:'Jane'}],DOI:'10.1234/popup'},html:'<html><body><p>Own evidence</p></body></html>',selection,resources:[],warnings:[]});
async function popup(port,data,lockApi=globalThis.navigator,privateTab=false){
  const items={};
  for(const id of ['port','token','remember','offline','pdf','save','check','forget','recover','discard','pending_controls','status']){
    items[id]={id,value:'',checked:false,disabled:false,hidden:false,textContent:'',handlers:{},addEventListener(event,fn){this.handlers[event]=fn;}};
  }
  items.port.value=String(port);items.offline.checked=true;items.pdf.checked=!!data.pdf;
  const api={
    storage:{local:{
      async get(keys){if(storageReadDenied)throw Error('synthetic unreadable storage');return Object.fromEntries(keys.filter(k=>k in store).map(k=>[k,structuredClone(store[k])]));},
      async set(values){Object.assign(store,structuredClone(values));},
      async remove(keys){for(const key of Array.isArray(keys)?keys:[keys])delete store[key];}
    }},
    tabs:{async query(filter){assert.equal(filter.active,true);assert.equal(filter.currentWindow,true);return [{id:activeTab,url:'https://example.invalid/synthetic',incognito:privateTab}];}},
    scripting:{async executeScript(request){scripts++;assert.equal(request.target.tabId,17);assert.equal(request.func.name,'collectPage');assert.deepEqual(Array.from(request.args),[true,'https://example.invalid/synthetic',!!data.pdf]);assert.ok(!JSON.stringify(request.args).includes(token));return [{result:structuredClone(data)}];}}
  };
  const localFetch=async(url,options)=>{
    const parsed=new URL(url);assert.equal(parsed.hostname,'127.0.0.1');assert.equal(Number(parsed.port),port);assert.equal(options.redirect,'error');assert.equal(options.credentials,'omit');
    const capture=parsed.pathname==='/v1/capture';
    if(mode==='switch-after-query'&&parsed.pathname==='/v1/status'){activeTab=99;mode='ok';}
    if(capture){
      const body=JSON.parse(options.body);assert.ok(!options.body.includes(token));assert.equal(body.operation_id,store[pendingKey].operation_id);assert.equal(body.expected_capture_scope,store[pendingKey].scope);posts++;
      if(mode==='fail-before-send'){mode='ok';throw Error('synthetic transport failure before submission');}
    }
    const response=await fetch(url,{...options,headers:{...options.headers,Origin:fixtureOrigin}});
    if(capture&&mode==='hold-lose-response'){mode='ok';assert.equal(response.status,201);await response.arrayBuffer();holdArrival();await new Promise(ok=>{holdRelease=ok;});throw Error('synthetic response lost after held native commit');}
    if(capture&&mode==='lose-committed-response'){mode='ok';firstPayload=JSON.parse(options.body);assert.equal(response.status,201);await response.arrayBuffer();throw Error('synthetic response lost after native commit');}
    return response;
  };
  vm.runInNewContext(code,{navigator:lockApi,browser:api,document:{getElementById:id=>items[id]},fetch:localFetch,crypto:crypto.webcrypto,URL,TextEncoder,TextDecoder,AbortSignal,Number,console,confirm:()=>true},{filename:'popup.js'});
  for(let i=0;i<100&&items.save.disabled&&!items.status.textContent.includes('recovery storage');i++)await sleep(5);
  assert.equal(items.save.disabled,storageReadDenied,'popup initialization safety state');
  return {items,click:async id=>{assert.equal(items[id].disabled,false);await items[id].handlers.click();return items.status.textContent;}};
}
async function main(){
  const port=await portPromise();cli('init');const initial=await start(port);
  try{
    console.log('Actual connector CLI SHA256',sha(binary));
    let ui=await popup(port,fixturePdf('Popup retry fixture','Selected independent evidence'));
    ui.items.token.value='bad_token_abcdefghijklmnopqrstuvwxyz1234';
    assert.match(await ui.click('check'),/authorization required/);
    assert.equal(store.token,undefined);
    ui.items.token.value=token;
    assert.match(await ui.click('check'),/Connected/);
    assert.equal(store.token,undefined,'token saved without explicit remember');
    // Storage failure must leave all capture actions disabled, even after
    // asynchronous init rejects, because an older retry could be committed.
    storageReadDenied=true;const failed=await popup(port,fixture('Unreadable storage','Never collect'));
    assert.equal(failed.items.save.disabled,true);assert.equal(failed.items.recover.disabled,true);assert.match(failed.items.status.textContent,/recovery storage/);assert.equal(posts,0);assert.equal(scripts,0);storageReadDenied=false;
    // A connector status roundtrip changes the host-double active tab. The
    // initial click target remains ID17; collector args prove exact URL binding.
    mode='switch-after-query';await ui.click('save');assert.equal(activeTab,99);assert.equal(rows().length,1);assert.equal(scripts,1);activeTab=17;
    const first=rows()[0][0];cli('delete',first,'--confirm');assert.equal(rows().length,0);
    mode='lose-committed-response';
    assert.match(await ui.click('save'),/synthetic response lost/);
    const p=structuredClone(store[pendingKey]);assert.ok(p.operation_id);
    assert.deepEqual(Object.keys(p).sort(),['operation_id','port','request_sha256','scope']);
    assert.equal(store.token,undefined);
    assert.equal(rows().length,1);
    const m=JSON.parse(cli('show',p.operation_id));assert.equal(m.title,'Popup retry fixture');assert.equal(m.notes[0].text,'Selected independent evidence');
    assert.equal(m.metadata.doi,'10.1234/popup');const pdf=m.attachments.find(x=>x.media_type==='application/pdf');assert.ok(pdf);assert.equal(pdf.sha256,crypto.createHash('sha256').update(pdfBytes).digest('hex'));assert.deepEqual(fs.readFileSync(path.join(library,'units',p.operation_id,pdf.relative_path)),pdfBytes);cli('verify',p.operation_id);
    // Restart the real native connector, then reopen the popup on a different
    // page. Recovery must find the already committed unit without collecting
    // that different page or submitting another capture.
    await stop();const restarted=await start(port);assert.equal(restarted.capture_scope,initial.capture_scope);
    const priorScripts=scripts,priorPosts=posts;
    ui=await popup(port,fixture('Different active page','Changed selection'));ui.items.token.value=token;
    assert.match(await ui.click('save'),/recovered earlier save/);
    assert.equal(scripts,priorScripts);assert.equal(posts,priorPosts);assert.equal(store[pendingKey],undefined);assert.equal(rows().length,1);
    // Independently exercise exact native POST replay after the real server
    // restart, and reject a changed payload or library scope under that UUID.
    const nativeHeaders={Authorization:`Bearer ${token}`,Origin:fixtureOrigin,'Content-Type':'application/json'};
    const endpoint=`http://127.0.0.1:${port}/v1/capture`;
    const replay=async body=>fetch(endpoint,{method:'POST',headers:nativeHeaders,body:JSON.stringify(body),redirect:'error'});
    assert.equal((await (await replay(firstPayload)).json()).unit_id,p.operation_id);
    assert.equal((await replay({...firstPayload,title:'Different payload'})).status,422);assert.equal((await replay({...firstPayload,pdf:{...firstPayload.pdf,sha256:'f'.repeat(64)}})).status,422);
    assert.equal((await replay({...firstPayload,expected_capture_scope:'f'.repeat(64)})).status,409);
    assert.equal(rows().length,1);assert.deepEqual(JSON.parse(cli('show',p.operation_id)),m);
    // Failure before any request arrived: changed page must NOT silently be
    // submitted with a new identity. Explicit discard allows a new capture.
    ui=await popup(port,fixture('Not committed fixture','Initial selection'));ui.items.token.value=token;
    mode='fail-before-send';assert.match(await ui.click('save'),/synthetic transport failure/);
    const unknown=store[pendingKey].operation_id;assert.equal(rows().length,1);
    ui=await popup(port,fixture('Changed page fixture','Different selection'));ui.items.token.value=token;
    const before=posts;assert.match(await ui.click('recover'),/not verified as committed/);
    assert.match(await ui.click('save'),/page, selection or resources changed/);
    assert.equal(posts,before);assert.equal(store[pendingKey].operation_id,unknown);assert.equal(rows().length,1);
    assert.match(await ui.click('discard'),/no library data changed/);
    assert.match(await ui.click('save'),/^Saved /);assert.equal(rows().length,2);
    // Two independent production popup contexts, same extension lock/storage.
    // Commit while A holds its response; B cannot overwrite/clear the receipt,
    // nor queue a delayed click against a possibly changed tab.
    const a=await popup(port,fixture('Concurrent owner fixture','A exact selection'));
    const b=await popup(port,fixture('Unreviewed second page','B selection'));
    a.items.token.value=token;b.items.token.value=token;
    const arrived=new Promise(ok=>{holdArrival=ok;});
    mode='hold-lose-response';const aSave=a.click('save');await arrived;
    const concurrent=structuredClone(store[pendingKey]),afterCommitPosts=posts,afterCommitScripts=scripts;
    try{
      assert.match(await b.click('save'),/Another connector window is saving/);
      assert.match(await b.click('discard'),/Another connector window is saving/);
      assert.deepEqual(store[pendingKey],concurrent);
      assert.equal(posts,afterCommitPosts);assert.equal(scripts,afterCommitScripts);
    }finally{holdRelease();}
    assert.match(await aSave,/synthetic response lost/);
    // B had never seen this receipt. Its stale discard only refreshes, even
    // though the confirm host double would answer true.
    assert.match(await b.click('discard'),/changed in another window/);
    assert.deepEqual(store[pendingKey],concurrent);
    assert.match(await b.click('recover'),/recovered earlier save/);
    assert.equal(store[pendingKey],undefined);assert.match(await a.click('discard'),/changed in another window/);
    assert.equal(posts,afterCommitPosts);assert.equal(scripts,afterCommitScripts);
    assert.equal(rows().length,3);
    assert.equal(JSON.parse(cli('show',concurrent.operation_id)).title,'Concurrent owner fixture');
    cli('delete',concurrent.operation_id,'--confirm');
    // Unsupported lock API and malformed recovery record fail closed.
    const noLock=await popup(port,fixture('No lock','Never collect'),{});noLock.items.token.value=token;
    assert.match(await noLock.click('save'),/locking unavailable/);assert.equal(posts,afterCommitPosts);assert.equal(scripts,afterCommitScripts);
    const privateUi=await popup(port,fixture('Private tab','Never collect'),globalThis.navigator,true);privateUi.items.token.value=token;
    assert.match(await privateUi.click('save'),/unavailable in private browsing/);
    storageReadDenied=true;
    assert.match(await b.click('save'),/unreadable storage/);storageReadDenied=false;
    assert.equal(posts,afterCommitPosts);assert.equal(scripts,afterCommitScripts);

    store[pendingKey]={operation_id:'invalid'};
    const damaged=await popup(port,fixture('Damaged recovery','Never collect'));damaged.items.token.value=token;
    assert.match(await damaged.click('save'),/Invalid recovery record/);assert.deepEqual(store[pendingKey],{operation_id:'invalid'});
    assert.match(await damaged.click('discard'),/no library data changed/);assert.equal(store[pendingKey],undefined);
    assert.equal(posts,afterCommitPosts);assert.equal(scripts,afterCommitScripts);
    console.log('Cross-popup Web Lock test: exact committed receipt preserved through concurrent save, stale discard, response loss, committed recovery and unsupported-lock denial.');
    // Explicit remember and forget affect only browser-side credentials.
    ui.items.remember.checked=true;assert.match(await ui.click('check'),/Connected/);assert.equal(store.token,token);
    assert.match(await ui.click('forget'),/Saved token removed/);assert.equal(store.token,undefined);assert.equal(rows().length,2);
    // An explicitly deleted capture is a tombstone, not authority to recreate.
    assert.equal(m.id,p.operation_id);cli('verify',p.operation_id);cli('delete',p.operation_id,'--confirm');
    const deleted=await fetch(`http://127.0.0.1:${port}/v1/capture-status/${p.operation_id}`,{headers:nativeHeaders});
    assert.equal((await deleted.json()).status,'deleted');
    assert.equal((await replay(firstPayload)).status,422);
    assert.equal(rows().length,1);
    console.log('Actual direct native POST replay, changed payload/scope denial and tombstone preservation PASS.');
    console.log('Actual popup command handlers + actual native auth/POST/status/restart + response-loss recovery + changed-page denial + token opt-in/forget + click-time tab identity + failed recovery storage PASS.');
    console.log('Host double: tabs, activeTab, scripting and storage; not actual installed toolbar or extension permission verification.');
    completed=true;
  }finally{await stop();fs.rmSync(root,{recursive:true,force:true});}
}
main().catch(async error=>{console.error(error);await stop();fs.rmSync(root,{recursive:true,force:true});process.exitCode=1;});
