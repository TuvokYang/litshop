'use strict';
// The local token remains in the task pane, never the document or Google/MS cloud.
const KEY='lit.citation.document.v1',PREFIX='lit:cite:',BIB='lit:bibliography';
const $=id=>document.getElementById(id);const stateStatus=s=>{$('status').textContent=s;};
let busy=false;
const uuid=()=>crypto.randomUUID().replaceAll('-','');
function readState(){const raw=Office.context.document.settings.get(KEY);return raw?JSON.parse(raw):{document_id:uuid(),revision:0,style:'apa',locale:null,clusters:{}};}
async function writeState(state){Office.context.document.settings.set(KEY,JSON.stringify(state));await new Promise((ok,no)=>Office.context.document.settings.saveAsync(r=>r.status===Office.AsyncResultStatus.Succeeded?ok():no(Error(r.error?.message||'Cannot save document settings'))));}
function token(){const t=$('token').value.trim();if(!/^[A-Za-z0-9_-]{32,256}$/.test(t))throw Error('Enter the local citation connector token');return t;}
async function call(path,body){const res=await fetch(`/v1/${path}`,{method:body?'POST':'GET',headers:{Authorization:`Bearer ${token()}`,...(body?{'Content-Type':'application/json'}:{})},body:body?JSON.stringify(body):undefined,cache:'no-store',credentials:'omit',redirect:'error'});const value=await res.json();if(!res.ok)throw Error(value.error||`HTTP ${res.status}`);return value;}
function requestFrom(state,controls){const seen=new Set();let bib=0;const clusters=[];for(const c of controls){if(c.tag===BIB){if(++bib>1)throw Error('More than one linked bibliography. Unlink duplicates before refresh.');continue;}if(!c.tag.startsWith(PREFIX))continue;const id=c.tag.slice(PREFIX.length);if(seen.has(id))throw Error('Duplicate linked citation control. Unlink duplicate before refresh.');seen.add(id);if(!state.clusters[id])throw Error(`Missing document citation metadata: ${id}`);clusters.push(state.clusters[id]);}return {api_version:1,document_id:state.document_id,document_revision:state.revision,style:state.style,locale:state.locale,clusters};}
async function controlList(){return Word.run(async context=>{const cc=context.document.body.contentControls;cc.load('items/id,items/tag');await context.sync();return cc.items.filter(x=>x.tag===BIB||x.tag.startsWith(PREFIX)).map(x=>({id:x.id,tag:x.tag}));});}
function equalControls(a,b){return JSON.stringify(a)===JSON.stringify(b);}
function escapeInline(text){return text.replaceAll('&','&amp;').replaceAll('<','&lt;').replaceAll('>','&gt;').replaceAll('"','&quot;').replaceAll("'",'&#39;');}
function safeFormatted(formatted){
    const plain=formatted?.plain;
    if(typeof plain!=='string'||plain.length>16*1024*1024)throw Error('Invalid citation plain text');
    const html=formatted.html??escapeInline(plain);
    if(typeof html!=='string'||html.length>32*1024*1024)throw Error('Invalid citation HTML');
    // Exactly the native CSL service's inert inline grammar. Validate text
    // equality before Word's insertHtml is invoked; no DOM interpretation,
    // arbitrary CSS, remote link/image, macro, script or HTML attributes.
    const allowed=new Map([['<i>','i'],['<b>','b'],['<u>','u'],['<sup>','sup'],['<sub>','sub'],['<span style="font-variant:small-caps">','span']]);
    const entities={'&amp;':'&','&lt;':'<','&gt;':'>','&quot;':'"','&#39;':"'"};
    let decoded='',stack=[],offset=0,runs=0;
    while(offset<html.length){
        if(++runs>100000)throw Error('Citation formatting run limit');
        if(html[offset]==='<'){
            const end=html.indexOf('>',offset);if(end<0)throw Error('Invalid citation markup');
            const token=html.slice(offset,end+1);offset=end+1;
            if(allowed.has(token)){
                const tag=allowed.get(token);
                if(stack.length>=16||(['sup','sub'].includes(tag)&&stack.some(t=>['sup','sub'].includes(t)&&t!==tag)))throw Error('Conflicting citation markup');
                stack.push(tag);
            }else if(/^<\/(i|b|u|sup|sub|span)>$/.test(token)&&stack.pop()===token.slice(2,-1)){}
            else throw Error('Unsafe or unbalanced citation markup');
        }else if(html[offset]==='&'){
            const end=html.indexOf(';',offset+1);const entity=end>=0?html.slice(offset,end+1):'';
            if(!Object.hasOwn(entities,entity))throw Error('Unsupported citation entity');
            decoded+=entities[entity];offset=end+1;
        }else{
            let next=offset+1;while(next<html.length&&html[next]!=='<'&&html[next]!=='&')next++;
            decoded+=html.slice(offset,next);offset=next;
        }
    }
    if(stack.length||decoded!==plain)throw Error('Citation HTML does not match plain text');
    return html;
}
function safeResult(request,result){
    if(result.api_version!==1||result.document_id!==request.document_id||result.document_revision!==request.document_revision||!Array.isArray(result.clusters)||result.clusters.length!==request.clusters.length||result.clusters.some((x,i)=>x.id!==request.clusters[i].id)||!Array.isArray(result.bibliography))throw Error('Stale or invalid citation response');
    for(const cluster of result.clusters)safeFormatted(cluster.text);
    for(const entry of result.bibliography)safeFormatted(entry.text);
}
async function refresh(){const state=readState();const controls=await controlList();const request=requestFrom(state,controls);const result=await call('render',request);safeResult(request,result);
    if(!equalControls(controls,await controlList())||readState().revision!==state.revision)throw Error('Document changed during rendering; retry refresh.');
    const values=new Map(result.clusters.map(x=>[PREFIX+x.id,{plain:x.text.plain,html:safeFormatted(x.text)}]));values.set(BIB,{plain:result.bibliography.map(x=>x.text.plain).join('\n'),html:result.bibliography.map(x=>`<p>${safeFormatted(x.text)}</p>`).join('')});
    await Word.run(async context=>{const cc=context.document.body.contentControls;cc.load('items/id,items/tag');await context.sync();const current=cc.items.filter(x=>x.tag===BIB||x.tag.startsWith(PREFIX));if(!equalControls(controls,current.map(x=>({id:x.id,tag:x.tag}))))throw Error('Document controls changed; retry.');for(const control of current){const text=values.get(control.tag);if(text){control.insertHtml(text.html||'<span></span>',Word.InsertLocation.replace);}}await context.sync();});
    stateStatus(`Updated ${result.clusters.length} linked citations; ${result.bibliography.length} bibliography entries.`);
}
async function addControl(tag,label){await Word.run(async context=>{const selection=context.document.getSelection();const parent=selection.parentContentControlOrNullObject;parent.load('isNullObject,tag');await context.sync();if(!parent.isNullObject&&(parent.tag===BIB||parent.tag.startsWith(PREFIX)))throw Error('Move outside the existing linked citation before inserting.');const range=selection.insertText(label,Word.InsertLocation.replace);const control=range.insertContentControl();control.title=tag===BIB?'Lit bibliography':'Lit citation';control.tag=tag;await context.sync();});}
async function insert(){const options=Array.from($('results').selectedOptions);if(!options.length)throw Error('Select one or more references.');const state=readState(),id=uuid();state.style=$('style').value;state.locale=$('locale').value.trim()||null;state.revision+=1;const loc=$('locator').value.trim();state.clusters[id]={id,items:options.map((x,i)=>({unit_id:x.value,...(loc&&i===0?{locator:loc,label:$('label').value}:{})}))};
    // Persist mapping first; if document mutation fails, an unused state entry
    // is harmless. A successful linked control must never lack its mapping.
    await writeState(state);await addControl(PREFIX+id,'[Lit citation awaiting refresh]');await refresh();}
