import {ChangeDetectionStrategy,Component,ElementRef,afterRenderEffect,inject,viewChild,type OnInit} from '@angular/core';
import {FormsModule} from '@angular/forms';
import {Icon,IconButton} from '../../shared/icon/icon';
import {MessageBody} from '../../shared/message-content/message-body';
import {IndependentFixtureStore} from './independent-fixture-store';

@Component({selector:'lit-independent-fixture',standalone:true,imports:[FormsModule,Icon,IconButton,MessageBody],providers:[IndependentFixtureStore],changeDetection:ChangeDetectionStrategy.OnPush,
 templateUrl:'./independent-fixture.html',styleUrls:['../independent-chat/independent-chat.component.css','./independent-fixture.css']})
export class IndependentFixture implements OnInit{
 protected readonly store=inject(IndependentFixtureStore);
 private readonly conversation=viewChild<ElementRef<HTMLElement>>('conversation');
 constructor(){afterRenderEffect(()=>{const viewport=this.conversation()?.nativeElement,generation=this.store.view().renderGeneration;if(viewport)this.store.reconcileScroll(viewport,generation);});}
 ngOnInit(){this.store.start();}
}
