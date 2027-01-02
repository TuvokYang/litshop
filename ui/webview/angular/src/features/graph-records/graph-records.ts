import {ChangeDetectionStrategy,Component,effect,inject,input,untracked} from '@angular/core';
import type {ResearchSnapshot} from '../../../../src/contracts.js';
import type {CoordinatorSnapshot} from '../../../../src/coordinator-presentation.js';
import type {BoardEventBatch} from '../../../../src/board-event-journal.js';
import {IconButton} from '../../shared/icon/icon';
import {ModalComponent} from '../../shared/modal';
import {GraphRecordsStore} from './graph-records-store';

@Component({selector:'lit-graph-records',standalone:true,imports:[IconButton,ModalComponent],providers:[GraphRecordsStore],changeDetection:ChangeDetectionStrategy.OnPush,
 templateUrl:'./graph-records.html',styleUrl:'./graph-records.css'})
export class GraphRecords{
 readonly snapshot=input<ResearchSnapshot|null>(null);
 readonly coordinator=input<CoordinatorSnapshot|null>(null);
 readonly eventBatch=input<BoardEventBatch|null>(null);
 readonly centerX=input<number|null>(null);
 readonly store=inject(GraphRecordsStore);
 constructor(){effect(()=>{const snapshot=this.snapshot(),c=this.coordinator(),events=this.eventBatch();untracked(()=>{if(this.store.bindSnapshot(snapshot,c)&&events)this.store.admitBoardEvents(events);});});}
}
