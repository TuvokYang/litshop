import {nativeAngularAssetManifest} from '../package-native-owner.mjs';
import assert from 'node:assert/strict';
import test from 'node:test';
import path from 'node:path';
import {fileURLToPath} from 'node:url';
const here=path.dirname(fileURLToPath(import.meta.url));
const assistant=path.resolve(here,'../dist-owners/native-reader-assistant-owner/browser');
test('actual dedicated reading assistant AOT has closed separate manifest',()=>{
  const manifest=nativeAngularAssetManifest(assistant,'reader-assistant');
  assert(manifest.startsWith('LITSHOP-WEBVIEW-ANGULAR-READER-ASSISTANT-ASSETS-V1\n'));
  for(const name of ['assistant.html','main.js','styles.css','icons/stop.svg','icons/send.svg'])assert(manifest.includes(' '+name+'\n'));
  assert(!manifest.includes(' browser.html\n'));assert(!manifest.includes(' settings.html\n'));
  assert.throws(()=>nativeAngularAssetManifest(assistant,'workbench'));
  assert.throws(()=>nativeAngularAssetManifest(assistant,'settings'));
});
