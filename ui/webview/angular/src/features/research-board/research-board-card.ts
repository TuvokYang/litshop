import {ChangeDetectionStrategy, Component, input} from '@angular/core';
import type {BoardCardView} from './research-graph-store.js';

/** Attribute component preserves native button semantics and existing layout CSS. */
@Component({
  selector:'button[litBoardCard]',standalone:true,changeDetection:ChangeDetectionStrategy.OnPush,
  templateUrl:'./research-board-card.html',
  host:{
    'type':'button','[class]':'card().className','[disabled]':'card().disabled',
    '[style.left.px]':'card().at.x','[style.top.px]':'card().at.y','[style.width.px]':'card().at.width','[style.height.px]':'card().at.height',
    '[attr.data-board-node]':'card().id','[attr.data-checklist-complete]':'card().complete ? "true" : null',
    '[attr.data-role-source]':'card().presentation.roleSource','[attr.title]':'card().tooltip','[attr.aria-label]':'card().ariaLabel',
  },
})
export class ResearchBoardCard {readonly card=input.required<BoardCardView>();}
