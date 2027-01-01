/** Trusted owner document Host adapter. Existing exact ArtifactRef and view
 * intent are the initial fence; the native authority must revalidate its
 * separate opaque ticket/lease/durable digest. No direct file/URL read. */
import {matchArtifactIntent,type ArtifactRef,type ArtifactAction,type ResearchSnapshot} from './contracts.js';
export interface ArtifactPreviewRequest{projectId:string;taskId:string;viewRevision:number;artifact:ArtifactRef;action:ArtifactAction}
export type HtmlTextStyle='paragraph'|'heading'|'quote'|'code'|'listItem'|'formula';
export type StaticHtmlBlock={kind:'text';style:HtmlTextStyle;text:string;headingLevel?:number}|{kind:'tableRow';cells:{text:string;header:boolean}[]}|{kind:'divider'};
export type StaticArtifactDocument={kind:'svgRaster';width:number;height:number;rgba:Uint8ClampedArray}|{kind:'htmlDocument';blocks:StaticHtmlBlock[];omittedResources:number};
export interface VerifiedArtifactDocument{projectId:string;taskId:string;viewRevision:number;artifact:ArtifactRef;sourceText:string;rendered?:StaticArtifactDocument;previewUnavailable?:true}
export function ownerArtifactRequest(snapshot:ResearchSnapshot,intent:unknown):ArtifactPreviewRequest|undefined{
 const matched=matchArtifactIntent(snapshot,intent);return matched?{projectId:snapshot.projectId,taskId:snapshot.taskId,viewRevision:snapshot.revision,artifact:matched.artifact,action:matched.mode}:undefined;
}
const object=(v:unknown):v is Record<string,unknown>=>!!v&&typeof v==='object'&&!Array.isArray(v);
const exact=(v:Record<string,unknown>,required:string[],optional:string[]=[])=>required.every(k=>Object.hasOwn(v,k))&&Object.keys(v).every(k=>required.includes(k)||optional.includes(k));
const integer=(n:unknown,min:number,max:number):n is number=>typeof n==='number'&&Number.isSafeInteger(n)&&n>=min&&n<=max;
const utf8=new TextEncoder();
const textBytes=(value:unknown,limit:number):Uint8Array|undefined=>{if(typeof value!=='string'||value.length>limit||value.includes('\0'))return;const bytes=utf8.encode(value);if(bytes.length>limit||new TextDecoder('utf-8',{fatal:true,ignoreBOM:true}).decode(bytes)!==value)return;return bytes};
const styles=['paragraph','heading','quote','code','listItem','formula'] as const;
function renderData(raw:unknown,artifact:ArtifactRef):StaticArtifactDocument|undefined{
 if(!object(raw))return;
 if(raw.kind==='svgRaster'&&artifact.kind==='svg'&&exact(raw,['kind','width','height','rgbaBase64'])){
  if(!integer(raw.width,1,224)||!integer(raw.height,1,224)||typeof raw.rgbaBase64!=='string'||raw.rgbaBase64.length!==4*Math.ceil(raw.width*raw.height*4/3)||!/^([A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/.test(raw.rgbaBase64))return;
  try{const binary=atob(raw.rgbaBase64);if(binary.length!==raw.width*raw.height*4||btoa(binary)!==raw.rgbaBase64)return;return {kind:'svgRaster',width:raw.width,height:raw.height,rgba:Uint8ClampedArray.from(binary,c=>c.charCodeAt(0))}}catch{return}
 }
 if(raw.kind!=='htmlDocument'||artifact.kind!=='html'||!exact(raw,['kind','blocks','omittedResources'])||!Array.isArray(raw.blocks)||raw.blocks.length>512||!integer(raw.omittedResources,0,512))return;
 const blocks:StaticHtmlBlock[]=[];let totalBytes=0,cells=0,columns:number|undefined;
 const bounded=(value:unknown):value is string=>{const bytes=textBytes(value,16*1024);if(!bytes)return false;totalBytes+=bytes.length;return totalBytes<=64*1024};
 for(const b of raw.blocks){if(!object(b))return;
  if(b.kind==='divider'&&exact(b,['kind'])){blocks.push({kind:'divider'});columns=undefined;continue}
  if(b.kind==='text'&&exact(b,['kind','style','text'],['headingLevel'])&&typeof b.style==='string'&&(styles as readonly string[]).includes(b.style)&&bounded(b.text)){
   if(b.style==='heading'?!integer(b.headingLevel,1,6):b.headingLevel!==undefined)return;const style=b.style as HtmlTextStyle;blocks.push({kind:'text',style,text:b.text,...(style==='heading'?{headingLevel:b.headingLevel as number}:{})});columns=undefined;continue;
  }
  if(b.kind==='tableRow'&&exact(b,['kind','cells'])&&Array.isArray(b.cells)&&integer(b.cells.length,1,12)&&(columns===undefined||columns===b.cells.length)){
   columns=b.cells.length;cells+=columns;if(cells>512)return;const row:{text:string;header:boolean}[]=[];for(const c of b.cells){if(!object(c)||!exact(c,['text','header'])||typeof c.header!=='boolean'||!bounded(c.text))return;row.push({text:c.text,header:c.header})}blocks.push({kind:'tableRow',cells:row});continue;
  }return;
 }
 return {kind:'htmlDocument',blocks,omittedResources:raw.omittedResources};
}
/** Trust only the exact currently issued row and verified UTF-8 source hash.
 * The caller must retain/recheck the same snapshot across this async digest
 * before mounting. Missing Web Crypto fails closed, never an unverified tab.
 * Render data can only become ImageData or plain DOM text/cells; it contains
 * neither HTML/SVG markup for insertion nor resource links. */
export async function decodeOwnerArtifactDocument(snapshot:ResearchSnapshot,raw:unknown):Promise<VerifiedArtifactDocument|undefined>{
 if(!object(raw)||!exact(raw,['projectId','taskId','viewRevision','artifact','sourceText'],['rendered','previewUnavailable'])||raw.projectId!==snapshot.projectId||raw.taskId!==snapshot.taskId||raw.viewRevision!==snapshot.revision||typeof raw.sourceText!=='string'||(raw.previewUnavailable!==undefined&&raw.previewUnavailable!==true)||raw.rendered!==undefined&&raw.previewUnavailable!==undefined)return;
 const isPreview=raw.rendered!==undefined||raw.previewUnavailable===true;
 const request=ownerArtifactRequest(snapshot,{version:1,type:'research.intent',projectId:raw.projectId,taskId:raw.taskId,expectedRevision:raw.viewRevision,requestId:'artifact-document',command:{kind:'open_artifact',artifact:raw.artifact,mode:isPreview?'preview':'open'}});if(!request||isPreview&&!['svg','html'].includes(request.artifact.kind))return;
 const bytes=textBytes(raw.sourceText,64*1024),crypto=globalThis.crypto?.subtle;if(!bytes||!crypto)return;
 try{const actual=Array.from(new Uint8Array(await crypto.digest('SHA-256',bytes as BufferSource)),b=>b.toString(16).padStart(2,'0')).join('');if(actual!==request.artifact.file.sha256)return;}catch{return}
 const rendered=raw.rendered===undefined?undefined:renderData(raw.rendered,request.artifact);if(raw.rendered!==undefined&&!rendered)return;
 return {projectId:request.projectId,taskId:request.taskId,viewRevision:request.viewRevision,artifact:request.artifact,sourceText:raw.sourceText,...(rendered?{rendered}:{}),...(raw.previewUnavailable===true?{previewUnavailable:true as const}:{})};
}
