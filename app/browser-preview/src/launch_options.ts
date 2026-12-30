/** Managed development launchers may supply the familiar host/port flags.
 * Never broaden the listener or silently move to another port. */
/** Exact, explicitly chosen loopback URL only; never trust forwarded headers. */
export function localPreviewOrigin(value:string|undefined){
  if(value===undefined)return undefined;
  const match=/^http:\/\/(127\.0\.0\.1|localhost):([1-9][0-9]{0,4})$/.exec(value);
  if(!match||Number(match[2])>65535)throw Error('Invalid local preview origin');
  return value;
}
export function launchOptions(args:readonly string[],env:NodeJS.ProcessEnv){
  let host:string|undefined,cliPort:string|undefined,strict=false;
  for(let i=0;i<args.length;i++){
    switch(args[i]){
      case '--host':if(host!==undefined||i+1>=args.length)throw Error('Invalid preview host');host=args[++i];if(host!=='127.0.0.1')throw Error('Preview host must be local');break;
      case '--port':if(cliPort!==undefined||i+1>=args.length)throw Error('Invalid preview port');cliPort=args[++i];break;
      case '--strictPort':if(strict)throw Error('Duplicate strict port');strict=true;break;
      default:throw Error('Unknown development preview argument');
    }
  }
  const parse=(raw:string)=>{if(!/^[1-9][0-9]{0,4}$/.test(raw)||Number(raw)>65535)throw Error('Invalid preview port');return Number(raw);};
  const fromCli=cliPort===undefined?undefined:parse(cliPort),fromEnv=env.PORT===undefined?undefined:parse(env.PORT);
  if(fromCli!==undefined&&fromEnv!==undefined&&fromCli!==fromEnv)throw Error('Conflicting preview ports');
  const visibleOrigin=localPreviewOrigin(env.LITSHOP_PREVIEW_ORIGIN);
  return {port:fromCli??fromEnv??4173,...(visibleOrigin?{visibleOrigin}:{})};
}
