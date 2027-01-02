import {ChangeDetectionStrategy,Component,effect,inject,input} from '@angular/core';
import {InlineRichImage} from '../inline-rich-image';
import {RichReferenceStore} from './rich-reference-store';
import type {RichReference} from './rich-reference';

@Component({selector:'lit-inline-rich-reference',standalone:true,imports:[InlineRichImage],providers:[RichReferenceStore],
 changeDetection:ChangeDetectionStrategy.OnPush,template:`@if(store.projection();as p){<lit-inline-rich-image [projection]="p" />}`,styles:':host{display:inline}'})
export class InlineRichReference{
 readonly reference=input.required<RichReference>();
 protected readonly store=inject(RichReferenceStore);
 constructor(){effect(()=>this.store.set(this.reference()));}
}
