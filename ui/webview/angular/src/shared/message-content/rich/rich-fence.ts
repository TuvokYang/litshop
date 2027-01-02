import {ChangeDetectionStrategy,Component,input} from '@angular/core';
import {SafeRichTree} from './safe-rich-tree.js';
import {verifiedProjection,type RichProjection} from './rich-projection.js';

@Component({
 selector:'lit-rich-fence',standalone:true,imports:[SafeRichTree],changeDetection:ChangeDetectionStrategy.OnPush,
 templateUrl:'./rich-fence.html',
 styles:':host{display:block;min-width:0;max-width:100%}',
})
export class RichFence{
 readonly projection=input.required<RichProjection,RichProjection>({transform:verifiedProjection});
}
