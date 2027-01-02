import {afterRenderEffect,ChangeDetectionStrategy,Component,effect,ElementRef,inject,input,output,untracked} from '@angular/core';
import type {ResearchSnapshot} from '../../../../src/contracts.js';
import {Icon,IconButton} from '../../shared/icon/icon.js';
import {ArtifactPanelStore,type ArtifactTabView} from './artifact-panel-store.js';
import {ArtifactRaster} from './artifact-raster.js';
import {DeclarativeArtifactView} from './declarative-html/declarative-html-artifact-view.js';

@Component({
 selector:'lit-artifact-panel',standalone:true,imports:[Icon,IconButton,ArtifactRaster,DeclarativeArtifactView],providers:[ArtifactPanelStore],
 changeDetection:ChangeDetectionStrategy.OnPush,templateUrl:'./artifact-panel.html',
 styles:'.artifact-view-toggle{display:grid;place-items:center;width:24px;height:24px;padding:0;flex:none}.artifact-view-toggle svg{width:16px;height:16px;display:block}.artifact-static-status{display:block;font-size:11px;color:var(--muted);margin-bottom:6px}',
 host:{'class':'artifact-tab-panel','role':'complementary','[hidden]':'!available()','[class.collapsed]':'collapsed()','[attr.aria-label]':'store.copy().panel'},
})
export class ArtifactPanel{
 readonly snapshot=input<ResearchSnapshot|null>(null);
 readonly locale=input<'zh-CN'|'en-US'>('zh-CN');
 readonly emptied=output<ResearchSnapshot|null>();
 readonly captureLabel=input<string|undefined>();
 protected readonly store=inject(ArtifactPanelStore);
 readonly available=this.store.available;
 readonly collapsed=this.store.collapsed;
 private readonly root=inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;
 constructor(){
  effect(()=>{const snapshot=this.snapshot(),locale=this.locale();untracked(()=>{this.store.setLocale(locale);this.store.retain(snapshot);});});
  afterRenderEffect({write:()=>{const request=this.store.focusRequest();if(request){const id=request.id;for(const tab of this.root.querySelectorAll<HTMLButtonElement>('[data-artifact-tab]'))if(tab.dataset.artifactTab===id){tab.focus({preventScroll:true});break;}}}});
 }
 /** Direct, bounded, exact existing native owner callback. HTTP/read-only
  * workbench cannot call this without a real document capability. */
 applyArtifactDocument(raw:unknown):Promise<boolean>{return this.store.show(raw,()=>this.snapshot());}
 clear():void{this.store.clear();}
 protected select(tab:ArtifactTabView):void{this.store.synchronize(this.snapshot());this.store.select(tab);}
 protected toggle():void{this.store.synchronize(this.snapshot());this.store.toggle();}
 protected toggleMode(tab:ArtifactTabView):void{this.store.synchronize(this.snapshot());this.store.toggleMode(tab);}
 protected close(tab:ArtifactTabView):void{
  this.store.synchronize(this.snapshot());
  const wasAvailable=this.store.available(),active=this.root.ownerDocument.activeElement;
  this.store.close(tab,active instanceof HTMLButtonElement&&this.root.contains(active));
  if(wasAvailable&&!this.store.available())this.emptied.emit(this.snapshot());
 }
}
