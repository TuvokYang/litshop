import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp,mkdir,writeFile,readFile,rm,cp,rename,readdir} from 'node:fs/promises';
import os from 'node:os';import path from 'node:path';
import {createServer} from 'node:net';
import {request} from 'node:http';
import {toBinary} from '@bufbuild/protobuf';
import {InboundMcpOperation as Op,InboundMcpState as State,InboundMcpStatusSchema,type InboundMcpStatus}
  from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {NativeInboundMcpClient,canonicalInboundMcpLaunch,sameInboundMcpEntry} from '../src/inbound_mcp_native';

test('native embedded MCP commands are declared with connected-only palette entries',async()=>{
  const manifest=JSON.parse(await readFile(path.join(__dirname,'../package.json'),'utf8'));
  for(const [command,title] of [['litshop.openInboundMcp','Litshop: Embedded MCP'],['litshop.stopInboundMcp','Litshop: Stop Embedded MCP']]){
    const declarations=manifest.contributes.commands.filter((item:{command:string})=>item.command===command);
    assert.deepEqual(declarations,[{command,title}]);
    assert.ok(manifest.activationEvents.includes('onCommand:'+command));
    assert.deepEqual(manifest.contributes.menus.commandPalette.filter((item:{command:string})=>item.command===command),[{command,when:'litshop.connected'}]);
    assert.ok(!Object.entries(manifest.contributes.menus).some(([menu,items])=>menu!=='commandPalette'&&(items as {command:string}[]).some(item=>item.command===command)));
  }
});
async function synthetic(mode:string){
  const dir=await mkdtemp(path.join(os.tmpdir(),'litshop-inbound-mcp-mock-')),library=path.join(dir,'library'),store=path.join(dir,'auth'),executable=path.join(dir,'litshopd');
  await mkdir(library);await mkdir(store,{mode:0o700});await writeFile(path.join(store,'fixture-mode'),mode);
  await writeFile(executable,'#!'+process.execPath+'\nrequire('+JSON.stringify(path.join(__dirname,'inbound_mcp_peer.js'))+')\n',{mode:0o700});
  return {dir,library,store,executable};
}
test('exact native MCP startup and view, decline and deny, stale view/replay withheld',{skip:process.platform==='win32'},async()=>{
  const f=await synthetic('normal');let client:NativeInboundMcpClient|undefined;
  try{
    const approved=await canonicalInboundMcpLaunch(f,f.store,34534);client=await NativeInboundMcpClient.connect(approved);
    const initial=await client.status();assert.equal(initial.state,State.STOPPED);
    let reviews=0;
    assert.equal(await client.control(initial,Op.START,'',async r=>{reviews++;assert.equal(r.resource,'http://127.0.0.1:34534/mcp');assert.equal(r.entry,undefined);return false}),false);
    await assert.rejects(client.control(initial,Op.START,'',async()=>{reviews++;return true}),/stale/);
    assert.equal(await client.control(await client.status(),Op.START,'',async()=>{reviews++;return true}),true);
    let v=await client.status('p:');assert.equal(v.pendingCount,1);const entry=v.entries[0];assert.equal(entry.value.case,'pending');
    assert.equal(await client.control(v,Op.APPROVE,entry.id,async r=>{reviews++;assert.ok(r.entry&&sameInboundMcpEntry(entry,r.entry));return false}),false);
    v=await client.status('p:');assert.equal(v.pendingCount,1);
    assert.equal(await client.control(v,Op.DENY,entry.id,async r=>{reviews++;return !!r.entry&&sameInboundMcpEntry(entry,r.entry)}),true);
    assert.equal((await client.status('p:')).pendingCount,0);assert.equal(reviews,4);
    assert.equal(await readFile(path.join(f.store,'fixture-receipts'),'utf8'),'1:false\n1:true\n3:false\n4:true\n');
  }finally{await client?.dispose();await rm(f.dir,{recursive:true,force:true})}
});
test('native launch identity replacement and forged/repeated reviews never prompt consent',{skip:process.platform==='win32'},async()=>{
  const f=await synthetic('forged');
  try{
    const old=await canonicalInboundMcpLaunch(f,f.store,34534);await rename(f.store,path.join(f.dir,'preserved'));await mkdir(f.store,{mode:0o700});
    await assert.rejects(NativeInboundMcpClient.connect(old),/startup changed/);
  }finally{await rm(f.dir,{recursive:true,force:true})}
  for(const mode of ['forged','result-without-review','replay']){
    const fixture=await synthetic(mode);let client:NativeInboundMcpClient|undefined;
    try{
      client=await NativeInboundMcpClient.connect(await canonicalInboundMcpLaunch(fixture,fixture.store,34534));
      let calls=0;
      if(mode==='replay')assert.equal(await client.control(await client.status(),Op.START,'',async()=>{calls++;return true}),true);
      const v=await client.status();const operation=mode==='replay'?Op.APPROVE:Op.START,target=mode==='replay'?v.entries[0].id:'';
      await assert.rejects(client.control(v,operation,target,async()=>{calls++;return true}));
      assert.equal(calls,mode==='replay'?1:0);assert.equal(client.isClosed,true);
      if(mode==='replay')assert.equal(await readFile(path.join(fixture.store,'fixture-receipts'),'utf8'),'1:true\n');
      else await assert.rejects(readFile(path.join(fixture.store,'fixture-receipts')));
    }finally{await client?.dispose();await rm(fixture.dir,{recursive:true,force:true})}
  }
});
test('native modal completion after close cannot send a decision',{skip:process.platform==='win32'},async()=>{
  const f=await synthetic('normal');let client:NativeInboundMcpClient|undefined;
  try{
    client=await NativeInboundMcpClient.connect(await canonicalInboundMcpLaunch(f,f.store,34534));
    assert.equal(await client.control(await client.status(),Op.START,'',async()=>true),true);
    const v=await client.status('p:');
    let entered!:()=>void,decide!:()=>void;
    const shown=new Promise<void>(r=>entered=r),decision=new Promise<boolean>(r=>decide=()=>r(true));
    const work=client.control(v,Op.APPROVE,v.entries[0].id,async()=>{entered();return decision});
    const rejected=assert.rejects(work);await shown;await client.dispose();decide();await rejected;
    assert.equal(await readFile(path.join(f.store,'fixture-receipts'),'utf8'),'1:true\n');
  }finally{await client?.dispose();await rm(f.dir,{recursive:true,force:true})}
});

