import { test } from 'node:test';
import assert from 'node:assert/strict';
import { productionWebviewHtml } from '../src/webview_security';
const template='<!doctype html><html><head><meta http-equiv="Content-Security-Policy" content="default-src \'none\';"><title>Litshop</title><link rel="stylesheet" href="gallery.css"><link rel="stylesheet" href="research.css"></head><body><main id="workspace"></main><script type="module" src="index.js"></script></body></html>';
const base={cspSource:'https://*.vscode-cdn.net',scriptUri:'https://webview.vscode-cdn.net/assets/index.js',styles:{'gallery.css':'https://webview.vscode-cdn.net/assets/gallery.css','research.css':'https://webview.vscode-cdn.net/assets/research.css'},nonce:'syntheticNonceForTest12'};
test('shared production document keeps component mount, has nonce local-module CSP, no network or inline scripts',()=>{
  const page=productionWebviewHtml(template,base);
  assert.match(page,/Content-Security-Policy/);
  assert.match(page,/connect-src &#39;none&#39;/);
  assert.match(page,/script-src https:\/\/\*\.vscode-cdn\.net &#39;nonce-syntheticNonceForTest12&#39;/);
  assert.match(page,/<main id="workspace"><\/main>/);
  assert.match(page,/<script type="module" nonce="syntheticNonceForTest12" src="https:\/\/webview.vscode-cdn.net\/assets\/index.js"><\/script>/);
  // Styles need inline custom properties and dynamic input sizing. Scripts do not.
  assert.match(page,/style-src https:\/\/\*\.vscode-cdn\.net &#39;unsafe-inline&#39;/);
  assert(!/script-src[^;]+unsafe-(?:inline|eval)/.test(page));
  assert(!page.includes('command:'));
});
test('reject injected CSP, nonce, fixture, scripts and external resource references',()=>{
  for(const invalid of [{cspSource:"https://host; script-src *"},{nonce:"bad'nonce"}]){
    assert.throws(()=>productionWebviewHtml(template,{...base,...invalid}));
  }
  for(const invalid of [template.replace('index.js','preview.js'),template.replace('</body>','<script>alert(1)</script></body>'),template.replace('research.css','https://evil.test/x.css'),template.replace('<main id="workspace">','<main id="workspace" onclick="alert(1)">')])assert.throws(()=>productionWebviewHtml(invalid,base));
  const page=productionWebviewHtml(template,{...base,scriptUri:'https://host/assets?a="x"&b=<x>'});
  assert.match(page,/a=&quot;x&quot;&amp;b=&lt;x&gt;/);assert(!page.includes('a="x"'));
});

import { SharedResearchBridge, type ResearchClear } from '../src/shared_research_bridge';
test('unavailable read-only task bridge responds only to exact ready; all intents are denied',()=>{
  const sent:ResearchClear[]=[];const bridge=new SharedResearchBridge(m=>sent.push(m));
  bridge.clear();assert.equal(sent.length,0);
  for(const malformed of [null,{type:'research.ready'},{version:2,type:'research.ready'},{version:1,type:'research.ready',command:'send'},{version:1,type:'research.intent',command:'send'}])assert(!bridge.receive(malformed));
  assert(bridge.receive({version:1,type:'research.ready'}));assert.deepEqual(sent,[{version:1,type:'research.clear'}]);
  assert(!bridge.receive({version:1,type:'research.ready'}));assert(!bridge.receive({version:1,type:'research.intent',command:'delete'}));
  bridge.clear();assert.equal(sent.length,2);
  bridge.dispose();bridge.clear();assert.equal(sent.length,2);
});

import {readFile,readdir} from 'node:fs/promises';
import path from 'node:path';
test('actual packaged shared production component is loaded; fixture and separate visual are absent',async()=>{
  const root=path.join(__dirname,'webview');
  const assets=await readdir(root);
  assert.deepEqual(assets.sort(),['contracts.js','gallery.css','icons','index.html','index.js','research-view.js','research.css']);
  const real=await readFile(path.join(root,'index.html'),'utf8');
  assert(!real.includes('preview.js'));
  const rendered=productionWebviewHtml(real,base);
  assert.match(rendered,/<main id="workspace"><\/main>/);
  assert(!rendered.includes('preview.js'));
  const script=await readFile(path.join(root,'index.js'),'utf8');
  assert.match(script,/research\.ready/);assert.match(script,/ResearchView/);
  assert(!script.includes('preview.js'));
  const icons=await readdir(path.join(root,'icons'));
  assert(icons.some(name=>name.endsWith('.svg')));
});
