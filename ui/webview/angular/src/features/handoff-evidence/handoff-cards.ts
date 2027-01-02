import {ChangeDetectionStrategy,Component,inject} from '@angular/core';
import {NgTemplateOutlet} from '@angular/common';
import {Icon} from '../../shared/icon/icon';
import {HandoffEvidenceStore} from './handoff-evidence-store';

@Component({selector:'lit-handoff-cards',standalone:true,imports:[Icon,NgTemplateOutlet],changeDetection:ChangeDetectionStrategy.OnPush,
 templateUrl:'./handoff-cards.html',styleUrl:'./handoff-cards.css'})
export class HandoffCards{protected readonly store=inject(HandoffEvidenceStore);}