async function freePort():Promise<number>{
  const listener=createServer();await new Promise<void>((resolve,reject)=>{listener.once('error',reject);listener.listen(0,'127.0.0.1',resolve)});
  const address=listener.address();assert.ok(address&&typeof address!=='string');
  await new Promise<void>((resolve,reject)=>listener.close(e=>e?reject(e):resolve()));return address.port;
}
function http(port:number,method:string,pathname:string,body='',headers:Record<string,string>={}):Promise<{status:number;body:string;location?:string}>{
  return new Promise((resolve,reject)=>{
    // No redirects/proxy/nonlocal destination. All synthetic traffic stays
    // within the distinct approved fixture's ephemeral loopback listener.
    const req=request({hostname:'127.0.0.1',port,path:pathname,method,headers:{'Content-Length':Buffer.byteLength(body),...headers}},res=>{
      let data='';res.setEncoding('utf8');res.on('data',v=>data+=v);res.on('end',()=>resolve({status:res.statusCode!,body:data,location:res.headers.location}));
    });
    req.setTimeout(3000,()=>req.destroy(Error('loopback timeout')));req.once('error',reject);req.end(body);
  });
}
async function waitFor<T>(read:()=>Promise<T>,ok:(v:T)=>boolean):Promise<T>{
  const until=Date.now()+5000;
  for(;;){const value=await read();if(ok(value))return value;assert.ok(Date.now()<until,'Synthetic service did not reach expected state');await new Promise(r=>setTimeout(r,40))}
}
const verifier='dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk',challenge='E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM';
const redirect='http://127.0.0.1:38444/callback';
test('actual Rust daemon through native TS owner transport and independent OAuth loopback',{skip:!process.env.LITSHOP_TEST_INBOUND_MCP_DAEMON||!process.env.LITSHOP_TEST_INBOUND_MCP_LIBRARY},async()=>{
  const source=process.env.LITSHOP_TEST_INBOUND_MCP_LIBRARY!,executable=process.env.LITSHOP_TEST_INBOUND_MCP_DAEMON!;
  // The supplied source must be the approved empty synthetic library only.
  assert.equal((await readdir(path.join(source,'units'))).length,0);
  const dir=await mkdtemp(path.join(os.tmpdir(),'litshop-inbound-mcp-real-owner-')),library=path.join(dir,'library'),store=path.join(dir,'auth'),port=await freePort();
  let client:NativeInboundMcpClient|undefined;
  try{
    await cp(source,library,{recursive:true});await mkdir(store,{mode:0o700});
    const resource='http://127.0.0.1:'+port+'/mcp';
    client=await NativeInboundMcpClient.connect(await canonicalInboundMcpLaunch({executable,library},store,port));
    const initial=await client.status();assert.equal(initial.state,State.STOPPED);
    assert.equal(await client.control(initial,Op.START,'',async()=>false),false);
    await assert.rejects(http(port,'GET','/.well-known/oauth-authorization-server'));
    const begin=await client.status();assert.equal(await client.control(begin,Op.START,'',async r=>r.resource===resource&&r.operation===Op.START&&!r.entry),true);
    await waitFor(()=>client!.status(),v=>v.state===State.RUNNING);
    const registration=await http(port,'POST','/oauth/register',JSON.stringify({client_name:'Synthetic native TS fixture',redirect_uris:[redirect],grant_types:['authorization_code','refresh_token'],token_endpoint_auth_method:'none',application_type:'native'}),{'Content-Type':'application/json'});
    assert.equal(registration.status,201);const id=JSON.parse(registration.body).client_id;
    const q=new URLSearchParams({client_id:id,redirect_uri:redirect,response_type:'code',state:'private-fixture-state',resource,scope:'library:read offline_access',code_challenge_method:'S256',code_challenge:challenge});
    const auth=await http(port,'GET','/oauth/authorize?'+q.toString());assert.equal(auth.status,302);
    const pending=new URL(auth.location!);assert.equal(pending.origin,'http://127.0.0.1:'+port);
    const ppath=pending.pathname+pending.search;
    let v=await waitFor(()=>client!.status('p:'),s=>s.pendingCount===1);const entry=v.entries[0];
    assert.equal(entry.value.case,'pending');if(entry.value.case!=='pending')throw Error('pending missing');
    assert.equal(entry.value.value.clientName,'Synthetic native TS fixture');
    assert.equal(entry.value.value.redirectUri,redirect);assert.equal(entry.value.value.refreshAllowed,true);assert.equal(entry.value.value.attachmentReadAllowed,false);
    const projection=Buffer.from(toBinary(InboundMcpStatusSchema,v)).toString('utf8');
    assert.ok(!projection.includes(pending.searchParams.get('request_id')!)&&!projection.includes('private-fixture-state')&&!projection.includes(verifier)&&!projection.includes(library)&&!projection.includes(store));
    assert.equal(await client.control(v,Op.APPROVE,entry.id,async r=>r.entry!==undefined&&sameInboundMcpEntry(entry,r.entry)&&r.resource===resource),true);
    const returned=await waitFor(()=>http(port,'GET',ppath),r=>r.status===302);
    const callback=new URL(returned.location!);assert.equal(callback.origin,new URL(redirect).origin);
    const code=callback.searchParams.get('code');assert.ok(code);
    const form=new URLSearchParams({grant_type:'authorization_code',client_id:id,code,redirect_uri:redirect,resource,code_verifier:verifier});
    const token=await http(port,'POST','/oauth/token',form.toString(),{'Content-Type':'application/x-www-form-urlencoded'});
    assert.equal(token.status,200);const bearer=JSON.parse(token.body).access_token;assert.ok(bearer);
    const body=JSON.stringify({jsonrpc:'2.0',id:1,method:'tools/list'});
    const headers={'Content-Type':'application/json',Authorization:'Bearer '+bearer};
    assert.equal((await http(port,'POST','/mcp',body,headers)).status,200);
    v=await waitFor(()=>client!.status(),s=>s.entries.some(e=>e.value.case==='grant'&&!e.value.value.revoked));
    const grant=v.entries.find(e=>e.value.case==='grant'&&!e.value.value.revoked)!;
    assert.ok(!Buffer.from(toBinary(InboundMcpStatusSchema,v)).toString('utf8').includes(bearer));
    assert.equal(await client.control(v,Op.REVOKE,grant.id,async r=>!!r.entry&&sameInboundMcpEntry(grant,r.entry)),true);
    assert.equal((await http(port,'POST','/mcp',body,headers)).status,401);
    const stillWaiting=await http(port,'GET','/oauth/authorize?'+q.toString());assert.equal(stillWaiting.status,302);
    await waitFor(()=>client!.status('p:'),s=>s.pendingCount===1);
    await client.dispose();await assert.rejects(http(port,'GET','/.well-known/oauth-authorization-server'));
  }finally{await client?.dispose();await rm(dir,{recursive:true,force:true})}
});
