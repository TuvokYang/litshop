import { provideZonelessChangeDetection } from '@angular/core';
import { createApplication } from '@angular/platform-browser';
import { NATIVE_READER_OWNER_PORT } from '../native-reader';
import { connectPrivateNativeReader,NATIVE_LIBRARY_READS,type NativeLibraryErrorCode } from './native-library-read';
import { NativeReaderOwnerPanel } from './native-reader-owner-panel';
export interface NativeReaderOwnerMounted{destroy():void}
/** Explicit canonical private native document only. The ordinary HTTP
 * workbench cannot mount this owner or obtain raw native reader projections. */
export async function mountNativeReaderOwner(element:HTMLElement,onNotification?:(category:NativeLibraryErrorCode)=>void):Promise<NativeReaderOwnerMounted>{
 const window=element.ownerDocument.defaultView;
 const ports=window&&connectPrivateNativeReader(window,element.ownerDocument);
 if(!ports)throw Error('Private native reader owner unavailable');
 let app:Awaited<ReturnType<typeof createApplication>>;
 try{app=await createApplication({providers:[provideZonelessChangeDetection(),
  {provide:NATIVE_LIBRARY_READS,useValue:ports.reads},{provide:NATIVE_READER_OWNER_PORT,useValue:ports.reader}]});}
 catch(error){ports.dispose();throw error;}
 const mount=element.ownerDocument.createElement('lit-native-reader-owner-panel');
 try{
  element.append(mount);const ref=app.bootstrap(NativeReaderOwnerPanel,mount);
  const subscription=onNotification?ref.instance.notifications.subscribe(onNotification):undefined;
  let disposed=false;
  return {destroy(){if(disposed)return;disposed=true;subscription?.unsubscribe();try{app.destroy();}finally{ports.dispose();mount.remove();}}};
 }catch(error){try{app.destroy();}finally{ports.dispose();mount.remove();}throw error;}
}
