import {provideZonelessChangeDetection} from '@angular/core';
import {bootstrapApplication} from '@angular/platform-browser';
import {NativeAddAgentForm,NATIVE_ADD_AGENT_PORT} from '../features/native-add-agent/native-add-agent-form';
import {prepareNativeAddAgentPort} from '../features/native-add-agent/native-add-agent-physical-port';
const port=prepareNativeAddAgentPort(window,document);
if(port){
 void port.ready().then(()=>{
  if(!port.current())return;
  return bootstrapApplication(NativeAddAgentForm,{providers:[provideZonelessChangeDetection(),{provide:NATIVE_ADD_AGENT_PORT,useValue:port}]})
   .then(app=>window.addEventListener('pagehide',()=>{try{app.destroy();}finally{port.dispose();}},{once:true}));
 }).catch(()=>port.dispose());
 window.addEventListener('pagehide',()=>port.dispose(),{once:true});
}
