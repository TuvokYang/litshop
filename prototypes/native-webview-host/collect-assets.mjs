
/* Build-time only: parse the actual approved emitted ESM, never execute it.
 * Output exact sorted SHA/length/name manifest to stdout. No HTTP or writes. */
import {readFileSync,lstatSync,realpathSync} from 'node:fs';
import {createHash} from 'node:crypto';
import {resolve,isAbsolute,join} from 'node:path';
import {pathToFileURL} from 'node:url';
import assert from 'node:assert/strict';

const css=["gallery.css","research.css","rich-content.css","api-statistics.css","library.css","browser.css","projected-conveyor.css","agent-settings.css"];
const icons=["icons/app-mark.svg","icons/mic.svg","icons/chain.svg","icons/send.svg","icons/code-file.svg","icons/shield.svg","icons/grid.svg","icons/info.svg","icons/folder.svg","icons/lit-unit.svg","icons/chart.svg","icons/agent-researcher.svg","icons/document.svg","icons/clock.svg","icons/more.svg","icons/at-sign.svg","icons/agent.svg","icons/add.svg","icons/agent-reviewer.svg","icons/bell.svg","icons/library.svg","icons/agent-verifier.svg","icons/agent-writer.svg","icons/quick-assistant.svg","icons/agent-coordinator.svg","icons/attachment.svg","icons/trash.svg","icons/search.svg","icons/agent-executor.svg","icons/compose.svg","icons/region.svg","icons/research.svg","icons/stop.svg","icons/list.svg","icons/close.svg","icons/highlight.svg","icons/model-add.svg","icons/check.svg","icons/chevron-right.svg","icons/refresh.svg","icons/copy.svg","icons/settings.svg","icons/chat.svg","icons/bell-off.svg","icons/chevron-down.svg","icons/note.svg","icons/pdf.svg"];
const maxFile=1024*1024, maxTotal=8*1024*1024, maxEntries=160;
const fail=msg=>{throw Error(msg)};
const plainDir=p=>{
 if(typeof p!=='string'||!isAbsolute(p)||resolve(p)!==p||realpathSync(p)!==p||!lstatSync(p).isDirectory()||lstatSync(p).isSymbolicLink())fail('Expected canonical local directory');
 return p;
};
function jsName(name){
 return /^[a-z0-9-]+\.js$/.test(name)&&
 !/(?:^|[-.])(?:synthetic|preview|fixture|test|index|demo)(?:[-.]|$)/.test(name);
}
function staticName(name){return name==='browser.html'||css.includes(name)||icons.includes(name)}
function directImports(ts,source,file){
 const ast=ts.createSourceFile(file,source,ts.ScriptTarget.ES2022,true,ts.ScriptKind.JS);
 if(ast.parseDiagnostics.length)fail('Invalid emitted JS: '+file);
 const imports=[];
 function visit(n){
  if((ts.isImportDeclaration(n)||ts.isExportDeclaration(n))&&n.moduleSpecifier){
   if(!ts.isStringLiteral(n.moduleSpecifier)||!n.moduleSpecifier.text.startsWith('./')||!jsName(n.moduleSpecifier.text.slice(2)))fail('Unapproved module import: '+file);
   imports.push(n.moduleSpecifier.text.slice(2));
  }
  if(ts.isCallExpression(n)&&n.expression.kind===ts.SyntaxKind.ImportKeyword)fail('Dynamic module import: '+file);
  ts.forEachChild(n,visit);
 }
 visit(ast);return imports;
}
function htmlAssets(parse5,html){
 const scripts=[],styles=[];
 function walk(n){
  const attrs=new Map((n.attrs??[]).map(a=>[a.name,a.value]));
  if(n.tagName==='script'){
   if(attrs.get('type')!=='module'||attrs.get('src')!=='browser.js'||(n.childNodes??[]).some(x=>x.value?.trim()))fail('Unexpected browser entry script');
   scripts.push('browser.js');
  }
  if(n.tagName==='link'){
   if(attrs.get('rel')!=='stylesheet'||!css.includes(attrs.get('href')))fail('Unexpected browser stylesheet');
   styles.push(attrs.get('href'));
  }
  if(['base','frame','iframe','object','embed'].includes(n.tagName))fail('Unexpected browser entry element');
  for(const child of n.childNodes??[])walk(child);
 }
 walk(parse5.parse(html));
 if(scripts.length!==1||styles.length!==css.length||new Set(styles).size!==css.length)fail('Incomplete browser entry dependencies');
 return scripts[0];
}
function cssAssets(source,name){
 if(/@import\b/i.test(source))fail('Unreviewed CSS import: '+name);
 const expected=[...source.matchAll(/\burl\s*\(/gi)].length;
 const urls=[...source.matchAll(/\burl\s*\(\s*(?:"([^"]*)"|'([^']*)'|([^\s)]+))\s*\)/gi)];
 if(urls.length!==expected)fail('Unreviewed CSS URL form: '+name);
 for(const m of urls){const url=m[1]??m[2]??m[3];
  if(!icons.includes(url)&&!(url.startsWith('data:image/svg+xml,')&&url.length<=4096)&&!url.startsWith('data:image/png;base64,'))fail('Unapproved CSS resource: '+name);
 }
}
function argumentTests(ts,parse5){
 assert.deepEqual(directImports(ts,"import './browser-host.js'; export {x} from './workbench-menu.js';","test.js"),["browser-host.js","workbench-menu.js"]);
 for(const bad of ["import 'https://example.invalid/x.js'","import '../outside.js'","import './synthetic-agent-preview.js'","import './native-research-index.js'","import './demo.js'","import('./browser-host.js')"])assert.throws(()=>directImports(ts,bad,"test.js"));
 assert.throws(()=>htmlAssets(parse5,'<script type="module" src="preview.js"></script>'));
 assert.throws(()=>cssAssets("x{background:url('https://example.invalid/x.png')}","test.css"));
 cssAssets("x{mask-image:url('icons/agent-writer.svg')}","test.css");
}
const [distArg,webviewArg,...args]=process.argv.slice(2);
if(args.length>1||(args.length===1&&args[0]!=='--self-test'))fail('Usage: node collect-assets.mjs <canonical-dist> <canonical-webview-source> [--self-test]');
const dist=plainDir(distArg),webview=plainDir(webviewArg);
// Explicit actual existing source build's locked parser packages, not a CDN,
// downloaded parser, dynamic source module execution or runtime dependency.
const ts=(await import(pathToFileURL(join(webview,'node_modules/typescript/lib/typescript.js')).href)).default;
const parse5=await import(pathToFileURL(join(webview,'node_modules/parse5/dist/index.js')).href);
if(args[0]==='--self-test'){argumentTests(ts,parse5);console.error('Asset collector: 10 negative/positive assertions passed');}
const files=new Map();let total=0;
function member(name){
 if(files.has(name))return files.get(name).bytes;
 if(!staticName(name)&&!jsName(name))fail('Unapproved asset name');
 if(files.size>=maxEntries)fail('Asset count bound');
 const file=join(dist,name),st=lstatSync(file);
 if(!st.isFile()||st.isSymbolicLink()||realpathSync(file)!==file||st.size>maxFile)fail('Non-plain or oversized asset: '+name);
 const bytes=readFileSync(file);
 if(bytes.length!==st.size||(total+=bytes.length)>maxTotal)fail('Asset changed or aggregate bound');
 files.set(name,{bytes,hash:createHash('sha256').update(bytes).digest('hex')});return bytes;
}
const entry=htmlAssets(parse5,member('browser.html').toString('utf8'));
for(const name of css)cssAssets(member(name).toString('utf8'),name);
// Dynamic glyph selection in canonical browser and shared presentation
// components uses this exact checked-in catalog, so package the 47 list
// members (and never enumerate arbitrary extra SVG files).
for(const name of icons)member(name);
const seen=new Set(),stack=[entry];
while(stack.length){const name=stack.pop();if(seen.has(name))continue;
 seen.add(name);for(const dependency of directImports(ts,member(name).toString('utf8'),name))stack.push(dependency);
}
const names=[...files.keys()].sort();
process.stdout.write('LITSHOP-WEBVIEW-ASSETS-V1\n'+names.map(name=>{
 const f=files.get(name);return f.hash+' '+f.bytes.length+' '+name;
}).join('\n')+'\n');
console.error('Approved browser closure:',seen.size,'JS,',css.length,'CSS,',icons.length,'SVG, 1 HTML;',total,'bytes');
