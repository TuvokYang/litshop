import {ChangeDetectionStrategy,Component,effect,inject,input} from '@angular/core';
import type {ResearchSnapshot} from '../../../../src/contracts.js';
import {Icon,IconButton} from '../../shared/icon/icon';
import {ModalComponent} from '../../shared/modal';
import {ResearchConversationStore} from './conversation-store';
import {ResearchMessageBody} from './message-body';
@Component({
 selector:'lit-research-conversation',
 standalone:true,
 imports:[Icon,IconButton,ModalComponent,ResearchMessageBody],
 providers:[ResearchConversationStore],
 changeDetection:ChangeDetectionStrategy.OnPush,
 templateUrl:'./research-conversation.html',
 styleUrl:'./research-conversation.css',
})
export class ResearchConversation {
 readonly snapshot=input<ResearchSnapshot|null>(null);
 readonly coordinator=input<unknown>(null);
 readonly history=input<unknown>(null);
 readonly store=inject(ResearchConversationStore);
 constructor(){effect(()=>{
   const snapshot=this.snapshot(),coordinator=this.coordinator();
   if(snapshot===null&&coordinator!==null){
     if(this.store.setCoordinatorOnly(coordinator))this.store.setHistory(this.history());
   }else{
     this.store.setSnapshot(snapshot);this.store.setCoordinator(coordinator);this.store.setHistory(this.history());
   }
 });}
}
