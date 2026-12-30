'use strict';
// Production popup commands with controlled tab/bridge doubles. No network,
// real extension toolbar, browser credential or live publisher interaction.
const fs=require('node:fs'),vm=require('node:vm'),assert=require('node:assert/strict'),{webcrypto,createHash}=require('node:crypto');
const code=fs.readFileSync(require('node:path').join(__dirname,'popup.js'),'utf8');
const origin='https://example.org',url=origin+'/papers/one',target=origin+'/papers/two',generation='c04ad34e-b662-4b7c-8f5a-12532bd7f40a',action='9a50d033-27fe-44f2-9c73-4e8eea9a6168';
const page={origin,title:'Fixture',text:'Visible Paper two',document:123.45,navigation:{url,links:[{label:'Paper two',url:target}]}};
const digest=createHash('sha256').update([page.title,page.text,url,String(page.document),'Paper two',target].join('\0')+'\0').digest('hex');
const identity={tab_id:7,origin,url,document:String(page.document),digest};
const pending={action_id:action,source_url:url,target_url:target,label:'Paper two',link_id:'L1'};
async function run(mode){
 const ids=['port','token','remember','offline','pdf','save','check','forget','recover','discard','pending_controls','status','browser_preview','browser_share','browser_clear','browser_cancel','browser_review','browser_identity','browser_text','browser_links','browser_navigation_enable','browser_nav_check','browser_nav_review','browser_nav_exact','browser_nav_confirm','browser_nav_deny'];
 const items=Object.fromEntries(ids.map(id=>[id,{value:'',checked:false,disabled:false,addEventListener(ev,fn){this[ev]=fn;}}]));
 items.port.value='17653';items.token.value='A'.repeat(32);items.browser_navigation_enable.checked=true;
 let tab={id:7,url},visible={...page};const requests=[],updates=[];
 const browser={storage:{local:{async get(){return {};},async set(v){assert(!JSON.stringify(v).includes(page.text));},async remove(){}}},tabs:{async query(){return [tab];},async update(id,v){assert.equal(id,7);assert.equal(v.url,target);updates.push(v.url);}},scripting:{async executeScript(o){assert.equal(o.target.tabId,tab.id);assert.equal(o.args[0],tab.url);assert.equal(o.args[1],true);return [{result:{...visible}}];}}};
 const fetch=async(url,o)=>{const endpoint=url.split('/').pop(),body=o.body?JSON.parse(o.body):null;requests.push([endpoint,body]);assert.equal(o.credentials,'omit');assert.equal(o.redirect,'error');assert.equal(o.headers.Authorization,'Bearer '+items.token.value);
  let v;if(endpoint==='status')v={api_version:1,ready:true,idempotent_capture:true,capture_scope:'a'.repeat(64),pdf_capture:true,browser_snapshot:true,browser_navigation_handoff:true};
  else if(endpoint==='browser-prepare-navigation'){assert.deepEqual(body,{tab_id:7,origin,digest});v={generation};}
  else if(endpoint==='browser-share-navigation'){assert.deepEqual(body,{generation,tab_id:7,origin,title:page.title,text:page.text,url:page.navigation.url,document:String(page.document),links:page.navigation.links});v={generation};}
  else if(endpoint==='browser-nav-poll'){assert.deepEqual(body,identity);v={pending:mode==='no-request'?null:mode==='wrong-target'?{...pending,target_url:'https://other.org/paper'}:pending};}
  else if(endpoint==='browser-nav-claim'){assert.deepEqual(body,{identity,action_id:action});v={claimed:mode==='changed-claim'?{...pending,target_url:'https://example.org/papers/three'}:pending,navigation_verified:false};if(mode==='after-claim-reload')visible={...page,document:124};}
  else if(endpoint==='browser-nav-deny'){assert.deepEqual(body,{identity,action_id:action});v={claimed:pending,navigation_verified:false};}
  else throw Error('unexpected endpoint '+endpoint);return new Response(JSON.stringify(v));};
 vm.runInNewContext(code,{navigator:globalThis.navigator,browser,document:{getElementById:id=>items[id]},fetch,URL,TextDecoder,TextEncoder,AbortSignal,crypto:webcrypto});
 for(let i=0;i<20&&items.save.disabled;i++)await new Promise(r=>setTimeout(r,1));
 await items.browser_preview.click();assert.equal(requests.length,0);assert.match(items.browser_links.textContent,/papers\/two/);assert.equal(updates.length,0);
 await items.browser_share.click();assert.deepEqual(requests.map(r=>r[0]),['status','browser-prepare-navigation','browser-share-navigation']);assert.equal(updates.length,0);
 await items.browser_nav_check.click();assert.equal(updates.length,0);assert.deepEqual(requests.map(r=>r[0]),['status','browser-prepare-navigation','browser-share-navigation','status','browser-nav-poll']);
 if(['no-request','wrong-target'].includes(mode)){await items.browser_nav_confirm.click();assert.equal(updates.length,0);assert(!requests.some(r=>r[0]==='browser-nav-claim'));return;}
 assert.match(items.browser_nav_exact.textContent,/papers\/two/);
 if(mode==='deny'){await items.browser_nav_deny.click();assert.equal(updates.length,0);assert.equal(requests.at(-1)[0],'browser-nav-deny');return;}
 if(mode==='tab-change')tab={id:8,url};if(mode==='reload')visible={...page,document:124};
 await items.browser_nav_confirm.click();if(['tab-change','reload'].includes(mode)){assert.equal(updates.length,0);assert(!requests.some(r=>r[0]==='browser-nav-claim'));return;}
 assert.equal(requests.at(-1)[0],'browser-nav-claim');if(['changed-claim','after-claim-reload'].includes(mode)){assert.equal(updates.length,0);return;}
 assert.deepEqual(updates,[target]);await items.browser_nav_confirm.click();assert.deepEqual(updates,[target]);
}
(async()=>{for(const mode of ['approve','deny','no-request','wrong-target','tab-change','reload','changed-claim','after-claim-reload'])await run(mode);console.log('PASS eight production popup navigation paths: explicit opt-in, exact handoff, no auto-navigation, deny/stale/forged/replay blocked, only selected tab updates.');})().catch(e=>{console.error(e);process.exitCode=1;});
