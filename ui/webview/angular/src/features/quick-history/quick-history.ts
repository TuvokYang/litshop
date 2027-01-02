import {ChangeDetectionStrategy,Component,inject,type OnInit} from '@angular/core';
import {QuickHistoryStore} from './quick-history-store';

@Component({
 selector:'lit-quick-history',standalone:true,providers:[QuickHistoryStore],
 changeDetection:ChangeDetectionStrategy.OnPush,templateUrl:'./quick-history.html',
 styles:':host{display:block;height:100%;overflow:auto;min-height:0;min-width:0}',
})
export class QuickHistoryComponent implements OnInit{
 protected readonly store=inject(QuickHistoryStore);
 ngOnInit(){this.store.start();}
}
