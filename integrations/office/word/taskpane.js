'use strict';
// The local token remains in the task pane, never the document or Google/MS cloud.
const KEY='lit.citation.document.v1',PREFIX='lit:cite:',BIB='lit:bibliography';
const $=id=>document.getElementById(id);const stateStatus=s=>{$('status').textContent=s;};
let busy=false,draft=null,itemLookupSupported=false,nativeBackendConfirmed=false,locatorPlaceholder='42–44';
const referenceTitles=new Map();
const CLUSTER_ID=/^[A-Za-z0-9_-]{1,128}$/;
const LOCATORS=['act','appendix','article-locator','book','canon','chapter','column','elocation','equation','figure','folio','issue','line','note','opus','page','paragraph','part','rule','scene','section','sub verbo','sub-verbo','supplement','table','timestamp','title','title-locator','verse','volume'];
const PURPOSES=['normal','author','year','prose','full'];
const uuid=()=>crypto.randomUUID().replaceAll('-','');
const clone=value=>JSON.parse(JSON.stringify(value));
const rawState=()=>Office.context.document.settings.get(KEY)??null;
function decodeState(raw){
    if(raw===null)return {document_id:uuid(),revision:0,style:'apa',locale:null,clusters:{}};
    if(typeof raw!=='string'||raw.length>16*1024*1024)throw Error('Invalid citation document state');
    const state=JSON.parse(raw);
    if(!state||typeof state.document_id!=='string'||!state.document_id||state.document_id.length>256||
        !Number.isSafeInteger(state.revision)||state.revision<0||state.revision>=Number.MAX_SAFE_INTEGER||
        typeof state.style!=='string'||!state.style||!(state.locale==null||typeof state.locale==='string')||
        !state.clusters||typeof state.clusters!=='object'||Array.isArray(state.clusters)||
        Object.keys(state.clusters).length>10000)throw Error('Invalid citation document state');
    for(const [id,c] of Object.entries(state.clusters))if(!CLUSTER_ID.test(id)||c?.id!==id||!Array.isArray(c.items)||!c.items.length||c.items.length>128)throw Error('Invalid linked citation metadata');
    return state;
}
function readState(){return decodeState(rawState());}
async function refreshedRaw(){
    // Office settings are cached in each add-in instance. Refresh before
    // comparing exact serialized state; not an atomic coauthoring CAS.
    const settings=Office.context.document.settings;
    if(typeof settings.refreshAsync==='function')await new Promise((ok,no)=>settings.refreshAsync(r=>r.status===Office.AsyncResultStatus.Succeeded?ok():no(Error('Cannot refresh document settings'))));
    return rawState();
}
async function writeState(state){
    const raw=JSON.stringify(state);if(raw.length>16*1024*1024)throw Error('Citation document settings too large');
    Office.context.document.settings.set(KEY,raw);
    await new Promise((ok,no)=>Office.context.document.settings.saveAsync(r=>r.status===Office.AsyncResultStatus.Succeeded?ok():no(Error(r.error?.message||'Cannot save document settings'))));
    return raw;
}
function token(){const t=$('token').value.trim();if(!/^[A-Za-z0-9_-]{32,256}$/.test(t))throw Error('Enter the local citation connector token');return t;}
async function call(path,body){if(path==='render'&&!nativeBackendConfirmed)throw Error('Connect to a native Rust citation engine first. External Pandoc requires MXC sandbox containment.');const res=await fetch(`/v1/${path}`,{method:body?'POST':'GET',headers:{Authorization:`Bearer ${token()}`,...(body?{'Content-Type':'application/json'}:{})},body:body?JSON.stringify(body):undefined,cache:'no-store',credentials:'omit',redirect:'error'});const value=await res.json();if(!res.ok)throw Error(value.error||`HTTP ${res.status}`);return value;}
function requestFrom(state,controls){const seen=new Set();let bib=0;const clusters=[];for(const c of controls){if(c.tag===BIB){if(++bib>1)throw Error('More than one linked bibliography. Unlink duplicates before refresh.');continue;}if(!c.tag.startsWith(PREFIX))continue;const id=c.tag.slice(PREFIX.length);if(seen.has(id))throw Error('Duplicate linked citation control. Unlink duplicate before refresh.');seen.add(id);if(!CLUSTER_ID.test(id)||!Object.hasOwn(state.clusters,id)||state.clusters[id].id!==id)throw Error(`Missing or invalid document citation metadata: ${id}`);clusters.push(state.clusters[id]);}return {api_version:1,document_id:state.document_id,document_revision:state.revision,style:state.style,locale:state.locale??null,clusters};}
function managedTag(tag){return typeof tag==='string'&&(tag===BIB||tag.startsWith(PREFIX));}
async function managed(context){
    // Only load text of litshop-managed controls, not unrelated document
    // ranges. Bind both text and stable identity for a reviewed edit.
    const cc=context.document.body.contentControls;cc.load('items/id,items/tag');await context.sync();
    const objects=cc.items.filter(x=>managedTag(x.tag));
    if(objects.length>10001)throw Error('Managed citation count limit');
    for(const c of objects)c.load('text');
    await context.sync();
    const snapshots=objects.map(c=>({id:c.id,tag:c.tag,text:c.text}));
    if(snapshots.some(c=>typeof c.text!=='string'))throw Error('Cannot read managed citation content');
    // Never replace an outer managed control with nested managed children.
    // Body controls created by this adapter are standalone rich-text fields.
    const parents=objects.map(c=>c.parentContentControlOrNullObject);
    for(const p of parents)if(p)p.load('isNullObject,tag');
    if(parents.some(Boolean))await context.sync();
    if(parents.some(p=>p&&!p.isNullObject))throw Error('Nested citation controls are not supported; move them to the document body.');
    return {objects,snapshots};
}
async function controlList(){return Word.run(async context=>(await managed(context)).snapshots);}
function equalControls(a,b){return JSON.stringify(a)===JSON.stringify(b);}
async function currentSelected(context){
    const parent=context.document.getSelection().parentContentControlOrNullObject;
    parent.load('isNullObject,id,tag');await context.sync();
    return parent.isNullObject?null:{id:parent.id,tag:parent.tag};
}
async function editSnapshot(){return Word.run(async context=>({
    controls:(await managed(context)).snapshots,selected:await currentSelected(context)
}));}
function assertContext(expected,current){
    if(!equalControls(expected,current))throw Error('Linked citation controls or displayed values changed. Reopen the editor.');
}
function sameSelection(a,b){return a?.id===b?.id&&a?.tag===b?.tag;}
async function assertDraftCurrent(d){
    if(await refreshedRaw()!==d.raw)throw Error('Citation settings changed. Reopen the editor.');
    const now=d.mode==='edit'?await editSnapshot():{controls:await controlList()};
    assertContext(d.controls,now.controls);
    if(d.mode==='edit'&&!sameSelection(d.selected,now.selected))throw Error('Selected citation changed. Reopen the editor.');
}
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
    if(result.api_version!==1||result.document_id!==request.document_id||result.document_revision!==request.document_revision||!Array.isArray(result.clusters)||result.clusters.length!==request.clusters.length||result.clusters.some((x,i)=>x.id!==request.clusters[i].id)||result.style!==request.style||result.locale!==request.locale||!Array.isArray(result.bibliography))throw Error('Stale or invalid citation response');
    for(const cluster of result.clusters)safeFormatted(cluster.text);
    const expected=new Set(request.clusters.flatMap(c=>c.items.map(i=>i.unit_id))),seen=new Set();
    // The renderer must bind the whole document to exactly the requested live
    // unit revisions. A partial result or substituted library ID is not safe
    // to apply, even if the cluster IDs and displayed markup are well formed.
    const revs=result.unit_revisions;
    if(!revs||typeof revs!=='object'||Array.isArray(revs)||Object.keys(revs).length!==expected.size||
        [...expected].some(id=>!Object.hasOwn(revs,id)||!Number.isSafeInteger(revs[id])||revs[id]<=0))throw Error('Citation result does not match the requested reference identities');
    for(const entry of result.bibliography){
        if(!expected.has(entry.unit_id)||seen.has(entry.unit_id))throw Error('Unexpected or duplicate bibliography entry');
        seen.add(entry.unit_id);safeFormatted(entry.text);
    }
}
function resultValues(request,result){
    safeResult(request,result);
    const values=new Map(result.clusters.map(x=>[PREFIX+x.id,{plain:x.text.plain,html:safeFormatted(x.text)}]));
    values.set(BIB,{plain:result.bibliography.map(x=>x.text.plain).join('\n'),html:result.bibliography.map(x=>`<p>${safeFormatted(x.text)}</p>`).join('')});
    return values;
}
function updateStatus(result){stateStatus(`Updated ${result.clusters.length} linked citations; ${result.bibliography.length} bibliography entries.`);}
function applyValues(objects,values){
    for(const c of objects){const text=values.get(c.tag);if(text)c.insertHtml(text.html||'<span></span>',Word.InsertLocation.replace);}
}
async function applyExisting(expected,values,expectedRaw,selected=null){
    if(await refreshedRaw()!==expectedRaw)throw Error('Citation settings changed; retry refresh.');
    await Word.run(async context=>{
        const current=await managed(context);assertContext(expected,current.snapshots);
        if(selected&&!sameSelection(selected,await currentSelected(context)))throw Error('Selected citation changed; reopen the editor.');
        if(rawState()!==expectedRaw)throw Error('Citation settings changed; retry refresh.');
        applyValues(current.objects,values);await context.sync();
    });
}
async function refresh(){
    const raw=await refreshedRaw();const state=decodeState(raw);const controls=await controlList();
    const request=requestFrom(state,controls);const result=await call('render',request);const values=resultValues(request,result);
    await applyExisting(controls,values,raw);updateStatus(result);
}
function checkedText(value,max,label){
    if(typeof value!=='string'||new TextEncoder().encode(value).length>max||/[\u0000-\u001f\u007f-\u009f]/.test(value))throw Error(`Invalid ${label}`);
    return value;
}
function normalizeCluster(cluster){
    if(!cluster||!CLUSTER_ID.test(cluster.id)||!Array.isArray(cluster.items)||!cluster.items.length||cluster.items.length>128)throw Error('Select 1–128 references');
    const out=clone(cluster);out.prefix=checkedText(out.prefix??'',1024,'prefix');out.suffix=checkedText(out.suffix??'',1024,'suffix');
    out.items=out.items.map(item=>{
        if(!item||typeof item.unit_id!=='string'||!item.unit_id.trim()||item.unit_id.length>128)throw Error('Invalid reference identity');
        const loc=checkedText(item.locator??'',512,'locator').trim(),label=item.label||'page';
        if(!LOCATORS.includes(label))throw Error('Invalid locator type');
        if(loc){item.locator=loc;item.label=label;}else{delete item.locator;delete item.label;}
        const purpose=item.purpose||'normal';if(!PURPOSES.includes(purpose))throw Error('Invalid citation purpose');
        if(purpose==='normal')delete item.purpose;else item.purpose=purpose;
        return item;
    });
    return out;
}
function selectedItems(){return Array.from($('results').selectedOptions).map(x=>({unit_id:x.value}));}
const knownTitle=id=>referenceTitles.get(id)||id;
async function resolveDraftLabels(d){
    if(!itemLookupSupported)return;
    // A cached search label may be stale after a delete, restore or rename.
    const ids=[...new Set(d.cluster.items.map(x=>x.unit_id))];
    if(!ids.length)return;
    try{
        const data=await call('items?'+ids.map(x=>'id='+encodeURIComponent(x)).join('&'));
        if(!Array.isArray(data.items)||!Array.isArray(data.unavailable))throw Error('Invalid exact label result');
        const allowed=new Set(ids),seen=new Set();
        for(const item of data.items){
            if(!allowed.has(item.id)||seen.has(item.id)||typeof item.title!=='string')throw Error('Invalid reference identity result');
            seen.add(item.id);
        }
        for(const id of data.unavailable){if(!allowed.has(id)||seen.has(id))throw Error('Invalid reference identity result');seen.add(id);}
        if(seen.size!==ids.length)throw Error('Incomplete exact label result');
        if(draft!==d)return;
        for(const item of data.items)referenceTitles.set(item.id,item.title);
        // Missing/deleted reference stays explicitly present until owner removes it.
        for(const id of data.unavailable)referenceTitles.set(id,'Unavailable · '+id);
        drawDraft();
    }catch{/* Labels are optional; stable IDs and native render remain authority. */}
}
async function openDraft(mode){
    if(draft)throw Error('Apply or cancel the current citation draft first.');
    const raw=await refreshedRaw(),state=decodeState(raw);
    const picked=mode==='edit'?await editSnapshot():{controls:await controlList(),selected:null};
    requestFrom(state,picked.controls); // duplicate or unmapped control denied
    let cluster;
    if(mode==='edit'){
        const selected=picked.selected;
        if(!selected||!selected.tag.startsWith(PREFIX)||!picked.controls.some(c=>c.id===selected.id&&c.tag===selected.tag))throw Error('Select inside a linked citation to edit.');
        cluster=clone(state.clusters[selected.tag.slice(PREFIX.length)]);
    }else{
        const items=selectedItems();if(!items.length)throw Error('Select one or more references.');
        cluster={id:uuid(),items,prefix:'',suffix:''};
    }
    draft={mode,raw,state,controls:picked.controls,selected:picked.selected,cluster:normalizeCluster(cluster)};
    drawDraft();await resolveDraftLabels(draft);
}
function updateDraftItem(index,property,value){
    if(!draft||!Number.isInteger(index)||index<0||index>=draft.cluster.items.length||!['locator','label','purpose'].includes(property))throw Error('Invalid citation draft row');
    draft.cluster.items[index][property]=value;
}
function updateDraftAffix(which,value){if(!draft||!['prefix','suffix'].includes(which))throw Error('Invalid citation affix');draft.cluster[which]=value;}
function removeDraftItem(index){
    if(!draft||!Number.isInteger(index)||index<0||index>=draft.cluster.items.length)throw Error('Invalid citation draft row');
    draft.cluster.items.splice(index,1);drawDraft();
}
function moveDraftItem(index,delta){
    if(!draft||!Number.isInteger(index)||Math.abs(delta)!==1||index<0||index>=draft.cluster.items.length||index+delta<0||index+delta>=draft.cluster.items.length)return;
    [draft.cluster.items[index],draft.cluster.items[index+delta]]=[draft.cluster.items[index+delta],draft.cluster.items[index]];drawDraft();
}
async function addSelectedToDraft(){
    if(!draft)throw Error('Start a citation draft first.');
    const seen=new Set(draft.cluster.items.map(x=>x.unit_id));
    const added=selectedItems().filter(x=>!seen.has(x.unit_id)&&seen.add(x.unit_id));
    if(draft.cluster.items.length+added.length>128)throw Error('Maximum 128 references in a citation.');
    draft.cluster.items.push(...added);drawDraft();await resolveDraftLabels(draft);
}
function cancelDraft(){draft=null;drawDraft();}
function drawDraft(){
    const box=$('editor');if(!box)return;box.hidden=!draft;
    if(!draft){$('editor_rows').replaceChildren();return;}
    $('editor_heading').textContent=draft.mode==='edit'?'Edit citation':'New citation';
    $('editor_hint').textContent=draft.mode==='edit'?'Keep the selected linked citation in Word.':'Place the cursor in the document body before Apply.';
    $('prefix').value=draft.cluster.prefix||'';$('suffix').value=draft.cluster.suffix||'';
    const make=(tag,text)=>{const el=document.createElement(tag);if(text!==undefined)el.textContent=text;return el;};
    const select=(values,current,callback,label)=>{const el=make('select');values.forEach(v=>{const opt=make('option',v);opt.value=v;el.appendChild(opt);});el.value=current;el.disabled=busy;el.setAttribute('aria-label',label);el.addEventListener('change',()=>callback(el.value));return el;};
    const button=(title,text,callback,disabled)=>{const b=make('button',text);b.type='button';b.title=title;b.disabled=busy||!!disabled;b.addEventListener('click',callback);return b;};
    const rows=draft.cluster.items.map((item,i)=>{
        const row=make('div');row.className='citation-row';
        const head=make('div');head.className='citation-row-head';const title=make('strong',knownTitle(item.unit_id));title.title=item.unit_id;head.appendChild(title);
        head.appendChild(button('Move up','↑',()=>moveDraftItem(i,-1),i===0));
        head.appendChild(button('Move down','↓',()=>moveDraftItem(i,1),i+1===draft.cluster.items.length));
        head.appendChild(button('Remove reference','×',()=>removeDraftItem(i)));row.appendChild(head);
        const loc=make('input');loc.placeholder=locatorPlaceholder;loc.disabled=busy;loc.value=item.locator||'';loc.setAttribute('aria-label','Locator');loc.addEventListener('input',()=>updateDraftItem(i,'locator',loc.value));row.appendChild(loc);
        const choices=make('div');choices.className='citation-options';
        choices.appendChild(select(LOCATORS,item.label||'page',v=>updateDraftItem(i,'label',v),'Locator type'));
        choices.appendChild(select(PURPOSES,item.purpose||'normal',v=>updateDraftItem(i,'purpose',v),'Citation purpose'));row.appendChild(choices);
        return row;
    });
    $('editor_rows').replaceChildren(...rows);$('apply_draft').disabled=!draft.cluster.items.length||busy;
}
// A new citation may only replace a collapsed cursor in the document body.
async function insertion(context,objects){
    const cursor=context.document.getSelection();cursor.load('text');
    const parent=cursor.parentContentControlOrNullObject;parent.load('isNullObject');
    const body=cursor.compareLocationWith(context.document.body.getRange());
    const relations=objects.map(c=>cursor.compareLocationWith(c.getRange()));
    await context.sync();
    if(cursor.text!==''||!parent.isNullObject||!['Inside','InsideStart','InsideEnd','Equal'].includes(body.value))
        throw Error('Place a collapsed cursor outside controls in the document body.');
    let index=0,after=false;
    for(const {value} of relations){
        if(['After','AdjacentAfter'].includes(value)){if(after)throw Error('Ambiguous citation order');index++;}
        else if(['Before','AdjacentBefore'].includes(value))after=true;
        else throw Error('Cursor overlaps a linked citation or bibliography.');
    }
    return {cursor,index};
}
async function installNew(d,next,tag){
    await Word.run(async context=>{
        const old=await managed(context);assertContext(d.controls,old.snapshots);
        const at=await insertion(context,old.objects);
        const proposed=[...old.snapshots];proposed.splice(at.index,0,{id:null,tag,text:''});
        const request=requestFrom(next,proposed),result=await call('render',request),values=resultValues(request,result);
        async function recheck(raw){
            if(await refreshedRaw()!==raw)throw Error('Citation settings changed; reopen the editor.');
            const current=await managed(context);assertContext(d.controls,current.snapshots);
            const now=await insertion(context,current.objects);
            const same=now.cursor.compareLocationWith(at.cursor);await context.sync();
            if(same.value!=='Equal'||now.index!==at.index)throw Error('Document insertion cursor changed; reopen the editor.');
            return current;
        }
        await recheck(d.raw);const saved=await writeState(next);
        try{
            const current=await recheck(saved);
            const c=at.cursor.insertText(values.get(tag).plain||' ',Word.InsertLocation.replace).insertContentControl();
            c.title=tag===BIB?'Lit bibliography':'Lit citation';c.tag=tag;
            applyValues([...current.objects,c],values);await context.sync();
        }catch(e){cancelDraft();throw Error('Citation metadata saved; linked fields may be stale. Refresh after resolving: '+e.message);}
        updateStatus(result);
    });
}
async function applyDraft(){
    if(!draft)throw Error('Start a citation draft first.');
    const d=draft,cluster=normalizeCluster(d.cluster);
    await assertDraftCurrent(d);
    const next=clone(d.state);next.revision+=1;
    if(d.mode==='new'){
        if(Object.hasOwn(next.clusters,cluster.id))throw Error('Citation identity collision');
        next.style=$('style').value;next.locale=$('locale').value.trim()||null;
    }
    next.clusters[cluster.id]=cluster;
    if(d.mode==='new')await installNew(d,next,PREFIX+cluster.id);
    else{
        const request=requestFrom(next,d.controls),result=await call('render',request),values=resultValues(request,result);
        await assertDraftCurrent(d);const saved=await writeState(next);
        try{await applyExisting(d.controls,values,saved,d.selected);}
        catch(e){cancelDraft();throw Error('Citation metadata saved; linked fields may be stale. Refresh after resolving: '+e.message);}
        updateStatus(result);
    }
    cancelDraft();
}
async function bibliography(){
    if(draft)throw Error('Apply or cancel the citation draft first.');
    const raw=await refreshedRaw(),state=decodeState(raw),controls=await controlList();
    const next=clone(state);next.revision++;next.style=$('style').value;next.locale=$('locale').value.trim()||null;
    if(!controls.some(c=>c.tag===BIB))return installNew({raw,controls},next,BIB);
    const request=requestFrom(next,controls),result=await call('render',request),values=resultValues(request,result);
    if(await refreshedRaw()!==raw)throw Error('Citation settings changed; retry.');
    assertContext(controls,await controlList());const saved=await writeState(next);
    await applyExisting(controls,values,saved);updateStatus(result);
}
async function unlink(){
    if(draft)throw Error('Apply or cancel the citation draft first.');
    const raw=await refreshedRaw(),state=decodeState(raw),picked=await editSnapshot();
    if(!picked.selected||!managedTag(picked.selected.tag))throw Error('Select a linked citation or bibliography.');
    requestFrom(state,picked.controls);
    const next=clone(state);next.revision++;const tag=picked.selected.tag;
    if(tag.startsWith(PREFIX))delete next.clusters[tag.slice(PREFIX.length)];
    const remaining=picked.controls.filter(c=>c.id!==picked.selected.id),request=requestFrom(next,remaining);
    const result=await call('render',request),values=resultValues(request,result);
    if(await refreshedRaw()!==raw)throw Error('Citation settings changed; retry.');
    await Word.run(async context=>{
        const current=await managed(context);assertContext(picked.controls,current.snapshots);
        if(!sameSelection(picked.selected,await currentSelected(context)))throw Error('Selection changed; retry.');
        current.objects.find(c=>c.id===picked.selected.id).delete(true);await context.sync();
    });
    const saved=await writeState(next);await applyExisting(remaining,values,saved);updateStatus(result);
}
async function search(){const data=await call(`items?q=${encodeURIComponent($('query').value)}`);$('results').replaceChildren(...data.items.map(i=>{const o=document.createElement('option');o.value=i.id;o.textContent=i.title;if(referenceTitles.size>=1024)referenceTitles.clear();referenceTitles.set(i.id,i.title);return o;}));stateStatus(`${data.items.length} references found.`);}
function backendNotice(backend){
    if(backend?.engine==='pandoc'){
        return {text:'External Pandoc unavailable (requires MXC sandbox).',placeholder:'42–44'};
    }
    if(backend?.engine==='native'){
        return {text:'Native Rust CSL engine. Date intervals are not supported by this engine. External Pandoc unavailable (requires MXC sandbox).',placeholder:'42–44'};
    }
    return {text:'Local citation engine capabilities were not reported by this connector.',placeholder:'42–44'};
}
async function connect(){nativeBackendConfirmed=false;const s=await call('status');if(s.api_version!==1)throw Error('Unsupported connector version');const notice=backendNotice(s.citation_backend);$('backend').textContent=notice.text;if(s.citation_backend?.engine!=='native'||s.citation_backend?.available===false)throw Error('Native Rust citation engine not confirmed; external execution requires MXC sandbox.');const data=await call('styles');itemLookupSupported=s.item_lookup_by_id===true;referenceTitles.clear();const selected=readState().style;$('style').replaceChildren(...data.styles.map(x=>{const o=document.createElement('option');o.textContent=x;o.value=x;return o;}));$('style').value=selected||'apa';locatorPlaceholder=notice.placeholder;if($('locator'))$('locator').placeholder=notice.placeholder;drawDraft();nativeBackendConfirmed=true;stateStatus('Connected to local citation service.');}
async function changeFormat(){
    if(draft)throw Error('Apply or cancel the citation draft first.');
    const raw=await refreshedRaw(),state=decodeState(raw),controls=await controlList();
    const next=clone(state);next.style=$('style').value;next.locale=$('locale').value.trim()||null;next.revision++;
    const request=requestFrom(next,controls),result=await call('render',request),values=resultValues(request,result);
    if(await refreshedRaw()!==raw)throw Error('Citation settings changed; retry.');
    assertContext(controls,await controlList());const saved=await writeState(next);
    await applyExisting(controls,values,saved);updateStatus(result);
}
const action=fn=>async()=>{if(busy)return;busy=true;const locked=Array.from(document.querySelectorAll('button,input,select')).filter(x=>!x.disabled);for(const field of locked)field.disabled=true;try{await fn();}catch(e){stateStatus(e.message+'\nNo automatic retry or overwrite.');}finally{busy=false;for(const field of locked)field.disabled=false;drawDraft();}};
if(typeof Office!=='undefined')Office.onReady(info=>{
    if(info.host!==Office.HostType.Word){stateStatus('This integration requires Word.');return;}
    if(!Office.context.requirements.isSetSupported('WordApi','1.3')){stateStatus('WordApi 1.3 is required.');return;}
    const state=readState();$('locale').value=state.locale||'';
    for(const [id,fn] of Object.entries({connect,search,insert:()=>openDraft('new'),edit:()=>openDraft('edit'),apply_draft:applyDraft,cancel_draft:cancelDraft,add_refs:addSelectedToDraft,refresh:changeFormat,bibliography,unlink}))$(id).addEventListener('click',action(fn));
    for(const field of ['prefix','suffix'])$(field).addEventListener('input',()=>updateDraftAffix(field,$(field).value));
    stateStatus('Enter the local connector token and Connect.');
});
if(typeof module!=='undefined')module.exports={requestFrom,equalControls,safeResult,safeFormatted,openDraft,applyDraft,cancelDraft,updateDraftItem,updateDraftAffix,addSelectedToDraft,moveDraftItem,removeDraftItem,refresh,bibliography,unlink,changeFormat,readState,connect,backendNotice};
