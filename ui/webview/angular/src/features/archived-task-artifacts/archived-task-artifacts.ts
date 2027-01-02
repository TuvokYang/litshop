import {ChangeDetectionStrategy,Component,inject,type OnDestroy} from '@angular/core';
import {ARCHIVED_TASK_ARTIFACT_OWNER} from './archived-task-owner';

/** Mounted only into the actual sealed-result owner's private child surface.
 * The service exclusively controls projection, selection and one-use intents. */
@Component({
 selector:'lit-archived-task-artifacts',standalone:true,
 changeDetection:ChangeDetectionStrategy.OnPush,
 templateUrl:'./archived-task-artifacts.html',
 styleUrl:'./archived-task-artifacts.css',
})
export class ArchivedTaskArtifacts implements OnDestroy{
 protected readonly owner=inject(ARCHIVED_TASK_ARTIFACT_OWNER,{optional:true});
 ngOnDestroy():void{this.owner?.dispose();}
}
