// Private owner-only draft. No generic browser route or provider/installation,
// authentication, launch approval, executable paths or raw argv.
export const builtinPresets=['codex','antigravity','gemini','opencode'] as const;
export type BuiltinPreset=typeof builtinPresets[number];
export type AddPreset=BuiltinPreset|'custom';
export type PathState='none'|'scanning'|'recognized'|'file'|'directory'|'unavailable';
export type DiscoveryStatus='manual'|'scanning'|'found'|'missing'|'unsupported'|'unavailable';
export interface NativeAddAgentSnapshot{
 readonly version:1;readonly scope:string;readonly revision:number;readonly preset:AddPreset;readonly status:DiscoveryStatus;
 readonly pathState:PathState;readonly name:string|null;readonly argumentCount:number;readonly recognized:readonly BuiltinPreset[];
 readonly commands:Readonly<{browseFile:boolean;browseFolder:boolean;nativeDetails:boolean;apply:boolean;cancel:boolean}>;
}
export type NativeAddAgentCommand={kind:'browse_file'|'browse_folder'|'native_details';name?:string}|{kind:'cancel'}|{kind:'apply';name?:string}|{kind:'apply_detected';preset:BuiltinPreset};
export interface NativeAddAgentIntent{
 readonly version:1;readonly scope:string;readonly expectedRevision:number;readonly requestId:string;readonly command:NativeAddAgentCommand;
}
export interface NativeAddAgentPort{
 readonly scope:string;
 read(signal:AbortSignal):Promise<unknown>;
 /** Admission only. Host must conceal before spending its exact local receipt.
  * Resolution is not a save/install/probe/authentication result. */
 command(intent:NativeAddAgentIntent,signal:AbortSignal):Promise<void>;
}
const record=(v:unknown):v is Record<string,unknown>=>!!v&&typeof v==='object'&&!Array.isArray(v);
const exact=(v:Record<string,unknown>,keys:readonly string[])=>Object.keys(v).length===keys.length&&keys.every(k=>Object.hasOwn(v,k));
const one=<T extends string>(v:unknown,values:readonly T[]):v is T=>typeof v==='string'&&(values as readonly string[]).includes(v);
export function addAgentScope(v:unknown):v is string{return typeof v==='string'&&/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(v)}
const positive=(v:unknown):v is number=>typeof v==='number'&&Number.isSafeInteger(v)&&v>0;
export function validAddAgentName(value:unknown):value is string{
 if(typeof value!=='string')return false;
 const lower=value.replace(/[A-Z]/g,c=>c.toLowerCase());
 return !!value.trim()&&value===value.trim()&&new TextEncoder().encode(value).length<=256&&
 !/[\\/\p{Cc}\p{Cs}\u061c\u200b-\u200f\u202a-\u202e\u2060-\u206f\ufeff]/u.test(value)&&
 !['sk-','sk_','aiza','ghp_','gho_','github_pat_','bearer ','authorization:','password=','password:','secret=','secret:','api_key=','apikey=','api key:','access_token=','refresh_token=','token=','-----begin','eyj','x-amz-signature'].some(p=>lower.includes(p));
}
export function decodeNativeAddAgentSnapshot(raw:unknown,scope:string):NativeAddAgentSnapshot|undefined{
 if(!record(raw)||!exact(raw,['version','scope','revision','preset','status','pathState','name','argumentCount','recognized','commands'])||
   raw.version!==1||!addAgentScope(scope)||raw.scope!==scope||!positive(raw.revision)||!one(raw.preset,[...builtinPresets,'custom'] as const)||
   !one(raw.status,['manual','scanning','found','missing','unsupported','unavailable'] as const)||
   !one(raw.pathState,['none','scanning','recognized','file','directory','unavailable'] as const)||
   (raw.name!==null&&!validAddAgentName(raw.name))||typeof raw.argumentCount!=='number'||!Number.isInteger(raw.argumentCount)||raw.argumentCount<0||raw.argumentCount>128||
   !Array.isArray(raw.recognized)||raw.recognized.length>4||!raw.recognized.every(p=>one(p,builtinPresets))||new Set(raw.recognized).size!==raw.recognized.length||
   !record(raw.commands)||!exact(raw.commands,['browseFile','browseFolder','nativeDetails','apply','cancel'])||!Object.values(raw.commands).every(v=>typeof v==='boolean'))return;
 if(raw.preset==='custom'){
   if(raw.status!=='manual'||raw.recognized.length>0&&raw.pathState!=='recognized'||raw.commands.apply===true&&!['file','recognized'].includes(raw.pathState))return;
 }else if(raw.status==='manual'||raw.name!==null||raw.recognized.length!==0||raw.commands.apply===true&&
   (raw.pathState==='none'?raw.status==='scanning':raw.pathState!=='recognized'))return;
 return raw as unknown as NativeAddAgentSnapshot;
}
export function matchNativeAddAgentIntent(s:NativeAddAgentSnapshot,raw:unknown):NativeAddAgentIntent|undefined{
 if(!record(raw)||!exact(raw,['version','scope','expectedRevision','requestId','command'])||raw.version!==1||raw.scope!==s.scope||
   raw.expectedRevision!==s.revision||!addAgentScope(raw.requestId)||!record(raw.command))return;
 const c=raw.command,allowed=s.commands;
 const localDraft=()=>exact(c,['kind'])||s.preset==='custom'&&exact(c,['kind','name'])&&(c.name===''||validAddAgentName(c.name));
 switch(c.kind){
   case 'browse_file':if(!allowed.browseFile||!localDraft())return;break;
   case 'browse_folder':if(!allowed.browseFolder||!localDraft())return;break;
   case 'native_details':if(!allowed.nativeDetails||!localDraft())return;break;
   case 'cancel':if(!allowed.cancel||!exact(c,['kind']))return;break;
   case 'apply':
     if(!allowed.apply||(s.preset==='custom'?(!exact(c,['kind','name'])||!validAddAgentName(c.name)):!exact(c,['kind'])))return;
     break;
   case 'apply_detected':
     if(s.preset!=='custom'||!exact(c,['kind','preset'])||!s.recognized.includes(c.preset as BuiltinPreset))return;break;
   default:return;
 }
 return raw as unknown as NativeAddAgentIntent;
}
