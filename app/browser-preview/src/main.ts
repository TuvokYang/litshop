import path from 'node:path';
import {spawn} from 'node:child_process';
import {openPreview} from './server';
import {launchOptions} from './launch_options';
async function main(){
  const daemon=process.env.LITSHOP_PREVIEW_DAEMON,root=process.env.LITSHOP_PREVIEW_ROOT;
  const {port,visibleOrigin}=launchOptions(process.argv.slice(2),process.env);
  if(!daemon||!root)throw Error('Explicit local preview configuration required');
  const history=process.env.LITSHOP_PREVIEW_HISTORY;if(history!==undefined&&history!=='0'&&history!=='1')throw Error('Invalid explicit history opt-in');
  const independent=process.env.LITSHOP_PREVIEW_INDEPENDENT_CHATS;
  if(independent!==undefined&&independent!=='read'&&independent!=='create')throw Error('Invalid reviewed standalone chat opt-in');
  const shared=path.resolve(__dirname,'../../../ui/webview');
  const angular=process.env.LITSHOP_PREVIEW_ANGULAR;if(angular!==undefined&&angular!=='1')throw Error('Angular is the only interactive preview renderer');
  const watch=process.env.LITSHOP_PREVIEW_ANGULAR_WATCH;
  if(watch!==undefined&&watch!=='0'&&watch!=='1')throw Error('Invalid Angular watch opt-in');
  const angularRoot=path.join(shared,'angular');
  const preview=await openPreview({daemon,root,history:history==='1',independent,assets:path.join(shared,'dist'),angularAssets:path.join(angularRoot,'dist-preview/browser'),port,visibleOrigin,diagnostics:process.env.LITSHOP_PREVIEW_DIAGNOSTICS==='1',locale:process.env.LITSHOP_PREVIEW_LOCALE==='en-US'?'en-US':'zh-CN'});
  const builder=watch==='1'?spawn(process.execPath,[path.join(angularRoot,'node_modules/@angular/cli/bin/ng.js'),'build','--configuration','production,workbench-preview','--watch','--progress=false'],{cwd:angularRoot,stdio:'inherit'}):undefined;
  builder?.on('error',()=>process.stderr.write('Angular watch unavailable; keeping last successful build.\n'));
  process.stdout.write(`Litshop development preview: http://127.0.0.1:${preview.port}\n`);
  const stop=()=>{builder?.kill();void preview.close().then(()=>process.exit(0),()=>process.exit(1));};process.once('SIGINT',stop);process.once('SIGTERM',stop);
}
void main().catch(()=>{console.error('Litshop preview unavailable. Check explicit marked development fixture, daemon and built browser assets.');process.exitCode=1;});
