import {ChangeDetectionStrategy,Component,effect,inject,input,untracked} from '@angular/core';
import type {ResearchSnapshot} from '../../../../src/contracts.js';
import {Icon,IconButton} from '../../shared/icon/icon';
import {ApiStatisticsDialog} from '../api-statistics/api-statistics-dialog';
import {ResearchConversationStore} from './conversation-store';
import {ResearchMessageBody} from './message-body';
@Component({
 selector:'lit-research-conversation',
 standalone:true,
 imports:[Icon,IconButton,ApiStatisticsDialog,ResearchMessageBody],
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
   const snapshot=this.snapshot(),coordinator=this.coordinator(),history=this.history();
   untracked(()=>{if(snapshot===null&&coordinator!==null){
     if(this.store.setCoordinatorOnly(coordinator))this.store.setHistory(history);
   }else{
     this.store.setSnapshot(snapshot);this.store.setCoordinator(coordinator);this.store.setHistory(history);
   }});
 });}
}
