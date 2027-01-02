// The two intentionally private, real-ACP acceptance listeners ship their
// own isolated Angular entries; never load a normal or native owner here.
import path from 'node:path';
import {lstat,readFile} from 'node:fs/promises';
import {plainPath} from './asset-path';
import {collectAngularOwnerAssets} from '../../../ui/webview/angular/owner-assets.mjs';
export async function loadAngularFixtureAssets(root:string,kind:'synthetic'|'independent'){
 const payload=collectAngularOwnerAssets(root),entry=kind+'-agent.html';
 const file=await plainPath(path.join(root,entry),'file'),stat=await lstat(file),bytes=await readFile(file);
 if(stat.size<=0||stat.size>1024*1024||bytes.length!==stat.size||[...payload.values()].reduce((n,b)=>n+b.length,bytes.length)>8*1024*1024)throw Error('Fixture asset bound exceeded');
 const html=bytes.toString('utf8');
 if(!html.includes('非真实模型')||!html.includes('src="main.js"')||html.includes('lit-browser-workbench')||html.includes('read-only-library-preview')||
   (kind==='synthetic'?!html.includes('<lit-synthetic-fixture-owner>'):!html.includes('<main id="workspace"></main>')))throw Error('Unexpected Angular fixture entry');
 const assets=new Map<string,{bytes:Buffer;type:string}>();
 for(const [name,bytes] of payload)assets.set('/'+name,{bytes,type:name.endsWith('.js')?'text/javascript; charset=utf-8':name.endsWith('.css')?'text/css; charset=utf-8':'image/svg+xml'});
 const page={bytes,type:'text/html; charset=utf-8'};
 assets.set('/'+entry,page);assets.set('/',page);
 return assets;
}
