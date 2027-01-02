import {afterRenderEffect,Directive,ElementRef,inject,input} from '@angular/core';
export interface ArtifactPixels {readonly width:number;readonly height:number;readonly rgba:Uint8ClampedArray}
/** Only actual owner-decoded pixels: no SVG markup, data URL or file lookup. */
@Directive({selector:'canvas[litArtifactRaster]',standalone:true,
 host:{'[attr.width]':'pixels().width','[attr.height]':'pixels().height'}})
export class ArtifactRaster{
 readonly pixels=input.required<ArtifactPixels>({alias:'litArtifactRaster'});
 private readonly canvas=inject<ElementRef<HTMLCanvasElement>>(ElementRef).nativeElement;
 constructor(){
  afterRenderEffect({write:()=>{
   const {width,height,rgba}=this.pixels();
   if(!Number.isInteger(width)||!Number.isInteger(height)||width<1||height<1||width>224||height>224||rgba.length!==width*height*4)return;
   const context=this.canvas.getContext('2d');if(!context)return;
   const image=context.createImageData(width,height);image.data.set(rgba);context.putImageData(image,0,0);
  }});
 }
}
