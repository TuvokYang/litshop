'use strict';
// Actual popup and isolated collector, native authenticated loopback server.
// The browser APIs/DOM are an owned synthetic host double, not installed UI.
const fs=require('node:fs'),vm=require('node:vm'),assert=require('node:assert/strict');
const path=require('node:path'),os=require('node:os'),net=require('node:net'),crypto=require('node:crypto');
const {spawn,execFileSync}=require('node:child_process');
const exe=process.argv[2];if(!exe)throw Error('Usage: node test_select_articles.js /path/to/litshop');
const root=fs.mkdtempSync(path.join(os.tmpdir(),'lit-select-articles-')),library=path.join(root,'library');
const token=crypto.randomBytes(32).toString('base64url'),origin='chrome-extension://abcdefghijklmnopqrstuvwxyzabcdef';
const code=fs.readFileSync(path.join(__dirname,'popup.js'),'utf8');
const start=code.indexOf('async function collectPage('),end=code.indexOf("byId('check').addEventListener",start);
const listUrl='https://example.invalid/results';
const article=(title,doi,url)=>({'@type':'ScholarlyArticle',headline:title,doi,url,author:[{name:title+' Author'}],datePublished:'2024-02-29'});
const A=article('Alpha','10.1234/alpha','https://example.invalid/a'),B=article('Beta','10.1234/beta','https://example.invalid/b');
let listing=[A,B],tabId=1,tabUrl=listUrl,posts=0,network=0,store={};
const cli=(...a)=>execFileSync(exe,['--library',library,...a],{encoding:'utf8'});
const delay=ms=>new Promise(r=>setTimeout(r,ms));
const portNumber=()=>new Promise((resolve,reject)=>{const s=net.createServer();s.on('error',reject);s.listen(0,'127.0.0.1',()=>{const p=s.address().port;s.close(()=>resolve(p));});});
async function collect(args){
 const loc=new URL(tabUrl),document={title:'Search results',documentElement:{lang:'en'},contentType:'text/html',baseURI:tabUrl,querySelectorAll(s){if(s==='meta')return [{content:'Listing Author',getAttribute:k=>k==='name'?'citation_author':null}];if(s==='script[type="application/ld+json"]')return [{textContent:JSON.stringify({'@type':'ItemList',itemListElement:listing.map(item=>({item}))})}];throw Error('unexpected selector');},querySelector(){throw Error('no PDF/HTML requested');}};
 return JSON.parse(JSON.stringify(await vm.runInNewContext(code.slice(start,end)+'\ncollectPage(...args)',{document,location:loc,URL,getSelection:()=>null,args,fetch(){network++;throw Error('no network');}})));
}
async function popup(port){
 const elements={};
 const make=()=>({value:'',checked:false,disabled:false,hidden:true,textContent:'',children:[],replaceChildren(){this.children=[];},append(x){this.children.push(x);},addEventListener(ev,fn){this.click=fn;}});
 for(const id of ['port','token','remember','offline','pdf','save','check','forget','recover','discard','pending_controls','status','article_picker','article_select'])elements[id]=make();
 elements.port.value=String(port);elements.token.value=token;elements.pdf.checked=true;elements.offline.checked=true;
 const browser={storage:{local:{async get(){return structuredClone(store);},async set(x){Object.assign(store,structuredClone(x));},async remove(k){for(const n of [k].flat())delete store[n];}}},tabs:{async query(){return [{id:tabId,url:tabUrl}];},async get(){throw Error('PDF fallback must never run');}},scripting:{async executeScript(req){assert.equal(req.target.tabId,tabId);return [{result:await collect(req.args)}];}}};
 const local=async(u,opt)=>{assert.equal(new URL(u).hostname,'127.0.0.1');assert.ok(opt.headers.Authorization===`Bearer ${token}`);assert.equal(opt.redirect,'error');
 if(opt.method==='POST'){posts++;const body=JSON.parse(opt.body);assert.equal(body.title,'Beta');assert.equal(body.metadata.DOI,'10.1234/beta');assert.equal(body.url,B.url);assert.equal(body.metadata.author[0].literal,'Beta Author');assert.equal(body.html,null);assert.equal(body.selection,null);assert.deepEqual(body.resources,[]);assert.equal(body.pdf,undefined);assert.equal(body.operation_id,store.lit_pending_capture_v1.operation_id);}
 return fetch(u,{...opt,headers:{...opt.headers,Origin:origin}});};
 vm.runInNewContext(code,{navigator:globalThis.navigator,browser,document:{getElementById:id=>elements[id],createElement:make},fetch:local,URL,TextEncoder,TextDecoder,AbortSignal,crypto:crypto.webcrypto});
 for(let i=0;i<50&&elements.save.disabled;i++)await delay(5);
 return elements;
}
(async()=>{
 // Duplicate DOI/URL identities and changed metadata cannot be selected.
 let initial=await collect([false,listUrl,false]);assert.equal(initial.capture_error,'ambiguous_articles');assert.equal(initial.capture_candidates.length,2);
 const beta=initial.capture_candidates.find(x=>x.title==='Beta');
 listing=[A,{...B,author:[{name:'Changed Beta Author'}]}];assert.equal((await collect([false,listUrl,false,JSON.stringify(beta)])).capture_error,'article_changed');
 listing=[A,{...B,doi:A.doi}];assert.equal((await collect([false,listUrl,false])).capture_candidates.length,0);
 listing=[A,B];assert.equal((await collect([false,listUrl,false,JSON.stringify(beta)])).metadata.author[0].literal,'Beta Author');
 const port=await portNumber();cli('init');
 const proc=spawn(exe,['--library',library,'connector','--port',String(port)],{env:{...process.env,LIT_CONNECTOR_TOKEN:token},stdio:'ignore'});
 try {
   for(let i=0;i<100;i++){try{if((await fetch(`http://127.0.0.1:${port}/v1/status`,{headers:{Authorization:`Bearer ${token}`}})).ok)break;}catch{}await delay(50);}
   let ui=await popup(port);
   await ui.save.click();assert.equal(ui.article_picker.hidden,false);assert.equal(posts,0);assert.equal(store.lit_pending_capture_v1,undefined);
   await ui.save.click();assert.equal(posts,0);assert.equal(ui.status.textContent,'Choose article');
   ui.article_select.value='1';listing=[A,{...B,author:[{name:'Changed Beta Author'}]}];
   await ui.save.click();assert.equal(posts,0);assert.match(ui.status.textContent,/Article list changed/);assert.equal(store.lit_pending_capture_v1,undefined);
   listing=[A,B];await ui.save.click();ui.article_select.value='1';tabId=99;
   await ui.save.click();assert.equal(posts,0);assert.match(ui.status.textContent,/Article list changed/);tabId=1;
   await ui.save.click();ui.article_select.value='1';await ui.save.click();
   assert.equal(posts,1);assert.equal(ui.article_picker.hidden,true);assert.equal(store.lit_pending_capture_v1,undefined);
   const rows=cli('list').split('\n').filter(x=>x.includes('\t'));assert.equal(rows.length,1);const id=rows[0].split('\t')[0];
   const saved=JSON.parse(cli('show',id));assert.equal(saved.title,'Beta');assert.equal(saved.metadata.doi,'10.1234/beta');assert.equal(saved.metadata.creators[0],'Beta Author');assert.deepEqual(saved.attachments,[]);assert.deepEqual(saved.notes,[]);cli('verify',id);
   assert.equal(network,0);console.log('PASS exact production picker: native selected record only, duplicate/source change/tab switch rejected; no PDF or HTML/other network; verified native unit');
 }finally{proc.kill();await delay(100);fs.rmSync(root,{recursive:true,force:true});}
})().catch(e=>{console.error(e);process.exitCode=1;});
