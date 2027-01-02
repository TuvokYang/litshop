import { ChangeDetectionStrategy, Component, input } from '@angular/core';

/** Render an already resolved, owner-local SVG without replacing its native element. */
@Component({
  selector: 'img[litIcon]',
  standalone: true,
  changeDetection: ChangeDetectionStrategy.OnPush,
  template: '',
  host: { '[attr.src]': 'src()', 'alt': '', 'aria-hidden': 'true' },
})
export class Icon {
  readonly src = input.required<string>();
}

/** Attribute component keeps native button semantics, keyboard interaction and CSS. */
@Component({
  selector: 'button[litIconButton]',
  standalone: true,
  imports: [Icon],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: {
    'type': 'button',
    '[attr.aria-label]': 'label()',
    '[attr.title]': 'label()',
  },
  template: '<img litIcon [src]="iconSrc()" [class]="iconClass()">',
})
export class IconButton {
  readonly iconSrc = input.required<string>();
  readonly label = input.required<string>();
  readonly iconClass = input('');
}
