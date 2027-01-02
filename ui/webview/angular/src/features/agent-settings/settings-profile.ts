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
  const controls=this.buttons(),at=controls.findIndex(b=>b.nativeElement===event.target);
  if(at<0)return;
  let next:number;
  switch(event.key){
   case 'ArrowLeft':next=(at+controls.length-1)%controls.length;break;
   case 'ArrowRight':next=(at+1)%controls.length;break;
   case 'Home':next=0;break;
   case 'End':next=controls.length-1;break;
   default:return;
  }
  event.preventDefault();const tab=this.profile().tabs[next];if(tab){this.store.selectTab(this.profile(),tab.key);controls[next]?.nativeElement.focus();}
 }
}
