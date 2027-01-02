import {Component,ChangeDetectionStrategy,inject,input,viewChild,afterRenderEffect,computed} from '@angular/core';
import {NATIVE_ARTIFACT_OWNER} from './native-artifact-owner';
import {ArtifactPanel} from '../artifact-panel/artifact-panel';
import {ArtifactDiff} from '../artifact-diff/artifact-diff';
import {IconButton} from '../../shared/icon/icon';
@Component({selector:'lit-native-artifact-links',standalone:true,changeDetection:ChangeDetectionStrategy.OnPush,template:`@if(owner?.available()){@for(v of owner!.choiceViews();track v.choice.id){<div><button type="button" class="artifact-link" [disabled]="owner!.pending()" (click)="owner!.request(v.choice,v.preferred,$event)">{{v.name}}</button>@if(v.canDiff){<button type="button" class="artifact-link" [disabled]="owner!.pending()" (click)="owner!.request(v.choice,'diff',$event)">{{diffLabel()}}</button>}</div>}}`})
export class NativeArtifactLinks{protected readonly owner=inject(NATIVE_ARTIFACT_OWNER,{optional:true});readonly locale=input<'zh-CN'|'en-US'>('zh-CN');protected readonly diffLabel=computed(()=>this.locale()==='zh-CN'?'差异':'Diff');}
const labels={'zh-CN':{old:'原始',next:'修改',diff:'差异',unavailable:'差异超出精确比较范围',close:'关闭差异',historical:'已读取的快照'},'en-US':{old:'Original',next:'Modified',diff:'Diff',unavailable:'Exact diff exceeds view budget',close:'Close diff',historical:'Captured snapshot'}} as const;
@Component({selector:'lit-native-artifact-dock',standalone:true,imports:[ArtifactPanel,ArtifactDiff,IconButton],changeDetection:ChangeDetectionStrategy.OnPush,
 template:`@if(owner?.delivery();as d){
 <div class="native-artifact-display" [hidden]="!owner?.displayVisible()">
  @if(d.kind==='document'){<lit-artifact-panel [snapshot]="d.context" [locale]="locale()" [captureLabel]="owner?.historical()?copy().historical:undefined" (emptied)="closeDocument(d,$event)" />}
  @else{<section class="artifact-tab-panel"><div class="artifact-tab-path"><span class="artifact-tab-relative">{{d.offer.artifact.file.relativePath}}</span>@if(owner?.historical()){<small class="artifact-static-status">{{copy().historical}}</small>}<button litIconButton class="artifact-tab-close" iconClass="artifact-tab-icon" iconSrc="icons/close.svg" [label]="copy().close" (click)="owner?.closeDiff(d)"></button></div><lit-artifact-diff [snapshot]="d.context" [offer]="d.offer" [copy]="copy()" /></section>}
 </div>}`,
 styles:`:host,.native-artifact-display{display:contents}.native-artifact-display[hidden]{display:none}.artifact-tab-path{display:flex;align-items:center;justify-content:space-between}.artifact-static-status{color:var(--muted);font-size:11px}`})
export class NativeArtifactDock{
 protected readonly owner=inject(NATIVE_ARTIFACT_OWNER,{optional:true});
 readonly locale=input<'zh-CN'|'en-US'>('zh-CN');protected readonly copy=computed(()=>labels[this.locale()]);
 private readonly panel=viewChild(ArtifactPanel);private readonly diff=viewChild(ArtifactDiff);
 private applied=0;
 constructor(){afterRenderEffect({write:()=>{
  const d=this.owner?.delivery();if(!d||d.id===this.applied)return;
  const target=d.kind==='document'?this.panel():this.diff();if(!target||target.snapshot()!==d.context)return;if(d.kind==='diff'&&this.diff()?.offer()!==d.offer)return;
  this.applied=d.id;const result=d.kind==='document'?this.panel()!.applyArtifactDocument(d.raw):this.diff()!.applyVerifiedOwnerDiff(d.raw);
  void result.then(ok=>{if(ok)this.owner?.confirmDelivery(d);else this.owner?.rejectDelivery(d);},()=>this.owner?.rejectDelivery(d));
 }});}
 protected closeDocument(d:import('./native-artifact-owner').ArtifactDelivery,context:import('../../../../src/contracts.js').ResearchSnapshot|null):void{
  if(d.kind==='document'&&d.context===context)this.owner?.closeDisplay(d);
 }
}
