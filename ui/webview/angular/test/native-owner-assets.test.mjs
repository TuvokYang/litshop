import {nativeAngularAssetManifest} from '../package-native-owner.mjs';
import fs from 'node:fs';import path from 'node:path';import os from 'node:os';import assert from 'node:assert/strict';import test from 'node:test';
import {fileURLToPath} from 'node:url';
const here=path.dirname(fileURLToPath(import.meta.url));
const reader=path.resolve(here,'../dist-owners/native-reader-owner/browser');
const research=path.resolve(here,'../dist-owners/research-owner/browser');
test('exact native Angular reader asset receipt',()=>{
 const manifest=nativeAngularAssetManifest(reader);
 assert(manifest.startsWith('LITSHOP-WEBVIEW-ANGULAR-ASSETS-V1\n'));
 for(const name of ['browser.html','main.js','styles.css','media/agent-coordinator.svg'])assert(manifest.includes(' '+name+'\n'));
});
test('actual AOT lazy graph admits only reachable modules, exact glyphs and native entry',()=>{
 const root=fs.mkdtempSync(path.join(os.tmpdir(),'angular-native-owner-test-'));
 try{
  fs.cpSync(research,root,{recursive:true});
  fs.copyFileSync(path.join(root,'owner.html'),path.join(root,'browser.html'));
  assert(nativeAngularAssetManifest(root).includes('chunk-'));
  const main=path.join(root,'main.js'),original=fs.readFileSync(main);
  fs.appendFileSync(main,'\nimport("https://foreign.invalid/runtime.js");');assert.throws(()=>nativeAngularAssetManifest(root));fs.writeFileSync(main,original);
  fs.appendFileSync(main,'\nimport("./chunk-AAAAAAAA.js");');assert.throws(()=>nativeAngularAssetManifest(root));fs.writeFileSync(main,original);
  fs.writeFileSync(path.join(root,'chunk-AAAAAAAA.js'),'export const a=1');assert.throws(()=>nativeAngularAssetManifest(root));fs.unlinkSync(path.join(root,'chunk-AAAAAAAA.js'));
  const media=path.join(root,'media','agent-coordinator.svg'),bytes=fs.readFileSync(media);fs.appendFileSync(media,' ');assert.throws(()=>nativeAngularAssetManifest(root));fs.writeFileSync(media,bytes);
  const html=path.join(root,'browser.html'),valid=fs.readFileSync(html);fs.writeFileSync(html,valid.toString().replace('</head>','<script src="https://foreign.invalid/x.js"></script></head>'));assert.throws(()=>nativeAngularAssetManifest(root));
 }finally{fs.rmSync(root,{recursive:true,force:true});}
});

const settings=path.resolve(here,'../dist-owners/native-settings-window-owner/browser');
test('actual dedicated settings AOT has a separate closed manifest and mount',()=>{
 const manifest=nativeAngularAssetManifest(settings,'settings');
 assert(manifest.startsWith('LITSHOP-WEBVIEW-ANGULAR-SETTINGS-ASSETS-V1\n'));
 for(const name of ['settings.html','main.js','styles.css','media/agent-coordinator.svg'])assert(manifest.includes(' '+name+'\n'));
 assert(!manifest.includes(' browser.html\n'));
 assert.throws(()=>nativeAngularAssetManifest(reader,'settings'));
 assert.throws(()=>nativeAngularAssetManifest(settings,'workbench'));
 const root=fs.mkdtempSync(path.join(os.tmpdir(),'angular-settings-owner-test-'));
 try{
  fs.cpSync(settings,root,{recursive:true});
  const html=path.join(root,'settings.html');
  const valid=fs.readFileSync(html,'utf8');
  fs.writeFileSync(html,valid.replace(/<lit-native-settings-window[^>]*>/,'<lit-wrong-owner>'));
  assert.throws(()=>nativeAngularAssetManifest(root,'settings'));
  fs.writeFileSync(html,valid.replace('</head>','<base href="/"></head>'));
  assert.throws(()=>nativeAngularAssetManifest(root,'settings'));
 }finally{fs.rmSync(root,{recursive:true,force:true});}
});
