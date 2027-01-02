// Build-side asset witness for private Wry Angular owner. No runtime file
// resolution or origin relaxation. Output is a deterministic SHA manifest.
import {collectAngularOwnerAssets} from './owner-assets.mjs';
import {lstatSync,readFileSync,realpathSync} from 'node:fs';
import {createHash} from 'node:crypto';
import path from 'node:path';
import {fileURLToPath} from 'node:url';
import ts from 'typescript';
import {parse} from 'parse5';

const chunk=/^chunk-[A-Z0-9]{8}\.js$/;
function exactModuleGraph(files){
 const seen=new Set(),pending=['main.js'];
 while(pending.length){
  const name=pending.pop();
  if(seen.has(name))continue;
  const content=files.get(name);if(!content)throw Error('Missing native Angular module');
  seen.add(name);
  const ast=ts.createSourceFile(name,content.toString('utf8'),ts.ScriptTarget.ES2022,true,ts.ScriptKind.JS);
  if(ast.parseDiagnostics.length)throw Error('Invalid native Angular JavaScript');
  const add=specifier=>{
   if(!specifier||!ts.isStringLiteral(specifier)||!specifier.text.startsWith('./')||!chunk.test(specifier.text.slice(2)))throw Error('Unapproved native Angular import');
   pending.push(specifier.text.slice(2));
  };
  function visit(node){
   if((ts.isImportDeclaration(node)||ts.isExportDeclaration(node))&&node.moduleSpecifier)add(node.moduleSpecifier);
   if(ts.isCallExpression(node)&&node.expression.kind===ts.SyntaxKind.ImportKeyword){
    if(node.arguments.length!==1)throw Error('Unapproved native Angular import options');
    add(node.arguments[0]);
   }
   ts.forEachChild(node,visit);
  }
  visit(ast);
 }
 for(const name of files.keys())if(name.endsWith('.js')&&!seen.has(name))throw Error('Unreachable native Angular JS');
 return seen;
}
function verifyHtml(html,modules,owner){
 const scripts=[],styles=[],preloads=[];let mounts=0;let settingsMounts=0;let assistantMounts=0;let archivedMounts=0;let addMounts=0;
 function walk(node){
  const attrs=new Map((node.attrs??[]).map(a=>[a.name,a.value]));
  if([...attrs.keys()].some(k=>/^on/i.test(k)))throw Error('Inline native event handler');
  if(['base','iframe','frame','object','embed','form'].includes(node.tagName))throw Error('Unapproved native entry element');
  if(node.tagName==='main'&&attrs.get('id')==='workspace'){mounts++;if(attrs.get('data-litshop-owner')==='archived-task')archivedMounts++;}
  if(node.tagName==='lit-native-settings-window')settingsMounts++;
  if(node.tagName==='lit-native-reader-assistant')assistantMounts++;
  if(node.tagName==='lit-native-add-agent-form')addMounts++;
  if(node.tagName==='script'){
   if(attrs.get('type')!=='module'||attrs.get('src')!=='main.js'||(node.childNodes??[]).some(c=>c.value?.trim()))throw Error('Unapproved native script');
   scripts.push('main.js');
  }
  if(node.tagName==='link'){
   const rel=attrs.get('rel'),href=attrs.get('href');
   if(rel==='stylesheet'&&href==='styles.css')styles.push(href);
   else if(rel==='modulepreload'&&href&&chunk.test(href)&&modules.has(href))preloads.push(href);
   else throw Error('Unapproved native link');
  }
  if(node.tagName==='meta'&&attrs.get('name')==='litshop-owner')throw Error('Preview marker in native entry');
  for(const child of node.childNodes??[])walk(child);
 }
 walk(parse(html));
 if(mounts!==1||(owner==='settings'?settingsMounts!==1:settingsMounts!==0)||(owner==='reader-assistant'?assistantMounts!==1:assistantMounts!==0)||(owner==='archived-task'?archivedMounts!==1:archivedMounts!==0)||(owner==='add-agent'?addMounts!==1:addMounts!==0)||scripts.length!==1||styles.length!==1||new Set(preloads).size!==preloads.length)throw Error('Incomplete native Angular entry');
}
export function nativeAngularAssetManifest(root,owner='workbench'){
 if(owner!=='workbench'&&owner!=='settings'&&owner!=='reader-assistant'&&owner!=='archived-task'&&owner!=='add-agent')throw Error('Invalid native asset owner');
 const entry=owner==='settings'?'settings.html':owner==='reader-assistant'?'assistant.html':owner==='archived-task'?'artifacts.html':owner==='add-agent'?'add.html':'browser.html';
 const files=collectAngularOwnerAssets(root),modules=exactModuleGraph(files);
 const file=path.join(root,entry),meta=lstatSync(file);
 if(!meta.isFile()||meta.isSymbolicLink()||realpathSync(file)!==file||meta.size<=0||meta.size>1024*1024)throw Error('Invalid native Angular entry');
 const html=readFileSync(file);if(html.length!==meta.size)throw Error('Changed native entry');
 verifyHtml(html.toString('utf8'),modules,owner);
 files.set(entry,html);
 if(files.size>160||[...files.values()].reduce((n,b)=>n+b.length,0)>8*1024*1024)throw Error('Native Angular asset bound exceeded');
 return (owner==='settings'?'LITSHOP-WEBVIEW-ANGULAR-SETTINGS-ASSETS-V1\n':owner==='reader-assistant'?'LITSHOP-WEBVIEW-ANGULAR-READER-ASSISTANT-ASSETS-V1\n':owner==='archived-task'?'LITSHOP-WEBVIEW-ANGULAR-ARCHIVED-TASK-ASSETS-V1\n':owner==='add-agent'?'LITSHOP-WEBVIEW-ANGULAR-ADD-AGENT-ASSETS-V1\n':'LITSHOP-WEBVIEW-ANGULAR-ASSETS-V1\n')+[...files].sort(([a],[b])=>a<b?-1:a>b?1:0).map(([name,bytes])=>createHash('sha256').update(bytes).digest('hex')+' '+bytes.length+' '+name).join('\n')+'\n';
}
if(process.argv[1]&&path.resolve(process.argv[1])===fileURLToPath(import.meta.url)){
 if(process.argv.length!==3&&!(process.argv.length===4&&['--settings','--reader-assistant','--archived-task','--add-agent'].includes(process.argv[3])))throw Error('Usage: node package-native-owner.mjs ABSOLUTE_AOT_DIST [--settings|--reader-assistant|--archived-task|--add-agent]');
 process.stdout.write(nativeAngularAssetManifest(process.argv[2],process.argv[3]==='--settings'?'settings':process.argv[3]==='--reader-assistant'?'reader-assistant':process.argv[3]==='--archived-task'?'archived-task':process.argv[3]==='--add-agent'?'add-agent':'workbench'));
}
