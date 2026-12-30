'use strict';
// Exercises the exact production isolated collector on an owned DOM double.
// No network, no actual browser account, and no native connector required.
const fs=require('node:fs'),vm=require('node:vm'),assert=require('node:assert/strict');
const code=fs.readFileSync(require('node:path').join(__dirname,'popup.js'),'utf8');
const start=code.indexOf('async function collectPage('),end=code.indexOf("byId('check').addEventListener",start);
const url='https://example.invalid/page';
const article=(title,doi,more={})=>({'@type':'ScholarlyArticle',headline:title,doi,author:[{name:title+' Author'}],...more});
const A=article('Alpha','10.1234/alpha'),B=article('Beta','10.1234/beta');
async function collect(ld,title='Results',meta={}){
  const location=new URL(url);
  const document={title,documentElement:{lang:'en'},contentType:'text/html',baseURI:url,querySelectorAll(s){if(s==='meta')return Object.entries(meta).flatMap(([name,values])=>[values].flat().map(content=>({content,getAttribute(k){return k==='name'?name:null;}})));if(s==='script[type="application/ld+json"]')return [{textContent:JSON.stringify(ld)}];throw Error('unexpected selector: '+s);},querySelector(){throw Error('unexpected selector');}};
  return JSON.parse(JSON.stringify(await vm.runInNewContext(code.slice(start,end)+'\ncollectPage(false,location.href,false)',{document,location,URL,getSelection:()=>null,fetch(){throw Error('network prohibited');}})));
}
(async()=>{
  for(const list of [[A,B],[B,A]])assert.equal((await collect({'@graph':list})).capture_error,'ambiguous_articles');
  assert.equal((await collect({'@type':'ItemList',itemListElement:[{item:A},{item:B}]})).capture_error,'ambiguous_articles');
  let r=await collect({'@graph':[B,A]},'Alpha'); assert.equal(r.metadata.DOI,'10.1234/alpha');assert.equal(r.metadata.author[0].literal,'Alpha Author');
  r=await collect({'@graph':[B,{...A,url}]},'Publisher page');assert.equal(r.metadata.DOI,'10.1234/alpha');
  assert.equal((await collect({'@graph':[{...B,url},A]},'Alpha')).capture_error,'ambiguous_articles');
  assert.equal((await collect({'@graph':[{...A,'@id':'#alpha'},{...B,'@id':'#beta'}]})).capture_error,'ambiguous_articles');
  assert.equal((await collect({'@graph':[{...A,url},{...B,url}]})).capture_error,'ambiguous_articles');
  r=await collect(B,'Alpha',{'citation_title':'Alpha','citation_doi':'10.1234/alpha'});assert.equal(r.metadata.title,'Alpha');assert.equal(r.metadata.DOI,'10.1234/alpha');assert.equal(r.metadata.author,undefined);
  r=await collect({'@graph':[{'@type':'WebPage',name:'Generic'},A]},'Alpha');assert.equal(r.metadata.DOI,'10.1234/alpha');
  assert.equal((await collect({},'Results',{'citation_title':['Alpha','Beta']})).capture_error,'ambiguous_articles');
  assert.equal((await collect({},'Results',{'citation_doi':['10.1234/alpha','10.1234/beta']})).capture_error,'ambiguous_articles');
  r=await collect(B,'Beta',{'citation_title':'Beta','citation_doi':'10.1234/alpha'});assert.equal(r.metadata.author,undefined);
  // Real popup command handlers: ambiguous collector results stop BEFORE
  // persistent identity allocation, native POST, or direct-PDF fallback.
  for(const pdf of [false,true]){
    const items=Object.fromEntries(['port','token','remember','offline','pdf','save','check','forget','recover','discard','pending_controls','status'].map(id=>[id,{value:'',checked:false,disabled:false,addEventListener(ev,fn){this.click=fn;}}]));
    items.port.value='17653';items.token.value='A'.repeat(32);items.pdf.checked=pdf;
    let requests=0,writes=0;
    const browser={storage:{local:{async get(){return {};},async set(x){assert.ok(!Object.keys(x).includes('lit_pending_capture_v1'));writes++;},async remove(){}}},tabs:{async query(){return [{id:1,url}];},async get(){throw Error('PDF fallback must not run');}},scripting:{async executeScript(){return [{result:{capture_error:'ambiguous_articles'}}];}}};
    const localFetch=async(u,opt)=>{requests++;assert.equal(u,'http://127.0.0.1:17653/v1/status');assert.equal(opt.method,undefined);return new Response(JSON.stringify({api_version:1,ready:true,idempotent_capture:true,capture_scope:'a'.repeat(64),pdf_capture:true}));};
    vm.runInNewContext(code,{navigator:globalThis.navigator,browser,document:{getElementById:id=>items[id]},fetch:localFetch,URL,TextDecoder,TextEncoder,AbortSignal});
    for(let i=0;i<20&&items.save.disabled;i++)await new Promise(r=>setTimeout(r,1));
    assert.equal(items.save.disabled,false);await items.save.click();assert.match(items.status.textContent,/Multiple articles found/);assert.equal(requests,1);assert.equal(writes,1);
  }
  console.log('PASS production collector: 13 multi-record/identity controls; popup action aborts before native POST in both PDF modes; no network');
})().catch(e=>{console.error(e);process.exitCode=1;});
