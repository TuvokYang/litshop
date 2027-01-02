import {afterRenderEffect,ChangeDetectionStrategy,Component,effect,ElementRef,inject,input,untracked} from '@angular/core';
import type {ResearchSnapshot} from '../../../../src/contracts.js';
import {Icon,IconButton} from '../../shared/icon/icon.js';
import {ArtifactPanelStore,type ArtifactTabView} from './artifact-panel-store.js';
import {ArtifactRaster} from './artifact-raster.js';

@Component({
 selector:'lit-artifact-panel',standalone:true,imports:[Icon,IconButton,ArtifactRaster],providers:[ArtifactPanelStore],
 changeDetection:ChangeDetectionStrategy.OnPush,templateUrl:'./artifact-panel.html',
 host:{'class':'artifact-tab-panel','role':'complementary','[hidden]':'!available()','[class.collapsed]':'collapsed()','[attr.aria-label]':'store.copy().panel'},
})
export class ArtifactPanel{
 readonly snapshot=input<ResearchSnapshot|null>(null);
 readonly locale=input<'zh-CN'|'en-US'>('zh-CN');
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
 protected switch(mode:'source'|'render'):void{this.store.synchronize(this.snapshot());this.store.switch(mode);}
 protected close(tab:ArtifactTabView):void{
  this.store.synchronize(this.snapshot());
  const active=this.root.ownerDocument.activeElement;
  this.store.close(tab,active instanceof HTMLButtonElement&&this.root.contains(active));
 }
}
