import {ChangeDetectionStrategy,Component,inject} from '@angular/core';
import {FormsModule} from '@angular/forms';
import {IconButton} from '../../shared/icon/icon';
import {MessageBody} from '../../shared/message-content/message-body';
import {ReaderAssistantStore} from './reader-assistant-store';

/** Mounted only by an explicitly attached owned reader child; no demo data. */
@Component({selector:'lit-native-reader-assistant',standalone:true,imports:[FormsModule,IconButton,MessageBody],providers:[ReaderAssistantStore],
  changeDetection:ChangeDetectionStrategy.OnPush,templateUrl:'./reader-assistant-panel.html',styleUrl:'./reader-assistant-panel.css'})
export class ReaderAssistantPanel {readonly store=inject(ReaderAssistantStore);}
