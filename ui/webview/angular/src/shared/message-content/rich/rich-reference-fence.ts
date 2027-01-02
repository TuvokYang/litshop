import {ChangeDetectionStrategy,Component,effect,inject,input} from '@angular/core';
import {RichFence} from './rich-fence';
import {RichReferenceStore} from './rich-reference-store';
import type {RichReference} from './rich-reference';

@Component({selector:'lit-rich-reference-fence',standalone:true,imports:[RichFence],providers:[RichReferenceStore],
 changeDetection:ChangeDetectionStrategy.OnPush,template:`@if(store.projection();as p){<lit-rich-fence [projection]="p" />}`})
export class RichReferenceFence{
 readonly reference=input.required<RichReference>();
 protected readonly store=inject(RichReferenceStore);
 constructor(){effect(()=>this.store.set(this.reference()));}
}
