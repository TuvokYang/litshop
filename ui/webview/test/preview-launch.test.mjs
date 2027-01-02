import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp,mkdir,writeFile,readFile,rm,realpath } from 'node:fs/promises';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import { preparePreviewLaunch } from '../preview.mjs';

const preview=fileURLToPath(new URL('../preview.mjs',import.meta.url));
const legacy=fileURLToPath(new URL('../serve.mjs',import.meta.url));
async function fixture(run){
 const tmp=await realpath(await mkdtemp(path.join(tmpdir(),'litshop-preview-launch-test-')));
 try{
  const root=path.join(tmp,'fixture'),daemon=path.join(tmp,'reviewed-daemon');
  await mkdir(path.join(root,'library'),{recursive:true});await writeFile(daemon,'not executed by preflight');
  await writeFile(path.join(root,'.litshop-preview.json'),'{"version":1,"purpose":"litshop-dev-preview"}');
  await run({LITSHOP_PREVIEW_DAEMON:daemon,LITSHOP_PREVIEW_ROOT:root}, root);
 }finally{await rm(tmp,{recursive:true,force:true});}
}
test('ordinary preview preflight requires explicit canonical marked fixture and real daemon path',async()=>{
 await assert.rejects(preparePreviewLaunch([],{}));
 await fixture(async(env,root)=>{
  const launch=await preparePreviewLaunch([],env);
  assert.equal(launch.env.PORT,'4174');assert.equal(launch.env.HOST,'127.0.0.1');assert.equal(launch.env.LITSHOP_PREVIEW_ANGULAR,'1');
  assert(launch.cwd.endsWith(path.join('app','browser-preview')));
  assert.deepEqual(launch.buildArgs,[path.join(launch.cwd,'build.mjs')]);
  assert.deepEqual(launch.serverArgs,[path.join(launch.cwd,'dist/server.cjs'),'--host','127.0.0.1','--port','4174','--strictPort']);
  assert.equal(launch.env.LITSHOP_PREVIEW_ROOT,root);
  assert.equal(launch.env.LITSHOP_PREVIEW_INDEPENDENT_CHATS,undefined); // no extra execution/write opt-in
  await assert.rejects(preparePreviewLaunch([],{...env,LITSHOP_PREVIEW_ROOT:root+path.sep+'..'+path.sep+'fixture'}));
  await writeFile(path.join(root,'.litshop-preview.json'),'{"version":1,"purpose":"ordinary-library"}');
  await assert.rejects(preparePreviewLaunch([],env));
 });
});
test('local explicit port is allowed, public host, conflicting/invalid ports and legacy renderer switch denied before build',async()=>{
 await fixture(async(env)=>{
  const a=await preparePreviewLaunch(['--port','4180'],env);
  assert.equal(a.env.PORT,'4180');
  const b=await preparePreviewLaunch(['--host','127.0.0.1','--port','4180','--strictPort'],{...env,PORT:'4180'});
  assert.equal(b.env.PORT,'4180');
  for(const [args,other] of [
   [['--host','0.0.0.0'],{}],[[],{HOST:'0.0.0.0'}],
   [['--port','4180'],{PORT:'4174'}],[['--port','0'],{}],
   [[],{PORT:'65536'}],[['--legacy'],{}],[[],{LITSHOP_PREVIEW_ANGULAR:'0'}],
   [['--port','4174','--port','4180'],{}],
  ])await assert.rejects(preparePreviewLaunch(args,{...env,...other}));
 });
});
test('actual CLI refuses missing configuration with no fallback and legacy server cannot occupy ordinary port 4174',()=>{
 const env={...process.env};
 delete env.LITSHOP_PREVIEW_DAEMON;delete env.LITSHOP_PREVIEW_ROOT;
 const ordinary=spawnSync(process.execPath,[preview],{env,encoding:'utf8',timeout:4000});
 assert.equal(ordinary.status,1);
 assert.match(ordinary.stderr,/不会回退到旧展示页面/);
 assert.doesNotMatch(ordinary.stdout,/preview ready/i);
 for(const opts of [{PORT:'4174',HOST:'127.0.0.1',LITSHOP_LEGACY_COMPONENT_TEST:'1'},
                     {PORT:'4191',HOST:'127.0.0.1',LITSHOP_LEGACY_COMPONENT_TEST:'0'},
                     {PORT:'4191',HOST:'0.0.0.0',LITSHOP_LEGACY_COMPONENT_TEST:'1'}]){
  const old=spawnSync(process.execPath,[legacy],{env:{...env,...opts},encoding:'utf8',timeout:4000});
  assert.equal(old.status,1);assert.match(old.stderr,/explicit local historical tests/);
 }
});

test('ordinary npm preview command points only to the real Angular launcher',async()=>{
 const pkg=JSON.parse(await readFile(new URL('../package.json',import.meta.url),'utf8'));
 assert.equal(pkg.scripts.preview,'node preview.mjs');
 assert(!pkg.scripts.preview.includes('serve.mjs')&&!pkg.scripts.preview.includes('build.mjs'));
});
