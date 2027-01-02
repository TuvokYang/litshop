import { afterNextRender, ChangeDetectionStrategy, Component, ElementRef, inject, input, output, viewChild } from '@angular/core';
import type { BoardGraphProjection } from '../../../../src/research-board-shell.js';
import { ResearchGraph } from '../research-board/research-graph';
import type { BoardSelection } from '../research-board/research-graph-store';
import { EventTrack } from '../research-board/event-track/event-track';
import { EVENT_TRACK_SOURCE } from '../research-board/event-track/event-track-store';
import { BoardPanelService } from './board-panel.service';

@Component({
  selector:'lit-browser-board-panel',
  standalone:true,
  imports:[ResearchGraph,EventTrack],
  providers:[
    BoardPanelService,
    {provide:EVENT_TRACK_SOURCE,useFactory:()=>{const panel=inject(BoardPanelService);return panel.source.bind(panel);}},
  ],
  changeDetection:ChangeDetectionStrategy.OnPush,
  template: `
    <section class="browser-research-board">
      <header class="research-board-header">{{projection().title}}</header>
      <div #body class="angular-board-body">
      <div #graph class="angular-board-graph">
        <lit-research-graph #renderedGraph [projection]="projection()" [locale]="locale()" (selectedTask)="selectedTask.emit($event)" />
      </div>
      <lit-board-event-track #track [availableHeight]="panel.availableHeight()" [locale]="locale()" />
      </div>
    </section>
  `,
  styles:':host{display:flex;flex:1;width:100%;height:100%;min-width:0;min-height:0}.angular-board-body{display:flex;flex:1;flex-direction:column;min-height:0;min-width:0;overflow:hidden}.angular-board-graph{min-width:0;min-height:0;flex:1;display:flex}lit-research-graph{flex:1;width:100%;height:100%}',
})
export class BrowserBoardPanel {
  readonly projection=input.required<BoardGraphProjection>();
  readonly locale=input<'zh-CN'|'en-US'>('zh-CN');
  readonly selectedTask=output<BoardSelection>();
  protected readonly panel=inject(BoardPanelService);
  private readonly body=viewChild.required<ElementRef<HTMLElement>>('body');
  private readonly graph=viewChild.required<ElementRef<HTMLElement>>('graph');
  private readonly renderedGraph=viewChild.required<ResearchGraph>('renderedGraph');
  private readonly track=viewChild.required<EventTrack>('track');
  constructor(){
    afterNextRender(()=>{
      this.panel.attach(this.body().nativeElement,this.graph().nativeElement);
      this.panel.start(this.projection(),(batch,view,animate)=>this.track().applyBatch(batch,view,{animateEntrance:animate}),(record,abort)=>this.renderedGraph().animateSignal(record,abort));
    });
  }
}
