import {ChangeDetectionStrategy,Component,DestroyRef,InjectionToken,inject,type OnInit} from '@angular/core';
import {IconButton} from '../../shared/icon/icon';
import type {NativeAddAgentPort} from './native-add-agent-contract';
import {NativeAddAgentStore} from './native-add-agent-store';

/** Injected only by an actual dedicated Add-Agent owner; not app/root HTTP. */
export const NATIVE_ADD_AGENT_PORT=new InjectionToken<NativeAddAgentPort>('Private Add Agent owned draft port');
@Component({selector:'lit-native-add-agent-form',standalone:true,changeDetection:ChangeDetectionStrategy.OnPush,
 providers:[NativeAddAgentStore],imports:[IconButton],templateUrl:'./native-add-agent-form.html',styleUrl:'./native-add-agent-form.css'})
export class NativeAddAgentForm implements OnInit{
 protected readonly store=inject(NativeAddAgentStore);
 private readonly port=inject(NATIVE_ADD_AGENT_PORT,{optional:true});
 private readonly destroy=inject(DestroyRef);
 ngOnInit():void{
   if(!this.port||!this.store.attach(this.port)){this.store.unavailableWithoutOwner();return;}
   void this.store.refresh();
   // Metadata read only; underlying actual catalog worker is not recreated.
   const timer=setInterval(()=>{void this.store.refresh();},350);
   this.destroy.onDestroy(()=>clearInterval(timer));
 }
 /** Actual owner may call after its trusted native picker returns; no retry. */
 resumeFromNative():void{if(this.store.resume())void this.store.refresh();}
}
