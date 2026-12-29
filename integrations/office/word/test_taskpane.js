'use strict';const assert=require('node:assert/strict');const {requestFrom,equalControls,safeResult,safeFormatted}=require('./taskpane');
const state={document_id:'doc',revision:4,style:'ieee',locale:'en-US',clusters:{a:{id:'a',items:[{unit_id:'1'}]},b:{id:'b',items:[{unit_id:'2'}]}}};
const controls=[{id:2,tag:'lit:cite:b'},{id:1,tag:'lit:cite:a'},{id:3,tag:'lit:bibliography'}];const request=requestFrom(state,controls);assert.deepEqual(request.clusters.map(x=>x.id),['b','a']);assert.throws(()=>requestFrom(state,[...controls,{id:9,tag:'lit:cite:b'}]));assert.equal(equalControls(controls,[...controls]),true);assert.throws(()=>safeResult(request,{api_version:1,document_id:'doc',document_revision:3,clusters:request.clusters}));safeResult(request,{api_version:1,document_id:'doc',document_revision:4,style:'ieee',locale:'en-US',clusters:request.clusters.map(c=>({...c,text:{plain:'[1]',html:'<b>[1]</b>'}})),unit_revisions:{'1':1,'2':2},bibliography:[]});const revisionResponse={api_version:1,document_id:'doc',document_revision:4,style:'ieee',locale:'en-US',clusters:request.clusters.map(c=>({...c,text:{plain:'[1]',html:'<b>[1]</b>'}})),bibliography:[]};
for(const unit_revisions of [undefined,{}, {'1':1}, {'1':1,'foreign':2}, {'1':1,'2':0}, {'1':1,'2':'2'}, {'1':1,'2':2,'foreign':3}])assert.throws(()=>safeResult(request,{...revisionResponse,unit_revisions}),/requested reference identities/);
assert.equal(safeFormatted({plain:'A & B',html:'<i>A &amp; B</i>'}),'<i>A &amp; B</i>');for(const html of ['<script>x</script>','<i onclick="x">x</i>','<span style="color:red">x</span>','<i>y</i>','<sup><sub>x</sub></sup>','<i>x'])assert.throws(()=>safeFormatted({plain:'x',html}));console.log('Word command-state fixture passed');
// Actual task-pane commands exercised against a small Office.js host double and
// local citation bridge double. The production functions are not reimplemented.
async function lifecycle(){
    if(!global.crypto)global.crypto=require('node:crypto').webcrypto;
    const pane=require('./taskpane');let settings={},controls=[],selected=null,cursor=0,nextid=100,hook=null,fail=false,requests=[],lookups=[];
    const fields={token:{value:'test_token_abcdefghijklmnopqrstuvwxyz'},style:{value:'ieee',replaceChildren(...x){this.options=x;}},backend:{textContent:''},locale:{value:'en-US'},results:{selectedOptions:[{value:'unit-A'},{value:'unit-B'}]},status:{textContent:''}};global.document={getElementById:id=>fields[id],createElement:tag=>({tag})};
    global.Office={AsyncResultStatus:{Succeeded:'ok'},context:{document:{settings:{get:k=>settings[k],set:(k,v)=>{settings[k]=v;},refreshAsync:cb=>cb({status:'ok'}),saveAsync:cb=>cb({status:'ok'})}}}};
    const empty={isNullObject:true,load(){}};
    const newControl=(text,pos)=>{let control={id:nextid++,tag:'',title:'',text,pos,isNullObject:false,load(){},parentContentControlOrNullObject:empty,getRange(){return {pos:this.pos};},insertHtml(html){this.text=html;},delete(keep){if(keep)this.unlinkedText=this.text;controls=controls.filter(c=>c!==this);}};controls.push(control);controls.sort((a,b)=>a.pos-b.pos);return control;};
    global.Word={InsertLocation:{replace:'Replace'},run:async fn=>fn({document:{body:{getRange(){return {body:true};},contentControls:{load(){},get items(){return controls;}}},getSelection(){const pos=cursor;return {pos,text:'',load(){},parentContentControlOrNullObject:selected||empty,compareLocationWith(other){return {value:other.body?'Inside':pos===other.pos?'Equal':pos<other.pos?'Before':'After'};},insertText(text){return {insertContentControl(){return newControl(text,pos);}};}};}},sync:async()=>{}})};
    global.fetch=async(path,options)=>{
        assert.equal(options.headers.Authorization,'Bearer test_token_abcdefghijklmnopqrstuvwxyz');
        if(path==='/v1/status')return {ok:true,json:async()=>({api_version:1,ready:true,item_lookup_by_id:true,citation_backend:{engine:'native'}})};
        if(path==='/v1/styles')return {ok:true,json:async()=>({styles:['apa','ieee']})};
        if(path.startsWith('/v1/items?id=')){
            const ids=new URL(path,'https://localhost').searchParams.getAll('id');lookups.push(ids);
            return {ok:true,json:async()=>({items:ids.map(id=>({id,title:'Exact '+id,revision:1})),unavailable:[]})};
        }
        assert.equal(path,'/v1/render');
        const r=JSON.parse(options.body);requests.push(r);if(hook){const f=hook;hook=null;f();}
        if(fail)return {ok:false,json:async()=>({error:'Reference unavailable'})};
        return {ok:true,json:async()=>({api_version:1,document_id:r.document_id,document_revision:r.document_revision,style:r.style,locale:r.locale,clusters:r.clusters.map((c,i)=>({id:c.id,text:{plain:`[${i+1}]`,html:`<b>[${i+1}]</b>`}})),unit_revisions:Object.fromEntries([...new Set(r.clusters.flatMap(c=>c.items.map(x=>x.unit_id)))].map(id=>[id,1])),bibliography:[...new Set(r.clusters.flatMap(c=>c.items.map(x=>x.unit_id)))].map(unit_id=>({unit_id,text:{plain:'Reference '+unit_id,html:'<i>Reference '+unit_id+'</i>'}}))})};
    };
    await pane.connect();fields.style.value='ieee';
    await pane.openDraft('new');assert.deepEqual(lookups.at(-1),['unit-A','unit-B']);pane.updateDraftItem(0,'locator','42');pane.updateDraftItem(1,'locator','7');pane.updateDraftItem(1,'label','chapter');pane.updateDraftItem(1,'purpose','author');pane.updateDraftAffix('prefix','参见 ');pane.updateDraftAffix('suffix','（综述）');await pane.applyDraft();
    assert.equal(controls.length,1);assert.ok(controls[0].tag.startsWith('lit:cite:'));assert.equal(controls[0].text,'<b>[1]</b>');const cid=controls[0].tag.slice(9),id=controls[0].id;
    assert.deepEqual(pane.readState().clusters[cid].items,[{unit_id:'unit-A',locator:'42',label:'page'},{unit_id:'unit-B',locator:'7',label:'chapter',purpose:'author'}]);assert.equal(requests.at(-1).clusters[0].prefix,'参见 ');assert.equal(requests.at(-1).clusters[0].suffix,'（综述）');
    cursor=10;await pane.bibliography();assert.equal(controls.length,2);const bid=controls[1].id;assert.equal(controls[1].tag,'lit:bibliography');assert.ok(controls[1].text.includes('Reference'));
    cursor=-10;fields.results.selectedOptions=[{value:'unit-C'}];await pane.openDraft('new');await pane.applyDraft();assert.equal(controls.length,3);assert.equal(requests.at(-1).clusters[0].items[0].unit_id,'unit-C');assert.equal(controls[1].id,id);
    selected=controls[1];await pane.openDraft('edit');assert.deepEqual(lookups.at(-1),['unit-A','unit-B']);pane.moveDraftItem(1,-1);pane.updateDraftItem(0,'locator','8');pane.removeDraftItem(1);fields.results.selectedOptions=[{value:'unit-D'}];await pane.addSelectedToDraft();await pane.applyDraft();
    assert.equal(controls.length,3);assert.equal(controls[1].id,id);assert.equal(controls[1].tag,'lit:cite:'+cid);assert.equal(controls[2].id,bid);assert.equal(pane.readState().clusters[cid].items[0].unit_id,'unit-B');assert.equal(pane.readState().clusters[cid].items[0].locator,'8');assert.equal(pane.readState().clusters[cid].items[1].unit_id,'unit-D');assert.equal(pane.readState().clusters[cid].prefix,'参见 ');assert.equal(pane.readState().clusters[cid].suffix,'（综述）');
    const stable=[...controls.map(c=>[c.id,c.tag])];await pane.refresh();await pane.refresh();assert.deepEqual(controls.map(c=>[c.id,c.tag]),stable);
    await pane.openDraft('edit');let before=JSON.stringify(settings),old=controls.map(c=>c.text);fail=true;await assert.rejects(pane.applyDraft(),/unavailable/);fail=false;assert.equal(JSON.stringify(settings),before);assert.deepEqual(controls.map(c=>c.text),old);pane.cancelDraft();
    await pane.openDraft('edit');hook=()=>{const key=Object.keys(settings)[0];const s=JSON.parse(settings[key]);s.clusters[cid].suffix='other writer';settings[key]=JSON.stringify(s);};await assert.rejects(pane.applyDraft(),/settings changed/);assert.deepEqual(controls.map(c=>c.text),old);pane.cancelDraft();
    await pane.openDraft('edit');hook=()=>{selected=controls[0];};await assert.rejects(pane.applyDraft(),/Selected citation changed/);pane.cancelDraft();selected=controls[1];
    await pane.openDraft('edit');hook=()=>{selected.text='manual change';};await assert.rejects(pane.applyDraft(),/displayed values changed/);pane.cancelDraft();
    await pane.openDraft('edit');before=JSON.stringify(settings);let calls=requests.length;pane.cancelDraft();assert.equal(JSON.stringify(settings),before);assert.equal(requests.length,calls);
    selected=null;cursor=20;before=JSON.stringify(settings);await pane.openDraft('new');hook=()=>{cursor=30;};await assert.rejects(pane.applyDraft(),/cursor changed/);assert.equal(JSON.stringify(settings),before);assert.equal(controls.length,3);pane.cancelDraft();
    fields.style.value='apa';await pane.changeFormat();assert.equal(pane.readState().style,'apa');
    selected=controls[1];const removed=selected;await pane.unlink();assert.equal(controls.length,2);assert.equal(removed.unlinkedText,'<b>[2]</b>');assert.equal(Object.keys(pane.readState().clusters).length,1);assert.equal(controls[1].id,bid);
    assert.ok(!JSON.stringify(settings).includes(fields.token.value));console.log('Word taskpane production draft/new/edit/change/reorder/refresh/bibliography/unlink and stale/failed-render fixtures passed');
}
// Production Connect handler using a small DOM/Office/HTTP capability double.
async function capabilityDisplay(){
    const pane=require('./taskpane');
    const fields={token:{value:'test_token_abcdefghijklmnopqrstuvwxyz'},style:{value:'apa',replaceChildren(...x){this.options=x;}},locator:{placeholder:''},backend:{textContent:''},status:{textContent:''}};
    global.document={getElementById:id=>fields[id],createElement:tag=>({tag})};
    global.Office={context:{document:{settings:{get:()=>JSON.stringify({document_id:'d',revision:0,style:'ieee',locale:'zh-CN',clusters:{}})}}}};
    let capability={engine:'pandoc',date_intervals:true,note_styles:false,custom_locale_files:false,executable:'DO-NOT-DISPLAY'};
    global.fetch=async(path,options)=>{assert.equal(options.headers.Authorization,'Bearer test_token_abcdefghijklmnopqrstuvwxyz');return {ok:true,json:async()=>path==='/v1/status'?{api_version:1,ready:true,citation_backend:capability}:{styles:['apa','ieee']}}};
    await assert.rejects(pane.connect(),/Native Rust citation engine not confirmed/);
    assert.match(fields.backend.textContent,/MXC sandbox/);
    assert.ok(!fields.backend.textContent.includes('DO-NOT-DISPLAY'));
    capability={engine:'native',date_intervals:false};
    await pane.connect();assert.match(fields.backend.textContent,/Native Rust/);assert.match(fields.backend.textContent,/not supported/);assert.equal(fields.locator.placeholder,'42–44');
    capability=undefined;await assert.rejects(pane.connect(),/Native Rust citation engine not confirmed/);assert.match(fields.backend.textContent,/not reported/);
    console.log('Word Connect actual production handler backend/capability display passed (host double, not Word desktop)');
}

lifecycle().then(capabilityDisplay).catch(e=>{console.error(e);process.exitCode=1;});
