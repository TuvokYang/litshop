import {computed, Injectable, signal,type OnDestroy} from '@angular/core';
import {decodeOwnerArtifactDocument,type VerifiedArtifactDocument,type StaticArtifactDocument,type StaticHtmlBlock} from '../../../../src/artifact-document.js';
import {matchArtifactIntent,type ArtifactAction,type ArtifactRef,type ResearchSnapshot} from '../../../../src/contracts.js';
import {projectDeclarativeArtifact} from './declarative-html/declarative-html-artifact.js';
import type {RichProjection} from '../../shared/message-content/rich/rich-projection.js';

type Mode='source'|'render';
type TextBlock=Extract<StaticHtmlBlock,{kind:'text'}>;
type TableRow=Extract<StaticHtmlBlock,{kind:'tableRow'}>;
type HtmlBlock=TextBlock|{kind:'divider'}|{kind:'table';rows:TableRow[]};
type Preview={kind:'svgRaster';width:number;height:number;rgba:Uint8ClampedArray}|{kind:'htmlDocument';blocks:HtmlBlock[]};
interface DocumentState{doc:VerifiedArtifactDocument;allowSource:boolean;allowRender:boolean;preview?:Preview;declarative?:RichProjection}
export interface ArtifactTabView {id:string;name:string;relativePath:string;active:boolean;allowSource:boolean;allowRender:boolean;preview?:Preview;declarative?:RichProjection;sourceText?:string;unavailable:boolean}
const labels={
 'zh-CN':{panel:'预览',fold:'折叠预览',unfold:'展开预览',close:'关闭 ',source:'源码',render:'渲染',file:'源文件',static:'静态预览',staticHtml:'静态 · 未运行 JS/CSS',emptyStaticHtml:'无静态文档内容。',svg:'SVG 预览',unavailable:'预览不可用'},
 'en-US':{panel:'Preview',fold:'Collapse preview',unfold:'Expand preview',close:'Close ',source:'Source',render:'Render',file:'Source file',static:'Static preview',staticHtml:'Static · JS/CSS not run',emptyStaticHtml:'No static document content.',svg:'SVG preview',unavailable:'Preview unavailable'},
} as const;
function hasAction(snapshot:ResearchSnapshot,artifact:ArtifactRef,action:ArtifactAction):boolean{
 return !!matchArtifactIntent(snapshot,{version:1,type:'research.intent',projectId:snapshot.projectId,taskId:snapshot.taskId,expectedRevision:snapshot.revision,requestId:'artifact-panel-retain',command:{kind:'open_artifact',artifact,mode:action}});
}
function projectPreview(value:StaticArtifactDocument|undefined):Preview|undefined{
 if(!value)return;
 if(value.kind==='svgRaster')return {kind:'svgRaster',width:value.width,height:value.height,rgba:value.rgba};
 const blocks:HtmlBlock[]=[];let table:Extract<HtmlBlock,{kind:'table'}>|undefined;
 for(const block of value.blocks){
  if(block.kind==='tableRow'){if(!table){table={kind:'table',rows:[]};blocks.push(table);}table.rows.push(block);}
  else{table=undefined;blocks.push(block);}
 }
 return {kind:'htmlDocument',blocks};
}
function documentState(doc:VerifiedArtifactDocument,snapshot:ResearchSnapshot):DocumentState|undefined{
 if(doc.projectId!==snapshot.projectId||doc.taskId!==snapshot.taskId||doc.viewRevision!==snapshot.revision)return;
 const allowSource=hasAction(snapshot,doc.artifact,'open'),canPreview=hasAction(snapshot,doc.artifact,'preview');
 const allowRender=canPreview&&!!doc.rendered;
 if(!allowSource&&!allowRender&&!(canPreview&&doc.previewUnavailable))return;
 return {doc,allowSource,allowRender,preview:allowRender?projectPreview(doc.rendered):undefined,declarative:allowRender?projectDeclarativeArtifact(doc):undefined};
}
/** The exact opaque receipt, native owner ticket, and UTF-8 SHA-256 decoder
 * are the sole presentation source. Never read a filesystem path or URL.
 * No preview permission is inferred from a file extension. */
