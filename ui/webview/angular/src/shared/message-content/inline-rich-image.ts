import {ChangeDetectionStrategy,Component,input} from '@angular/core';
import {verifiedProjection,type RichProjection} from './rich/rich-projection';

@Component({
 selector:'lit-inline-rich-image',standalone:true,changeDetection:ChangeDetectionStrategy.OnPush,
 template: `@if(projection();as p){@if(p.kind==='png'){
  <img class="rich-image" [src]="p.image.src" [alt]="p.image.alt" [width]="p.image.width" [height]="p.image.height"
    decoding="async" referrerpolicy="no-referrer">
 }@else if(p.kind==='source'){<span>{{p.source}} @if(p.notice){<small>{{p.notice}}</small>}</span>}}`,
 styles:':host{display:inline;max-width:100%}img{max-width:100%;height:auto;vertical-align:middle}',
})
export class InlineRichImage{
 readonly projection=input.required<RichProjection,RichProjection>({transform:verifiedProjection});
}
