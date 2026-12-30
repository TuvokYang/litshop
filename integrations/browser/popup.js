'use strict';
const api=globalThis.browser||globalThis.chrome;
const byId=id=>document.getElementById(id);
const msg=(key,fallback,...subs)=>api.i18n?.getMessage(key,subs.length?subs:undefined)||fallback;
const localized=s=>STATUS_KEYS[s]?msg(STATUS_KEYS[s],s):s;
const status=s=>{byId('status').textContent=localized(s);};
function localizePopup(){for(const el of document.querySelectorAll?.('[data-i18n]')||[])el.textContent=msg(el.dataset.i18n,el.textContent);for(const el of document.querySelectorAll?.('[data-i18n-placeholder]')||[])el.placeholder=msg(el.dataset.i18nPlaceholder,el.placeholder);if(document.documentElement&&api.i18n?.getUILanguage)document.documentElement.lang=api.i18n.getUILanguage();}
const STATUS_KEYS={"Capture exceeds connector request limit":"captureWireLimit","Invalid connector port":"status01","A random connector token of 32+ URL-safe characters is required":"status02","Connector response too large":"status03","Connector response missing":"status04","Invalid connector response":"status05","This connector does not support safe capture recovery. Update the native program.":"status06","Earlier capture belongs to a different connector/library. Restore that connection or explicitly forget its retry record.":"status07","Invalid prior retry record removed; no library data changed.":"status08","Previous save may already be committed. Check it before saving a different page.":"status09","Invalid capture retry identity":"status10","No earlier save to check.":"status11","Connector library or operation changed while checking status":"status12","Earlier save is not verified as committed. Save the same page/selection again to retry the same operation.":"status13","Earlier capture identity is deleted or conflicts with another native unit. No new unit was created. You may explicitly forget this retry record.":"status14","Earlier save status could not be verified.":"status15","Checking local connector…":"status16","Connected. Check previous save before another capture.":"status17","Connected.":"status18","Saved token removed from this browser. Library and retry record unchanged.":"status19","Forget this local retry record? It does not delete any saved literature unit. A later save is a distinct capture.":"status20","Retry record forgotten; no library data changed.":"status21","Collecting the active page…":"status22","This page cannot be captured":"status23","Browser returned no page":"status24","Update the native connector for PDF capture":"status25","The page, selection or resources changed since the earlier save. No new unit was created. Check the prior save or explicitly forget its retry record.":"status26","Saving literature unit…":"status27","Save response identity could not be verified. Check previous save before resubmitting.":"status28","Cannot read connector recovery storage. No capture was attempted. Reopen the connector to retry.":"status29","The active page navigated before capture. Open the connector again on the intended page.":"status30","The active page navigated during capture. Open the connector again on the intended page.":"status31","authorization required":"status32"};
const PENDING_KEY='lit_pending_capture_v1';
const CAPTURE_LOCK='litshop.capture-recovery.v1';
const SCOPE=/^[a-f0-9]{64}$/i;
const OP=/^[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/;
let pending=null,pendingBody=null,invalidPending=false,busy=false,articlePicker=null,providerPreview=null;
function config(){const port=Number(byId('port').value);const token=byId('token').value.trim();if(!Number.isInteger(port)||port<1||port>65535)throw Error('Invalid connector port');if(!/^[A-Za-z0-9_-]{32,256}$/.test(token))throw Error('A random connector token of 32+ URL-safe characters is required');return {port,token};}
function pendingValid(p){return !!p&&typeof p==='object'&&!Array.isArray(p)&&Object.keys(p).length===4&&typeof p.operation_id==='string'&&typeof p.scope==='string'&&typeof p.request_sha256==='string'&&OP.test(p.operation_id)&&SCOPE.test(p.scope)&&SCOPE.test(p.request_sha256)&&Number.isInteger(p.port)&&p.port>=1&&p.port<=65535;}
function refreshPending(){byId('pending_controls').hidden=!pending&&!invalidPending;}
function updateArticlePdf(){const box=byId('article_pdf'),select=byId('article_select');if(!box||!select)return;const value=select.value;const picked=articlePicker&&/^(0|[1-9]\d*)$/.test(value)?articlePicker.records[Number(value)]:null;box.disabled=busy||!picked?.associated_pdf;if(byId('article_pdf_option'))byId('article_pdf_option').hidden=!!articlePicker&&!!providerName(articlePicker.url);if(!picked?.associated_pdf)box.checked=false;}
function setBusy(value){busy=value;for(const id of ['save','check','forget','recover','discard','browser_preview','browser_share','browser_clear','browser_cancel','browser_navigation_enable','browser_nav_check','browser_nav_confirm','browser_nav_deny','provider_confirm','provider_cancel','provider_open','provider_file','local_file'])if(byId(id))byId(id).disabled=value;if(byId('article_select'))byId('article_select').disabled=value;updateArticlePdf();}
function clearArticlePicker(){const wasNavigation=articlePicker?.navigation;articlePicker=null;const box=byId('article_picker');if(box)box.hidden=true;const options=byId('page_options');if(options)options.hidden=false;if(wasNavigation&&byId('save'))byId('save').textContent=msg('providerPreviewButton','Review');updateArticlePdf();}
function showArticlePicker(tab,records,navigation=false){
  const box=byId('article_picker'),select=byId('article_select');if(!box||!select||!Array.isArray(records)||records.length<1||records.length>32)return false;
  select.replaceChildren();const option=document.createElement('option');option.value='';option.textContent=msg('chooseArticle','Choose article');select.append(option);
  for(const [i,item] of records.entries()){const opt=document.createElement('option');opt.value=String(i);opt.textContent=item.title+(item.metadata?.DOI?' · '+item.metadata.DOI:' · '+item.url)+(item.associated_pdf?' · PDF':'');select.append(opt);}
  select.value='';if(byId('article_pdf'))byId('article_pdf').checked=false;articlePicker={tabId:tab.id,url:tab.url,records,navigation};if(navigation)byId('save').textContent=msg('providerOpenArticleButton','Open');box.hidden=false;const options=byId('page_options');if(options)options.hidden=true;updateArticlePdf();return true;
}
async function readResponse(res){
  const max=1024*1024;if(Number(res.headers.get('content-length'))>max)throw Error('Connector response too large');
  const reader=res.body?.getReader();if(!reader)throw Error('Connector response missing');
  const chunks=[];let size=0;
  try{while(true){const {done,value}=await reader.read();if(done)break;size+=value.byteLength;if(size>max){await reader.cancel();throw Error('Connector response too large');}chunks.push(value);}}finally{reader.releaseLock();}
  const all=new Uint8Array(size);let offset=0;for(const chunk of chunks){all.set(chunk,offset);offset+=chunk.byteLength;}
  let result;try{result=JSON.parse(new TextDecoder().decode(all));}catch{throw Error('Invalid connector response');}
  if(!result||typeof result!=='object')throw Error('Invalid connector response');
  if(!res.ok)throw Error(typeof result.error==='string'?result.error.slice(0,1024):`HTTP ${res.status}`);
  return result;
}
async function localRequest(path,c,options={}){
  // Token goes only to the explicit loopback origin, never a redirect or page.
  const res=await fetch(`http://127.0.0.1:${c.port}/v1/${path}`,{...options,headers:{...options.headers,Authorization:`Bearer ${c.token}`},cache:'no-store',credentials:'omit',redirect:'error',signal:AbortSignal.timeout(options.method==='POST'?180000:15000)});
  return readResponse(res);
}
async function authenticatedStatus(c){
  const info=await localRequest('status',c);
  if(info.api_version!==1||info.ready!==true||info.idempotent_capture!==true||!SCOPE.test(info.capture_scope||''))throw Error('This connector does not support safe capture recovery. Update the native program.');
  if(pending&&(pending.port!==c.port||pending.scope!==info.capture_scope))throw Error('Earlier capture belongs to a different connector/library. Restore that connection or explicitly forget its retry record.');
  const remember=byId('remember').checked;
  await api.storage.local.set({port:c.port,remember_token:remember});
  if(remember)await api.storage.local.set({token:c.token});else await api.storage.local.remove('token');
  return info;
}
async function init(){
  const c=await api.storage.local.get(['port','token','remember_token',PENDING_KEY]);
  if(c.port)byId('port').value=c.port;
  if(c.token&&/^[A-Za-z0-9_-]{32,256}$/.test(c.token))byId('token').value=c.token;
  byId('remember').checked=c.remember_token===true;
  // Older popup versions persisted token without explicit consent. Migrate it
  // into this popup only, and require an explicit remember choice for disk.
  if(c.token&&c.remember_token!==true)await api.storage.local.remove('token');
  if(c[PENDING_KEY]!==undefined){
    if(!pendingValid(c[PENDING_KEY])){
      // Startup is not a capture transaction. Never clear an unreadable
      // record (another popup may be resolving it) without the origin lock.
      invalidPending=true;status(msg('captureLockInvalid','Invalid recovery record. No capture attempted.'));
    }
    else {pending=c[PENDING_KEY];status('Previous save may already be committed. Check it before saving a different page.');}
  }
  refreshPending();
  if(byId('provider_hint')){
    const tab=(await api.tabs.query({active:true,currentWindow:true}))[0];
    if(providerName(tab?.url)){
      byId('provider_hint').hidden=false;byId('page_options').hidden=true;
      byId('save').textContent=msg('providerPreviewButton','Review');
    }
  }
}
// Extension-origin exclusive lock protects the single durable recovery
// record across popup windows. Not a site lock: no page/content script gets
// authority. Nonblocking acquisition avoids a delayed click operating on a
// changed page after another long upload. No process-local fallback.
async function withCaptureLock(fn,allowInvalidDiscard=false){
  const locks=globalThis.navigator?.locks;
  if(api.extension?.inIncognitoContext===true)throw Error(msg('captureLockPrivate','Capture is unavailable in private browsing.'));
  if(!locks||typeof locks.request!=='function')throw Error(msg('captureLockUnavailable','Capture recovery locking unavailable. Update your browser.'));
  return locks.request(CAPTURE_LOCK,{mode:'exclusive',ifAvailable:true},async lock=>{
    if(!lock)throw Error(msg('captureLockBusy','Another connector window is saving. Retry after it finishes.'));
    const saved=(await api.storage.local.get([PENDING_KEY]))[PENDING_KEY];
    if(saved!==undefined&&!pendingValid(saved)){
      pending=null;pendingBody=null;
      const previouslySeen=invalidPending;invalidPending=true;refreshPending();
      if(allowInvalidDiscard&&previouslySeen&&globalThis.confirm(msg('captureLockDiscardInvalid','Forget the invalid recovery record? This does not delete saved literature.'))){
        await api.storage.local.remove(PENDING_KEY);invalidPending=false;refreshPending();
        status('Retry record forgotten; no library data changed.');return;
      }
      throw Error(msg('captureLockInvalid','Invalid recovery record. No capture attempted.'));
    }
    const durable=saved??null;
    // Four immutable identity fields; compare explicitly (storage can reorder
    // object keys). A stale discard must not forget another popup's receipt.
    const same=!invalidPending&&((!durable&&!pending)||(durable&&pending&&['operation_id','scope','port','request_sha256'].every(k=>durable[k]===pending[k])));
    if(!same){
      pending=durable;pendingBody=null;invalidPending=false;refreshPending();clearArticlePicker();
      if(providerPreview)clearProviderPreview();
      throw Error(msg('captureLockChanged','Capture recovery changed in another window. Review it before retrying.'));
    }
    return fn();
  });
}
async function runCaptureAction(fn,allowInvalidDiscard=false,withTab=false){
  return runAction(()=>{
    // Snapshot only the click-time active tab identity before async lock /
    // storage operations; do not run a page collector under a denied lock.
    const tabAtClick=withTab?api.tabs.query({active:true,currentWindow:true}).then(tabs=>tabs[0],()=>null):null;
    return withCaptureLock(async()=>{
      if(withTab&&(await tabAtClick)?.incognito===true)throw Error(msg('captureLockPrivate','Capture is unavailable in private browsing.'));
      return fn(tabAtClick);
    },allowInvalidDiscard);
  });
}
async function rememberPending(record){if(!pendingValid(record))throw Error('Invalid capture retry identity');await api.storage.local.set({[PENDING_KEY]:record});pending=record;refreshPending();}
async function clearPending(){await api.storage.local.remove(PENDING_KEY);pending=null;pendingBody=null;refreshPending();}
async function bodyDigest(data){const bytes=new TextEncoder().encode(JSON.stringify(data));const hash=new Uint8Array(await crypto.subtle.digest('SHA-256',bytes));return [...hash].map(x=>x.toString(16).padStart(2,'0')).join('');}
async function recoverPending(c,info){
  if(!pending){status('No earlier save to check.');return 'none';}
  const result=await localRequest(`capture-status/${pending.operation_id}`,c);
  if(result.api_version!==1||result.capture_scope!==info.capture_scope||result.operation_id!==pending.operation_id)throw Error('Connector library or operation changed while checking status');
  if(result.status==='committed'){const id=pending.operation_id;await clearPending();clearArticlePicker();status(msg('savedRecovered',`Saved ${id} (recovered earlier save)`,id));return 'committed';}
  if(result.status==='unknown'){status('Earlier save is not verified as committed. Save the same page/selection again to retry the same operation.');return 'unknown';}
  if(result.status==='deleted'||result.status==='conflict')throw Error('Earlier capture identity is deleted or conflicts with another native unit. No new unit was created. You may explicitly forget this retry record.');
  throw Error('Earlier save status could not be verified.');
}
async function runAction(fn){if(busy)return;setBusy(true);try{await fn();}catch(e){status(e.message||String(e));}finally{setBusy(false);}}
// One-shot evidence only. This function runs in the extension's isolated
// world on the owner-clicked top-level tab. Text-only by default; an explicit
// navigation preview adds tightly bounded visible same-origin ordinary links. No HTML, forms, cookies,
// storage, frames, script, images or hidden/ offscreen text are returned.
function collectVisibleBrowserPage(expectedUrl,includeNavigation=false) {
  if(location.href!==expectedUrl||window!==window.top)throw Error('page changed');
  const u=new URL(location.href);
  if(u.protocol!=='https:'||u.port||u.username||u.password)throw Error('unsupported page');
  const host=u.hostname.toLowerCase(),labels=host.split('.');
  const privateSuffixes=new Set(['local','localhost','internal','intranet','lan','home','corp','test','invalid','onion','arpa','example']);
  if(host.length>253||host.endsWith('.')||labels.length<2||labels.some(label=>!/^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(label))||privateSuffixes.has(labels.at(-1))||/^\d+(?:\.\d+)+$/.test(host))throw Error('unsupported page');
  // Domain-shaped HTTPS is not proof of public DNS or nonprivate content.
  // This only narrows eligibility; exact visible content must be reviewed.
  // Fail closed on known private/auth/challenge routes and UI. We never
  // attempt to solve a challenge, click a control, or fetch another page.
  const challenged=/(?:^|[\/._-])(?:login|log-in|logon|signin|sign-in|signup|oauth|sso|auth|account|accounts|passport|settings|profile|captcha|challenge|verify|verification|password|reset-password|checkout|payment)(?:$|[\/._-])/i;
  const decode=s=>{
    let value=s;
    for(let n=0;n<4&&/%[0-9a-f]{2}/i.test(value);n++){const next=decodeURIComponent(value);if(next===value)break;value=next;}
    if(/%[0-9a-f]{2}/i.test(value))throw Error('ambiguous encoded locator');
    return value.normalize('NFKC');
  };
  const privateParam=raw=>{
    const k=raw.toLowerCase(),compact=k.replace(/[-_. ]/g,'');
    return /(?:token|session|auth|password|signature|credential|captcha|verify|secret|ticket|assertion|saml)/i.test(k)||
      /^(?:key|apikey|privatekey|accesskey|code|sid|sig|state|codeverifier|codechallenge|xamz.+|xgoog.+)$/.test(compact);
  };
  const path=decode(u.pathname),fragment=decode(u.hash);
  const navBlocked=new Set(['auth','oauth','sso','login','logon','signin','signout','logout','signup','register','account','accounts','profile','settings','password','reset','captcha','challenge','verify','verification','passport','checkout','payment','pay','purchase','cart','order','orders','admin','delete','remove','unsubscribe','subscribe','confirm','accept','reject','token','session','callback','private','download','export','upload','api','rpc','execute']);
  const safeNav=raw=>{try{const v=new URL(raw);return raw.length<=768&&/^[\x20-\x7e]+$/.test(raw)&&!/[\\%]/.test(raw)&&v.href===raw&&!raw.includes('?')&&!raw.includes('#')&&v.protocol==='https:'&&v.origin===u.origin&&!v.port&&!v.username&&!v.password&&!v.search&&!v.hash&&/^\/[A-Za-z0-9/_~.-]*$/.test(v.pathname)&&!v.pathname.includes('//')&&!v.pathname.toLowerCase().split(/[^a-z0-9]+/).some(s=>navBlocked.has(s))&&!v.pathname.toLowerCase().split('/').some(s=>navBlocked.has(s.replace(/[-_.]/g,'')));}catch{return false;}};
  if(includeNavigation&&!safeNav(u.href))throw Error('navigation unavailable on this URL');
  if(challenged.test(host)||challenged.test(path)||challenged.test(fragment)||[...u.searchParams.keys()].some(k=>privateParam(decode(k)))||
     fragment.split(/[?&#;]/).some(pair=>privateParam(pair.split('=')[0])&&pair.includes('=')))throw Error('private page');
  if(document.querySelector('input[type="password"],input[autocomplete*="password"],input[autocomplete="one-time-code"],input[autocomplete="username"],[data-sitekey],[id*="captcha" i],[class*="captcha" i],iframe[src*="captcha" i],iframe[src*="challenge" i],form[action*="login" i],form[action*="signin" i],form[action*="auth" i]'))throw Error('manual verification required');
  const title=document.title.trim();
  const invisible=/[\u061c\u200b-\u200f\u202a-\u202e\u2060-\u206f\ufeff]/u;
  const authWords=/(?:sign in|log in|verify (?:you are|your identity|you.re)|human verification|robot verification|security check|access denied|验证码|人机验证|登录验证|身份验证|用户登录|账号登录)/i;
  if(!title||authWords.test(title)||invisible.test(title))throw Error('private page');
  const encoder=new TextEncoder();
  const sanitize=(s,max)=>{
    const clean=s.replace(/[\u0000-\u001f\u007f-\u009f]/g,' ').replace(/\s+/g,' ').trim();
    let out='',size=0;for(const ch of clean){const n=encoder.encode(ch).byteLength;if(size+n>max)break;out+=ch;size+=n;}return out;
  };
  const excluded='script,style,noscript,template,iframe,frame,object,embed,svg,canvas,video,audio,form,input,textarea,select,button,option,[contenteditable],[hidden],[inert],[aria-hidden="true"],[role="dialog"],[role="textbox"],[role="menu"],[aria-modal="true"]';
  if(!document.body||document.querySelector('[aria-modal="true"],dialog[open]'))throw Error('private or modal page');
  const styleTransparent=color=>color==='transparent'||/^rgba\([^)]*,\s*0(?:\.0+)?\)$/.test(color||'');
  const walker=document.createTreeWalker(document.body,NodeFilter.SHOW_TEXT);
  const max=32768;let size=0,parts=[],count=0,node;const links=[],linkUrls=new Set();
  while((node=walker.nextNode())){
    if(++count>12000)break;
    const parent=node.parentElement;if(!parent||parent.closest(excluded))continue;
    let rendered=true,opacity=1,depth=0;
    for(let el=parent;el;el=el.parentElement){
      if(++depth>128){rendered=false;break;}
      const css=getComputedStyle(el);opacity*=Number(css.opacity);
      if(css.display==='none'||css.visibility!=='visible'||opacity<0.1||css.contentVisibility==='hidden'||css.clipPath!=='none'||css.clip!=='auto'){rendered=false;break;}
    }
    const own=getComputedStyle(parent);
    if(styleTransparent(own.color)||styleTransparent(own.webkitTextFillColor))rendered=false;
    if(!rendered)continue;
    // Only complete rendered text-node rectangles within the viewport.
    // Exclude clipped descendants and offscreen screen-reader-only text.
    const range=document.createRange();range.selectNodeContents(node);
    const rects=[...range.getClientRects()];
    if(!rects.length||rects.length>128||rects.some(r=>r.width<=0||r.height<=0||r.top<0||r.left<0||r.bottom>innerHeight||r.right>innerWidth))continue;
    for(let el=parent;el;el=el.parentElement){
      const css=getComputedStyle(el),r=el.getBoundingClientRect();
      if((css.overflowX!=='visible'||css.overflowY!=='visible')&&rects.some(t=>(css.overflowX!=='visible'&&(t.left<r.left||t.right>r.right))||(css.overflowY!=='visible'&&(t.top<r.top||t.bottom>r.bottom)))){rendered=false;break;}
    }
    if(!rendered)continue;
    // Geometry alone would reveal text hidden under ordinary overlays.
    // A conservative hit test on the rendered rectangles excludes covered
    // nodes. Browser compositing and pointer-events can still defeat
    // heuristics, so the exact disclosure preview remains mandatory.
    if(rects.some(r=>[[.15,.5],[.5,.5],[.85,.5]].some(([x,y])=>{
      const hit=document.elementFromPoint(r.left+r.width*x,r.top+r.height*y);
      return !hit||(hit!==parent&&!parent.contains(hit));
    })))continue;
    if(invisible.test(node.nodeValue||''))throw Error('ambiguous invisible text');
    const piece=sanitize(node.nodeValue||'',max-size-1);
    if(!piece)continue;
    parts.push(piece);size+=encoder.encode(piece).byteLength+1;
    if(includeNavigation&&links.length<16){const anchor=parent.closest('a[href]');if(anchor&&!anchor.hasAttribute('download')&&!anchor.hasAttribute('onclick')){const url=anchor.href;const label=sanitize(piece,256);if(label&&safeNav(url)&&url!==u.href&&!linkUrls.has(url)){links.push({label,url});linkUrls.add(url);}}}
    if(size>=max-4)break;
  }
  const text=parts.join('\n'),safeTitle=sanitize(title,512);
  // Visible text may contain private data despite structural checks. Block
  // obvious auth/secret prompts, and require exact owner preview regardless.
  const credential=/(?:\b(?:password|access token|api key|one.time code|private key)\s*[:：]|authorization:\s*bearer|-----begin (?:rsa |openssh |ec )?private key-----|(?:access_token|api_key)\s*=|(?:密码|访问令牌|密钥)\s*[:：])/i;
  if(!text||authWords.test(text)||credential.test(text)||credential.test(safeTitle))throw Error('private or empty page');
  if(location.href!==expectedUrl)throw Error('page changed');
  return {origin:u.origin,title:safeTitle,text,document:performance.timeOrigin,...(includeNavigation?{navigation:{url:u.href,links}}:{})};
}
let browserPreview=null;
function clearBrowserPreview(){browserPreview=null;if(byId('browser_review'))byId('browser_review').hidden=true;if(byId('browser_text'))byId('browser_text').value='';if(byId('browser_links')){byId('browser_links').textContent='';byId('browser_links').hidden=true;}}
async function activeBrowserTab(){
  const [tab]=await api.tabs.query({active:true,currentWindow:true});
  if(!Number.isSafeInteger(tab?.id)||tab.id<0||!/^https:/.test(tab.url||''))throw Error(msg('browserUnsupported','Select an ordinary web page.'));
  return {id:tab.id,url:tab.url};
}
async function extractBrowserPage(tab,includeNavigation=false){
  try{
    const results=await api.scripting.executeScript({target:{tabId:tab.id},func:collectVisibleBrowserPage,args:[tab.url,includeNavigation]});
    const p=results[0]?.result;
    if(results.length!==1||!p||p.origin!==new URL(tab.url).origin||typeof p.title!=='string'||typeof p.text!=='string'||!Number.isFinite(p.document)||includeNavigation&&(!p.navigation||p.navigation.url!==tab.url||!Array.isArray(p.navigation.links)||p.navigation.links.length>16))throw Error('no page');
    const active=await activeBrowserTab();if(active.id!==tab.id||active.url!==tab.url)throw Error('page changed');
    return p;
  }catch{throw Error(msg('browserBlocked','Page unavailable, private, or requires manual verification.'));}
}
function sameBrowserPage(a,b){return a.origin===b.origin&&a.title===b.title&&a.text===b.text&&a.document===b.document&&JSON.stringify(a.navigation||null)===JSON.stringify(b.navigation||null);}
function browserPost(path,c,body){return localRequest(path,c,{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(body)});}
async function browserDigest(p){
  const h=new Uint8Array(await crypto.subtle.digest('SHA-256',new TextEncoder().encode(p.title+'\0'+p.text)));
  return Array.from(h,b=>b.toString(16).padStart(2,'0')).join('');
}
async function navigationDigest(p){const n=p.navigation;const fields=[p.title,p.text,n.url,String(p.document),...n.links.flatMap(l=>[l.label,l.url])];const h=new Uint8Array(await crypto.subtle.digest('SHA-256',new TextEncoder().encode(fields.join('\0')+'\0')));return Array.from(h,b=>b.toString(16).padStart(2,'0')).join('');}
function strictNavigationUrl(raw,origin){try{const v=new URL(raw);const blocked=new Set(['auth','oauth','sso','login','logon','signin','signout','logout','signup','register','account','accounts','profile','settings','password','reset','captcha','challenge','verify','verification','passport','checkout','payment','pay','purchase','cart','order','orders','admin','delete','remove','unsubscribe','subscribe','confirm','accept','reject','token','session','callback','private','download','export','upload','api','rpc','execute']);return raw.length<=768&&/^[\x20-\x7e]+$/.test(raw)&&!/[\\%]/.test(raw)&&v.href===raw&&!raw.includes('?')&&!raw.includes('#')&&v.protocol==='https:'&&v.origin===origin&&!v.port&&!v.username&&!v.password&&!v.search&&!v.hash&&/^\/[A-Za-z0-9/_~.-]*$/.test(v.pathname)&&!v.pathname.includes('//')&&!v.pathname.toLowerCase().split(/[^a-z0-9]+/).some(s=>blocked.has(s))&&!v.pathname.toLowerCase().split('/').some(s=>blocked.has(s.replace(/[-_.]/g,'')));}catch{return false;}}
async function navigationIdentity(tab,p){if(!p.navigation||!strictNavigationUrl(tab.url,p.origin)||p.navigation.url!==tab.url)throw Error(msg('browserBlocked','Page unavailable or requires manual verification.'));return {tab_id:tab.id,origin:p.origin,url:tab.url,document:String(p.document),digest:await navigationDigest(p)};}
let navigationPreview=null;
function clearNavigationPreview(){navigationPreview=null;if(byId('browser_nav_review'))byId('browser_nav_review').hidden=true;if(byId('browser_nav_exact'))byId('browser_nav_exact').textContent='';}
async function checkNavigationContext(review){const tab=await activeBrowserTab();if(tab.id!==review.tab.id||tab.url!==review.tab.url)throw Error(msg('browserChanged','Page changed. Preview it again.'));const p=await extractBrowserPage(tab,true);if(!sameBrowserPage(p,review.p))throw Error(msg('browserChanged','Page changed. Preview it again.'));return navigationIdentity(tab,p);}
if(byId('browser_navigation_enable'))byId('browser_navigation_enable').addEventListener('change',()=>{clearBrowserPreview();clearNavigationPreview();});
if(byId('browser_preview')){
  byId('browser_preview').addEventListener('click',()=>runAction(async()=>{
    clearBrowserPreview();clearNavigationPreview();const tab=await activeBrowserTab(),navigation=byId('browser_navigation_enable')?.checked===true;if(navigation&&typeof api.tabs.update!=='function')throw Error(msg('browserUpdate','Navigation is unavailable in this browser.'));const p=await extractBrowserPage(tab,navigation);
    browserPreview={tab,p,navigation};byId('browser_identity').textContent=p.origin+' · '+p.title;
    byId('browser_text').value=p.text;byId('browser_review').hidden=false;if(navigation&&byId('browser_links')){byId('browser_links').textContent=p.navigation.url+'\n'+p.navigation.links.map((l,i)=>'L'+(i+1)+' '+l.label+'\n'+l.url).join('\n');byId('browser_links').hidden=false;}
    status(msg('browserReview','Review exactly what will be shared for five minutes.'));
  }));
  byId('browser_cancel').addEventListener('click',()=>{clearBrowserPreview();});
  byId('browser_share').addEventListener('click',()=>runAction(async()=>{
    const reviewed=browserPreview;if(!reviewed)throw Error(msg('browserChanged','Page changed. Preview it again.'));
    // Review binds exact tab, full URL locally, document epoch, title and text.
    const check=async()=>{const tab=await activeBrowserTab();if(tab.id!==reviewed.tab.id||tab.url!==reviewed.tab.url)throw Error(msg('browserChanged','Page changed. Preview it again.'));const p=await extractBrowserPage(tab,reviewed.navigation);if(!sameBrowserPage(p,reviewed.p))throw Error(msg('browserChanged','Page changed. Preview it again.'));};
    try{
      await check();const c=config();const info=await authenticatedStatus(c);
      if(info.browser_snapshot!==true)throw Error(msg('browserUpdate','Start the desktop browser connector with page sharing support.'));
      const {p,tab,navigation}=reviewed;if(navigation&&info.browser_navigation_handoff!==true)throw Error(msg('browserUpdate','Start the desktop connector with navigation handoff support.'));const {generation}=await browserPost(navigation?'browser-prepare-navigation':'browser-prepare',c,{tab_id:tab.id,origin:p.origin,digest:navigation?await navigationDigest(p):await browserDigest(p)});
      if(!OP.test(generation||''))throw Error(msg('browserChanged','Page changed. Preview it again.'));
      await check();
      const reply=await browserPost(navigation?'browser-share-navigation':'browser-share',c,{generation,tab_id:tab.id,origin:p.origin,title:p.title,text:p.text,...(navigation?{url:p.navigation.url,document:String(p.document),links:p.navigation.links}:{})});
      if(reply.generation!==generation)throw Error(msg('browserChanged','Page changed. Preview it again.'));
      status(msg('browserShared','Shared with desktop for five minutes. Agent access requires separate approval.'));
    }finally{clearBrowserPreview();}
  }));
  byId('browser_clear').addEventListener('click',()=>runAction(async()=>{
    clearBrowserPreview();clearNavigationPreview();const c=config();const info=await localRequest('status',c);
    if(info.ready!==true||info.api_version!==1||info.browser_snapshot!==true)throw Error(msg('browserUpdate','Start the desktop browser connector with page sharing support.'));
    const reply=await browserPost('browser-clear',c,{});if(reply.cleared!==true)throw Error(msg('browserChanged','Page changed. Preview it again.'));
    status(msg('browserCleared','Shared page revoked.'));
  }));
}
// The popup must be explicitly opened and clicked by the owner. No polling
// timer, background worker, page script execution from the model or automatic
// navigation. The page is re-extracted before disclosure, claim and tab.update.
if(byId('browser_nav_check')){
  byId('browser_nav_check').addEventListener('click',()=>runAction(async()=>{
    clearNavigationPreview();if(typeof api.tabs.update!=='function')throw Error(msg('browserUpdate','Navigation is unavailable in this browser.'));const tab=await activeBrowserTab();const p=await extractBrowserPage(tab,true);const identity=await navigationIdentity(tab,p);const c=config();const info=await authenticatedStatus(c);
    if(info.browser_navigation_handoff!==true)throw Error(msg('browserUpdate','Start the desktop connector with navigation handoff support.'));
    const {pending}=await browserPost('browser-nav-poll',c,identity);if(!pending){status(msg('browserNavNone','No exact navigation request for this tab.'));return;}
    const index=typeof pending.link_id==='string'&&/^L(?:[1-9]|1[0-6])$/.test(pending.link_id)?Number(pending.link_id.slice(1))-1:-1;
    const link=p.navigation.links[index];if(!OP.test(pending.action_id||'')||pending.source_url!==tab.url||!link||pending.target_url!==link.url||pending.label!==link.label||!strictNavigationUrl(pending.target_url,p.origin)||pending.target_url===tab.url)throw Error(msg('browserChanged','Page changed. Preview it again.'));
    navigationPreview={tab,p,identity,pending};byId('browser_nav_exact').textContent=pending.source_url+'\n→ '+pending.target_url+'\n'+pending.label;byId('browser_nav_review').hidden=false;status(msg('browserNavReview','Review exact destination. Open only if you intend to navigate this tab.'));
  }));
  byId('browser_nav_confirm').addEventListener('click',()=>runAction(async()=>{
    const reviewed=navigationPreview;if(!reviewed)throw Error(msg('browserChanged','Page changed. Preview it again.'));
    try{const identity=await checkNavigationContext(reviewed);const c=config();const reply=await browserPost('browser-nav-claim',c,{identity,action_id:reviewed.pending.action_id});const claimed=reply.claimed;
      if(reply.navigation_verified!==false||!claimed||['action_id','source_url','target_url','link_id','label'].some(k=>claimed[k]!==reviewed.pending[k])||!strictNavigationUrl(claimed.target_url,reviewed.p.origin))throw Error(msg('browserChanged','Page changed. Preview it again.'));
      await checkNavigationContext(reviewed);await api.tabs.update(reviewed.tab.id,{url:claimed.target_url});status(msg('browserNavOpened','Navigation requested in this tab. Review and share the new page manually.'));
    }finally{clearNavigationPreview();clearBrowserPreview();}
  }));
  byId('browser_nav_deny').addEventListener('click',()=>runAction(async()=>{const reviewed=navigationPreview;if(!reviewed)return;try{const identity=await checkNavigationContext(reviewed);await browserPost('browser-nav-deny',config(),{identity,action_id:reviewed.pending.action_id});status(msg('browserNavDenied','Navigation request denied.'));}finally{clearNavigationPreview();}}));
}
// IEEE/CNKI are always ordinary user-driven browser workflows. No hidden
// requests to provider endpoints, including PDF viewers. Preview is local to
// this popup and a normal file picker transfers only the selected PDF bytes.
function providerName(raw){
  try{const u=new URL(raw),h=u.hostname.toLowerCase().replace(/\.$/,'');
    if(/(?:^|\.)cnki\.net$/.test(h))return 'CNKI';
    if(/(?:^|\.)ieee\.org$/.test(h))return 'IEEE';
  }catch{}return null;
}
// Independently validate a navigation-only row at the owner-click boundary,
// even though the isolated collector already restricted its exact coordinates.
function reviewedPublisherLink(raw,sourceUrl){
  try{
    const p=new URL(raw),source=new URL(sourceUrl),h=p.hostname;
    if(p.origin!==source.origin||p.protocol!=='https:'||p.username||p.password||p.port||p.hash||p.href!==raw||p.href.length>4096)return false;
    if(h==='ieeexplore.ieee.org')return !p.search&&/^\/document\/\d{1,20}$/.test(p.pathname);
    if(!/(?:^|\.)cnki\.net$/.test(h)||!/^\/(?:detail\/detail\.aspx|kcms\/detail\.aspx|article\/abstract|kcms2\/article\/abstract)\/?$/i.test(p.pathname))return false;
    const keys=new Set();
    for(const [key,value] of p.searchParams){
      if(!['dbname','dbcode','filename'].includes(key)||keys.has(key)||!/^[A-Za-z0-9_-]{1,128}$/.test(value))return false;
      keys.add(key);
    }
    return keys.has('filename')&&(keys.has('dbcode')||keys.has('dbname'));
  }catch{return false;}
}
function stableProviderIdentity(data){
  if(/^10\.\d{4,9}\/[^\s]+$/i.test(data.metadata?.DOI||''))return true;
  try{const u=new URL(data.url);if(u.hostname==='ieeexplore.ieee.org'&&/^\/document\/\d{1,20}$/.test(u.pathname))return true;
    return /(?:^|\.)cnki\.net$/.test(u.hostname)&&/^\/(?:detail\/detail\.aspx|kcms\/detail\/detail\.aspx|article\/abstract|kcms2\/article\/abstract)\/?$/i.test(u.pathname)&&!!u.searchParams.get('filename')&&!!(u.searchParams.get('dbcode')||u.searchParams.get('dbname'));
  }catch{return false;}
}
function clearProviderPreview(){
  providerPreview=null;
  if(byId('provider_review'))byId('provider_review').hidden=true;
  if(byId('provider_file'))byId('provider_file').value='';
  if(byId('provider_link'))byId('provider_link').textContent='';
  if(byId('save'))byId('save').hidden=false;
  if(byId('page_options')&&!articlePicker)byId('page_options').hidden=byId('provider_hint')?.hidden===false;
  if(byId('article_picker')&&articlePicker)byId('article_picker').hidden=false;
}
// The desktop is authoritative. A bound token is deliberately not a
// general collector; check before provider preview and again before POST.
function boundIeeeDoi(info){
  const value=info.capture_expected_doi;
  if(value===undefined||value===null)return null;
  if(typeof value!=='string'||value.length>1024||!/^10\.[0-9.]+\/[^\s]+$/.test(value))throw Error(msg('providerUpdate','Update the desktop connector before reviewing provider captures.'));
  return value;
}
function boundIeeeArticle(raw){
  try{const u=new URL(raw);return u.protocol==='https:'&&u.hostname==='ieeexplore.ieee.org'&&!u.username&&!u.password&&!u.port&&/^\/document\/\d{1,20}\/?$/.test(u.pathname);}catch{return false;}
}
function checkBoundIeee(info,data){
  const expected=boundIeeeDoi(info);if(expected===null)return expected;
  const doi=data.metadata?.DOI;
  if(!boundIeeeArticle(data.url)||typeof doi!=='string'||!doi||doi.replace(/[A-Z]/g,ch=>ch.toLowerCase())!==expected)throw Error(msg('ieeeBoundMismatch','Open the reviewed IEEE article with the matching DOI.'));
  return expected;
}
function exactProviderDestination(info,p){
  if(info.provider_capture_review!==true||info.capture_scope!==p.scope||info.capture_collection!==p.collection||boundIeeeDoi(info)!==p.expectedDoi)throw Error(msg('providerChanged','Article or destination changed. Preview it again.'));
  checkBoundIeee(info,p.body);
}
function showProviderPreview(tab,data,info,picked){
  if(!byId('provider_review')||info.provider_capture_review!==true||typeof info.capture_collection!=='string'&&info.capture_collection!==null)throw Error(msg('providerUpdate','Update the desktop connector before reviewing provider captures.'));
  if(typeof data.provider_document_epoch!=='number'||!Number.isFinite(data.provider_document_epoch))throw Error(msg('providerChanged','Article changed. Preview it again.'));
  if(data.html||data.selection||data.resources?.length||data.pdf||providerName(data.url)!==providerName(tab.url))throw Error(msg('providerChanged','Article changed. Preview it again.'));
  const expectedDoi=checkBoundIeee(info,data);
  const {provider_pdf_link,provider_document_epoch,...body}=data;
  providerPreview={tab:{id:tab.id,url:tab.url},raw:data,body,picked,scope:info.capture_scope,collection:info.capture_collection,expectedDoi,link:provider_pdf_link||null};
  byId('provider_review').hidden=false;byId('save').hidden=true;byId('page_options').hidden=true;if(byId('article_picker'))byId('article_picker').hidden=true;
  const m=data.metadata||{},authors=Array.isArray(m.author)?m.author.map(a=>a.literal||[a.given,a.family].filter(Boolean).join(' ')).join('; '):'';
  const localizedUnknown=msg('providerUnknown','Unknown');
  const complete=stableProviderIdentity(data)&&authors&&m.date;
  const confidence=complete?msg('providerStrong','Strong identifiers'):msg('providerPartial','Partial metadata');
  const rows=[data.title,providerName(tab.url)+' · '+(m.provider_evidence||localizedUnknown)+' · '+confidence,authors||localizedUnknown,m.date||localizedUnknown,m.DOI||localizedUnknown,m['container-title']||'',data.url].filter(Boolean);
  byId('provider_exact').textContent=JSON.stringify(m,null,2);
  byId('provider_details').textContent=rows.join('\n');
  byId('provider_destination').textContent=msg('providerDestination','Collection: '+(info.capture_collection??msg('providerLibrary','Library')),info.capture_collection??msg('providerLibrary','Library'));
  if(expectedDoi!==null)byId('provider_destination').textContent+=' · '+msg('ieeeBoundDoi','Reviewed DOI: '+expectedDoi,expectedDoi);
  byId('provider_duplicate').textContent=stableProviderIdentity(data)?msg('providerExactDuplicate','Exact identifiers checked on save; existing literature is never overwritten.'):msg('providerUnknownDuplicate','No exact identifier; duplicate status unknown. Check the title before saving.');
  byId('provider_link').textContent=provider_pdf_link||'';
  byId('provider_open').hidden=!provider_pdf_link;
  status(msg('providerReview','Review bibliographic fields, select a normally downloaded PDF if desired, then save.'));
}
function showLocalFilePreview(tab,data,info,c){
  if(!byId('provider_review')||info.owner_local_pdf_review!==true||info.pdf_capture!==true||typeof info.capture_collection!=='string'&&info.capture_collection!==null)throw Error(msg('localFileUpdate','Update the desktop connector before selecting a file.'));
  if(typeof data.owner_document_epoch!=='number'||!Number.isFinite(data.owner_document_epoch)||data.html||data.selection||data.resources?.length||data.pdf||providerName(data.url)||data.capture_error)throw Error(msg('localFileArticle','Open the intended ordinary article page.'));
  const {owner_document_epoch,...body}=data;
  providerPreview={localFile:true,port:c.port,tab:{id:tab.id,url:tab.url},raw:data,body,picked:null,scope:info.capture_scope,collection:info.capture_collection,link:null};
  byId('provider_review').hidden=false;byId('save').hidden=true;byId('page_options').hidden=true;if(byId('article_picker'))byId('article_picker').hidden=true;
  byId('provider_file').value='';byId('provider_open').hidden=true;byId('provider_link').textContent='';
  const m=data.metadata||{},authors=Array.isArray(m.author)?m.author.map(a=>a.literal||[a.given,a.family].filter(Boolean).join(' ')).join('; '):'';
  byId('provider_exact').textContent=JSON.stringify(m,null,2);
  byId('provider_details').textContent=[data.title,authors,m.date,m.DOI,m['container-title'],data.url].filter(Boolean).join('\n');
  byId('provider_destination').textContent=msg('providerDestination','Collection: '+(info.capture_collection??msg('providerLibrary','Library')),info.capture_collection??msg('providerLibrary','Library'));
  byId('provider_duplicate').textContent=msg('localFileNewUnit','New record. Existing records unchanged.');
  status(msg('localFileReview','Review fields, select a downloaded PDF, then save.'));
}
function exactFileDestination(info,p,c){
  if(info.owner_local_pdf_review!==true||info.pdf_capture!==true||info.capture_scope!==p.scope||info.capture_collection!==p.collection||c.port!==p.port)throw Error(msg('localFileChanged','Article or destination changed. Preview again.'));
}
if(byId('local_file'))byId('local_file').addEventListener('click',()=>runCaptureAction(async(tabAtClick)=>{
  if(articlePicker||providerPreview)throw Error(msg('localFileArticle','Open the intended ordinary article page.'));
  const c=config(),info=await authenticatedStatus(c);
  if(pending&&await recoverPending(c,info)==='committed')return;
  if(info.owner_local_pdf_review!==true||info.pdf_capture!==true||boundIeeeDoi(info)!==null)throw Error(msg('localFileUpdate','Update the desktop connector before selecting a file.'));
  const tab=await tabAtClick;
  if(!Number.isSafeInteger(tab?.id)||tab.id<0||!/^https?:/.test(tab.url||'')||providerName(tab.url))throw Error(msg('localFileArticle','Open the intended ordinary article page.'));
  const active=(await api.tabs.query({active:true,currentWindow:true}))[0];
  if(active?.id!==tab.id||active.url!==tab.url)throw Error(msg('localFileChanged','Article or destination changed. Preview again.'));
  const data=(await api.scripting.executeScript({target:{tabId:tab.id},func:collectPage,args:[false,tab.url,false,null,true]}))[0]?.result;
  const final=(await api.tabs.query({active:true,currentWindow:true}))[0];
  if(final?.id!==tab.id||final.url!==tab.url)throw Error(msg('localFileChanged','Article or destination changed. Preview again.'));
  if(!data||data.capture_error)throw Error(msg('localFileArticle','Open the intended ordinary article page.'));
  showLocalFilePreview(tab,data,info,c);
},false,true));
async function providerActive(preview){
  const [tab]=await api.tabs.query({active:true,currentWindow:true});
  if(tab?.incognito===true||tab?.id!==preview.tab.id||tab.url!==preview.tab.url)throw Error(msg('providerChanged','Article changed. Preview it again.'));
  const args=preview.localFile?[false,tab.url,false,null,true]:preview.picked?[false,tab.url,false,JSON.stringify(preview.picked)]:[false,tab.url,false];
  const result=(await api.scripting.executeScript({target:{tabId:tab.id},func:collectPage,args}))[0]?.result;
  if(!result||JSON.stringify(result)!==JSON.stringify(preview.raw))throw Error(msg('providerChanged','Article changed. Preview it again.'));
  const [final]=await api.tabs.query({active:true,currentWindow:true});
  if(final?.id!==tab.id||final.url!==tab.url)throw Error(msg('providerChanged','Article changed. Preview it again.'));
}
async function selectedLocalPdf(file){
  const max=48*1024*1024;
  if(!file||!/^.+\.pdf$/i.test(file.name||'')||!['','application/pdf'].includes(file.type)||!Number.isSafeInteger(file.size)||file.size<14||file.size>max)throw Error(msg('providerBadPdf','Choose a valid PDF up to 48 MiB.'));
  const arr=new Uint8Array(await file.arrayBuffer());
  const d=new TextDecoder();let end=arr.length;while(end&&[0,9,10,13,32].includes(arr[end-1]))end--;
  if(arr.byteLength!==file.size||!/^%PDF-(?:1\.[0-7]|2\.0)[\r\n]$/.test(d.decode(arr.subarray(0,9)))||d.decode(arr.subarray(Math.max(0,end-5),end))!=='%%EOF')throw Error(msg('providerBadPdf','Choose a valid PDF up to 48 MiB.'));
  const digest=new Uint8Array(await crypto.subtle.digest('SHA-256',arr));
  let binary='';for(let i=0;i<arr.length;i+=32768)binary+=String.fromCharCode(...arr.subarray(i,i+32768));
  return {mime:'application/pdf',sha256:[...digest].map(x=>x.toString(16).padStart(2,'0')).join(''),data_base64:btoa(binary)};
}
if(byId('provider_confirm')){
  byId('provider_cancel').addEventListener('click',()=>clearProviderPreview());
  byId('provider_open').addEventListener('click',()=>runAction(async()=>{
    const p=providerPreview;if(!p?.link)return;await providerActive(p);
    // Exactly the visible reviewed URL, one owner click, normal browser tab.
    // No browser scripting, request interception, redirects followed by us,
    // cookie extraction or access-parameter reconstruction.
    await api.tabs.create({url:p.link,active:true});
    clearProviderPreview();
  }));
  byId('provider_confirm').addEventListener('click',()=>runCaptureAction(async()=>{
    const p=providerPreview;if(!p)return;
    const c=config(),info=await authenticatedStatus(c);
    if(p.localFile)exactFileDestination(info,p,c);
    else exactProviderDestination(info,p);
    await providerActive(p);
    const data=JSON.parse(JSON.stringify(p.body));
    let warnings=data.warnings||[];delete data.warnings;
    const file=byId('provider_file').files?.[0];
    if(p.localFile&&!file)throw Error(msg('localFileRequired','Select a downloaded PDF.'));
    if(file){
      if(info.pdf_capture!==true)throw Error('Update the native connector for PDF capture');
      data.pdf=await selectedLocalPdf(file);
      if(p.localFile)data.metadata.pdf_capture_source='owner_selected_file';
      else data.metadata.provider_pdf_source='owner_selected_file';
    }
    await providerActive(p);
    if(p.localFile||p.expectedDoi!=null){
      // Recheck again after the potentially large wire digest and after the
      // durable retry receipt is written, immediately before the native POST.
      const currentFile=()=>{if(byId('provider_file').files?.[0]!==file||config().port!==c.port||config().token!==c.token)throw Error(msg('localFileChanged','Article or destination changed. Preview again.'));};
      const revalidate=async()=>{
        currentFile();
        const finalInfo=await authenticatedStatus(c);if(p.localFile)exactFileDestination(finalInfo,p,c);else exactProviderDestination(finalInfo,p);
        await providerActive(p);currentFile();
      };
      await submitCapture(c,info,data,warnings,revalidate);
    }else await submitCapture(c,info,data,warnings);
    clearProviderPreview();
  }));
}
// Some native PDF viewers prohibit content scripts. With activeTab only,
// attempt the clicked HTTP(S) tab URL from the extension popup. Never a
// candidate on another origin, never redirects or injected auth headers.
async function directPdfTab(tab){
  const sameTab=async()=>{const current=await api.tabs.get(tab.id);if(current?.url!==tab.url)throw Error('The active page navigated before capture. Open the connector again on the intended page.');};await sameTab();
  const url=new URL(tab.url);if(/(?:^|\.)(?:cnki\.net|ieee\.org)$/.test(url.hostname.toLowerCase().replace(/\.$/,'')))throw Error('Open the article page and select a normally downloaded PDF.');if(!['http:','https:'].includes(url.protocol)||url.username||url.password)throw Error('This page cannot be captured');url.hash='';
  const response=await fetch(url,{credentials:'include',redirect:'error',cache:'no-store',signal:AbortSignal.timeout(45000)});
  const max=48*1024*1024;
  if(response.status!==200||(response.headers.get('content-type')||'').split(';')[0].trim().toLowerCase()!=='application/pdf'||Number(response.headers.get('content-length'))>max)throw Error('Direct PDF is not accessible');
  const reader=response.body?.getReader();if(!reader)throw Error('Missing PDF stream');const chunks=[];let size=0;
  try{while(true){const {done,value}=await reader.read();if(done)break;size+=value.byteLength;if(size>max){await reader.cancel();throw Error('PDF exceeds 48 MiB');}chunks.push(value);}}finally{reader.releaseLock();}
  const arr=new Uint8Array(size);let off=0;for(const chunk of chunks){arr.set(chunk,off);off+=chunk.byteLength;}
  const header=new TextDecoder().decode(arr.subarray(0,9));let end=arr.length;while(end&&[0,9,10,13,32].includes(arr[end-1]))end--;
  if(!/^%PDF-(?:1\.[0-7]|2\.0)[\r\n]$/.test(header)||new TextDecoder().decode(arr.subarray(Math.max(0,end-5),end))!=='%%EOF')throw Error('Invalid PDF');
  const digest=new Uint8Array(await crypto.subtle.digest('SHA-256',arr));const sha256=[...digest].map(x=>x.toString(16).padStart(2,'0')).join('');let binary='';for(let i=0;i<arr.length;i+=32768)binary+=String.fromCharCode(...arr.subarray(i,i+32768));
  // Never retain a credential-bearing download URL. In the direct-viewer
  // fallback, preserve the safe origin/path only; native metadata is minimal.
  await sameTab();url.search='';
  const provider=/(?:^|\.)cnki\.net$/.test(url.hostname.replace(/\.$/,''))||/(?:^|\.)ieee\.org$/.test(url.hostname.replace(/\.$/,''));
  // The direct viewer may have been opened at a signed delivery path. For
  // these providers do not persist the path or use its opaque ID as a title.
  const title=provider?'PDF':(url.pathname.split('/').pop()||'PDF').slice(0,4096);
  if(provider)url.pathname='/';
  return {api_version:1,title,url:url.href,html:null,selection:null,metadata:{title,URL:url.href,type:'document'},resources:[],pdf:{mime:'application/pdf',sha256,data_base64:btoa(binary)},warnings:[]};
}
// Runs only after the user's explicit click, inside the current tab's isolated
// execution world. The connector token never enters the content script.
async function collectPage(offline,expectedUrl=null,wantPdf=false,selectedArticle=null,ownerFileReview=false){
  // The explicit Save click identifies a tab and document URL before any
  // connector round trip. Refuse a navigation race before collecting content.
  const capturedUrl=location.href;
  if(expectedUrl!==null&&new URL(expectedUrl).href!==new URL(capturedUrl).href)throw Error('The active page navigated before capture. Open the connector again on the intended page.');
  // On manually authenticated scholarly providers, never treat a sign-in/
  // challenge page as a literature unit. This is a conservative capture gate,
  // not CAPTCHA detection or verification automation.
  const providerUrl=new URL(capturedUrl),providerHost=providerUrl.hostname.toLowerCase().replace(/\.$/,'');
  const manualProvider=/(?:^|\.)cnki\.net$/.test(providerHost)||/(?:^|\.)ieee\.org$/.test(providerHost);
  const directProviderPdf=(document.contentType||'').toLowerCase().split(';')[0]==='application/pdf';
  if(ownerFileReview===true){
    // No background fetch, selection or authenticated shell in this path.
    // File bytes are provided only by the extension popup's user file picker.
    const type=(document.contentType||'').toLowerCase().split(';')[0];
    const challengeRoute=/(?:^|[./_-])(?:login|logon|signin|sign-in|sso|passport|oauth|captcha|challenge|verify|verification)(?:[./_-]|$)/i;
    let decodedPath='';try{decodedPath=decodeURIComponent(providerUrl.pathname);}catch{return {capture_error:'local_file_article_required'};}
    if(manualProvider||offline||wantPdf||selectedArticle!==null||!['http:','https:'].includes(providerUrl.protocol)||providerUrl.username||providerUrl.password||!['text/html','application/xhtml+xml'].includes(type)||decodedPath.toLowerCase().endsWith('.pdf')||challengeRoute.test(providerHost+decodedPath)||document.querySelector('input[type="password"],input[autocomplete="one-time-code"],[data-sitekey],[id*="captcha" i],[class*="captcha" i],iframe[src*="captcha" i]'))return {capture_error:'local_file_article_required'};
  }

  if(manualProvider){
    const challengeRoute=/(?:^|[./_-])(?:login|logon|signin|sign-in|sso|passport|oauth|captcha|challenge|verify|verification)(?:[./_-]|$)/i;
    let decodedPath='';try{decodedPath=decodeURIComponent(providerUrl.pathname);}catch{return {capture_error:'provider_article_required'};}
    if(providerUrl.protocol!=='https:'||providerUrl.username||providerUrl.password||providerUrl.port||directProviderPdf||decodedPath.toLowerCase().endsWith('.pdf')||challengeRoute.test(providerHost+decodedPath)||document.querySelector('input[type="password"],input[autocomplete="one-time-code"],[data-sitekey],[id*="captcha" i],[class*="captcha" i],iframe[src*="captcha" i]'))return {capture_error:'provider_article_required'};
    // Never retain the authenticated site shell, account widgets, hidden
    // delivery links or challenge markup as an offline snapshot.
    offline=false;wantPdf=false;
  }
  const selectedText=manualProvider||ownerFileReview===true?null:globalThis.getSelection()?.toString().slice(0,256*1024)||null;
  const MAX_RESOURCE=16*1024*1024;let TOTAL=32*1024*1024,bytes=0,nextAsset=0;const deadline=Date.now()+60000;const warnings=[];const resources=[];const cache=new Map();
  // Bounded metadata-only capture uses the same conservative principles as the
  // native inert HTML importer. Highwire/DC/explicit page meta takes precedence;
  // typed JSON-LD can supply structure without guessing personal names.
  const metasByName=new Map();const compact=v=>typeof v==='string'?v.replace(/\s+/g,' ').trim().slice(0,16384):'';
  for(const el of Array.from(document.querySelectorAll('meta')).slice(0,4096)){
    const value=compact(el.content);if(!value)continue;
    for(const name of [el.getAttribute('name'),el.getAttribute('property')])if(name){const key=name.toLowerCase();if(!metasByName.has(key))metasByName.set(key,[]);if(metasByName.get(key).length<256)metasByName.get(key).push(value);}
  }
  const meta=(...names)=>{for(const name of names){const value=metasByName.get(name.toLowerCase())?.[0];if(value)return value;}return undefined;};
  const metas=name=>metasByName.get(name.toLowerCase())||[];
  const pageUrl=new URL(location.href);let redacted=false;
  if(pageUrl.username||pageUrl.password){pageUrl.username='';pageUrl.password='';redacted=true;}
  for(const key of [...pageUrl.searchParams.keys()]){
    if(/^(?:access_token|refresh_token|id_token|token|sessionid|session_id|sid|auth|authorization|password|secret|api_key|apikey|signature|sig|x-amz-.+|x-goog-.+|oauth_verifier|oauth_token)$/i.test(key)){
      pageUrl.searchParams.delete(key);redacted=true;
    }
  }
  if(pageUrl.hash&&/(?:token|secret|password|auth|session)=/i.test(pageUrl.hash))redacted=true;
  pageUrl.hash='';
  if(manualProvider){
    const stableIeee=providerHost==='ieeexplore.ieee.org'&&/^\/document\/\d{1,20}\/?$/.test(pageUrl.pathname);
    const stableCnki=/(?:^|\.)cnki\.net$/.test(providerHost)&&/^\/(?:detail\/detail\.aspx|kcms\/detail\/detail\.aspx|article\/abstract|kcms2\/article\/abstract)\/?$/i.test(pageUrl.pathname);
    // Evaluate all original recognized coordinates together. Never remove
    // same-case duplicates first and accidentally promote a differently
    // cased third value to a stable record identity. An invalid or repeated
    // coordinate prevents fallback to another key (including dbname).
    const grouped=new Map();let ambiguous=false;
    for(const [raw,value] of pageUrl.searchParams){
      const key=raw.toLowerCase();
      if(!stableCnki||!['dbname','dbcode','filename'].includes(key)){redacted=true;continue;}
      if(grouped.has(key)||!/^[A-Za-z0-9_-]{1,128}$/.test(value)){ambiguous=true;redacted=true;}
      grouped.set(key,value);
    }
    const exactCnki=stableCnki&&!ambiguous&&grouped.has('filename')&&(grouped.has('dbcode')||grouped.has('dbname'));
    pageUrl.search='';
    if(stableIeee){pageUrl.pathname=pageUrl.pathname.replace(/\/$/,'');}
    else if(exactCnki){for(const key of [...grouped.keys()].sort())pageUrl.searchParams.append(key,grouped.get(key));}
    else{pageUrl.pathname='/';}
  }
  const publicUrl=pageUrl.href;
  if(redacted)warnings.push('Credential-like URL parameters were omitted from bibliographic metadata.');
  const nameText=value=>{
    const label=compact(value);if(!label)return null;
    // Only unambiguously comma-separated names are split here; an unstructured
    // string (e.g. an organization or East Asian name) remains literal.
    const parts=label.split(',').map(x=>x.trim());if(parts.length===2&&parts[0]&&parts[1]&&!/consortium|university|institute|group|organization|division|committee/i.test(label))return {family:parts[0],given:parts[1]};
    return {literal:label};
  };
  const typeMap={ScholarlyArticle:[10,'article-journal'],MedicalScholarlyArticle:[10,'article-journal'],Article:[8,'article'],TechArticle:[8,'article'],NewsArticle:[9,'article-newspaper'],BlogPosting:[9,'post-weblog'],Book:[10,'book'],Chapter:[10,'chapter'],Dataset:[10,'dataset'],Thesis:[10,'thesis'],Report:[10,'report'],SoftwareApplication:[8,'software'],VideoObject:[8,'motion_picture'],WebPage:[3,'webpage']};
  const types=e=>(Array.isArray(e?.['@type'])?e['@type']:[e?.['@type']]).filter(x=>typeof x==='string').map(x=>x.split(/[\/#]/).pop());
  const typeOf=e=>types(e).map(x=>typeMap[x]||[0,'document']).sort((a,b)=>b[0]-a[0])[0]||[0,'document'];
  const candidates=[];let visited=0;
  const visit=(obj,depth)=>{if(!obj||typeof obj!=='object'||depth>16||visited++>=1024)return;if(Array.isArray(obj)){for(const x of obj.slice(0,256))visit(x,depth+1);return;}if(typeOf(obj)[0]&&candidates.length<256)candidates.push(obj);for(const key of ['@graph','mainEntity','subjectOf','hasPart','itemListElement','item'])if(obj[key])visit(obj[key],depth+1);};
  for(const el of Array.from(document.querySelectorAll('script[type="application/ld+json"]')).slice(0,32)){try{if(el.textContent.length<=1024*1024)visit(JSON.parse(el.textContent.replace(/^\uFEFF/,'')),0);}catch{warnings.push('Malformed JSON-LD omitted.');}}
  candidates.sort((a,b)=>typeOf(b)[0]-typeOf(a)[0]||Number(!!b.author)-Number(!!a.author));
  // A search/results page can contain several independent articles. Never
  // promote whichever JSON-LD record happens to sort first, or mix its
  // identifiers/authors with explicit metadata from another paper. Prefer a
  // unique match to the page identity; otherwise refuse the ambiguous capture
  // before downloading resources or creating a native literature unit.
  const articles=candidates.filter(x=>typeOf(x)[0]>=8);
  const normalizedTitle=x=>compact(x).toLowerCase();
  const articleTitle=x=>normalizedTitle(x.headline||x.name);
  const pageTitle=normalizedTitle(meta('citation_title','dc.title','dcterms.title','og:title')||document.title);
  const explicitTitle=normalizedTitle(meta('citation_title','dc.title','dcterms.title'));
  const normalizedDoi=x=>compact(x).replace(/^https?:\/\/(?:dx\.)?doi.org\//i,'').replace(/^doi:\s*/i,'').toLowerCase();
  const explicitDois=[...new Set([...metas('citation_doi'),...metas('dc.identifier'),...metas('prism.doi')].map(normalizedDoi).filter(x=>/^10\.\d{4,9}\/[^\s]+$/.test(x)))];

  const conflictingDoi=x=>explicitDois.length===1&&typeof x.doi==='string'&&normalizedDoi(x.doi)&&normalizedDoi(x.doi)!==explicitDois[0];
  const identityUrl=x=>{try{const raw=typeof x==='string'?x:x?.['@id'];if(typeof raw!=='string'||!raw.trim()||raw.trim().startsWith('#'))return '';const u=new URL(raw,capturedUrl);if(!['http:','https:'].includes(u.protocol)||u.username||u.password||u.hash)return '';return u.href;}catch{return '';}};
  const requiredUrl=identityUrl(capturedUrl.split('#')[0]);
  const urls=x=>[x.url,x.mainEntityOfPage,x['@id']].map(identityUrl).filter(Boolean);
  // The native connector uses typed publisher coordinates for duplicate
  // verification. Preserve exact CNKI detail coordinates in a selected
  // result even without a DOI; strip all non-bibliographic parameters from
  // the review DTO. No URL is fetched here.
  const publisherCoordinate=(raw,forNavigation=false)=>{
    try{
      const p=new URL(raw,capturedUrl);
      if(p.origin!==providerUrl.origin||p.protocol!=='https:'||p.username||p.password||p.port||p.hash||p.href.length>4096)return null;
      if(providerHost==='ieeexplore.ieee.org'&&/^\/document\/\d{1,20}\/?$/.test(p.pathname)){
        if(forNavigation&&p.search)return null;
        const id=p.pathname.replace(/\/$/,'').split('/').pop();p.pathname='/document/'+id;p.search='';
        return {url:p.href,identity:'ieee:'+id};
      }
      if(!/(?:^|\.)cnki\.net$/.test(providerHost)||!/^\/(?:detail\/detail\.aspx|kcms\/detail\/detail\.aspx|article\/abstract|kcms2\/article\/abstract)\/?$/i.test(p.pathname))return null;
      const grouped=new Map();
      for(const [rawKey,value] of p.searchParams){
        const key=rawKey.toLowerCase();
        if(!['dbname','dbcode','filename'].includes(key)){if(forNavigation)return null;continue;}
        if(grouped.has(key)||!/^[A-Za-z0-9_-]{1,128}$/.test(value))return null;
        grouped.set(key,value);
      }
      const db=grouped.get('dbcode')||grouped.get('dbname'),file=grouped.get('filename');
      if(!db||!file)return null;
      p.search='';for(const key of [...grouped.keys()].sort())p.searchParams.append(key,grouped.get(key));
      return {url:p.href,identity:'cnki:'+db.toUpperCase()+':'+file.toUpperCase()};
    }catch{return null;}
  };
  const publisherLinks=()=>{
    // Only visible ordinary anchors on the current document: no page
    // fetching, JS handler execution, hidden metadata or speculative URL.
    if(!manualProvider||typeof performance==='undefined'||!Number.isFinite(performance.timeOrigin)||
       typeof getComputedStyle!=='function'||typeof innerWidth!=='number'||typeof innerHeight!=='number')return [];
    const found=new Map(),conflicts=new Set(),anchors=document.querySelectorAll('a[href]');
    for(let i=0;i<Math.min(anchors.length,4096);i++){
      const anchor=anchors[i];
      try{
        if(anchor.hasAttribute('download')||anchor.closest('[hidden],[inert],[aria-hidden="true"]')||!anchor.getClientRects().length)continue;
        const r=anchor.getBoundingClientRect(),css=getComputedStyle(anchor);
        if(r.width<=0||r.height<=0||r.bottom<=0||r.right<=0||r.top>=innerHeight||r.left>=innerWidth||css.display==='none'||css.visibility!=='visible'||Number(css.opacity)===0)continue;
        // A transparent ancestor makes the rendered link invisible too.
        let visible=true,ancestor=anchor.parentElement;
        for(let depth=0;ancestor&&depth<64;depth++,ancestor=ancestor.parentElement){
          const style=getComputedStyle(ancestor);
          if(style.display==='none'||style.visibility!=='visible'||Number(style.opacity)===0){visible=false;break;}
        }
        if(!visible||ancestor||typeof document.elementFromPoint!=='function')continue;
        const x=(Math.max(0,r.left)+Math.min(innerWidth,r.right))/2,y=(Math.max(0,r.top)+Math.min(innerHeight,r.bottom))/2;
        const hit=document.elementFromPoint(x,y);
        if(!hit||!anchor.contains(hit))continue;
        const route=publisherCoordinate(anchor.href,true);
        const current=publisherCoordinate(capturedUrl);
        if(!route||(current&&route.identity===current.identity))continue;
        const title=typeof anchor.innerText==='string'?anchor.innerText.replace(/\s+/g,' ').trim():'';
        if(!title||title.length>512||/[\u0000-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069]/.test(title))continue;
        const row={title,url:route.url,provider_document_epoch:performance.timeOrigin};
        if(found.has(route.identity)&&JSON.stringify(found.get(route.identity))!==JSON.stringify(row)){conflicts.add(route.identity);continue;}
        found.set(route.identity,row);
      }catch{}
    }
    return [...found].filter(([id])=>!conflicts.has(id)).slice(0,32).map(([,row])=>row);
  };
  const providerLinkFallback=()=>{
    const rows=publisherLinks();
    return rows.length?{capture_error:'provider_links_only',capture_candidates:rows}:{capture_error:'provider_article_required'};
  };
  // A result-associated PDF must be explicitly nested as an encoding on
  // that article. Page-level citation_pdf_url, references, and arbitrary
  // download links never identify a listed article's PDF.
  const declaredPdfPaths=x=>{
    const enc=Array.isArray(x.encoding)?x.encoding:[x.encoding];
    if(enc.length>16)return [];
    return enc.flatMap(e=>{
      if(!e||typeof e!=='object'||!types(e).includes('MediaObject')||e.encodingFormat!=='application/pdf'||typeof e.contentUrl!=='string')return [];
      try{
        const u=new URL(e.contentUrl,capturedUrl);
        if(u.origin!==new URL(capturedUrl).origin||!['http:','https:'].includes(u.protocol)||u.username||u.password||u.search||u.hash||u.href.length>4096||u.href===requiredUrl||urls(x).includes(u.href))return [];
        return [u.href];
      }catch{return [];}
    });
  };
  // Explicit search-result capture defaults to metadata-only. A result cannot use the
  // listing's title, authors, URL, selection, HTML or declared PDF. Require a
  // bounded unique identity, and re-extract the exact entire selected DTO
  // on the next click. Only an explicitly chosen, unique nested PDF may be fetched.
  const resultRecords=()=>{
    if(articles.length<2||articles.length>32)return [];
    const rows=[];
    for(const x of articles){
      const title=compact(x.headline||x.name).slice(0,4096);
      const rawDoi=normalizedDoi(x.doi);
      const doi=/^10\.\d{4,9}\/[^\s]+$/.test(rawDoi)&&rawDoi.length<=512?rawDoi:'';
      const coordinates=manualProvider?urls(x).map(u=>publisherCoordinate(u)).filter(Boolean):[];
      // Do not silently collapse disagreeing article coordinates into one
      // identity. Two aliases of the same typed coordinate are equivalent.
      const identities=new Set(coordinates.map(c=>c.identity));
      if(identities.size>1)continue;
      const links=manualProvider?(coordinates.length?[coordinates[0].url]:[]):[...new Set(urls(x).filter(u=>{try{const p=new URL(u);return !p.search&&!p.hash&&u.length<=4096;}catch{return false;}}))];
      // Multiple distinct link identities are not silently resolved by rank.
      if(!title||links.length>1||(!doi&&!links.length))continue;
      const url=links[0]||(manualProvider?providerUrl.origin+'/':('https://doi.org/'+encodeURIComponent(doi).replace('%2F','/')));
      if(url===requiredUrl||(manualProvider&&publisherCoordinate(url)?.identity&&publisherCoordinate(requiredUrl)?.identity===publisherCoordinate(url)?.identity))continue;
      const metadata={title,URL:url,type:typeOf(x)[1]};
      if(doi)metadata.DOI=doi;
      const people=(Array.isArray(x.author)?x.author:[x.author]).slice(0,128).map(a=>{
        if(typeof a==='string')return nameText(a);
        if(!a||typeof a!=='object')return null;
        const given=compact(a.givenName),family=compact(a.familyName),label=compact(a.name);
        if(types(a).includes('Organization'))return label?{literal:label}:null;
        return given||family?{given,family}:nameText(label);
      }).filter(Boolean);
      if(people.length)metadata.author=people;
      const fields={'container-title':compact(x.isPartOf?.name),publisher:compact(x.publisher?.name)||compact(x.publisher),date:compact(x.datePublished)||compact(x.dateCreated),ISBN:compact(x.isbn),ISSN:compact(x.issn),page:compact(String(x.pagination??'')),volume:compact(String(x.volumeNumber??'')),issue:compact(String(x.issueNumber??''))};
      for(const [key,value] of Object.entries(fields))if(value)metadata[key]=value;
      if(manualProvider)metadata.provider_evidence='json-ld';
      const data={api_version:1,title,url,html:null,selection:null,metadata,resources:[],warnings:manualProvider?['provider_metadata_only']:[],...(manualProvider&&typeof performance!=='undefined'?{provider_document_epoch:performance.timeOrigin}:{})};
      const declared=[...new Set(declaredPdfPaths(x))];
      // Also refuse paths shared by any other result, even one ineligible
      // for the picker, or identifying another article itself.
      if(!manualProvider&&declared.length===1&&!articles.some(y=>y!==x&&(declaredPdfPaths(y).includes(declared[0])||urls(y).includes(declared[0]))))data.associated_pdf=declared[0];
      // Keep popup transfers bounded; no arbitrary LD payload is returned.
      if(JSON.stringify(data).length<=32768)rows.push(data);
    }
    return rows.filter(a=>rows.filter(b=>{
      const identity=manualProvider?publisherCoordinate(a.url)?.identity:null;
      return (identity&&publisherCoordinate(b.url)?.identity===identity)||(b.url===a.url&&(!manualProvider||a.url!==providerUrl.origin+'/'))||(a.metadata.DOI&&b.metadata.DOI===a.metadata.DOI)||a===b;
    }).length===1);
  };
  const ambiguous=()=>{
    const rows=resultRecords();
    if(manualProvider&&!rows.length)return providerLinkFallback();
    return {capture_error:'ambiguous_articles',capture_candidates:rows};
  };
  if(selectedArticle!==null){
    if(typeof selectedArticle!=='string'||selectedArticle.length>32768)return {capture_error:'article_changed'};
    const matches=resultRecords().filter(x=>JSON.stringify(x)===selectedArticle);
    if(matches.length!==1||location.href!==capturedUrl)return {capture_error:'article_changed'};
    const {associated_pdf,...data}=matches[0];
    if(!wantPdf)return data;
    if(!associated_pdf)return {capture_error:'article_pdf_unavailable'};
    try{
      const r=await fetch(associated_pdf,{credentials:'omit',redirect:'error',cache:'no-store',referrerPolicy:'no-referrer',signal:AbortSignal.timeout(45000)});
      const max=48*1024*1024;
      if(!r.ok||r.status!==200||(r.headers.get('content-type')||'').split(';')[0].trim().toLowerCase()!=='application/pdf'||Number(r.headers.get('content-length'))>max)throw Error('not accessible PDF');
      const reader=r.body?.getReader();if(!reader)throw Error('missing PDF stream');const chunks=[];let size=0;
      try{while(true){const {done,value}=await reader.read();if(done)break;size+=value.byteLength;if(size>max){await reader.cancel();throw Error('PDF limit');}chunks.push(value);}}finally{reader.releaseLock();}
      const arr=new Uint8Array(size);let offset=0;for(const chunk of chunks){arr.set(chunk,offset);offset+=chunk.byteLength;}
      const decoder=new TextDecoder();let end=arr.length;while(end&&[0,9,10,13,32].includes(arr[end-1]))end--;
      if(!/^%PDF-(?:1\.[0-7]|2\.0)[\r\n]$/.test(decoder.decode(arr.subarray(0,9)))||decoder.decode(arr.subarray(Math.max(0,end-5),end))!=='%%EOF')throw Error('invalid PDF');
      const hash=new Uint8Array(await crypto.subtle.digest('SHA-256',arr));
      let binary='';for(let i=0;i<arr.length;i+=32768)binary+=String.fromCharCode(...arr.subarray(i,i+32768));
      const late=await collectPage(false,expectedUrl,false,selectedArticle);
      if(late.capture_error||JSON.stringify(late)!==JSON.stringify(data))return {capture_error:'article_changed'};
      data.pdf={mime:'application/pdf',sha256:[...hash].map(x=>x.toString(16).padStart(2,'0')).join(''),data_base64:btoa(binary)};
      return data;
    }catch{return {capture_error:'article_pdf_unavailable'};}
  }
  if(new Set(metas('citation_title').map(normalizedTitle)).size>1||explicitDois.length>1)return manualProvider?{capture_error:'provider_identity_conflict'}:ambiguous();
  const matchesUrl=articles.filter(x=>requiredUrl&&urls(x).includes(requiredUrl));
  const matchesTitle=articles.filter(x=>pageTitle&&articleTitle(x)===pageTitle);
  let ld=candidates[0]||{};
  if(articles.length>1){
    // A URL/title disagreement is also ambiguous; both signals must point to
    // the same object if present. Never merge two separate JSON-LD records.
    const matches=matchesUrl.length&&matchesTitle.length?matchesUrl.filter(x=>matchesTitle.includes(x)):matchesUrl.length?matchesUrl:matchesTitle;
    if(matches.length!==1||(explicitTitle&&articleTitle(matches[0])&&explicitTitle!==articleTitle(matches[0]))||conflictingDoi(matches[0]))return ambiguous();
    ld=matches[0];
  }else if(articles.length===1&&((explicitTitle&&articleTitle(articles[0])&&explicitTitle!==articleTitle(articles[0]))||conflictingDoi(articles[0]))){
    // Explicit citation metadata identifies the active article, not related
    // paper JSON-LD: keep the explicit fields but do not enrich from LD.
    ld={};
  }

  const nameLD=a=>{if(typeof a==='string')return nameText(a);if(!a||typeof a!=='object')return null;const given=compact(a.givenName),family=compact(a.familyName),label=compact(a.name);if(types(a).includes('Organization'))return label?{literal:label}:null;if(given||family)return {given,family};return nameText(label);};
  let authors=metas('citation_author').map(nameText).filter(Boolean);
  if(!authors.length)authors=metas('dc.creator').map(nameText).filter(Boolean);
  const ldAuthors=(Array.isArray(ld.author)?ld.author:[ld.author]).slice(0,256).map(nameLD).filter(Boolean);
  const nameLabel=a=>a.literal||`${a.given||''} ${a.family||''}`.trim();
  if(!authors.length)authors=ldAuthors;
  else if(ldAuthors.length===authors.length&&ldAuthors.every((a,i)=>nameLabel(a).toLowerCase()===nameLabel(authors[i]).toLowerCase())){
    authors=authors.map((a,i)=>a.literal&&!ldAuthors[i].literal?ldAuthors[i]:a);
  }
  const title=(meta('citation_title','dc.title','dcterms.title','og:title')||compact(ld.headline)||compact(ld.name)||compact(document.title)||location.hostname).slice(0,4096);
  const metadata={title,URL:publicUrl};if(authors.length)metadata.author=authors;
  const firstIdentifier=(values,kind)=>{
    for(let value of values){if(typeof value!=='string')continue;value=value.trim();if(kind==='DOI'){value=value.replace(/^https?:\/\/(?:dx\.)?doi.org\//i,'').replace(/^doi:\s*/i,'');if(/^10\.\d{4,9}\/[^\s]+$/i.test(value))return value;}else if(value)return value;}
  };
  const identifiers=Array.isArray(ld.identifier)?ld.identifier:[ld.identifier];const ids=kind=>identifiers.slice(0,64).flatMap(x=>{
    if(typeof x==='string')return kind==='DOI'?[x]:[];
    if(!x||typeof x!=='object')return [];
    const p=compact(x.propertyID||x.name).toLowerCase();return p===kind.toLowerCase()?[compact(x.value||x['@id'])]:[];
  });
  const doi=firstIdentifier([...metas('citation_doi'),...metas('dc.identifier'),...metas('prism.doi'),compact(ld.doi),...ids('DOI')],'DOI');if(doi)metadata.DOI=doi;
  const fields={ISBN:meta('citation_isbn')||compact(ld.isbn)||firstIdentifier(ids('ISBN'),'ISBN'),ISSN:meta('citation_issn')||compact(ld.issn),PMID:meta('citation_pmid')||firstIdentifier(ids('PMID'),'PMID'),arXiv:meta('citation_arxiv_id')||firstIdentifier(ids('arXiv'),'arXiv'),volume:meta('citation_volume')||compact(String(ld.volumeNumber??'')),issue:meta('citation_issue')||compact(String(ld.issueNumber??'')),'container-title':meta('citation_journal_title','prism.publicationname')||compact(ld.isPartOf?.name),publisher:meta('citation_publisher','dc.publisher')||compact(ld.publisher?.name)||compact(ld.publisher),abstract:meta('description','og:description')||compact(ld.description),keyword:meta('keywords')||(Array.isArray(ld.keywords)?ld.keywords.map(compact).filter(Boolean).join('; '):compact(ld.keywords)),language:document.documentElement.lang||compact(ld.inLanguage)};
  for(const[k,v]of Object.entries(fields))if(v)metadata[k]=v;
  if(meta('citation_journal_title'))metadata.type='article-journal';else if(metadata.ISBN)metadata.type='book';else if(typeOf(ld)[0]&&typeOf(ld)[1]!=='webpage')metadata.type=typeOf(ld)[1];
  if(manualProvider&&!directProviderPdf){
    delete metadata.abstract;delete metadata.keyword;
    const explicitScholarly=!!meta('citation_title')&&(!!meta('citation_author','citation_doi','citation_journal_title','citation_isbn','citation_issn')||!!metadata.DOI);
    const structuredScholarly=articles.includes(ld)&&typeOf(ld)[0]>=8&&!!articleTitle(ld)&&(!!metadata.DOI||!!authors.length)&&
      (matchesUrl.includes(ld)||matchesTitle.includes(ld));
    const dcScholarly=!!meta('dc.title','dcterms.title')&&!!authors.length&&(!!metadata.DOI||!!meta('dc.source','dcterms.ispartof','dc.date','dcterms.issued'));
    if(!explicitScholarly&&!structuredScholarly&&!dcScholarly)return providerLinkFallback();
    metadata.provider_evidence=explicitScholarly?(structuredScholarly?'citation+json-ld':'citation'):dcScholarly?(structuredScholarly?'dublin-core+json-ld':'dublin-core'):'json-ld';
    if(!metadata['container-title'])metadata['container-title']=meta('dc.source','dcterms.ispartof')||undefined;
    if(metadata['container-title']===undefined)delete metadata['container-title'];
  }
  const sp=meta('citation_firstpage'),ep=meta('citation_lastpage');if(sp)metadata.page=ep?`${sp}-${ep}`:sp;else if(ld.pagination)metadata.page=compact(String(ld.pagination));
  // Keep the complete bibliographic date. The native capture parser is the
  // single authority for exact dates, ranges, circa and literal uncertainty,
  // including metadata-only capture when there is no HTML snapshot.
  const date=meta('citation_publication_date','citation_date','prism.publicationdate')||compact(ld.datePublished)||compact(ld.dateCreated)||meta('dc.date','dcterms.issued','article:published_time','datepublished');
  if(date)metadata.date=date;
  // Only the explicitly selected page's own PDF, or a declared same-origin
  // scholarly PDF link. Never chase redirects, scrape paywall links, probe
  // a DOI resolver or request access to a different host.
  let pdf=null;
  if(wantPdf){
    const direct=(document.contentType||'').toLowerCase().split(';')[0]==='application/pdf'||new URL(capturedUrl).pathname.toLowerCase().endsWith('.pdf');
    const declared=meta('citation_pdf_url')||document.querySelector('link[rel~="alternate"][type="application/pdf"]')?.getAttribute('href');
    const candidate=direct?capturedUrl:declared;
    if(candidate){
      try{
        const u=new URL(candidate,document.baseURI);
        if(u.origin!==location.origin||!['http:','https:'].includes(u.protocol)||u.username||u.password)throw Error('outside scope');
        u.hash='';const r=await fetch(u,{credentials:'same-origin',redirect:'error',cache:'no-store',signal:AbortSignal.timeout(45000)});
        const max=48*1024*1024;
        if(!r.ok||r.status!==200||(r.headers.get('content-type')||'').split(';')[0].trim().toLowerCase()!=='application/pdf'||Number(r.headers.get('content-length'))>max)throw Error('not accessible PDF');
        const reader=r.body?.getReader();if(!reader)throw Error('missing PDF stream');const chunks=[];let size=0;
        try{while(true){const {done,value}=await reader.read();if(done)break;size+=value.byteLength;if(size>max){await reader.cancel();throw Error('PDF limit');}chunks.push(value);}}finally{reader.releaseLock();}
        const arr=new Uint8Array(size);let off=0;for(const chunk of chunks){arr.set(chunk,off);off+=chunk.byteLength;}
        const header=new TextDecoder().decode(arr.subarray(0,9));let end=arr.length;while(end&&[0,9,10,13,32].includes(arr[end-1]))end--;
        if(!/^%PDF-(?:1\.[0-7]|2\.0)[\r\n]$/.test(header)||new TextDecoder().decode(arr.subarray(Math.max(0,end-5),end))!=='%%EOF')throw Error('invalid PDF');
        const digest=new Uint8Array(await crypto.subtle.digest('SHA-256',arr));const sha256=[...digest].map(x=>x.toString(16).padStart(2,'0')).join('');
        let binary='';for(let i=0;i<arr.length;i+=32768)binary+=String.fromCharCode(...arr.subarray(i,i+32768));
        pdf={mime:'application/pdf',sha256,data_base64:btoa(binary)};
        // Reserve 12 MiB for HTML and keep the combined decoded input <=64MiB.
        TOTAL=Math.max(0,Math.min(TOTAL,64*1024*1024-size-12*1024*1024));
      }catch{warnings.push('pdf_unavailable');}
    }else warnings.push('pdf_unavailable');
  }
  if(manualProvider&&directProviderPdf&&!pdf)return {capture_error:'provider_article_required'};
  if(manualProvider){
    warnings.push('provider_metadata_only');
    // No access probes or file requests. A declared safe public PDF link can
    // only be shown for explicit browser navigation; never persisted.
  }
  let html=null;
  if(offline&&!((document.contentType||'').toLowerCase().split(';')[0]==='application/pdf'||new URL(capturedUrl).pathname.toLowerCase().endsWith('.pdf'))){
    // A detached clone still belongs to the live page document: assigning a
    // rewritten img src can cause an unintended request to the page origin.
    // Import into a document with no browsing context before rewriting URLs.
    const inert=document.implementation.createHTMLDocument('Lit snapshot');
    const clone=inert.importNode(document.documentElement,true);
    // Delivery URLs are local access locators (potentially signed). They are
    // already consumed for the explicit PDF request, not retained in raw
    // scholarly meta or the offline HTML snapshot.
    for(const el of clone.querySelectorAll('meta'))if([el.getAttribute('name'),el.getAttribute('property'),el.getAttribute('itemprop')].some(x=>['citation_pdf_url','citation_fulltext_pdf_url'].includes((x||'').trim().toLowerCase())))el.remove();
    const extFor=(m)=>({'image/png':'png','image/jpeg':'jpg','image/webp':'webp','image/gif':'gif','image/avif':'avif','image/x-icon':'ico','image/vnd.microsoft.icon':'ico','font/woff':'woff','font/woff2':'woff2','font/ttf':'ttf','text/css':'css'}[m]);
    const to64=arr=>{let out='';for(let i=0;i<arr.length;i+=32768)out+=String.fromCharCode(...arr.subarray(i,i+32768));return btoa(out);};
    const readBounded=async r=>{if(Number(r.headers.get('content-length'))>MAX_RESOURCE)throw Error('resource too large');const reader=r.body?.getReader();if(!reader)throw Error('missing resource stream');const chunks=[];let size=0;try{while(true){const {done,value}=await reader.read();if(done)break;size+=value.byteLength;if(size>MAX_RESOURCE||bytes+size>TOTAL){await reader.cancel();throw Error('resource budget exceeded');}chunks.push(value);}}finally{reader.releaseLock();}const arr=new Uint8Array(size);let offset=0;for(const chunk of chunks){arr.set(chunk,offset);offset+=chunk.byteLength;}return arr;};
    const saveAsset=async(raw,base=location.href)=>{
      let url;try{url=new URL(raw,base);}catch{return null;}
      if(url.origin!==location.origin||!['http:','https:'].includes(url.protocol))return null;
      const key=url.href;if(cache.has(key))return cache.get(key);
      if(nextAsset>=1024||Date.now()>=deadline)return null;
      const number=nextAsset++;
      const promise=(async()=>{try{
        const r=await fetch(url,{credentials:'same-origin',redirect:'error',signal:AbortSignal.timeout(Math.max(1,Math.min(10000,deadline-Date.now())))});
        if(!r.ok)return null;const mime=(r.headers.get('content-type')||'').split(';')[0].toLowerCase();const ext=extFor(mime);if(!ext||mime==='text/css')return null;
        const arr=await readBounded(r);const path=`resources/${String(number).padStart(5,'0')}.${ext}`;
        if(bytes+arr.length>TOTAL)return null;bytes+=arr.length;resources.push({path,mime,data_base64:to64(arr)});return path;
      }catch{warnings.push('A resource was omitted (unavailable or over size limit).');return null;}})();
      cache.set(key,promise);return promise;
    };
    // CSSOM supplies the actual browser-parsed, loaded same-origin style
    // rules. The lightweight URL scanner below operates on serialized CSSOM
    // text, skipping comments/strings and decoding CSS escapes. The native
    // tokenizer independently proves every final declared resource reference.
    const isWhite=c=>/[\t\n\f\r ]/.test(c||'');
    const escapeAt=(s,i)=>{
      i++;if(i>=s.length)return {text:'',end:i};
      if(s[i]==='\r'&&s[i+1]==='\n')return {text:'',end:i+2};
      if(/[\r\n\f]/.test(s[i]))return {text:'',end:i+1};
      const m=s.slice(i,i+6).match(/^[0-9a-f]{1,6}/i);if(m){let cp=parseInt(m[0],16);let end=i+m[0].length;if(isWhite(s[end]))end+=s[end]==='\r'&&s[end+1]==='\n'?2:1;if(!cp||cp>0x10ffff||cp>=0xd800&&cp<=0xdfff)cp=0xfffd;return {text:String.fromCodePoint(cp),end};}
      return {text:s[i],end:i+1};
    };
    const quotedAt=(s,i)=>{const q=s[i];let value='';for(i++;i<s.length;){const c=s[i];if(c===q)return {value,end:i+1};if(c==='\\'){const e=escapeAt(s,i);value+=e.text;i=e.end;}else{value+=c;i++;}}return null;};
    const urlAt=(s,start)=>{let i=start+4;while(isWhite(s[i]))i++;let value='';if(s[i]==='"'||s[i]==="'"){const q=quotedAt(s,i);if(!q)return null;value=q.value;i=q.end;while(isWhite(s[i]))i++;if(s[i]!==')')return null;return {value,end:i+1};}for(;i<s.length;){const c=s[i];if(c===')')return {value:value.trim(),end:i+1};if(c==='\\'){const e=escapeAt(s,i);value+=e.text;i=e.end;}else if(c==='"'||c==="'"||c==='(')return null;else{value+=c;i++;}}return null;};
    const rewriteCssUrls=async(css,base)=>{let out='',i=0,refs=0;while(i<css.length){if(css.startsWith('/*',i)){const end=css.indexOf('*/',i+2);if(end<0)break;out+='/**/';i=end+2;continue;}const c=css[i];if(c==='"'||c==="'"){const q=quotedAt(css,i);if(!q){out+=css.slice(i);break;}out+=css.slice(i,q.end);i=q.end;continue;}if(css.slice(i,i+4).toLowerCase()==='url('&&(i===0||!/[\w\-\\]/.test(css[i-1]))){const u=urlAt(css,i);if(u){const found=refs++<256?await saveAsset(u.value,base):null;out+=found?`url("${found.split('/').pop()}")`:'none';if(!found)warnings.push('A stylesheet resource was omitted.');i=u.end;continue;}}out+=c;i++;}return out;};
    const sheets=new WeakMap();
    const saveSheet=async(sheet,base,ancestors=new Set(),depth=0)=>{
      if(!sheet||sheet.disabled||depth>=12||Date.now()>=deadline||nextAsset>=1024)return null;
      let key=sheet.href||sheet;try{if(sheet.href){const u=new URL(sheet.href,base);if(u.origin!==location.origin)return null;base=u.href;key=base;}}catch{return null;}
      if(ancestors.has(key)){warnings.push('A cyclic stylesheet import was omitted.');return null;}
      if(sheets.has(sheet))return sheets.get(sheet);
      let rules;try{if(sheet.cssRules.length>4096){warnings.push('A stylesheet exceeded the capture rule limit.');return null;}rules=Array.from(sheet.cssRules);}catch{return null;}
      const number=nextAsset++,path=`resources/${String(number).padStart(5,'0')}.css`,nextAncestors=new Set(ancestors);nextAncestors.add(key);
      const promise=(async()=>{let css='';for(const rule of rules){if(Date.now()>=deadline)return null;if(rule.cssText.length>MAX_RESOURCE){warnings.push('An oversized stylesheet rule was omitted.');continue;}
        if(rule.type===3){const child=await saveSheet(rule.styleSheet,base,nextAncestors,depth+1);if(!child){warnings.push('An unavailable stylesheet import was omitted.');continue;}
          const raw=rule.cssText;let i=raw.toLowerCase().indexOf('@import')+7;while(isWhite(raw[i]))i++;let target=null;if(raw.slice(i,i+4).toLowerCase()==='url(')target=urlAt(raw,i);else if(raw[i]==='"'||raw[i]==="'")target=quotedAt(raw,i);if(!target){warnings.push('An unsupported stylesheet import was omitted.');continue;}css+=`@import url("${child.split('/').pop()}")${raw.slice(target.end)}\n`;
        }else css+=await rewriteCssUrls(rule.cssText,base)+'\n';
        if(css.length>MAX_RESOURCE)return null;
      }const arr=new TextEncoder().encode(css);if(arr.length>MAX_RESOURCE||bytes+arr.length>TOTAL)return null;bytes+=arr.length;resources.push({path,mime:'text/css',data_base64:to64(arr)});return path;})();sheets.set(sheet,promise);return promise;
    };
    const pool=async(list,fn)=>{let next=0;await Promise.all(Array.from({length:Math.min(6,list.length)},async()=>{while(next<list.length){const i=next++;await fn(list[i],i);}}));};
    const originalImgs=Array.from(document.querySelectorAll('img'));const imgs=Array.from(clone.querySelectorAll('img'));
    await pool(imgs.slice(0,1024),async(el,i)=>{const src=originalImgs[i]?.currentSrc||el.getAttribute('src');el.removeAttribute('srcset');el.removeAttribute('sizes');if(src){const path=await saveAsset(src,document.baseURI);if(path)el.setAttribute('src',path);else{el.removeAttribute('src');el.setAttribute('data-lit-missing-resource','true');}}});
    const originalStyles=Array.from(document.querySelectorAll('link[rel~="stylesheet"],style')),clonedStyles=Array.from(clone.querySelectorAll('link[rel~="stylesheet"],style'));
    // Sequential sheet traversal preserves source rule order and avoids a
    // cycle of concurrently awaited import promises.
    for(let i=0;i<Math.min(clonedStyles.length,64);i++){const el=clonedStyles[i],original=originalStyles[i];let path=null;try{path=await saveSheet(original?.sheet,document.baseURI);}catch{}if(!path){el.remove();warnings.push('A stylesheet was omitted.');continue;}if(el.localName==='style'){const link=inert.createElement('link');link.setAttribute('rel','stylesheet');link.setAttribute('href',path);if(el.hasAttribute('media'))link.setAttribute('media',el.getAttribute('media'));el.replaceWith(link);}else{el.setAttribute('rel','stylesheet');el.setAttribute('href',path);}}
    for(const el of clonedStyles.slice(64))el.remove();
    // Forms and executable/remote-active elements are removed. Keep displayed
    // text and ordinary links, but no form field contents or event handlers.
    clone.querySelectorAll('script,iframe,frame,object,embed,form,input,textarea,select,button,base,svg,video,audio,source,track,meta[http-equiv="refresh"],meta[http-equiv="Content-Security-Policy"],link:not([rel="stylesheet"])').forEach(el=>el.remove());
    for(const el of clone.querySelectorAll('*'))for(const a of Array.from(el.attributes)){const n=a.name.toLowerCase();if(n.startsWith('on')||['srcdoc','integrity','crossorigin','ping','action','formaction','autofocus'].includes(n))el.removeAttribute(a.name);else if(['src','href','poster','background','xlink:href'].includes(n)&&/^\s*(javascript:|vbscript:|data:text\/html)/i.test(a.value))el.removeAttribute(a.name);}
    html=clone.outerHTML;
    if(new TextEncoder().encode(html).byteLength>12*1024*1024){html=null;resources.length=0;warnings.push('The page was too large for a portable offline snapshot; saved metadata/selection only.');}
  }
  resources.sort((a,b)=>a.path.localeCompare(b.path));
  if(location.href!==capturedUrl)throw Error('The active page navigated during capture. Open the connector again on the intended page.');
  let provider_pdf_link;
  if(manualProvider){
    try{
      const declarations=[...new Set(metas('citation_pdf_url'))];
      if(declarations.length===1){const u=new URL(declarations[0],capturedUrl);
        const decoded=decodeURIComponent(u.pathname);
        if(u.protocol==='https:'&&u.origin===providerUrl.origin&&!u.username&&!u.password&&!u.search&&!u.hash&&!u.port&&u.href.length<=2048&&/\.pdf$/i.test(decoded)&&!/(?:token|signature|auth|session|private|captcha|challenge|verify|login|sign-in)/i.test(decoded))provider_pdf_link=u.href;
      }
    }catch{}
  }
  return {api_version:1,title:metadata.title,url:publicUrl,html,selection:selectedText,metadata,resources,...(pdf?{pdf}:{}),...(provider_pdf_link?{provider_pdf_link}:{}),...(manualProvider&&typeof performance!=='undefined'?{provider_document_epoch:performance.timeOrigin}:{}),...(ownerFileReview===true&&typeof performance!=='undefined'?{owner_document_epoch:performance.timeOrigin}:{}),warnings};
}
byId('check').addEventListener('click',()=>runAction(async()=>{status('Checking local connector…');const c=config();await authenticatedStatus(c);status(pending?'Connected. Check previous save before another capture.':'Connected.');}));
if(byId('article_select'))byId('article_select').addEventListener('change',()=>{if(byId('article_pdf'))byId('article_pdf').checked=false;updateArticlePdf();});
byId('forget').addEventListener('click',()=>runAction(async()=>{await api.storage.local.remove(['token','remember_token']);byId('token').value='';byId('remember').checked=false;status('Saved token removed from this browser. Library and retry record unchanged.');}));
byId('recover').addEventListener('click',()=>runCaptureAction(async()=>{const c=config();const info=await authenticatedStatus(c);await recoverPending(c,info);}));
byId('discard').addEventListener('click',()=>runCaptureAction(async()=>{if(!pending)return;if(globalThis.confirm(localized('Forget this local retry record? It does not delete any saved literature unit. A later save is a distinct capture.'))){await clearPending();status('Retry record forgotten; no library data changed.');}},true));
async function submitCapture(c,info,data,warnings,beforePost=null){
  // Combined decoded limits are checked by native code. An unusually escaped
  // HTML snapshot can still exceed the HTTP JSON bound; preserve PDF and
  // metadata by omitting that optional snapshot before computing retry SHA.
  const wireSize=()=>new TextEncoder().encode(JSON.stringify(data)).byteLength;
  if(wireSize()>94*1024*1024&&data.html){data.html=null;data.resources=[];warnings.push('snapshot_wire_limit');}
  if(wireSize()>94*1024*1024)throw Error('Capture exceeds connector request limit');
  const digest=await bodyDigest(data);
  if(pending&&digest!==pending.request_sha256)throw Error('The page, selection or resources changed since the earlier save. No new unit was created. Check the prior save or explicitly forget its retry record.');
  const operation_id=pending?.operation_id||crypto.randomUUID();
  // Persist only operation UUID, scope, port and digest BEFORE sending. No
  // captured page content is written into extension storage.
  if(beforePost)await beforePost();
  const createdHere=!pending;
  if(createdHere)await rememberPending({operation_id,scope:info.capture_scope,port:c.port,request_sha256:digest});
  if(beforePost){
    try{await beforePost();}
    catch(e){
      // No capture POST has been sent by this action. Browser storage
      // has no compare-and-delete across popup windows. Retain the recovery
      // record rather than clear a potentially newer uncertain operation.
      if(createdHere)throw Error(msg('localFileNotSent','Capture not sent. Check or discard the retry record.'));
      throw e;
    }
  }
  pendingBody={operation_id,data,warnings};
  status('Saving literature unit…');
  const result=await localRequest('capture',c,{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({...data,operation_id,expected_capture_scope:info.capture_scope})});
  if(result.api_version!==1||result.capture_scope!==info.capture_scope||result.unit_id!==operation_id)throw Error('Save response identity could not be verified. Check previous save before resubmitting.');
  await clearPending();clearArticlePicker();const omissions=warnings.filter(w=>w!=='pdf_unavailable'&&w!=='provider_metadata_only').length;status(msg('saved',`Saved ${result.unit_id}`,result.unit_id)+(data.pdf?'\n'+msg('pdfSaved','PDF saved'):warnings.includes('pdf_unavailable')?'\n'+msg('pdfUnavailable','PDF unavailable; metadata saved'):'')+(warnings.includes('provider_metadata_only')?'\n'+msg('providerMetadataOnly','Provider capture saved bibliographic metadata and any owner-selected PDF, without authenticated page markup.'):'')+(omissions?'\n'+msg('resourceOmissions',`${omissions} resources unavailable, omitted or redacted`,String(omissions)):''));
}
byId('save').addEventListener('click',()=>runCaptureAction(async(tabAtClick)=>{
  const c=config();
  // Start the active-tab query at the Save click, not after the local HTTP
  // status/recovery round trips. A committed retry still resolves without
  // requiring a supported active page or running any content script.
  const selectedValue=articlePicker?byId('article_select')?.value:'';
  const picked=articlePicker&&selectedValue!==''&&/^(0|[1-9]\d*)$/.test(selectedValue)?articlePicker.records[Number(selectedValue)]:null;
  if(articlePicker&&!picked&&!pendingBody){status(msg('chooseArticle','Choose article'));return;}
  if(articlePicker?.navigation){
    if(pending)throw Error('Previous save may already be committed. Check it before saving a different page.');
    const reviewed=articlePicker;
    try{
      const [tab]=await api.tabs.query({active:true,currentWindow:true});
      if(tab?.id!==reviewed.tabId||tab.url!==reviewed.url||!providerName(tab.url))throw Error(msg('articleChanged','Article list changed. Open the connector again.'));
      const latest=(await api.scripting.executeScript({target:{tabId:tab.id},func:collectPage,args:[false,tab.url,false]}))[0]?.result;
      if(latest?.capture_error!=='provider_links_only'||!Array.isArray(latest.capture_candidates)||
         latest.capture_candidates.filter(x=>JSON.stringify(x)===JSON.stringify(picked)).length!==1)throw Error(msg('articleChanged','Article list changed. Open the connector again.'));
      // Independent popup boundary: only the exact re-collected, ordinary,
      // same-origin publisher destination; no cross-domain redirects fetched.
      const target=new URL(picked.url),source=new URL(tab.url);
      if(!reviewedPublisherLink(picked.url,source.href))throw Error(msg('articleChanged','Article list changed. Open the connector again.'));
      const [current]=await api.tabs.query({active:true,currentWindow:true});
      if(current?.id!==tab.id||current.url!==tab.url)throw Error(msg('articleChanged','Article list changed. Open the connector again.'));
      await api.tabs.create({url:target.href});
      status(msg('providerArticleOpened','Article opened. Review it in the browser, then save from its page.'));
    }finally{clearArticlePicker();}
    return;
  }
  const offline=picked?false:byId('offline').checked,wantPdf=picked?byId('article_pdf')?.checked===true:byId('pdf').checked;
  const info=await authenticatedStatus(c);
  if(pending&&await recoverPending(c,info)==='committed')return;
  let data,warnings;
  if(pending&&pendingBody?.operation_id===pending.operation_id){data=pendingBody.data;warnings=pendingBody.warnings;}
  else {
    status('Collecting the active page…');
    const tab=await tabAtClick;
    if(!Number.isInteger(tab?.id)||tab.id<0||!/^https?:/.test(tab.url||''))throw Error('This page cannot be captured');
    if(picked&&(tab.id!==articlePicker.tabId||tab.url!==articlePicker.url)){clearArticlePicker();throw Error(msg('articleChanged','Article list changed. Open the connector again.'));}
    const provider=providerName(tab.url);
    if(boundIeeeDoi(info)!==null&&!boundIeeeArticle(tab.url))throw Error(msg('ieeeBoundMismatch','Open the reviewed IEEE article with the matching DOI.'));
    if(wantPdf&&!provider&&info.pdf_capture!==true)throw Error('Update the native connector for PDF capture');
    if(provider&&info.provider_capture_review!==true)throw Error(msg('providerUpdate','Update the desktop connector before reviewing provider captures.'));
    try{const results=await api.scripting.executeScript({target:{tabId:tab.id},func:collectPage,args:picked?[false,tab.url,provider?false:wantPdf,JSON.stringify(picked)]:[provider?false:offline,tab.url,provider?false:wantPdf]});data=results[0]?.result;if(!data)throw Error('Browser returned no page');}
    catch(e){if(provider)throw Error(msg('providerOpenArticle','Open the article page and select a normally downloaded PDF.'));if(picked||!wantPdf)throw e;const u=new URL(tab.url);const manualProvider=/(?:^|\.)cnki\.net$/.test(u.hostname.replace(/\.$/,''))||/(?:^|\.)ieee\.org$/.test(u.hostname.replace(/\.$/,''));
      // Do not refetch an ordinary authenticated provider page just because
      // its content script failed, and do not fabricate inaccessible PDF metadata.
      if(manualProvider&&!u.pathname.toLowerCase().endsWith('.pdf'))throw Error(msg('providerArticleRequired','Open the article after manual sign-in/verification, then Save.'));
      try{data=await directPdfTab(tab);}catch{
      if(manualProvider)throw Error(msg('providerArticleRequired','Open the article after manual sign-in/verification, then Save.'));
      // A protected PDF viewer can deny both scripting and PDF fetch. Keep
      // minimal safe visibly selected PDF metadata only, not a guessed URL.
      const current=await api.tabs.get(tab.id);const url=new URL(tab.url);if(current?.url!==tab.url||!url.pathname.toLowerCase().endsWith('.pdf')||url.username||url.password)throw e;url.search='';url.hash='';const title=(url.pathname.split('/').pop()||'PDF').slice(0,4096);data={api_version:1,title,url:url.href,html:null,selection:null,metadata:{title,URL:url.href,type:'document'},resources:[],warnings:['pdf_unavailable']};
    }}
    if(picked){const active=(await api.tabs.query({active:true,currentWindow:true}))[0];if(active?.id!==tab.id||active?.url!==tab.url){clearArticlePicker();throw Error(msg('articleChanged','Article list changed. Open the connector again.'));}}
    if(picked&&data.capture_error==='article_pdf_unavailable')throw Error(msg('articlePdfUnavailable','Selected PDF unavailable. Uncheck PDF to save metadata only.'));
    if(picked){const {associated_pdf,...expected}=picked;const {pdf,...actual}=data;if(data.capture_error||JSON.stringify(actual)!==JSON.stringify(expected)||!!pdf!==(provider?false:wantPdf)){clearArticlePicker();throw Error(msg('articleChanged','Article list changed. Open the connector again.'));}}
    if(data.capture_error==='ambiguous_articles'){if(showArticlePicker(tab,data.capture_candidates)){status(msg('chooseArticleHint','Select an article, then Save.'));return;}throw Error(msg('ambiguousArticles','Multiple articles found. Open the intended article and save again.'));}
    if(data.capture_error==='provider_links_only'){
      if(provider&&showArticlePicker(tab,data.capture_candidates,true)){status(msg('providerLinkHint','Select a visible article link, then Open. Nothing is saved yet.'));return;}
      throw Error(msg('providerOpenArticle','Open the article page after manual sign-in/verification; choose a normally downloaded PDF if needed.'));
    }
    if(data.capture_error==='provider_article_required')throw Error(msg('providerOpenArticle','Open the article page after manual sign-in/verification; choose a normally downloaded PDF if needed.'));
    if(data.capture_error==='provider_identity_conflict')throw Error(msg('providerIdentityConflict','Conflicting article identifiers. Open the intended article page.'));
    if(data.capture_error)throw Error('Browser returned no page');
    if(provider){showProviderPreview(tab,data,info,picked);return;}
    warnings=data.warnings||[];delete data.warnings;
  }
  await submitCapture(c,info,data,warnings);
},false,true));
// If persistent storage is unreadable, the pending retry identity is unknown.
// Fail closed rather than allowing a new duplicate capture. Reopen to retry.
localizePopup();setBusy(true);init().then(()=>setBusy(false),()=>status('Cannot read connector recovery storage. No capture was attempted. Reopen the connector to retry.'));