@Injectable()
export class ArtifactPanelStore implements OnDestroy{
 private readonly documents=signal<readonly DocumentState[]>([]);
 private readonly selected=signal<string|undefined>(undefined);
 private readonly language=signal<'zh-CN'|'en-US'>('zh-CN');
 private readonly folded=signal(false);
 private readonly mode=signal<Mode>('source');
 private readonly focus=signal<{id:string;sequence:number}|undefined>(undefined);
 private focusSequence=0;
 private scope?:ResearchSnapshot;
 private epoch=0;
 private retired=false;
 readonly copy=computed(()=>labels[this.language()]);
 readonly available=computed(()=>this.documents().length>0);
 readonly collapsed=this.folded.asReadonly();
 readonly focusRequest=this.focus.asReadonly();
 readonly tabs=computed<readonly ArtifactTabView[]>(()=>this.documents().map(({doc,allowSource,allowRender,preview,declarative})=>{
  const relativePath=doc.artifact.file.relativePath,id=doc.artifact.receiptId;
  return {id,name:relativePath.split('/').at(-1)??relativePath,relativePath,active:this.selected()===id,allowSource,allowRender,preview,declarative,
   // In a preview-only grant the source string is never exposed to template.
   ...(allowSource?{sourceText:doc.sourceText}:{}),unavailable:!!doc.previewUnavailable};
 }));
 readonly current=computed(()=>this.tabs().find(t=>t.active));
 readonly showing= computed(():Mode|'unavailable'|undefined=>{
  const current=this.current();if(!current)return;
  if(current.allowRender&&(!current.allowSource||this.mode()==='render'))return 'render';
  if(current.allowSource)return 'source';
  return current.unavailable?'unavailable':undefined;
 });
 readonly toggleAvailable=computed(()=>!!this.current()?.allowSource&&!!this.current()?.allowRender);
 readonly toggleLabel=computed(()=>this.showing()==='source'?this.copy().render:this.copy().source);
 readonly foldIcon=computed(()=>this.folded()?'icons/chevron-right.svg':'icons/chevron-down.svg');
 readonly foldLabel=computed(()=>this.folded()?this.copy().unfold:this.copy().fold);
 setLocale(locale:'zh-CN'|'en-US'):void{this.language.set(locale);}
 retain(snapshot:ResearchSnapshot|null|undefined):void{
  if(this.retired)return;
  if(this.scope!==snapshot){this.scope=snapshot??undefined;this.epoch++;}
  if(!snapshot){this.clear();return;}
  const retained=this.documents().flatMap(entry=>{const state=documentState(entry.doc,snapshot);return state?[state]:[];});
  this.documents.set(retained);
  if(!retained.some(entry=>entry.doc.artifact.receiptId===this.selected())){
   this.selectLast(retained);if(!retained.length)this.folded.set(false);
  }
 }
 synchronize(snapshot:ResearchSnapshot|null|undefined):void{if(this.scope!==(snapshot??undefined))this.retain(snapshot);}
 async show(raw:unknown,current:()=>ResearchSnapshot|null|undefined):Promise<boolean>{
  const snapshot=current();if(this.retired||!snapshot)return false;
  if(this.scope!==snapshot)this.retain(snapshot);
  // Snapshot and raw delivery belong to this owner. Clone the direct adapter
  // values before digest awaits; a sender cannot change bytes/markup later.
  let input:unknown,captured:ResearchSnapshot;
  try{input=structuredClone(raw);captured=structuredClone(snapshot);}catch{return false;}
  const epoch=this.epoch,doc=await decodeOwnerArtifactDocument(captured,input);
  if(!doc||this.retired||epoch!==this.epoch||current()!==snapshot||this.scope!==snapshot)return false;
  const state=documentState(doc,snapshot);if(!state)return false;
  const docs=this.documents().slice(),position=docs.findIndex(d=>d.doc.artifact.receiptId===doc.artifact.receiptId);
  if(position>=0)docs[position]=state;else if(docs.length<16)docs.push(state);else return false;
  this.documents.set(docs);this.selected.set(doc.artifact.receiptId);this.mode.set(state.allowRender?'render':'source');this.folded.set(false);return true;
 }
 private selectLast(docs:readonly DocumentState[]):void{
  const last=docs.at(-1);this.selected.set(last?.doc.artifact.receiptId);this.mode.set(last?.allowRender?'render':'source');
 }
 select(tab:ArtifactTabView):void{
  if(!this.tabs().includes(tab))return;
  this.selected.set(tab.id);this.mode.set(tab.allowRender?'render':'source');
 }
 close(tab:ArtifactTabView,restoreFocus=false):void{
  if(!this.tabs().includes(tab))return;
  const rest=this.documents().filter(d=>d.doc.artifact.receiptId!==tab.id);this.documents.set(rest);
  if(tab.active)this.selectLast(rest);
  if(!rest.length)this.folded.set(false);
  const selected=this.selected();if(restoreFocus&&selected)this.focus.set({id:selected,sequence:++this.focusSequence});
 }
 toggleMode(tab:ArtifactTabView):void{if(this.current()===tab&&this.toggleAvailable())this.mode.set(this.showing()==='source'?'render':'source');}
 toggle():void{if(this.available())this.folded.update(value=>!value);}
 clear():void{this.epoch++;this.documents.set([]);this.selected.set(undefined);this.folded.set(false);this.focus.set(undefined);}
 ngOnDestroy():void{this.retired=true;this.clear();}
}
