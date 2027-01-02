import {ChangeDetectionStrategy,Component,effect,forwardRef,inject,untracked,viewChild,type OnInit} from '@angular/core';
import {ResearchComposer,RESEARCH_COMPOSER_HOST} from '../research-composer';
import {ResearchConversation} from '../research-conversation';
import {SyntheticFixtureStore} from './synthetic-fixture-store';

/** Test-only shell. The real synthetic DTO exposes no scheduler projection;
 * do not invent graph nodes, agents, permission grants, or tool statistics. */
@Component({
 selector:'lit-synthetic-fixture-owner',standalone:true,changeDetection:ChangeDetectionStrategy.OnPush,
 imports:[ResearchConversation,ResearchComposer],
 providers:[SyntheticFixtureStore,{provide:RESEARCH_COMPOSER_HOST,useExisting:forwardRef(()=>SyntheticFixtureStore)}],
 templateUrl:'./synthetic-fixture-owner.html',styleUrl:'./synthetic-fixture-owner.css',
 host:{'(window:pagehide)':'store.retire()'},
})
export class SyntheticFixtureOwner implements OnInit{
 protected readonly store=inject(SyntheticFixtureStore);
 private readonly composer=viewChild(ResearchComposer);
 constructor(){effect(()=>{
  const rejected=this.store.rejection(),composer=this.composer();if(rejected&&composer)untracked(()=>{composer.store.rejectUnsent(rejected);this.store.clearRejection(rejected);});
 });}
 ngOnInit(){this.store.start();}
}
