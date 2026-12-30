'use strict';
// Actual popup and isolated collector, native authenticated loopback server.
// The browser APIs/DOM are an owned synthetic host double, not installed UI.
const fs=require('node:fs'),vm=require('node:vm'),assert=require('node:assert/strict');
const path=require('node:path'),os=require('node:os'),net=require('node:net'),crypto=require('node:crypto');
const {spawn,execFileSync}=require('node:child_process');
const exe=process.argv[2];if(!exe)throw Error('Usage: node test_selected_article_pdf.js /path/to/litshop');
const root=fs.mkdtempSync(path.join(os.tmpdir(),'lit-select-articles-')),library=path.join(root,'library');
const token=crypto.randomBytes(32).toString('base64url'),origin='chrome-extension://abcdefghijklmnopqrstuvwxyzabcdef';
const code=fs.readFileSync(path.join(__dirname,'popup.js'),'utf8');
const start=code.indexOf('async function collectPage('),end=code.indexOf("byId('check').addEventListener",start);
const listUrl='https://example.invalid/results';
const article=(title,doi,url)=>({'@type':'ScholarlyArticle',headline:title,doi,url,author:[{name:title+' Author'}],datePublished:'2024-02-29'});
const encoding=contentUrl=>({'@type':'MediaObject',encodingFormat:'application/pdf',contentUrl});
const A={...article('Alpha','10.1234/alpha','https://example.invalid/a'),encoding:encoding('/a.pdf')},B={...article('Beta','10.1234/beta','https://example.invalid/b'),encoding:encoding('/b.pdf')};
// Self-authored one-page PDF with exact xref offsets.
let pdf='%PDF-1.4\n',offsets=[0];
for(const [idx,body] of ['<< /Type /Catalog /Pages 2 0 R >>','<< /Type /Pages /Kids [3 0 R] /Count 1 >>','<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>'].entries()){offsets.push(pdf.length);pdf+=`${idx+1} 0 obj\n${body}\nendobj\n`;}
const xref=pdf.length;pdf+='xref\n0 4\n0000000000 65535 f \n'+offsets.slice(1).map(x=>String(x).padStart(10,'0')+' 00000 n \n').join('')+'trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n'+xref+'\n%%EOF\n';
const original=Buffer.from(pdf),sha=crypto.createHash('sha256').update(original).digest('hex');
let fetchMode='ok';
let listing=[A,B],tabId=1,tabUrl=listUrl,posts=0,network=0,store={};
const cli=(...a)=>execFileSync(exe,['--library',library,...a],{encoding:'utf8'});
const delay=ms=>new Promise(r=>setTimeout(r,ms));
const portNumber=()=>new Promise((resolve,reject)=>{const s=net.createServer();s.on('error',reject);s.listen(0,'127.0.0.1',()=>{const p=s.address().port;s.close(()=>resolve(p));});});
async function collect(args){
 const loc=new URL(tabUrl),document={title:'Search results',documentElement:{lang:'en'},contentType:'text/html',baseURI:tabUrl,querySelectorAll(s){if(s==='meta')return [{content:'Listing Author',getAttribute:k=>k==='name'?'citation_author':null}];if(s==='script[type="application/ld+json"]')return [{textContent:JSON.stringify({'@type':'ItemList',itemListElement:listing.map(item=>({item}))})}];throw Error('unexpected selector');},querySelector(){throw Error('no PDF/HTML requested');}};
 return JSON.parse(JSON.stringify(await vm.runInNewContext(code.slice(start,end)+'\ncollectPage(...args)',{document,location:loc,URL,getSelection:()=>null,args,TextDecoder,TextEncoder,AbortSignal,crypto:crypto.webcrypto,btoa,async fetch(url,opts){network++;assert.equal(url,'https://example.invalid/b.pdf');assert.equal(opts.credentials,'omit');assert.equal(opts.redirect,'error');assert.equal(opts.referrerPolicy,'no-referrer');if(fetchMode==='error')throw Error('not accessible');if(fetchMode==='mutate')listing=[A,{...B,encoding:encoding('/changed.pdf')}];return new Response(original,{status:200,headers:{'content-type':'application/pdf'}});}})));
}
async function popup(port){
 const elements={};
 const make=()=>({value:'',checked:false,disabled:false,hidden:true,textContent:'',children:[],replaceChildren(){this.children=[];},append(x){this.children.push(x);},addEventListener(ev,fn){this.click=fn;}});
 for(const id of ['port','token','remember','offline','pdf','save','check','forget','recover','discard','pending_controls','status','article_picker','article_select','article_pdf','page_options'])elements[id]=make();
 elements.port.value=String(port);elements.token.value=token;elements.pdf.checked=true;elements.offline.checked=true;
 const browser={storage:{local:{async get(){return structuredClone(store);},async set(x){Object.assign(store,structuredClone(x));},async remove(k){for(const n of [k].flat())delete store[n];}}},tabs:{async query(){return [{id:tabId,url:tabUrl}];},async get(){throw Error('PDF fallback must never run');}},scripting:{async executeScript(req){assert.equal(req.target.tabId,tabId);return [{result:await collect(req.args)}];}}};
 const local=async(u,opt)=>{assert.equal(new URL(u).hostname,'127.0.0.1');assert.ok(opt.headers.Authorization===`Bearer ${token}`);assert.equal(opt.redirect,'error');
 if(opt.method==='POST'){posts++;const body=JSON.parse(opt.body);assert.equal(body.title,'Beta');assert.equal(body.metadata.DOI,'10.1234/beta');assert.equal(body.url,B.url);assert.equal(body.metadata.author[0].literal,'Beta Author');assert.equal(body.html,null);assert.equal(body.selection,null);assert.deepEqual(body.resources,[]);assert.equal(body.associated_pdf,undefined);assert.equal(body.pdf.sha256,sha);assert.deepEqual(Buffer.from(body.pdf.data_base64,'base64'),original);assert.equal(body.operation_id,store.lit_pending_capture_v1.operation_id);}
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
 assert.equal(beta.associated_pdf,'https://example.invalid/b.pdf');
 for(const enc of [encoding('https://foreign.invalid/b.pdf'),encoding('/b.pdf?token=secret'),encoding('/b.pdf#fragment'),[encoding('/b.pdf'),encoding('/alternate.pdf')],encoding('/a.pdf')]){
  listing=[A,{...B,encoding:enc}];const selected=(await collect([false,listUrl,false])).capture_candidates.find(x=>x.title==='Beta');assert.equal(selected.associated_pdf,undefined);assert.equal((await collect([false,listUrl,true,JSON.stringify(selected)])).capture_error,'article_pdf_unavailable');
 }
 assert.equal(network,0);listing=[A,B];fetchMode='mutate';assert.equal((await collect([false,listUrl,true,JSON.stringify(beta)])).capture_error,'article_changed');listing=[A,B];fetchMode='ok';
 const port=await portNumber();cli('init');
 const proc=spawn(exe,['--library',library,'connector','--port',String(port)],{env:{...process.env,LIT_CONNECTOR_TOKEN:token},stdio:'ignore'});
 try {
   for(let i=0;i<100;i++){try{if((await fetch(`http://127.0.0.1:${port}/v1/status`,{headers:{Authorization:`Bearer ${token}`}})).ok)break;}catch{}await delay(50);}
   let ui=await popup(port);
   await ui.save.click();assert.equal(ui.article_picker.hidden,false);assert.equal(ui.page_options.hidden,true);assert.equal(ui.article_pdf.disabled,true);assert.equal(posts,0);assert.equal(store.lit_pending_capture_v1,undefined);
   await ui.save.click();assert.equal(posts,0);assert.equal(ui.status.textContent,'Choose article');
   ui.article_select.value='1';listing=[A,{...B,author:[{name:'Changed Beta Author'}]}];
   await ui.save.click();assert.equal(posts,0);assert.match(ui.status.textContent,/Article list changed/);assert.equal(store.lit_pending_capture_v1,undefined);
   listing=[A,B];await ui.save.click();ui.article_select.value='1';tabId=99;
   await ui.save.click();assert.equal(posts,0);assert.match(ui.status.textContent,/Article list changed/);tabId=1;
   await ui.save.click();ui.article_select.value='1';ui.article_select.click();assert.equal(ui.article_pdf.checked,false);assert.equal(ui.article_pdf.disabled,false);ui.article_pdf.checked=true;fetchMode='error';await ui.save.click();assert.equal(posts,0);assert.equal(store.lit_pending_capture_v1,undefined);assert.match(ui.status.textContent,/Selected PDF unavailable/);fetchMode='ok';await ui.save.click();
   assert.equal(posts,1);assert.equal(ui.article_picker.hidden,true);assert.equal(ui.page_options.hidden,false);assert.equal(ui.article_pdf.disabled,true);assert.equal(store.lit_pending_capture_v1,undefined);
   const rows=cli('list').split('\n').filter(x=>x.includes('\t'));assert.equal(rows.length,1);const id=rows[0].split('\t')[0];
   const saved=JSON.parse(cli('show',id));assert.equal(saved.title,'Beta');assert.equal(saved.metadata.doi,'10.1234/beta');assert.equal(saved.metadata.creators[0],'Beta Author');assert.equal(saved.attachments.length,1);const att=saved.attachments[0];assert.equal(att.sha256,sha);assert.deepEqual(fs.readFileSync(path.join(library,'units',id,att.relative_path)),original);const pack=path.join(root,'independent.lit');cli('export',id,pack);const restored=path.join(root,'restored');execFileSync(exe,['--library',restored,'import',pack]);execFileSync(exe,['--library',restored,'verify',id]);assert.deepEqual(fs.readFileSync(path.join(restored,'units',id,att.relative_path)),original);assert.deepEqual(saved.notes,[]);cli('verify',id);
   listing=[A,{...B,encoding:encoding('/b.pdf?token=private')}];ui=await popup(port);await ui.save.click();ui.article_select.value='1';ui.article_select.click();assert.equal(ui.article_pdf.disabled,true);assert.equal(ui.article_pdf.checked,false);assert.equal(posts,1);assert.equal(network,3);console.log('PASS exact selected PDF: explicit opt-in, no Alpha/other URL fetch, credentialless, cross-origin/shared/query/fragment/ambiguity denied; mutation and unavailable block save; native exact bytes + independent .lit recovery');
 }finally{proc.kill();await delay(100);fs.rmSync(root,{recursive:true,force:true});}
})().catch(e=>{console.error(e);process.exitCode=1;});
