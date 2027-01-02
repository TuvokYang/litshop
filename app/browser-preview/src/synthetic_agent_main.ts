import path from 'node:path';
import {writeFile} from 'node:fs/promises';
import {openSyntheticAgentPreview} from './synthetic_agent_server';
import {plainPath} from './asset-path';
async function main(){
 if(process.argv.length!==2||process.env.LITSHOP_DEV_SYNTHETIC_AGENT!=='1')throw Error('Explicit synthetic owner opt-in required');
 const executable=process.env.LITSHOP_PREVIEW_DAEMON,fixtureRoot=process.env.LITSHOP_SYNTHETIC_FIXTURE_ROOT,rawPort=process.env.LITSHOP_SYNTHETIC_PORT;
 if(!executable||!fixtureRoot||!rawPort||!(/^[1-9][0-9]{0,4}$/.test(rawPort))||Number(rawPort)>65535)throw Error('Explicit synthetic-only startup configuration required');
 const preview=await openSyntheticAgentPreview({executable,fixtureRoot,assets:path.resolve(__dirname,'../../../ui/webview/angular/dist-owners/synthetic-fixture/browser'),port:Number(rawPort)});
 try{
  // Private generated fixture only. Never put the token in stdout, an HTTP
  // URL query, a normal preview page or a user-facing chat log.
  await plainPath(fixtureRoot,'directory');await writeFile(path.join(fixtureRoot,'webview-session.token'),preview.token,{flag:'wx',mode:0o600});
 }catch(e){await preview.close();throw e}
 process.stdout.write('Synthetic ACP acceptance ready at http://127.0.0.1:'+preview.port+' (private fragment token in generated fixture)\n');
 const stop=()=>{void preview.close().then(()=>process.exit(0),()=>process.exit(1))};process.once('SIGINT',stop);process.once('SIGTERM',stop);
}
void main().catch(()=>{console.error('Synthetic ACP acceptance unavailable. Requires explicit fresh local fixture and verified daemon.');process.exitCode=1});
