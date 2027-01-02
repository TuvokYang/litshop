import {ChangeDetectionStrategy,Component,inject,input} from '@angular/core';
import {ModalComponent} from '../../shared/modal';
import {HandoffEvidenceStore} from './handoff-evidence-store';

@Component({selector:'lit-research-evidence',standalone:true,imports:[ModalComponent],changeDetection:ChangeDetectionStrategy.OnPush,
 templateUrl:'./research-evidence.html',styleUrl:'./research-evidence.css'})
export class ResearchEvidence{
 readonly centerX=input<number|null>(null);
 protected readonly store=inject(HandoffEvidenceStore);
}
