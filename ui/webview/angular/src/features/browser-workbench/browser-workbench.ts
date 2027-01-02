import { afterNextRender, ChangeDetectionStrategy, Component, DestroyRef, inject, viewChild } from '@angular/core';
import { Icon, IconButton } from '../../shared/icon/icon';
import { BrowserChatHistory } from './browser-chat-history';
import { WorkbenchLayoutComponent } from '../../shared/workbench-layout';
import { WorkbenchMenubar } from '../../shared/workbench-chrome/workbench-menubar';
import { WorkbenchNotifications } from '../../shared/workbench-chrome/workbench-notifications';
import {NativeReaderChoices} from '../native-reader/native-reader-choices';
import { LibraryPanel } from '../library/library-panel';
import { ReadOnlyLibraryPort } from '../../core/read-only-library-port';
import { BrowserWorkbenchStore } from './browser-workbench-store';
import { WorkbenchPresentation } from './workbench-presentation';
import { WorkbenchSidebarComponent } from './sidebar';
import { BrowserBoardPanel } from './board-panel';
import { BrowserResearchView } from './browser-research-view';
import {NativeSettingsModal} from '../native-settings';

@Component({
  selector:'lit-browser-workbench',
  standalone:true,
  changeDetection:ChangeDetectionStrategy.OnPush,
  providers:[ReadOnlyLibraryPort,BrowserWorkbenchStore,WorkbenchPresentation],
  imports:[Icon,IconButton,BrowserChatHistory,WorkbenchLayoutComponent,WorkbenchMenubar,WorkbenchNotifications,WorkbenchSidebarComponent,LibraryPanel,NativeReaderChoices,BrowserBoardPanel,BrowserResearchView,NativeSettingsModal],
  templateUrl:'./browser-workbench.html',
  styleUrl:'./browser-workbench.css',
})
export class BrowserWorkbench {
  protected readonly workbench=inject(BrowserWorkbenchStore);
  protected readonly presentation=inject(WorkbenchPresentation);
  private readonly notifications=viewChild.required<WorkbenchNotifications>('notify');
  constructor(){
    const destroy=inject(DestroyRef);
    afterNextRender(()=>{
      const subscription=this.workbench.notificationEvents.subscribe(event=>this.notifications().record(event.category,event.source,event.time));
      destroy.onDestroy(()=>subscription.unsubscribe());
      void this.workbench.start();
    });
  }
}
