import {ChangeDetectionStrategy,Component,ElementRef,afterRenderEffect,inject,viewChild,type OnInit} from '@angular/core';
import {FormsModule} from '@angular/forms';
import {Icon,IconButton} from '../../shared/icon/icon';
import {MessageBody} from '../../shared/message-content/message-body';
import {NativeResearchStore} from './native-research-store';

@Component({
 selector:'lit-native-research-panel',standalone:true,imports:[FormsModule,Icon,IconButton,MessageBody],
 providers:[NativeResearchStore],changeDetection:ChangeDetectionStrategy.OnPush,
 templateUrl:'./native-research-panel.html',
 styleUrls:['../research-conversation/research-conversation.css','./native-research-panel.css'],
})
export class NativeResearchPanel implements OnInit{
 protected readonly store=inject(NativeResearchStore);
 private readonly conversation=viewChild<ElementRef<HTMLElement>>('conversation');
 constructor(){afterRenderEffect(()=>{const viewport=this.conversation()?.nativeElement,generation=this.store.view().renderGeneration;if(viewport)this.store.reconcileScroll(viewport,generation);});}
 ngOnInit(){this.store.start();}
 receiveHostMessage(raw:unknown):boolean{return this.store.receive(raw);}
}
