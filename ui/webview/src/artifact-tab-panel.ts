import {visibleArtifactActions,type ArtifactRef,type ResearchSnapshot} from './contracts.js';
import {decodeOwnerArtifactDocument,type VerifiedArtifactDocument,type StaticArtifactDocument} from './artifact-document.js';
export type ArtifactDocumentProjection=VerifiedArtifactDocument;
const sameRef=(a:ArtifactRef,b:ArtifactRef)=>
  a.projectId===b.projectId&&a.receiptId===b.receiptId&&a.kind===b.kind&&
  a.file.workspaceId===b.file.workspaceId&&a.file.generation===b.file.generation&&a.file.relativePath===b.file.relativePath&&a.file.sha256===b.file.sha256&&
  a.documentHandle===b.documentHandle&&a.actions.length===b.actions.length&&a.actions.every(v=>b.actions.includes(v));
export const validateArtifactDocument=decodeOwnerArtifactDocument;
const el=<K extends keyof HTMLElementTagNameMap>(tag:K,cls='',text?:string)=>{const n=document.createElement(tag);if(cls)n.className=cls;if(text!==undefined)n.textContent=text;return n};
const button=(name:string,onClick:()=>void,cls='')=>{const b=el('button',cls,name);b.type='button';b.onclick=onClick;return b};
/** Owner-issued documents only. No iframe, URLs, raw HTML, network or file
 * system. A host with an independently verified renderer can extend this
 * surface; absent one, only the actual source is available. */
export class ArtifactTabPanel {
  readonly element=el('aside','artifact-tab-panel');
  private documents:(ArtifactDocumentProjection&{allowSource:boolean;allowRender:boolean})[]=[];
  private selected?:string;
  private collapsed=false;
  private mode:'source'|'render'='source';
  constructor(private readonly onChange:()=>void,private readonly iconBase=new URL('icons/',import.meta.url)){this.element.hidden=true;this.element.setAttribute('aria-label','预览')}
  get available(){return this.documents.length>0}
  private icon(name:string){const img=el('img','artifact-tab-icon');img.alt='';img.src=new URL(name+'.svg',this.iconBase).href;return img}
  show(value:ArtifactDocumentProjection,snapshot:ResearchSnapshot){
    const actions=visibleArtifactActions(snapshot,value.artifact),doc={...value,allowSource:actions.includes('open'),allowRender:actions.includes('preview')};if(!doc.allowSource&&!doc.allowRender)return false;
    const position=this.documents.findIndex(d=>d.artifact.receiptId===doc.artifact.receiptId);
    if(position>=0)this.documents[position]=doc;else if(this.documents.length<16)this.documents.push(doc);else return false;
    this.selected=doc.artifact.receiptId;this.collapsed=false;this.mode=doc.rendered?'render':'source';this.render();this.onChange();return true;
  }
  clear(){this.documents=[];this.selected=undefined;this.collapsed=false;this.render()}
  retain(snapshot:ResearchSnapshot){
    this.documents=this.documents.filter(d=>d.projectId===snapshot.projectId&&d.taskId===snapshot.taskId&&d.viewRevision===snapshot.revision&&
      [...snapshot.artifacts??[],...snapshot.messages.flatMap(m=>m.artifacts??[])].some(a=>sameRef(a,d.artifact)&&(visibleArtifactActions(snapshot,a).includes('open')||!!d.rendered&&visibleArtifactActions(snapshot,a).includes('preview'))));
    if(!this.documents.some(d=>d.artifact.receiptId===this.selected))this.selected=this.documents.at(-1)?.artifact.receiptId;this.render()
  }
  private render(){
    this.element.replaceChildren();this.element.hidden=!this.available;this.element.classList.toggle('collapsed',this.collapsed);
    if(!this.available)return;
    const fold=button('',()=>{this.collapsed=!this.collapsed;this.render();this.onChange()},'artifact-panel-fold');fold.append(this.icon(this.collapsed?'chevron-right':'chevron-down'));fold.setAttribute('aria-label',this.collapsed?'展开预览':'折叠预览');fold.setAttribute('aria-expanded',String(!this.collapsed));this.element.append(fold);
    if(this.collapsed)return;
    const tablist=el('div','artifact-tabs');tablist.setAttribute('role','tablist');
    for(const doc of this.documents){const tab=el('div','artifact-tab');const active=doc.artifact.receiptId===this.selected;tab.classList.toggle('selected',active);
      const basename=doc.artifact.file.relativePath.split('/').at(-1)??doc.artifact.file.relativePath;
      const choose=button('',()=>{this.selected=doc.artifact.receiptId;this.mode=doc.rendered?'render':'source';this.render()},'artifact-tab-select');choose.setAttribute('role','tab');choose.setAttribute('aria-selected',String(active));choose.append(this.icon('code-file'),el('span','artifact-tab-name',basename));
      const close=button('',()=>{this.documents=this.documents.filter(d=>d!==doc);if(active)this.selected=this.documents.at(-1)?.artifact.receiptId;this.render();this.onChange()},'artifact-tab-close');close.setAttribute('aria-label','关闭 '+basename);close.append(this.icon('close'));tab.append(choose,close);tablist.append(tab);
    }this.element.append(tablist);
    const selected=this.documents.find(d=>d.artifact.receiptId===this.selected);if(!selected)return;
    const path=el('div','artifact-tab-path');path.append(el('span','artifact-tab-relative',selected.artifact.file.relativePath));
    const sourceAllowed=selected.allowSource,renderAllowed=!!selected.rendered&&selected.allowRender;
    if(sourceAllowed&&renderAllowed){const modes=el('div','artifact-view-modes');for(const [mode,label] of [['source','源码'],['render','渲染']] as const){const b=button(label,()=>{this.mode=mode;this.render()},'artifact-view-mode');b.setAttribute('aria-pressed',String(this.mode===mode));modes.append(b)}path.append(modes)}this.element.append(path);
    if(renderAllowed&&(!sourceAllowed||this.mode==='render'))this.element.append(this.renderStatic(selected.rendered!));
    else if(sourceAllowed){const source=el('pre','artifact-tab-source');source.setAttribute('role','region');source.setAttribute('aria-label','源文件');source.textContent=selected.sourceText;source.tabIndex=0;this.element.append(source)}
    else if(selected.previewUnavailable)this.element.append(el('div','artifact-tab-source','预览不可用'));
  }
  private renderStatic(value:StaticArtifactDocument){
    const box=el('div','artifact-static-preview');box.setAttribute('aria-label','静态预览');
    if(value.kind==='svgRaster'){
      const canvas=el('canvas');canvas.width=value.width;canvas.height=value.height;canvas.setAttribute('role','img');canvas.setAttribute('aria-label','SVG 预览');
      const ctx=canvas.getContext('2d');if(ctx)ctx.putImageData(new ImageData(new Uint8ClampedArray(value.rgba),value.width,value.height),0,0);box.append(canvas);return box;
    }
    let table:HTMLTableElement|undefined;
    for(const block of value.blocks){
      if(block.kind==='tableRow'){if(!table){table=el('table','artifact-static-table');box.append(table)}const tr=el('tr');for(const cell of block.cells)tr.append(el(cell.header?'th':'td','',cell.text));table.append(tr);continue}
      table=undefined;
      if(block.kind==='divider'){box.append(el('hr'));continue}
      const tag=block.style==='heading'?'h'+block.headingLevel:block.style==='quote'?'blockquote':block.style==='code'?'pre':'p';
      const row=document.createElement(tag);row.className='artifact-static-'+block.style;row.textContent=block.text;box.append(row);
    }return box;
  }
}
