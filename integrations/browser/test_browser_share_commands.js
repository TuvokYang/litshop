'use strict';
// Exact production popup handlers with synthetic tab and connector doubles.
// No browser account, no actual extension/toolbar runtime claim.
const fs=require('node:fs'),vm=require('node:vm'),assert=require('node:assert/strict'),{webcrypto,createHash}=require('node:crypto');
const code=fs.readFileSync(require('node:path').join(__dirname,'popup.js'),'utf8');
const generation='c04ad34e-b662-4b7c-8f5a-12532bd7f40a',origin='https://example.org';
const page={origin,title:'Fixture evidence',text:'Visible owner-reviewed text.',document:42};
async function run(mode){
  const items=Object.fromEntries(['port','token','remember','offline','pdf','save','check','forget','recover','discard','pending_controls','status','browser_preview','browser_share','browser_clear','browser_cancel','browser_review','browser_identity','browser_text'].map(id=>[id,{value:'',checked:false,disabled:false,addEventListener(ev,fn){this.click=fn;}}]));
  items.port.value='17653';items.token.value='A'.repeat(32);
  let active={id:7,url:origin+'/not-disclosed'},visible={...page};
  const requests=[];
  const browser={storage:{local:{async get(){return {};},async set(v){assert(!JSON.stringify(v).includes(page.text));},async remove(){}}},tabs:{async query(){return [active];}},scripting:{async executeScript(o){assert.equal(o.target.tabId,active.id);assert.equal(o.args[0],active.url);if(mode==='blocked')throw Error('manual challenge');return [{result:{...visible}}];}}};
  const fetch=async(url,o)=>{
    const endpoint=url.split('/').pop(),body=o.body?JSON.parse(o.body):null;requests.push([endpoint,body]);
    assert.equal(o.credentials,'omit');assert.equal(o.redirect,'error');assert.equal(o.headers.Authorization,'Bearer '+items.token.value);
    if(endpoint==='status')return new Response(JSON.stringify({api_version:1,ready:true,idempotent_capture:true,capture_scope:'a'.repeat(64),pdf_capture:true,browser_snapshot:true}));
    if(endpoint==='browser-prepare'){
      assert.deepEqual(body,{tab_id:7,origin,digest:createHash('sha256').update(page.title+'\0'+page.text).digest('hex')});
      if(mode==='after-prepare-change')visible={...page,text:'Changed'};
      return new Response(JSON.stringify({generation}));
    }
    if(endpoint==='browser-share'){assert.deepEqual(body,{generation,tab_id:7,origin,title:page.title,text:page.text});return new Response(JSON.stringify({generation}));}
    if(endpoint==='browser-clear'){assert.deepEqual(body,{});return new Response(JSON.stringify({cleared:true}));}
    throw Error('unexpected endpoint');
  };
  vm.runInNewContext(code,{navigator:globalThis.navigator,browser,document:{getElementById:id=>items[id]},fetch,URL,TextDecoder,TextEncoder,AbortSignal,crypto:webcrypto});
  for(let i=0;i<20&&items.save.disabled;i++)await new Promise(r=>setTimeout(r,1));
  await items.browser_preview.click();assert.equal(requests.length,0);
  if(mode==='blocked'){assert.match(items.status.textContent,/private|verification/i);return;}
  assert.equal(items.browser_review.hidden,false);assert.equal(items.browser_text.value,page.text);
  if(mode==='cancel'){items.browser_cancel.click();await items.browser_share.click();assert.equal(requests.length,0);return;}
  if(mode==='tab-change')active={id:8,url:active.url};
  if(mode==='same-url-reload')visible={...page,document:43};
  if(mode==='text-change')visible={...page,text:'Changed'};
  await items.browser_share.click();assert.equal(items.browser_review.hidden,true);assert.equal(items.browser_text.value,'');
  if(['tab-change','same-url-reload','text-change'].includes(mode)){assert.equal(requests.length,0);return;}
  if(mode==='after-prepare-change'){assert.deepEqual(requests.map(r=>r[0]),['status','browser-prepare']);return;}
  assert.deepEqual(requests.map(r=>r[0]),['status','browser-prepare','browser-share']);
  assert(!JSON.stringify(requests).includes('/not-disclosed'));
  await items.browser_clear.click();assert.deepEqual(requests.map(r=>r[0]),['status','browser-prepare','browser-share','status','browser-clear']);
}
(async()=>{for(const mode of ['success','blocked','cancel','tab-change','same-url-reload','text-change','after-prepare-change'])await run(mode);
console.log('PASS seven production popup command paths: explicit preview/share/revoke, exact digest, no raw URL, cancellation/challenge/stale tab/reload/content denied before share.');})().catch(e=>{console.error(e);process.exitCode=1;});
