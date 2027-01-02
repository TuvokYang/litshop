import fs from 'node:fs';import path from 'node:path';import {fileURLToPath} from 'node:url';
import test from 'node:test';import assert from 'node:assert/strict';import ts from 'typescript';
const here=path.dirname(fileURLToPath(import.meta.url)),angular=path.resolve(here,'../src'),legacy=path.resolve(here,'../../src'),vscode=path.resolve(here,'../../../../app/vscode/src');
const legacyRenderers=new Set(['index.ts','browser.ts','browser-menubar.ts','composer-popup.ts','research-view.ts','research-board-shell.ts','research-board-graph.ts','research-board-events.ts','research-task-history.ts','research-evidence-dialog.ts','research-graph-records.ts','task-card-hover.ts','projected-conveyor.ts','projected-scrollbar.ts','rich-content.ts','api-statistics.ts','artifact-tab-panel.ts','handoff-card.ts','library-index.ts','library-view.ts','library-preview.ts','agent-settings-index.ts','agent-settings-view.ts','native-independent-index.ts','native-research-index.ts','independent-chat-view.ts','quick-assistant-view.ts','quick-assistant-history-index.ts','native-agent-settings-owner.ts','native-workbench.ts','preview.ts','synthetic-agent-preview.ts','independent-agent-preview.ts']);
function sources(directory){
 return fs.readdirSync(directory,{withFileTypes:true}).flatMap(entry=>entry.isDirectory()?(entry.name==='generated'?[]:sources(path.join(directory,entry.name))):entry.name.endsWith('.ts')&&!/\.(?:spec|test|d)\.ts$/.test(entry.name)?[path.join(directory,entry.name)]:[]);
}
function resolve(file,importName){
 if(!importName.startsWith('.'))return;
 const base=path.resolve(path.dirname(file),importName),candidates=[base,base.replace(/\.js$/,'.ts'),base+'.ts',path.join(base,'index.ts')];
 return candidates.find(p=>p.endsWith('.ts')&&fs.existsSync(p)&&fs.statSync(p).isFile());
}
test('Angular and VS Code production dependency graph never imports legacy DOM renderer, even for types',()=>{
 const pending=[...sources(angular),...sources(vscode)],seen=new Set(),violations=[];
 while(pending.length){const file=pending.pop();if(seen.has(file))continue;seen.add(file);
  if(path.dirname(file)===legacy&&legacyRenderers.has(path.basename(file))||file.startsWith(path.join(legacy,'legacy-test')+path.sep))violations.push(path.relative(legacy,file));
  const ast=ts.createSourceFile(file,fs.readFileSync(file,'utf8'),ts.ScriptTarget.ESNext,true);
  function visit(n){
   const spec=(ts.isImportDeclaration(n)||ts.isExportDeclaration(n))?n.moduleSpecifier
    :ts.isCallExpression(n)&&n.expression.kind===ts.SyntaxKind.ImportKeyword?n.arguments[0]
    :ts.isImportTypeNode(n)&&ts.isLiteralTypeNode(n.argument)?n.argument.literal
    :ts.isImportEqualsDeclaration(n)&&ts.isExternalModuleReference(n.moduleReference)?n.moduleReference.expression
    :undefined;
   if(spec&&ts.isStringLiteral(spec)){const next=resolve(file,spec.text);if(next)pending.push(next);}
   ts.forEachChild(n,visit);
  }
  visit(ast);
 }
 assert.deepEqual(violations,[]);
 assert(seen.size>150,'Test must actually inspect Angular, VS Code and shared contract modules');
 assert(seen.has(path.join(vscode,'native_research_read_facade.ts')));
});
