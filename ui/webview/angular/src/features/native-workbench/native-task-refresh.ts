import {DestroyRef,inject,Injectable} from '@angular/core';
import {Subject} from 'rxjs';
import type {NativeTaskRefreshReason} from './native-task-owner';
/** Local notification edge, not a new backend command. */
@Injectable()
export class NativeTaskRefreshBus{
 private readonly subject=new Subject<NativeTaskRefreshReason>();
 readonly events=this.subject.asObservable();
 constructor(){inject(DestroyRef).onDestroy(()=>this.subject.complete());}
 notify(reason:NativeTaskRefreshReason){this.subject.next(reason);}
}
