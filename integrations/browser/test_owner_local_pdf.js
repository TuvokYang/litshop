'use strict';
// Production popup and injected metadata collector, owned DOM/tab API double.
// No installed extension claim, no publisher/network requests. Native loopback
// admission/collection/recovery is verified independently by Rust integration.
const fs=require('node:fs'),vm=require('node:vm'),assert=require('node:assert/strict'),crypto=require('node:crypto');
const code=fs.readFileSync(require('node:path').join(__dirname,'popup.js'),'utf8');
const start=code.indexOf('async function collectPage('),end=code.indexOf("byId('check').addEventListener",start);
const article='http://127.0.0.1:18901/article?access_token=DO_NOT_PERSIST';
const pdf=Buffer.from('%PDF-1.4\nowned local file\n%%EOF\n'),sha=crypto.createHash('sha256').update(pdf).digest('hex');
const initialMeta={citation_title:'Owned local paper',citation_doi:'10.1234/local-file',citation_author:'Owner Example',citation_journal_title:'Synthetic journal',citation_date:'2024-02-29',citation_pdf_url:'http://127.0.0.1:18901/never-fetch.pdf?secret=DO_NOT_PERSIST'};
async function scenario(mode){
 let tab={id:7,url:article},epoch=1234,meta={...initialMeta},scope='a'.repeat(64),collection='Research / Papers',capable=true,requests=[],captures=[],stored={},file=null;
 let challenge=mode==='challenge',contentType=mode==='pdf-tab'?'application/pdf':'text/html';
 if(mode==='provider')tab.url='https://ieeexplore.ieee.org/document/123';
 const ids=['port','token','remember','offline','pdf','save','check','forget','recover','discard','pending_controls','status','page_options','article_picker','article_select','article_pdf','article_pdf_option','provider_hint','provider_review','provider_details','provider_exact','provider_destination','provider_duplicate','provider_link','provider_open','provider_confirm','provider_cancel','provider_file','local_file'];
 const items=Object.fromEntries(ids.map(id=>[id,{value:'',checked:false,hidden:true,disabled:false,files:[],addEventListener(ev,fn){this.click=fn;}}]));
 items.port.value='17653';items.token.value='A'.repeat(32);items.offline.checked=true;items.pdf.checked=true;
 async function collect(args){
   assert.equal(args.length,5);assert.equal(args[0],false);assert.equal(args[2],false);assert.equal(args[3],null);assert.equal(args[4],true);
   const location=new URL(tab.url),document={title:meta.citation_title,documentElement:{lang:'en'},contentType,baseURI:tab.url,
    querySelectorAll(s){if(s==='meta')return Object.entries(meta).flatMap(([name,values])=>[values].flat().map(content=>({content,getAttribute(k){return k==='name'?name:null;}})));if(s==='script[type="application/ld+json"]')return [];throw Error('Unexpected selector '+s);},
    querySelector(s){if(s.includes('input[type="password"]'))return challenge?{}:null;throw Error('Unexpected selector '+s);}};
   let network=0;
   const result=JSON.parse(JSON.stringify(await vm.runInNewContext(code.slice(start,end)+'\ncollectPage(...args)',{document,location,URL,args,performance:{timeOrigin:epoch},getSelection(){throw Error('Selection not granted');},fetch(){network++;throw Error('Publisher request prohibited');}})));
   assert.equal(network,0);return result;
 }
 const browser={storage:{local:{async get(){return structuredClone(stored);},async set(x){Object.assign(stored,structuredClone(x));if(x.lit_pending_capture_v1&&mode==='after-receipt-tab')tab={...tab,id:8};if(x.lit_pending_capture_v1&&mode==='after-receipt-scope')scope='b'.repeat(64);if(x.lit_pending_capture_v1&&mode==='after-receipt-overwrite'){stored.lit_pending_capture_v1={operation_id:'12345678-1234-4123-8123-123456789abc',scope:'a'.repeat(64),port:17653,request_sha256:'c'.repeat(64)};tab={...tab,id:8};}},async remove(k){for(const n of [k].flat())delete stored[n];}}},
  tabs:{async query(){return [{...tab}]},async get(){throw Error('No direct PDF fallback');},async create(){throw Error('No navigation');}},
  scripting:{async executeScript(req){assert.equal(req.target.tabId,tab.id);return [{result:await collect(req.args)}];}}};
 const local=async(u,o)=>{
   const endpoint=new URL(u);assert.equal(endpoint.hostname,'127.0.0.1');assert.equal(o.credentials,'omit');assert.equal(o.redirect,'error');requests.push(endpoint.pathname);
   if(endpoint.pathname==='/v1/status')return new Response(JSON.stringify({api_version:1,ready:true,idempotent_capture:true,capture_scope:scope,pdf_capture:true,owner_local_pdf_review:capable,capture_collection:collection}));
   if(endpoint.pathname==='/v1/capture'){const body=JSON.parse(o.body);captures.push(body);return new Response(JSON.stringify({api_version:1,capture_scope:scope,unit_id:body.operation_id}));}
   throw Error('Unexpected endpoint '+endpoint.pathname);
 };
 vm.runInNewContext(code,{navigator:globalThis.navigator,browser,document:{getElementById:id=>items[id]},fetch:local,URL,TextEncoder,TextDecoder,AbortSignal,crypto:crypto.webcrypto,btoa});
 for(let i=0;i<100&&items.local_file.disabled;i++)await new Promise(r=>setTimeout(r,2));
 if(mode==='old-native')capable=false;
 await items.local_file.click();
 assert.equal(captures.length,0);assert.equal(stored.lit_pending_capture_v1,undefined);
 if(['challenge','pdf-tab','provider','old-native'].includes(mode)){assert.equal(items.provider_review.hidden,true);return;}
 assert.equal(items.provider_review.hidden,false);assert.match(items.provider_destination.textContent,/Research \/ Papers/);
 assert.match(items.provider_details.textContent,/10.1234\/local-file/);
 assert(!items.provider_details.textContent.includes('DO_NOT_PERSIST')&&!items.provider_exact.textContent.includes('never-fetch.pdf'));
 if(mode==='cancel'){await items.provider_cancel.click();assert.equal(items.provider_review.hidden,true);assert.equal(captures.length,0);return;}
 // User-selected file remains the exact object during hashing. Simulate
 // changes during file read, not only before confirmation.
 const chosen={name:'local-paper.pdf',type:'application/pdf',size:pdf.length,arrayBuffer:async()=>{
   if(mode==='after-file-tab')tab={...tab,id:8};
   if(mode==='after-file-epoch')epoch++;
   if(mode==='after-file-scope')scope='b'.repeat(64);
   if(mode==='after-file-collection')collection='Other';
   if(mode==='after-file-capability')capable=false;
   if(mode==='after-file-replace')items.provider_file.files=[{...chosen,name:'replaced.pdf'}];
   return Uint8Array.from(pdf).buffer;
 }};
 file=chosen;
 if(mode==='bad-file')file={...chosen,arrayBuffer:async()=>new Uint8Array(pdf.length).buffer};
 if(mode==='no-file')file=null;
 items.provider_file.files=file?[file]:[];
 if(mode==='before-tab')tab={...tab,id:8};
 if(mode==='before-epoch')epoch++;
 if(mode==='before-fields')meta={...meta,citation_title:'Different paper'};
 if(mode==='before-scope')scope='b'.repeat(64);
 await items.provider_confirm.click();
 if(mode!=='ok'){
   assert.equal(captures.length,0,mode);
   if(mode.startsWith('after-receipt-')){
     assert(stored.lit_pending_capture_v1,mode);
     if(mode==='after-receipt-overwrite')assert.equal(stored.lit_pending_capture_v1.operation_id,'12345678-1234-4123-8123-123456789abc');
     assert.match(items.status.textContent,/Capture not sent/,mode);
   }else{
     assert.equal(stored.lit_pending_capture_v1,undefined,mode);
     assert.match(items.status.textContent,/changed|different connector|Select a downloaded|valid PDF/i,mode);
   }return;
 }
 assert.equal(captures.length,1);
 const body=captures[0];assert.equal(body.title,'Owned local paper');assert.equal(body.metadata.DOI,'10.1234/local-file');
 assert.equal(body.metadata.pdf_capture_source,'owner_selected_file');assert.equal(body.html,null);assert.equal(body.selection,null);assert.deepEqual(body.resources,[]);
 assert.equal(body.url,'http://127.0.0.1:18901/article');assert.equal(body.owner_document_epoch,undefined);assert.equal(body.pdf.sha256,sha);
 assert.deepEqual(Buffer.from(body.pdf.data_base64,'base64'),pdf);
 assert.equal(body.expected_capture_scope,scope);assert(!JSON.stringify(body).includes('DO_NOT_PERSIST'));assert(!JSON.stringify(body).includes('local-paper.pdf'));
 assert.equal(stored.lit_pending_capture_v1,undefined);assert.equal(items.provider_review.hidden,true);assert.deepEqual(requests,['/v1/status','/v1/status','/v1/status','/v1/status','/v1/capture']);
}
(async()=>{
 for(const mode of ['ok','cancel','challenge','pdf-tab','provider','old-native','no-file','bad-file','before-tab','before-epoch','before-fields','before-scope','after-file-tab','after-file-epoch','after-file-scope','after-file-collection','after-file-capability','after-file-replace','after-receipt-tab','after-receipt-scope','after-receipt-overwrite'])await scenario(mode);
 console.log('PASS 21 production owner-local PDF popup paths: exact visible tab/document/metadata and native authority before/after file hashing, zero publisher requests/selection, no installed browser claim.');
})().catch(e=>{console.error(e);process.exitCode=1});
