import { computed, Injectable, inject, signal } from '@angular/core';
import { projectRichFences, verifiedProjection, type RichProjection } from './rich-projection';
import type { RichBatch, RichReference } from './rich-reference';

@Injectable({providedIn:'root'})
export class RichBatchResolver {
  private readonly cache=new WeakMap<RichBatch,readonly RichProjection[]>();
  resolve(reference:RichReference):RichProjection{
    const batch=reference.batch;
    let projected=this.cache.get(batch);
    if(!projected){projected=projectRichFences(batch.inputs);this.cache.set(batch,projected);}
    return verifiedProjection(projected[reference.index]??{kind:'source',source:'',notice:'预览不可用'});
  }
}
@Injectable()
export class RichReferenceStore{
  private readonly resolver=inject(RichBatchResolver);
  private readonly source=signal<RichReference|null>(null);
  readonly projection=computed(()=>{const reference=this.source();return reference?this.resolver.resolve(reference):null;});
  set(value:RichReference):void{this.source.set(value);}
}
