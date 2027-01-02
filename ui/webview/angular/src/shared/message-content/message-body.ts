import {NgTemplateOutlet} from '@angular/common';
import {ChangeDetectionStrategy,Component,input} from '@angular/core';
import {RichReferenceFence} from './rich/rich-reference-fence';
import {InlineRichReference} from './rich/inline-rich-reference';
import type {MessageBlock} from './message-blocks';
@Component({
 selector:'lit-message-body, lit-research-message-body',
 standalone:true,
 imports:[NgTemplateOutlet,RichReferenceFence,InlineRichReference],
 changeDetection:ChangeDetectionStrategy.OnPush,
 templateUrl:'./message-body.html',
 styleUrl:'./message-body.css',
})
export class MessageBody{readonly blocks=input.required<readonly MessageBlock[]>();}
