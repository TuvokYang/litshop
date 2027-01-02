// Deliberately not imported by any production/native/VScode owner.
// Builds only under the synthetic ACP acceptance entry configuration.
import {bootstrapApplication} from '@angular/platform-browser';
import {provideZonelessChangeDetection} from '@angular/core';
import {SyntheticFixtureOwner} from './synthetic-fixture-owner';
import {captureSyntheticFixtureTransport,SYNTHETIC_FIXTURE_TRANSPORT} from './synthetic-fixture-transport';

const transport=captureSyntheticFixtureTransport(window);
void bootstrapApplication(SyntheticFixtureOwner,{providers:[
 provideZonelessChangeDetection(),{provide:SYNTHETIC_FIXTURE_TRANSPORT,useValue:transport},
]}).catch(()=>{ /* No token, absolute path or internal transport response in logs. */ });
