import {nativeAngularAssetManifest} from '../package-native-owner.mjs';
import assert from 'node:assert/strict';
import test from 'node:test';
import path from 'node:path';
import fs from 'node:fs';
import os from 'node:os';
import {fileURLToPath} from 'node:url';
const here=path.dirname(fileURLToPath(import.meta.url));
const archived=path.resolve(here,'../dist-owners/native-archived-task-owner/browser');
test('actual dedicated archive Angular AOT and closed manifest',()=>{
 const manifest=nativeAngularAssetManifest(archived,'archived-task');
 assert(manifest.startsWith('LITSHOP-WEBVIEW-ANGULAR-ARCHIVED-TASK-ASSETS-V1\n'));
 for(const name of ['artifacts.html','main.js','styles.css'])assert(manifest.includes(' '+name+'\n'));
 for(const name of ['browser.html','settings.html','assistant.html'])assert(!manifest.includes(' '+name+'\n'));
 for(const owner of ['workbench','settings','reader-assistant'])assert.throws(()=>nativeAngularAssetManifest(archived,owner));
 const root=fs.mkdtempSync(path.join(os.tmpdir(),'litshop-archive-aot-'));
 try{
  fs.cpSync(archived,root,{recursive:true});
  const entry=path.join(root,'artifacts.html'),valid=fs.readFileSync(entry,'utf8');
  fs.writeFileSync(entry,valid.replace('data-litshop-owner="archived-task"',''));assert.throws(()=>nativeAngularAssetManifest(root,'archived-task'));
 }finally{fs.rmSync(root,{recursive:true,force:true});}
});
