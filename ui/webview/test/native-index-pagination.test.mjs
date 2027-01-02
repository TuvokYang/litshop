import test from 'node:test';
import assert from 'node:assert/strict';
import {BrowserReadHost,reissueIndexPage} from '../dist/browser-host.js';

const id=n=>'00000000-0000-4000-8000-'+String(n).padStart(12,'0');
const item=n=>({id:id(n),title:'Paper '+n,revision:'1'});
const project=n=>({id:id(n),name:'Study '+n,generation:'2'});
const page=(kind,rows,nextToken)=>({[kind]:rows,hasMore:nextToken!==undefined,...(nextToken?{nextToken}:{})});
const caps={version:1,readOnly:true,library:true,researchProgress:true,libraryPagination:true,researchPagination:true};
const response=(payload,status=200)=>new Response(JSON.stringify(payload),{status,headers:{'Content-Type':'application/json'}});
function harness(mode='native'){
 const calls=[],replies=[];const fetcher=async(url,init)=>{calls.push({url,method:init.method,body:init.body&&JSON.parse(init.body)});const p=replies.shift();assert(p,'unplanned read');return typeof p==='function'?p():p};
 return{host:mode==='native'?BrowserReadHost.nativeRead(fetcher):new BrowserReadHost(fetcher),calls,replies};
}
test('native library/research page tokens are exact, independent, and replaced once',async()=>{
 const {host,calls,replies}=harness();replies.push(response(caps));await host.capabilities();
 replies.push(response(page('items',[item(1)],id(101))),response(page('projects',[project(2)],id(102))));
 const library=await host.library(),research=await host.projects();
 assert.equal(library.nextToken,id(101));assert.equal(research.nextToken,id(102));
 await assert.rejects(host.libraryPage(research.nextToken));await assert.rejects(host.projectsPage(library.nextToken));assert.equal(calls.length,3);
 replies.push(response(page('items',[item(3)],id(103))));
 const current=await host.libraryPage(library.nextToken);assert.deepEqual(current.items,[item(3)]);assert.equal(current.nextToken,id(103));
 assert.deepEqual(calls.at(-1),{url:'/api/preview/library/page',method:'POST',body:{token:id(101)}});
 await assert.rejects(host.libraryPage(library.nextToken));assert.equal(calls.length,4);
 replies.push(response(page('projects',[project(4)])));
 assert.deepEqual((await host.projectsPage(research.nextToken)).projects,[project(4)]);
 assert.deepEqual(calls.at(-1),{url:'/api/preview/research/page',method:'POST',body:{token:id(102)}});
 replies.push(response({error:'stale'},409));
 await assert.rejects(host.libraryPage(current.nextToken));await assert.rejects(host.libraryPage(current.nextToken));assert.equal(calls.length,6);
});
test('ordinary browser requires the HTTP-issued continuation, and cannot accept native capability or native page helper',async()=>{
 const {host,calls,replies}=harness('legacy');
 const ordinary={version:1,readOnly:true,library:true,researchProgress:true};
 // Dev ordinary pagination is now real and bounded; the pre-dev legacy
 // truncated list shape must not silently become a fabricated continuation.
 replies.push(response(ordinary),response({items:[item(1)],hasMore:true}));await host.capabilities();
 await assert.rejects(host.library());
 const issued=page('items',Array.from({length:64},(_,i)=>item(i+1)),id(101));
 replies.push(response(issued));assert.deepEqual(await host.library(),issued);
 await assert.rejects(host.libraryPage(id(101)));assert.equal(calls.length,3);
 replies.push(response(caps));await assert.rejects(host.capabilities());assert.equal(calls.length,4);
});
test('native malformed, mismatched, superseded page replies cannot issue a next token',async()=>{
 const {host,calls,replies}=harness();replies.push(response(caps));await host.capabilities();
 replies.push(response({items:[item(1)],hasMore:true}));await assert.rejects(host.library());
 replies.push(response(page('items',[item(1)],id(101))));await host.library();
 replies.push(response(page('items',[item(2)],id(101))));await assert.rejects(host.libraryPage(id(101)));
 await assert.rejects(host.libraryPage(id(101)));assert.equal(calls.length,4);
 let resolve;replies.push(()=>new Promise(r=>{resolve=r}));const old=host.library();
 replies.push(response(page('items',[item(3)],id(103))));await host.library();resolve(response(page('items',[item(4)],id(104))));await assert.rejects(old);
 await assert.rejects(host.libraryPage(id(104)));
 replies.push(response({ok:true}));await host.clear('library');await assert.rejects(host.libraryPage(id(103)));
});
test('restoration traverses fresh opaque pages only, checks current and bounded ordinal',async()=>{
 const {host,calls,replies}=harness();replies.push(response(caps));await host.capabilities();
 replies.push(response(page('projects',[project(1)],id(101))));await host.projects();
 replies.push(response(page('projects',[project(1)],id(201))),response(page('projects',[project(2)],id(202))),response(page('projects',[project(3)])));
 const restored=await reissueIndexPage(2,()=>host.projects(),token=>host.projectsPage(token),()=>true);
 assert.equal(restored.depth,2);assert.deepEqual(restored.page.projects,[project(3)]);
 assert.deepEqual(calls.slice(-3).map(x=>x.body),[undefined,{token:id(201)},{token:id(202)}]);
 await assert.rejects(host.projectsPage(id(101)));
 const count=calls.length;await assert.rejects(reissueIndexPage(129,()=>host.projects(),token=>host.projectsPage(token),()=>true));assert.equal(calls.length,count);
 replies.push(response(page('projects',[project(1)])));const shortened=await reissueIndexPage(2,()=>host.projects(),token=>host.projectsPage(token),()=>true);assert.equal(shortened.depth,0);
 await assert.rejects(reissueIndexPage(1,()=>host.projects(),token=>host.projectsPage(token),()=>false));assert.equal(calls.length,count+1);
});