async function bibliography(){let state=readState();state.revision+=1;state.style=$('style').value;state.locale=$('locale').value.trim()||null;await writeState(state);if(!(await controlList()).some(c=>c.tag===BIB))await addControl(BIB,'[Lit bibliography awaiting refresh]');await refresh();}
async function unlink(){let removed;await Word.run(async context=>{const c=context.document.getSelection().parentContentControlOrNullObject;c.load('isNullObject,tag');await context.sync();if(c.isNullObject||!c.tag.startsWith(PREFIX)&&c.tag!==BIB)throw Error('Select inside the linked citation or bibliography.');removed=c.tag;c.delete(true);await context.sync();});const state=readState();if(removed.startsWith(PREFIX))delete state.clusters[removed.slice(PREFIX.length)];state.revision+=1;await writeState(state);await refresh();}
async function search(){const data=await call(`items?q=${encodeURIComponent($('query').value)}`);$('results').replaceChildren(...data.items.map(i=>{const o=document.createElement('option');o.value=i.id;o.textContent=i.title;return o;}));stateStatus(`${data.items.length} references found.`);}
function backendNotice(backend){
    if(backend?.engine==='pandoc'){
        const intervals=backend.date_intervals===true?'Date intervals supported. ':'';
        return {text:'Local Pandoc citeproc (explicitly selected by connector operator). '+intervals+'In-text styles; English numeric page locators (e.g. 42-44). Use en-US for locators.',placeholder:'42-44'};
    }
    if(backend?.engine==='native'){
        return {text:'Native Rust CSL engine. Date intervals are not supported by this engine.',placeholder:'42–44'};
    }
    return {text:'Local citation engine capabilities were not reported by this connector.',placeholder:'42–44'};
}
async function connect(){const s=await call('status');if(s.api_version!==1)throw Error('Unsupported connector version');const data=await call('styles');const selected=readState().style;$('style').replaceChildren(...data.styles.map(x=>{const o=document.createElement('option');o.textContent=x;o.value=x;return o;}));$('style').value=selected||'apa';const notice=backendNotice(s.citation_backend);$('backend').textContent=notice.text;$('locator').placeholder=notice.placeholder;stateStatus('Connected to local citation service.');}
async function changeFormat(){const s=readState();s.style=$('style').value;s.locale=$('locale').value.trim()||null;s.revision+=1;await writeState(s);await refresh();}
const action=(fn)=>async()=>{if(busy)return;busy=true;try{await fn();}catch(e){stateStatus(`${e.message}\nNo automatic retry or overwrite. You can refresh after resolving this.`);}finally{busy=false;}};
if(typeof Office!=='undefined')Office.onReady(info=>{if(info.host!==Office.HostType.Word){stateStatus('This integration requires Word.');return;}if(!Office.context.requirements.isSetSupported('WordApi','1.3')){stateStatus('WordApi 1.3 is required.');return;}const state=readState();$('locale').value=state.locale||'';for(const [id,fn]of Object.entries({connect,search,insert,refresh:changeFormat,bibliography,unlink}))$(id).addEventListener('click',action(fn));stateStatus('Enter the local connector token and Connect.');});
// Pure command-state helpers are also exercised by Node fixture tests.
if(typeof module!=='undefined')module.exports={requestFrom,equalControls,safeResult,safeFormatted,insert,refresh,bibliography,unlink,changeFormat,readState,connect,backendNotice};
