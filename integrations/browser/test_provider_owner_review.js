'use strict';
// Controlled publisher-shaped HTML metadata fixtures, exact production
// collector and popup command handlers. No external provider traffic,
// browser account, CAPTCHA solving, or installed-toolbar claim.
const fs=require('node:fs'),vm=require('node:vm'),assert=require('node:assert/strict'),crypto=require('node:crypto');
const code=fs.readFileSync(require('node:path').join(__dirname,'popup.js'),'utf8');
const start=code.indexOf('async function collectPage('),end=code.indexOf("byId('check').addEventListener",start);
const ieee='https://ieeexplore.ieee.org/document/1234?private=PRIVATE_URL';
const cnki='https://kns.cnki.net/kcms/detail/detail.aspx?filename=DEMO&dbcode=CJFQ&session=PRIVATE_URL';
const doi='10.1234/synthetic';
const citation={citation_title:'Synthetic IEEE study',citation_author:['Doe, Jane','Research Institute'],citation_doi:doi,citation_publication_date:'2024-02-29',citation_journal_title:'Synthetic journal',citation_pdf_url:'https://ieeexplore.ieee.org/paper.pdf',description:'PRIVATE_SHELL'};
const dc={'dc.title':'合成知网文献','dc.creator':['作者甲','作者乙'],'dc.source':'合成期刊','dc.date':'2025'};
const pdf=Buffer.from('%PDF-1.4\n%%EOF'),sha=crypto.createHash('sha256').update(pdf).digest('hex');
async function collect(url,args,{meta=citation,ld={},challenge=false,contentType='text/html',epoch=42}={}){
 const location=new URL(url),document={title:meta.citation_title||meta['dc.title']||'Fixture',documentElement:{lang:'zh'},contentType,baseURI:url,
  querySelectorAll(s){if(s==='meta')return Object.entries(meta).flatMap(([name,vs])=>[vs].flat().map(content=>({content,getAttribute(k){return k==='name'?name:null;}})));if(s==='script[type="application/ld+json"]')return [{textContent:JSON.stringify(ld)}];throw Error('unexpected selector '+s);},
  querySelector(s){if(s.includes('input[type="password"]'))return challenge?{}:null;throw Error('unexpected selector '+s);}};
 let providerRequests=0;const ctx={document,location,URL,args,performance:{timeOrigin:epoch},getSelection(){throw Error('provider selected text must never be read');},TextEncoder,TextDecoder,AbortSignal,crypto:crypto.webcrypto,btoa,
  fetch(){providerRequests++;throw Error('hidden provider request attempted');}};
 const output=JSON.parse(JSON.stringify(await vm.runInNewContext(code.slice(start,end)+'\ncollectPage(...args)',ctx)));
 assert.equal(providerRequests,0,'hidden provider request attempted (even if collector catches fetch error)');return output;
}
async function scenario(mode){
 let tab={id:7,url:mode==='cnki'?cnki:ieee},meta=mode==='cnki'?dc:{...citation},epoch=42,scope='a'.repeat(64),collection='Study / Signal',requests=[],opened=[],captures=[],storage={};
 let expectedDoi=mode.startsWith('bound-')?doi:null;
 if(mode==='bound-other-doi')meta.citation_doi='10.1234/wrong';
 if(mode==='bound-cnki'){tab.url=cnki;meta=dc;}
 if(mode==='bound-generic')tab.url='https://example.invalid/article';
 if(mode==='direct')tab.url='https://ieeexplore.ieee.org/paper.pdf?sig=PRIVATE_URL';
 const ids=['port','token','remember','offline','pdf','save','check','forget','recover','discard','pending_controls','status','page_options','article_picker','article_select','article_pdf','article_pdf_option','provider_hint','provider_review','provider_details','provider_exact','provider_destination','provider_duplicate','provider_link','provider_open','provider_confirm','provider_cancel','provider_file'];
 const items=Object.fromEntries(ids.map(id=>[id,{value:'',checked:false,hidden:true,disabled:false,files:[],addEventListener(ev,fn){this.click=fn;}}]));
 items.port.value='17653';items.token.value='A'.repeat(32);items.pdf.checked=true;items.offline.checked=true;
 const browser={storage:{local:{async get(){return structuredClone(storage);},async set(x){Object.assign(storage,structuredClone(x));},async remove(k){for(const n of [k].flat())delete storage[n];}}},
  tabs:{async query(){return [{...tab}];},async get(){throw Error('direct PDF fallback forbidden');},async create(x){opened.push(x);}},
  scripting:{async executeScript(req){assert.equal(req.target.tabId,tab.id);assert.equal(req.args[0],false);assert.equal(req.args[2],false);return [{result:await collect(tab.url,req.args,{meta,epoch,challenge:mode==='challenge',contentType:mode==='direct'?'application/pdf':'text/html'})}];}}};
 const local=async(u,o)=>{
   const endpoint=new URL(u);assert.equal(endpoint.hostname,'127.0.0.1');assert.equal(o.credentials,'omit');assert.equal(o.redirect,'error');requests.push(endpoint.pathname);
   if(endpoint.pathname==='/v1/status')return new Response(JSON.stringify({api_version:1,ready:true,idempotent_capture:true,capture_scope:scope,pdf_capture:true,provider_capture_review:true,capture_collection:collection,capture_expected_doi:expectedDoi}));
   if(endpoint.pathname==='/v1/capture'){const body=JSON.parse(o.body);captures.push(body);if(mode==='duplicate')return new Response(JSON.stringify({error:'matching literature identity already exists; no new unit created'}),{status:422});return new Response(JSON.stringify({api_version:1,capture_scope:scope,unit_id:body.operation_id}));}
   throw Error('unexpected endpoint');
 };
 vm.runInNewContext(code,{navigator:globalThis.navigator,browser,document:{getElementById:id=>items[id]},fetch:local,URL,TextEncoder,TextDecoder,AbortSignal,crypto:crypto.webcrypto,btoa});
 for(let i=0;i<50&&items.save.disabled;i++)await new Promise(r=>setTimeout(r,2));
 assert.equal(items.page_options.hidden,true);
 await items.save.click();assert.equal(captures.length,0);assert.equal(storage.lit_pending_capture_v1,undefined);
 if(['bound-other-doi','bound-cnki','bound-generic'].includes(mode)){assert.equal(items.provider_review.hidden,true);assert.match(items.status.textContent,/matching DOI/i);return;}
 if(['challenge','direct'].includes(mode)){assert.match(items.status.textContent,/article page/i);return;}
 assert.equal(items.provider_review.hidden,false);assert.equal(items.save.hidden,true);
 assert.match(items.provider_destination.textContent,/Study \/ Signal/);
 if(expectedDoi)assert(items.provider_destination.textContent.includes(expectedDoi));
 assert(!items.provider_details.textContent.includes('PRIVATE_URL')&&!items.provider_exact.textContent.includes('PRIVATE_SHELL'));
 if(mode==='open'){
  assert.equal(items.provider_link.textContent,citation.citation_pdf_url);
  await items.provider_open.click();assert.deepEqual(opened.map(x=>x.url),[citation.citation_pdf_url]);assert.equal(captures.length,0);return;
 }
 if(mode==='stale-tab')tab={...tab,id:8};
 if(mode==='reload')epoch++;
 if(mode==='changed')meta={...meta,citation_title:'Different paper'};
 if(mode==='bound-stale')expectedDoi='10.1234/wrong';
 if(mode==='scope')scope='b'.repeat(64);
 if(mode==='collection')collection='Other';
 if(mode==='bad-pdf')items.provider_file.files=[{name:'bad.pdf',type:'application/pdf',size:15,arrayBuffer:async()=>new Uint8Array(15).buffer}];
 if(mode==='pdf'||mode==='bound-pdf')items.provider_file.files=[{name:'selected.pdf',type:'application/pdf',size:pdf.length,arrayBuffer:async()=>Uint8Array.from(pdf).buffer}];
 await items.provider_confirm.click();
 if(['stale-tab','reload','changed','scope','collection','bad-pdf','bound-stale'].includes(mode)){assert.equal(captures.length,0);assert.match(items.status.textContent,/changed|valid PDF/i);return;}
 assert.equal(captures.length,1);let body=captures[0];
 assert.equal(body.html,null);assert.equal(body.selection,null);assert.deepEqual(body.resources,[]);
 assert(!JSON.stringify(body).includes('PRIVATE_'));assert.equal(body.provider_pdf_link,undefined);assert.equal(body.provider_document_epoch,undefined);
 if(mode==='cnki'){assert.equal(body.url,'https://kns.cnki.net/kcms/detail/detail.aspx?dbcode=CJFQ&filename=DEMO');assert.equal(body.metadata.provider_evidence,'dublin-core');assert.equal(body.metadata.date,'2025');assert.deepEqual(body.metadata.author,[{literal:'作者甲'},{literal:'作者乙'}]);}
 else{assert.equal(body.url,'https://ieeexplore.ieee.org/document/1234');assert.equal(body.metadata.DOI,doi);assert.equal(body.metadata.date,'2024-02-29');assert.equal(body.metadata.provider_evidence,'citation');assert.deepEqual(body.metadata.author,[{family:'Doe',given:'Jane'},{literal:'Research Institute'}]);}
 if(mode==='pdf'||mode==='bound-pdf'){assert.equal(body.metadata.provider_pdf_source,'owner_selected_file');assert.equal(body.pdf.sha256,sha);assert.deepEqual(Buffer.from(body.pdf.data_base64,'base64'),pdf);}
 else assert.equal(body.pdf,undefined);
 if(mode==='duplicate'){assert.match(items.status.textContent,/already exists/);assert(storage.lit_pending_capture_v1);return;}
 assert.equal(storage.lit_pending_capture_v1,undefined);
 assert.equal(items.provider_review.hidden,true);
}
(async()=>{
 for(const mode of ['pdf','cnki','open','direct','challenge','stale-tab','reload','changed','scope','collection','bad-pdf','duplicate','bound-pdf','bound-other-doi','bound-cnki','bound-generic','bound-stale'])await scenario(mode);
 // Provider PDF link is a never-fetched UI handoff, only when exact safe
 // declared URL. Signed, cross-origin, encoded auth, ambiguous denied.
 for(const value of ['/signed.pdf?token=PRIVATE','https://other.invalid/p.pdf','/private/file.pdf','/auth%2Ffile.pdf',['/a.pdf','/b.pdf']]){
  const m={...citation,citation_pdf_url:value};const d=await collect(ieee,[true,ieee,true],{meta:m});
  assert.equal(d.provider_pdf_link,undefined);assert.equal(d.pdf,undefined);assert.equal(d.html,null);
 }
 const conflict=await collect(ieee,[false,ieee,false],{meta:{...citation,'prism.doi':'10.9999/conflict'}});
 assert.equal(conflict.capture_error,'provider_identity_conflict');
 const unsafe='https://kns.cnki.net/token/PRIVATE/detail/detail.aspx?dbcode=CJFQ&filename=DEMO';
 const a=await collect(unsafe,[false,unsafe,false],{meta:dc});assert.equal(a.url,'https://kns.cnki.net/');
 // Every recognized coordinate participates in ambiguity checks before
 // any case normalization; no duplicate or malformed dbcode fallback.
 for(const query of [
  'dbcode=CJFQ&filename=DEMO&filename=OTHER&Filename=THIRD',
  'dbcode=CJFQ&dbcode=OTHER&dbname=SAFE&filename=DEMO',
  'DBCODE=CJFQ&dbcode=OTHER&filename=DEMO',
  'dbcode=invalid%20id&dbname=SAFE&filename=DEMO',
  'dbcode=CJFQ&filename=invalid%20id'
 ]){const raw='https://kns.cnki.net/detail/detail.aspx?'+query;const d=await collect(raw,[false,raw,false],{meta:dc});assert.equal(d.url,'https://kns.cnki.net/');assert.equal(d.metadata.URL,d.url);}
 const valid='https://kns.cnki.net/detail/detail.aspx?DBCODE=CJFQ&filename=DEMO';
 assert.equal((await collect(valid,[false,valid,false],{meta:dc})).url,'https://kns.cnki.net/detail/detail.aspx?dbcode=CJFQ&filename=DEMO');
 console.log('PASS 17 production provider popup paths plus 13 exact metadata/PDF-link privacy controls; no hidden provider fetch, no installed browser claim.');
})().catch(e=>{console.error(e);process.exitCode=1;});
