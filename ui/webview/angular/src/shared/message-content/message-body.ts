import {NgTemplateOutlet} from '@angular/common';
import {ChangeDetectionStrategy,Component,input} from '@angular/core';
import type {MessageBlock} from './message-blocks';
@Component({
 selector:'lit-message-body, lit-research-message-body',
 standalone:true,
 imports:[NgTemplateOutlet],
 changeDetection:ChangeDetectionStrategy.OnPush,
 templateUrl:'./message-body.html',
 styleUrl:'./message-body.css',
})
export class MessageBody{readonly blocks=input.required<readonly MessageBlock[]>();}
