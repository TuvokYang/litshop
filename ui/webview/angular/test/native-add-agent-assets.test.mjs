import {nativeAngularAssetManifest} from '../package-native-owner.mjs';
import assert from 'node:assert/strict';
import test from 'node:test';
import path from 'node:path';
import fs from 'node:fs';
import os from 'node:os';
import {fileURLToPath} from 'node:url';
const here=path.dirname(fileURLToPath(import.meta.url));
const add=path.resolve(here,'../dist-owners/native-add-agent-owner/browser');
test('actual dedicated Add Agent Angular AOT and separate exact manifest',()=>{
 const manifest=nativeAngularAssetManifest(add,'add-agent');
 assert(manifest.startsWith('LITSHOP-WEBVIEW-ANGULAR-ADD-AGENT-ASSETS-V1\n'));
 for(const name of ['add.html','main.js','styles.css','icons/document.svg','icons/folder.svg'])assert(manifest.includes(' '+name+'\n'));
 for(const name of ['browser.html','settings.html','assistant.html','artifacts.html'])assert(!manifest.includes(' '+name+'\n'));
 for(const owner of ['workbench','settings','reader-assistant','archived-task'])assert.throws(()=>nativeAngularAssetManifest(add,owner));
 const root=fs.mkdtempSync(path.join(os.tmpdir(),'litshop-add-agent-aot-'));
 try{
  fs.cpSync(add,root,{recursive:true});const entry=path.join(root,'add.html'),valid=fs.readFileSync(entry,'utf8');
  assert(valid.includes("connect-src 'none'")&&valid.includes('lit-native-add-agent-form'));
  fs.writeFileSync(entry,valid.replaceAll('lit-native-add-agent-form','lit-native-reader-assistant'));
  assert.throws(()=>nativeAngularAssetManifest(root,'add-agent'));
 }finally{fs.rmSync(root,{recursive:true,force:true});}
});
