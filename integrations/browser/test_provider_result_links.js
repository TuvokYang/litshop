'use strict';
// Production popup and injected collector + actual optional native CLI
// loopback. Synthetic publisher-shaped DOM only, never actual site requests.
const fs=require('node:fs'),vm=require('node:vm'),assert=require('node:assert/strict');
const path=require('node:path'),os=require('node:os'),net=require('node:net'),crypto=require('node:crypto');
const {spawn,execFileSync}=require('node:child_process');
const exe=process.argv[2];if(!exe)throw Error('Usage: node test_provider_result_links.js /path/to/litshop');
const root=fs.mkdtempSync(path.join(os.tmpdir(),'lit-provider-results-')),library=path.join(root,'library');
const token=crypto.randomBytes(32).toString('base64url'),origin='chrome-extension://abcdefghijklmnopqrstuvwxyzabcdef';
const code=fs.readFileSync(path.join(__dirname,'popup.js'),'utf8'),start=code.indexOf('async function collectPage('),end=code.indexOf("byId('check').addEventListener",start);
const base='https://kns.cnki.net/',listUrl=base+'kns8s/search?source=PRIVATE_SCOPE';
const link=(file,query='')=>base+'detail/detail.aspx?filename='+file+'&dbcode=CJFQ'+query;
const article=(title,url)=>({'@type':'ScholarlyArticle',headline:title,url,author:[{name:title+' 作者'}],datePublished:'2025'});
const A=article('甲文献',link('A','&session=PRIVATE_A')),B=article('乙文献',link('B','&source=PRIVATE_B'));
const canonicalA=base+'detail/detail.aspx?dbcode=CJFQ&filename=A',canonicalB=base+'detail/detail.aspx?dbcode=CJFQ&filename=B';
let listing=[A,B],links=[],tabId=7,tabUrl=listUrl,epoch=42,challenge=false,posts=0,network=0,opened=[],store={};
const cli=(...args)=>execFileSync(exe,['--library',library,...args],{encoding:'utf8'});
const delay=ms=>new Promise(r=>setTimeout(r,ms));
const portNumber=()=>new Promise((resolve,reject)=>{const s=net.createServer();s.on('error',reject);s.listen(0,'127.0.0.1',()=>{const p=s.address().port;s.close(()=>resolve(p));});});
let anchorIndex=0;
function anchor(title,href,{hidden=false,offscreen=false,transparent=false,download=false,covered=false}={}){
 const y=(anchorIndex++%30)*24+10;
 return {contains(x){return !covered&&x===this;},innerText:title,href,hasAttribute:n=>n==='download'&&download,closest:()=>hidden?{}:null,getClientRects:()=>[{}],
   getBoundingClientRect:()=>({height:18,width:300,bottom:offscreen?1018:y+18,right:320,top:offscreen?1000:y,left:20}),
   parentElement:null,css:{display:'inline',visibility:'visible',opacity:transparent?'0':'1'}};
}
async function collect(args=[false,tabUrl,false]){
 const location=new URL(tabUrl),document={title:'Search results',documentElement:{lang:'zh'},contentType:'text/html',baseURI:tabUrl,
   querySelectorAll(s){if(s==='meta')return [];if(s==='script[type="application/ld+json"]')return listing.length?[{textContent:JSON.stringify({'@type':'ItemList',itemListElement:listing.map(item=>({item}))})}]:[];if(s==='a[href]')return links;throw Error('unexpected selector '+s);},
   elementFromPoint(x,y){return links.find(a=>{const r=a.getBoundingClientRect();return y>=r.top&&y<=r.bottom;})},
   querySelector(s){if(s.includes('input[type="password"]'))return challenge?{}:null;throw Error('unexpected query selector '+s);}};
 const ctx={document,location,URL,args,performance:{timeOrigin:epoch},innerWidth:1200,innerHeight:800,getComputedStyle:a=>a.css,
   getSelection(){throw Error('no provider selected text');},TextEncoder,TextDecoder,AbortSignal,crypto:crypto.webcrypto,btoa,fetch(){network++;throw Error('no provider network');}};
 return JSON.parse(JSON.stringify(await vm.runInNewContext(code.slice(start,end)+'\ncollectPage(...args)',ctx)));
}
async function popup(port){
 const els={};const make=()=>({value:'',checked:false,disabled:false,hidden:true,textContent:'',files:[],children:[],replaceChildren(){this.children=[];},append(x){this.children.push(x);},addEventListener(ev,fn){this.click=fn;}});
 for(const id of ['port','token','remember','offline','pdf','save','check','forget','recover','discard','pending_controls','status','page_options','article_picker','article_select','article_pdf','article_pdf_option','provider_hint','provider_review','provider_details','provider_exact','provider_destination','provider_duplicate','provider_link','provider_open','provider_confirm','provider_cancel','provider_file'])els[id]=make();
 els.port.value=String(port);els.token.value=token;els.offline.checked=true;els.pdf.checked=true;
 const browser={storage:{local:{async get(){return structuredClone(store)},async set(x){Object.assign(store,structuredClone(x))},async remove(k){for(const n of [k].flat())delete store[n]}}},
 tabs:{async query(){return [{id:tabId,url:tabUrl}]},async get(){throw Error('no PDF fallback')},async create(x){opened.push(x.url)}},
 scripting:{async executeScript(req){assert.equal(req.target.tabId,tabId);assert.equal(req.args[0],false);assert.equal(req.args[2],false);return [{result:await collect(req.args)}];}}};
 const local=async(u,opt)=>{assert.equal(new URL(u).hostname,'127.0.0.1');assert.equal(opt.headers.Authorization,'Bearer '+token);assert.equal(opt.redirect,'error');
 if(opt.method==='POST'){posts++;const body=JSON.parse(opt.body);assert.equal(body.title,'乙文献');assert.equal(body.url,canonicalB);assert.equal(body.metadata.URL,canonicalB);assert.equal(body.metadata.DOI,undefined);assert.equal(body.pdf,undefined);assert.equal(body.html,null);assert.equal(body.selection,null);assert(!JSON.stringify(body).includes('PRIVATE_'));}
 return fetch(u,{...opt,headers:{...opt.headers,Origin:origin}});
 };
 vm.runInNewContext(code,{navigator:globalThis.navigator,browser,document:{getElementById:id=>els[id],createElement:make},fetch:local,URL,TextEncoder,TextDecoder,AbortSignal,crypto:crypto.webcrypto,btoa});
 for(let i=0;i<50&&els.save.disabled;i++)await delay(5);
 assert.equal(els.save.disabled,false);return els;
}
(async()=>{
 let r=await collect();assert.equal(r.capture_error,'ambiguous_articles');assert.deepEqual(r.capture_candidates.map(x=>x.url),[canonicalA,canonicalB]);
 assert(!JSON.stringify(r).includes('PRIVATE_'));assert.equal(r.capture_candidates[0].metadata.DOI,undefined);
 const picked=r.capture_candidates[1];assert.equal((await collect([false,listUrl,false,JSON.stringify(picked)])).metadata.URL,canonicalB);
 for(const invalid of [
   link('B','&filename=evil'),link('B','&Filename=evil'),link('B','&DBCODE=evil&dbname=SAFE'),base+'detail/detail.aspx?dbcode=bad%20code&dbname=SAFE&filename=B',
   'https://other.cnki.net/detail/detail.aspx?filename=B&dbcode=CJFQ','https://cnki.net.evil.invalid/detail/detail.aspx?filename=B&dbcode=CJFQ','https://user:secret@kns.cnki.net/detail/detail.aspx?filename=B&dbcode=CJFQ',
   base+'login/detail/detail.aspx?filename=B&dbcode=CJFQ'
 ]){listing=[A,article('bad',invalid)];r=await collect();assert.deepEqual(r.capture_candidates.map(x=>x.url),[canonicalA],invalid);}
 listing=[A,article('duplicate',link('a'))];assert.equal((await collect()).capture_error,'provider_article_required');
 listing=[A,B];const p=await portNumber();cli('init');
 const proc=spawn(exe,['--library',library,'connector','--port',String(p)],{env:{...process.env,LIT_CONNECTOR_TOKEN:token},stdio:'ignore'});
 try{
   for(let i=0;i<100;i++){try{if((await fetch(`http://127.0.0.1:${p}/v1/status`,{headers:{Authorization:`Bearer ${token}`}})).ok)break;}catch{}await delay(50);}
   let ui=await popup(p);
   await ui.save.click();assert.equal(ui.article_picker.hidden,false);assert.equal(posts,0);
   ui.article_select.value='1';await ui.save.click();assert.equal(ui.provider_review.hidden,false);assert.equal(posts,0);assert.match(ui.provider_details.textContent,/Strong identifiers/);
   assert(!ui.provider_exact.textContent.includes('PRIVATE_'));await ui.provider_confirm.click();assert.equal(posts,1);
   const rows=cli('list').split('\n').filter(x=>x.includes('\t'));assert.equal(rows.length,1);
   const id=rows[0].split('\t')[0],manifest=JSON.parse(cli('show',id));assert.equal(manifest.title,'乙文献');assert.equal(manifest.metadata.url,canonicalB);assert.deepEqual(manifest.attachments,[]);cli('verify',id);
   // Ordinary visible link fallback when listing lacks structured data.
   listing=[];links=[
     anchor('甲文献',canonicalA),anchor('乙文献',canonicalB),
     anchor('private',link('T','&session=PRIVATE')),anchor('duplicate',link('D','&filename=X')),
     anchor('foreign','https://other.cnki.net/detail/detail.aspx?filename=F&dbcode=CJFQ'),
     anchor('hide',canonicalA.replace('filename=A','filename=H'),{hidden:true}),
     anchor('offscreen',canonicalA.replace('filename=A','filename=O'),{offscreen:true}),
     anchor('transparent',canonicalA.replace('filename=A','filename=P'),{transparent:true}),
     anchor('download',canonicalA.replace('filename=A','filename=Q'),{download:true}),
     anchor('covered',canonicalA.replace('filename=A','filename=Z'),{covered:true}),
     anchor('conflict title',link('C')),anchor('different label',link('C'))
   ];
   r=await collect();assert.equal(r.capture_error,'provider_links_only');assert.deepEqual(r.capture_candidates.map(x=>x.url),[canonicalA,canonicalB]);assert(!JSON.stringify(r).includes('PRIVATE_'));
   challenge=true;assert.equal((await collect()).capture_error,'provider_article_required');challenge=false;
   // Preview and explicit owner Open is not a capture; exact stale checks.
   ui=await popup(p);await ui.save.click();assert.equal(ui.article_picker.hidden,false);assert.equal(opened.length,0);assert.equal(posts,1);
   ui.article_select.value='1';epoch++;await ui.save.click();assert.equal(opened.length,0);assert.match(ui.status.textContent,/changed/);
   await ui.save.click();ui.article_select.value='1';tabId++;await ui.save.click();assert.equal(opened.length,0);assert.match(ui.status.textContent,/changed/);
   await ui.save.click();ui.article_select.value='1';links[1]=anchor('changed title',canonicalB);await ui.save.click();assert.equal(opened.length,0);
   links[1]=anchor('乙文献',canonicalB);await ui.save.click();ui.article_select.value='1';await ui.save.click();assert.deepEqual(opened,[canonicalB]);assert.equal(posts,1);assert.equal(store.lit_pending_capture_v1,undefined);
   // IEEE ordinary document links also accepted, signed/tracking URLs denied.
   tabUrl='https://ieeexplore.ieee.org/results';links=[anchor('Paper','https://ieeexplore.ieee.org/document/123/'),anchor('signed','https://ieeexplore.ieee.org/document/999?sig=PRIVATE'),anchor('foreign','https://www.ieee.org/document/456')];
   r=await collect();assert.equal(r.capture_error,'provider_links_only');assert.deepEqual(r.capture_candidates.map(x=>x.url),['https://ieeexplore.ieee.org/document/123']);
   assert.equal(network,0);assert.equal(cli('list').split('\n').filter(x=>x.includes('\t')).length,1);
   console.log('PASS production CNKI typed results → exact owner review → native verified unit without DOI; visible CNKI/IEEE links → explicit owner Open, no capture; stale/hidden/foreign/credential/duplicate/challenge denied; zero provider fetches.');
 }finally{proc.kill();await delay(100);fs.rmSync(root,{recursive:true,force:true});}
})().catch(e=>{console.error(e);fs.rmSync(root,{recursive:true,force:true});process.exitCode=1;});
