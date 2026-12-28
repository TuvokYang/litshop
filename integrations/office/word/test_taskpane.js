'use strict';const assert=require('node:assert/strict');const {requestFrom,equalControls,safeResult,safeFormatted}=require('./taskpane');
const state={document_id:'doc',revision:4,style:'ieee',locale:'en-US',clusters:{a:{id:'a',items:[{unit_id:'1'}]},b:{id:'b',items:[{unit_id:'2'}]}}};
const controls=[{id:2,tag:'lit:cite:b'},{id:1,tag:'lit:cite:a'},{id:3,tag:'lit:bibliography'}];const request=requestFrom(state,controls);assert.deepEqual(request.clusters.map(x=>x.id),['b','a']);assert.throws(()=>requestFrom(state,[...controls,{id:9,tag:'lit:cite:b'}]));assert.equal(equalControls(controls,[...controls]),true);assert.throws(()=>safeResult(request,{api_version:1,document_id:'doc',document_revision:3,clusters:request.clusters}));safeResult(request,{api_version:1,document_id:'doc',document_revision:4,clusters:request.clusters.map(c=>({...c,text:{plain:'[1]',html:'<b>[1]</b>'}})),bibliography:[]});assert.equal(safeFormatted({plain:'A & B',html:'<i>A &amp; B</i>'}),'<i>A &amp; B</i>');for(const html of ['<script>x</script>','<i onclick="x">x</i>','<span style="color:red">x</span>','<i>y</i>','<sup><sub>x</sub></sup>','<i>x'])assert.throws(()=>safeFormatted({plain:'x',html}));console.log('Word command-state fixture passed');
// Actual task-pane commands exercised against a small Office.js host double and
// local citation bridge double. The production functions are not reimplemented.
async function lifecycle(){
    if(!global.crypto)global.crypto=require('node:crypto').webcrypto;
    const pane=require('./taskpane');let settings={},controls=[],selected=null;
    const fields={token:{value:'test_token_abcdefghijklmnopqrstuvwxyz'},style:{value:'ieee'},locale:{value:'en-US'},locator:{value:'42'},label:{value:'page'},results:{selectedOptions:[{value:'unit-A'}]},status:{textContent:''}};global.document={getElementById:id=>fields[id]};
    global.Office={AsyncResultStatus:{Succeeded:'ok'},context:{document:{settings:{get:k=>settings[k],set:(k,v)=>{settings[k]=v;},saveAsync:cb=>cb({status:'ok'})}}}};
    const newControl=text=>{let control={id:controls.length+100,tag:'',title:'',text,load(){},insertHtml(html){this.text=html;},delete(keep){if(keep)this.unlinkedText=this.text;controls=controls.filter(c=>c!==this);}};controls.push(control);return control;};
    global.Word={InsertLocation:{replace:'Replace'},run:async fn=>fn({document:{body:{contentControls:{load(){},get items(){return controls;}}},getSelection(){return {parentContentControlOrNullObject:selected||{isNullObject:true,load(){}},insertText(text){return {insertContentControl(){return newControl(text);}};}};}},sync:async()=>{}})};
    global.fetch=async(path,options)=>({ok:true,json:async()=>{const r=JSON.parse(options.body);return {api_version:1,document_id:r.document_id,document_revision:r.document_revision,clusters:r.clusters.map((c,i)=>({id:c.id,text:{plain:`[${i+1}]`,html:`<b>[${i+1}]</b>`}})),bibliography:[{text:{plain:'Reference',html:'<i>Reference</i>'}}]};}});
    await pane.insert();assert.equal(controls.length,1);assert.ok(controls[0].tag.startsWith('lit:cite:'));assert.equal(controls[0].text,'<b>[1]</b>');const cid=controls[0].tag.slice(9);assert.equal(pane.readState().clusters[cid].items[0].locator,'42');
    await pane.bibliography();assert.equal(controls.length,2);assert.equal(controls[1].tag,'lit:bibliography');assert.ok(controls[1].text.includes('Reference'));
    fields.style.value='apa';await pane.changeFormat();assert.equal(pane.readState().style,'apa');
    selected=controls[0];selected.isNullObject=false;await pane.unlink();assert.equal(controls.length,1);assert.equal(selected.unlinkedText,'<b>[1]</b>');assert.equal(Object.keys(pane.readState().clusters).length,0);console.log('Word taskpane insert/bibliography/refresh/unlink mock lifecycle passed');
}
// Production Connect handler using a small DOM/Office/HTTP capability double.
async function capabilityDisplay(){
    const pane=require('./taskpane');
    const fields={token:{value:'test_token_abcdefghijklmnopqrstuvwxyz'},style:{value:'apa',replaceChildren(...x){this.options=x;}},locator:{placeholder:''},backend:{textContent:''},status:{textContent:''}};
    global.document={getElementById:id=>fields[id],createElement:tag=>({tag})};
    global.Office={context:{document:{settings:{get:()=>JSON.stringify({document_id:'d',revision:0,style:'ieee',locale:'zh-CN',clusters:{}})}}}};
    let capability={engine:'pandoc',date_intervals:true,note_styles:false,custom_locale_files:false,executable:'DO-NOT-DISPLAY'};
    global.fetch=async(path,options)=>{assert.equal(options.headers.Authorization,'Bearer test_token_abcdefghijklmnopqrstuvwxyz');return {ok:true,json:async()=>path==='/v1/status'?{api_version:1,ready:true,citation_backend:capability}:{styles:['apa','ieee']}}};
    await pane.connect();
    assert.match(fields.backend.textContent,/Local Pandoc citeproc/);assert.match(fields.backend.textContent,/Date intervals supported/);assert.match(fields.backend.textContent,/English numeric page locators/);
    assert.ok(!fields.backend.textContent.includes('DO-NOT-DISPLAY'));assert.equal(fields.locator.placeholder,'42-44');assert.equal(fields.style.value,'ieee');
    capability={engine:'native',date_intervals:false};
    await pane.connect();assert.match(fields.backend.textContent,/Native Rust/);assert.match(fields.backend.textContent,/not supported/);assert.equal(fields.locator.placeholder,'42–44');
    capability=undefined;await pane.connect();assert.match(fields.backend.textContent,/not reported/);
    console.log('Word Connect actual production handler backend/capability display passed (host double, not Word desktop)');
}

lifecycle().then(capabilityDisplay).catch(e=>{console.error(e);process.exitCode=1;});
