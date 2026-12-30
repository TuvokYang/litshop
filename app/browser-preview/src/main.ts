import path from 'node:path';
import {openPreview} from './server';
async function main(){
  const daemon=process.env.LITSHOP_PREVIEW_DAEMON,root=process.env.LITSHOP_PREVIEW_ROOT,rawPort=process.env.PORT??'4173';
  if(!daemon||!root||!/^\d{1,5}$/.test(rawPort)||Number(rawPort)<1||Number(rawPort)>65535)throw Error('Explicit local preview configuration required');
  const preview=await openPreview({daemon,root,assets:path.resolve(__dirname,'../../../ui/webview/dist'),port:Number(rawPort),locale:process.env.LITSHOP_PREVIEW_LOCALE==='en-US'?'en-US':'zh-CN'});
  process.stdout.write(`Litshop read-only development preview: http://127.0.0.1:${preview.port}\n`);
  const stop=()=>{void preview.close().then(()=>process.exit(0),()=>process.exit(1));};process.once('SIGINT',stop);process.once('SIGTERM',stop);
}
void main().catch(()=>{console.error('Litshop preview unavailable. Check explicit marked development fixture, daemon and built browser assets.');process.exitCode=1;});
