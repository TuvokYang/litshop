import {ChangeDetectionStrategy,Component,input,inject,effect,untracked} from '@angular/core';
import type {ResearchSnapshot} from '../../../../src/contracts.js';
import type {Offer} from './artifact-diff-model.js';
import {ArtifactDiffStore} from './artifact-diff-store.js';
@Component({selector:'lit-artifact-diff',standalone:true,providers:[ArtifactDiffStore],changeDetection:ChangeDetectionStrategy.OnPush,
 host:{'[hidden]':'!store.available()','class':'artifact-diff-page'},template:`
 @if(store.view();as view){
  @if(view.kind==='diff'){
   <header class="artifact-diff-header">
    <div><span>{{copy().old}}</span><span class="artifact-diff-count">−{{view.removals}}</span></div>
    <div><span>{{copy().next}}</span><span class="artifact-diff-count">+{{view.additions}}</span></div>
   </header>
   <div class="artifact-diff-scroll" role="region" [attr.aria-label]="copy().diff" tabindex="0">
    @for(row of view.parallelRows;track $index){
     <div class="artifact-diff-line">
      <div class="artifact-diff-side" data-side="original" [class.remove]="row.left?.kind==='remove'" [class.empty]="!row.left" [attr.aria-label]="row.left?copy().old:null" [attr.aria-hidden]="row.left?null:true">
       @if(row.left;as line){<span class="artifact-diff-number">{{line.line}}</span><span aria-hidden="true">@if(line.kind==='remove'){−}</span><span class="artifact-diff-text">{{line.text}}</span><span class="artifact-diff-eol">{{line.ending}}</span>}
      </div>
      <div class="artifact-diff-side" data-side="modified" [class.add]="row.right?.kind==='add'" [class.empty]="!row.right" [attr.aria-label]="row.right?copy().next:null" [attr.aria-hidden]="row.right?null:true">
       @if(row.right;as line){<span class="artifact-diff-number">{{line.line}}</span><span aria-hidden="true">@if(line.kind==='add'){+}</span><span class="artifact-diff-text">{{line.text}}</span><span class="artifact-diff-eol">{{line.ending}}</span>}
      </div>
     </div>
    }
   </div>
  }@else{<div class="artifact-tab-source">{{copy().unavailable}}</div>}
 }`,styles:[`
 :host{display:flex;flex:1;min-height:0;min-width:0;flex-direction:column}
 :host([hidden]){display:none}
 .artifact-diff-header,.artifact-diff-line{display:grid;grid-template-columns:minmax(0,1fr) minmax(0,1fr);min-width:0}
 .artifact-diff-header{flex:none;border-bottom:1px solid var(--line);font-size:12px}
 .artifact-diff-header>div{display:flex;justify-content:space-between;align-items:center;padding:4px 8px;min-width:0;gap:4px}
 .artifact-diff-header>div+div,.artifact-diff-side+ .artifact-diff-side{border-left:1px solid var(--line)}
 .artifact-diff-count,.artifact-diff-number,.artifact-diff-eol{font-family:monospace;white-space:nowrap}
 .artifact-diff-count,.artifact-diff-eol{color:var(--muted,inherit)}
 .artifact-diff-scroll{flex:1;min-height:0;overflow:auto}
 .artifact-diff-line{font:inherit;font-family:monospace;line-height:1.5}
 .artifact-diff-side{display:grid;grid-template-columns:2.8em .8em minmax(0,1fr) 3.3em;gap:.25em;align-content:start;min-width:0;padding:0 3px}
 .artifact-diff-number{text-align:right;color:var(--muted,inherit);user-select:none}
 .artifact-diff-text{white-space:pre-wrap;overflow-wrap:anywhere;min-width:0}
 .artifact-diff-eol{text-align:right;font-size:.83em}
 .artifact-diff-side.empty{background:var(--sidebar,transparent)}
 .artifact-diff-side.add{background:var(--artifact-diff-added-bg,#e9f6ed);color:var(--artifact-diff-added-fg,#177245)}
 .artifact-diff-side.remove{background:var(--artifact-diff-removed-bg,#fdecec);color:var(--artifact-diff-removed-fg,#b42318)}
 `]})
export class ArtifactDiff{readonly snapshot=input<ResearchSnapshot|null>(null);readonly offer=input<Offer|null>(null);readonly copy=input.required<{old:string;next:string;diff:string;unavailable:string}>();protected readonly store=inject(ArtifactDiffStore);private current=()=>{const snapshot=this.snapshot(),offer=this.offer();return snapshot&&offer?{snapshot,offer}:undefined;};constructor(){effect(()=>{this.snapshot();this.offer();untracked(()=>this.store.retain(this.current));});}applyVerifiedOwnerDiff(raw:unknown):Promise<boolean>{return this.store.apply(raw,this.current);}clear(){this.store.clear();}}
