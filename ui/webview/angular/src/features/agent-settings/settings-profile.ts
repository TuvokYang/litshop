import { ChangeDetectionStrategy, Component, inject, input, ElementRef, viewChildren } from '@angular/core';
import { AgentSettingsStore } from './settings-store';
import type { ProfileView } from './settings-presentation';

@Component({selector:'details[litSettingsProfile]',standalone:true,changeDetection:ChangeDetectionStrategy.OnPush,
 host:{class:'agent-profile-row','[open]':'profile().expanded','(toggle)':'store.toggle(profile(), $any($event.currentTarget).open)'},
 templateUrl:'./settings-profile.html'})
export class SettingsProfile {
 readonly profile=input.required<ProfileView>();
 protected readonly store=inject(AgentSettingsStore);
 private readonly buttons=viewChildren<ElementRef<HTMLButtonElement>>('tabButton');
 protected navigate(event:KeyboardEvent):void {
  this.store.navigateTabs(this.profile(),event,this.buttons().map(b=>b.nativeElement));
 }
}
