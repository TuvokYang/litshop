import { ChangeDetectionStrategy, Component, inject, type OnInit } from '@angular/core';
import { outputFromObservable } from '@angular/core/rxjs-interop';
import { LibraryPanel } from '../library';
import { NativeReaderStore } from '../native-reader';
import { NativeReaderOwnerStore } from './native-reader-owner-store';
import { Icon } from '../../shared/icon/icon';

@Component({selector:'lit-native-reader-owner-panel',standalone:true,changeDetection:ChangeDetectionStrategy.OnPush,
 imports:[LibraryPanel,Icon],providers:[NativeReaderStore,NativeReaderOwnerStore],templateUrl:'./native-reader-owner-panel.html',
 styleUrl:'./native-reader-owner-panel.css'})
export class NativeReaderOwnerPanel implements OnInit{
 protected readonly store=inject(NativeReaderOwnerStore);
 readonly notifications=outputFromObservable(this.store.notifications);
 ngOnInit():void{void this.store.start();}
}
