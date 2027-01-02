import {ChangeDetectionStrategy,Component,computed,input} from '@angular/core';
import {RichFence} from '../../../shared/message-content/rich/rich-fence.js';
import type {RichProjection} from '../../../shared/message-content/rich/rich-projection.js';
import {verifiedDeclarativeDisclosure} from './declarative-html-artifact.js';

@Component({
 selector:'lit-declarative-artifact-view',standalone:true,
 imports:[RichFence],changeDetection:ChangeDetectionStrategy.OnPush,
 template:`
  @if(accepted();as projection){
   <small class="artifact-static-status">{{locale()==='zh-CN'?'安全交互 · 原生折叠，未执行 JS/CSS':'Safe interaction · native disclosures; JS/CSS not executed'}}</small>
   <lit-rich-fence [projection]="projection"></lit-rich-fence>
  }
 `,
 styles:':host{display:block;min-width:0;max-width:100%}',
})
export class DeclarativeArtifactView {
 readonly projection=input.required<RichProjection>();
 readonly locale=input<'zh-CN'|'en-US'>('zh-CN');
 readonly accepted=computed(()=>verifiedDeclarativeDisclosure(this.projection()));
}
