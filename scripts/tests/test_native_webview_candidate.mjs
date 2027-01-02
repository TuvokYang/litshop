import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdirSync,mkdtempSync,writeFileSync,realpathSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import path from 'node:path';
import {fileURLToPath} from 'node:url';
import {parseArgs,validatePlatform,planCandidate,cargoEnvironment,checkDirectDependencies,reviewedRuntimeCache} from '../build-native-webview-candidate.mjs';

const root=path.resolve('fixture-checkout'),candidate=path.join(root,'target','native-webview-candidate-fixture');
const cli=fileURLToPath(new URL('../build-native-webview-candidate.mjs',import.meta.url));
test('explicit mode, build profile, no arbitrary flags or duplicate mode',()=>{
 assert.deepEqual(parseArgs(['--prepare-only']),{mode:'prepare-only'});
 assert.deepEqual(parseArgs(['--build']),{mode:'build',profile:'release'});
 assert.deepEqual(parseArgs(['--debug','--build']),{mode:'build',profile:'debug'});
 assert.deepEqual(parseArgs(['--build','--release']),{mode:'build',profile:'release'});
 assert.deepEqual(parseArgs(['--help']),{mode:'help'});
 for(const args of [[],['--help','--build'],['--build','--prepare-only'],['--build','--build'],['--build','--debug','--release'],['--prepare-only','--debug'],['--target-dir','/any'],['--build','--features','other']])assert.throws(()=>parseArgs(args));
});
test('native Windows x64 build only, prepare-only platform-independent',()=>{
 assert.doesNotThrow(()=>validatePlatform('prepare-only','linux','x64'));
 assert.doesNotThrow(()=>validatePlatform('build','win32','x64'));
 assert.throws(()=>validatePlatform('build','linux','x64'),/prepare-only/);
 assert.throws(()=>validatePlatform('build','win32','arm64'),/Windows x64/);
});
test('fixed five AOT owners, distinct UTF-8 closure manifests, no cargo in preparation plan',()=>{
 const plan=planCandidate(root,candidate,parseArgs(['--prepare-only']),'node-fixture');
 assert.equal(plan.node,'node-fixture');assert.equal(plan.cargoArgs,undefined);assert.equal(plan.checker,undefined);
 assert.deepEqual(plan.owners.map(x=>x.configuration),['production,native-workbench-owner','production,native-settings-window-owner','production,native-archived-task-owner','production,native-reader-assistant-owner','production,native-add-agent-owner']);
 assert.deepEqual(plan.owners.map(x=>x.manifestArgs.at(-1)),[path.join(plan.owners[0].output,'browser'),'--settings','--archived-task','--reader-assistant','--add-agent']);
 assert.equal(new Set(plan.owners.map(x=>x.manifest)).size,5);
 for(const owner of plan.owners){assert(owner.dist.startsWith(candidate+path.sep));assert(owner.manifest.startsWith(candidate+path.sep));assert.equal(owner.buildArgs.at(-1),owner.output);}
 assert.equal(Object.keys(plan.env).length,10);assert.equal(plan.env.LITSHOP_APPROVED_WEBVIEW_DIST,plan.owners[0].dist);
 assert.equal(plan.env.LITSHOP_APPROVED_SETTINGS_MANIFEST,plan.owners[1].manifest);
 assert.equal(plan.env.LITSHOP_APPROVED_ARCHIVED_TASK_MANIFEST,plan.owners[2].manifest);
 assert.equal(plan.env.LITSHOP_APPROVED_READER_ASSISTANT_MANIFEST,plan.owners[3].manifest);
 assert.equal(plan.env.LITSHOP_APPROVED_ADD_AGENT_MANIFEST,plan.owners[4].manifest);
});
test('exact existing Cargo feature with isolated target, both locked/offline controls and no ambient stale manifests',()=>{
 for(const profile of ['debug','release']){
  const plan=planCandidate(root,candidate,parseArgs(['--build','--'+profile]));
  assert.deepEqual(plan.cargoArgs,['build','--locked','--offline','--target','x86_64-pc-windows-msvc','--target-dir',path.join(candidate,'cargo-target'),'-p','litshop','-p','litshop-gui','--features','litshop-gui/native-webview-host',...(profile==='release'?['--release']:[])]);
  assert.equal(plan.profileDir,path.join(candidate,'cargo-target','x86_64-pc-windows-msvc',profile));
  const env=cargoEnvironment({LITSHOP_APPROVED_WEBVIEW_DIST:'stale',CARGO_TARGET_DIR:'wrong',LIT_NATIVE_RUNTIME_OFFLINE:'0',PATH:'existing'},plan);
  assert.equal(env.LITSHOP_APPROVED_WEBVIEW_DIST,plan.owners[0].dist);assert.equal(env.CARGO_TARGET_DIR,plan.cargoTarget);
  assert.equal(env.CARGO_NET_OFFLINE,'true');assert.equal(env.LIT_NATIVE_RUNTIME_OFFLINE,'1');assert.equal(env.PATH,'existing');
 }
});
test('artifact acceptance feature requires explicit debug and is never inferred from normal build',()=>{
 assert.deepEqual(parseArgs(['--build','--debug','--artifact-test']),{mode:'build',profile:'debug',artifactTest:true});
 for(const a of [['--artifact-test'],['--prepare-only','--artifact-test'],['--build','--artifact-test'],['--build','--release','--artifact-test'],['--build','--debug','--artifact-test','--artifact-test']])assert.throws(()=>parseArgs(a));
 const debug=planCandidate(root,candidate,parseArgs(['--build','--debug','--artifact-test']));
 assert.equal(debug.cargoArgs[debug.cargoArgs.indexOf('--features')+1],'litshop-gui/native-webview-host,litshop-gui/native-artifact-owner-test');
 assert(!debug.cargoArgs.includes('--release'));
 for(const a of [['--build','--debug'],['--build','--release']])assert.equal(planCandidate(root,candidate,parseArgs(a)).features,'litshop-gui/native-webview-host');
 assert.throws(()=>planCandidate(root,candidate,{mode:'build',profile:'release',artifactTest:true}));
});
test('direct dependency validator rejects missing, stale, or inconsistent lock without installing',()=>{
 const dir=realpathSync(mkdtempSync(path.join(tmpdir(),'litshop-native-deps-test-')));
 const put=(file,value)=>writeFileSync(path.join(dir,file),JSON.stringify(value));
 const declared={dependencies:{fixture:'1.2.3'},devDependencies:{}};
 put('package.json',declared);put('package-lock.json',{packages:{'':declared,'node_modules/fixture':{version:'1.2.3'}}});
 assert.throws(()=>checkDirectDependencies(dir),/Missing locked/);
 mkdirSync(path.join(dir,'node_modules','fixture'),{recursive:true});put('node_modules/fixture/package.json',{version:'2.0.0'});
 assert.throws(()=>checkDirectDependencies(dir),/differs from lock/);
 put('node_modules/fixture/package.json',{version:'1.2.3'});assert.doesNotThrow(()=>checkDirectDependencies(dir));
 put('package-lock.json',{packages:{'':declared,'node_modules/fixture':{version:'2.0.0'}}});assert.throws(()=>checkDirectDependencies(dir),/package and lock differ/);
});
test('offline cache must exist, rejects local DLL overrides or skip; actual archive integrity remains Cargo-owned',()=>{
 const dir=realpathSync(mkdtempSync(path.join(tmpdir(),'litshop-native-cache-test-')));
 for(const env of [{LIT_NATIVE_RUNTIME_CACHE:'relative'},{LIT_NATIVE_RUNTIME_SKIP:'1'},{LIT_PDFIUM_PATH:'override'},{LIT_MPV_PATH:'override'}])assert.throws(()=>reviewedRuntimeCache(dir,env));
 assert.throws(()=>reviewedRuntimeCache(dir,{LIT_NATIVE_RUNTIME_CACHE:dir}),/Both pinned/);
 // This tests path and preflight presence only. It is not a genuine native
 // runtime fixture and is never passed to Cargo.
 writeFileSync(path.join(dir,'pdfium-win-x64-8179.tgz'),'presence test');
 writeFileSync(path.join(dir,'libmpv-v0.42.0-x86_64-w64-mingw32-lgpl.zip'),'presence test');
 assert.equal(reviewedRuntimeCache(dir,{LIT_NATIVE_RUNTIME_CACHE:dir}),dir);
});
test('actual CLI help and malformed args exit before preparing or launching anything',()=>{
 let r=spawnSync(process.execPath,[cli,'--help'],{encoding:'utf8'});assert.equal(r.status,0);assert.match(r.stdout,/--prepare-only/);
 for(const args of [[],['--prepare-only','--release'],['--build','--feature'],['--build','--artifact-test'],['--prepare-only','--artifact-test']]){r=spawnSync(process.execPath,[cli,...args],{encoding:'utf8'});assert.equal(r.status,1);assert.match(r.stderr,/Native WebView candidate/);}
 if(process.platform!=='win32'||process.arch!=='x64'){r=spawnSync(process.execPath,[cli,'--build'],{encoding:'utf8'});assert.equal(r.status,1);assert.match(r.stderr,/Windows x64 MSVC/);}
});
