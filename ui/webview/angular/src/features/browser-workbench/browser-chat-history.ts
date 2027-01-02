import {ChangeDetectionStrategy,Component,input,output,inject,Injectable,computed,signal,effect} from '@angular/core';
import {Icon,IconButton} from '../../shared/icon/icon';
import {NativeTaskComposer} from '../native-workbench/native-task-owner';
import {MessageBody} from '../../shared/message-content/message-body';
import {projectMessageBlocks} from '../../shared/message-content/message-blocks';
import type {StandaloneHistory} from '../../../../src/chat-history-assembly.js';

@Injectable()
export class BrowserChatHistoryStore{
 private readonly history=signal<StandaloneHistory|null>(null);
 readonly view=computed(()=>{
  const history=this.history();if(!history)return null;
  return {title:history.summary.title,workspaceReady:history.summary.workspaceReady,
    rows:history.messages.map(row=>({...row,blocks:projectMessageBlocks(row.text,!row.human)})),more:!!history.next};
 });
 setHistory(value:StandaloneHistory|null):void{this.history.set(value);}
}
@Component({
 selector:'lit-browser-chat-history',standalone:true,imports:[Icon,IconButton,MessageBody,NativeTaskComposer],
 providers:[BrowserChatHistoryStore],changeDetection:ChangeDetectionStrategy.OnPush,
 templateUrl:'./browser-chat-history.html',
 styles:':host{display:flex;flex:1;min-height:0;min-width:0;height:100%;width:100%}',
})
export class BrowserChatHistory{
 readonly history=input<StandaloneHistory|null>(null);
 readonly busy=input(false);
 readonly refresh=output<void>();
 readonly more=output<void>();
 protected readonly store=inject(BrowserChatHistoryStore);
 constructor(){effect(()=>this.store.setHistory(this.history()));}
}
