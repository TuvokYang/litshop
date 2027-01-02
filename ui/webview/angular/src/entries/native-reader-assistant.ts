import {provideZonelessChangeDetection} from '@angular/core';
import {bootstrapApplication} from '@angular/platform-browser';
import {ReaderAssistantPanel} from '../features/native-reader-assistant/reader-assistant-panel';
import {NATIVE_READER_ASSISTANT_PORT,prepareNativeReaderAssistantPort} from '../features/native-reader-assistant/reader-assistant-physical-port';
const port=prepareNativeReaderAssistantPort(window,document);
if(port){
  void port.ready().then(()=>{
    if(!port.current())return;
    return bootstrapApplication(ReaderAssistantPanel,{providers:[provideZonelessChangeDetection(),{provide:NATIVE_READER_ASSISTANT_PORT,useValue:port}]})
      .then(app=>window.addEventListener('pagehide',()=>{try{app.destroy();}finally{port.dispose();}},{once:true}));
  }).catch(()=>port.dispose());
  window.addEventListener('pagehide',()=>port.dispose(),{once:true});
}
