import {provideZonelessChangeDetection} from '@angular/core';
import {bootstrapApplication} from '@angular/platform-browser';
import {NativeSettingsWindow} from '../features/native-settings-window/native-settings-window';
import {NATIVE_SETTINGS_WINDOW_OWNER,prepareNativeSettingsWindowOwner} from '../features/native-settings-window/native-settings-window-owner';
// This exact supplied owner is the only mounting path. Ordinary preview,
// other native windows, iframes and VS Code never acquire this transport.
const owner=prepareNativeSettingsWindowOwner(window,document);
if(owner){
 void bootstrapApplication(NativeSettingsWindow,{providers:[provideZonelessChangeDetection(),{provide:NATIVE_SETTINGS_WINDOW_OWNER,useValue:owner}]})
  .then(app=>window.addEventListener('pagehide',()=>{try{app.destroy();}finally{owner.dispose();}},{once:true}))
  .catch(()=>owner.dispose());
}
