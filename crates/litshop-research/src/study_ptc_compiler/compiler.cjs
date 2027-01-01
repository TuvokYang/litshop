// Litshop-owned driver; stdin is untrusted data, never evaluated. No tsconfig,
// project resolution, npm plugins, automatic typings or workspace module paths.
'use strict';
const fs = require('node:fs');
const path = require('node:path');
const crypto = require('node:crypto');
const Module = require('node:module');
const dir = process.argv[1];
const pins = {
  'typescript.js':'0fba5508ecbe50cd00a45f132a76582fb22a4ec55769fd3d794fd0e026f9fb67',
  'lib.es5.d.ts':'e41c290ef7dd7dab3493e6cbe5909e0148edf4a8dad0271be08edec368a0f7b9',
  'lib.es2015.promise.d.ts':'0dc1e7ceda9b8b9b455c3a2d67b0412feab00bd2f66656cd8850e8831b08b537',
  'lib.decorators.d.ts':'8e7f8264d0fb4c5339605a15daadb037bf238c10b654bb3eee14208f860a32ea',
  'lib.decorators.legacy.d.ts':'782dec38049b92d4e85c1585fbea5474a219c6984a35b004963b00beb1aab538'
};
function checked(name) {
  const file = path.join(dir,name), stat = fs.statSync(file);
  if (!stat.isFile() || stat.size > 10*1024*1024) throw Error('compiler unavailable');
  const bytes = fs.readFileSync(file);
  if (crypto.createHash('sha256').update(bytes).digest('hex') !== pins[name]) throw Error('compiler unavailable');
  return bytes.toString('utf8');
}
function check(source) {
  const tsModule = new Module('litshop-pinned-typescript');
  tsModule.paths = [];
  // These bytes were hash-verified, not subsequently reopened by require().
  tsModule._compile(checked('typescript.js'), path.join(dir,'typescript.js'));
  const ts = tsModule.exports;
  if (ts.version !== '5.7.3') throw Error('compiler unavailable');
  const files = new Map();
  for (const name of Object.keys(pins).filter(k=>k.endsWith('.d.ts'))) files.set(name,checked(name));
  files.set('context.d.ts','interface ToolContext { call<T=unknown>(name:string,args:unknown):Promise<T>; }');
  files.set('index.ts',source);
  const options = {target:ts.ScriptTarget.ES2020,module:ts.ModuleKind.CommonJS,
    strict:true,noEmitOnError:true,types:[],noLib:true,noResolve:true,
    removeComments:true,sourceMap:false,declaration:false};
  let js=null;
  const host={getSourceFile(name,target){const s=files.get(name);return s===undefined?undefined:ts.createSourceFile(name,s,target,true);},
    writeFile(name,data){if(name==='index.js') js=data;},getDefaultLibFileName:()=>'',
    getCurrentDirectory:()=>'',getDirectories:()=>[],directoryExists:()=>false,
    fileExists:n=>files.has(n),readFile:n=>files.get(n),getCanonicalFileName:n=>n,
    useCaseSensitiveFileNames:()=>true,getNewLine:()=>'\n'};
  const program=ts.createProgram([...files.keys()],options,host);
  const sourceFile=program.getSourceFile('index.ts');
  const diagnostics=ts.getPreEmitDiagnostics(program);
  const issues=diagnostics.slice(0,20).map(d=>{
    const p=d.file===sourceFile&&d.start!==undefined?sourceFile.getLineAndCharacterOfPosition(d.start):{line:0,character:0};
    return {code:'TS'+d.code,line:p.line+1,column:p.character+1};
  });
  // Require a concrete named entry point rather than a type-only declaration.
  const found=sourceFile.statements.some(s=>ts.isFunctionDeclaration(s)&&s.name?.text==='run'&&s.body&&s.parameters.length===2
    &&s.modifiers?.some(m=>m.kind===ts.SyntaxKind.ExportKeyword)&&!s.modifiers?.some(m=>m.kind===ts.SyntaxKind.DefaultKeyword));
  if(/@ts-(?:nocheck|ignore|expect-error)\b/i.test(source)&&issues.length<20) issues.push({code:'TS_DIRECTIVE',line:1,column:1});
  if(!found&&issues.length<20) issues.push({code:'ENTRY',line:1,column:1});
  if(!issues.length) {
    const emit=program.emit(); if(emit.emitSkipped||js===null) throw Error('compiler failed');
  }
  return {compiler:'ts-5.7.3',issues,output:issues.length?null:Buffer.from(js).toString('base64')};
}
try { process.stdout.write(JSON.stringify(check(fs.readFileSync(0,'utf8')))); }
catch { process.exitCode=3; }
