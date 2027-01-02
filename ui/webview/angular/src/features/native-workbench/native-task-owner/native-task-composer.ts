import {ChangeDetectionStrategy,Component,inject} from '@angular/core';
import {FormsModule} from '@angular/forms';
import {IconButton} from '../../../shared/icon/icon';
import {NATIVE_TASK_OWNER} from './native-task-owner-service';

@Component({selector:'lit-native-task-composer',standalone:true,imports:[FormsModule,IconButton],changeDetection:ChangeDetectionStrategy.OnPush,
 templateUrl:'./native-task-composer.html',styleUrl:'./native-task-composer.css'})
export class NativeTaskComposer{protected readonly owner=inject(NATIVE_TASK_OWNER,{optional:true});}
