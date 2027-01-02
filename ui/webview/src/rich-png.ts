const MAX_PNG=160*1024;
/** PNG byte identity, header, chunk lengths/CRCs and pixel bounds. Reject
 * animation, unknown chunks, trailing data, URL variants and SVG polyglots. */
function crc32(bytes:Uint8Array,begin:number,end:number){let c=0xffffffff;for(let i=begin;i<end;i++){c^=bytes[i]!;for(let j=0;j<8;j++)c=(c>>>1)^((c&1)?0xedb88320:0)}return (c^0xffffffff)>>>0}
export function checkedInlinePng(src:string):{src:string;width:number;height:number}|undefined{
 const prefix='data:image/png;base64,';if(!src.startsWith(prefix)||src.length>prefix.length+4*Math.ceil(MAX_PNG/3))return;
 const encoded=src.slice(prefix.length);if(!encoded||encoded.length%4!==0||!/^[A-Za-z0-9+/]+={0,2}$/.test(encoded))return;
 try{
  const raw=atob(encoded);if(raw.length<45||raw.length>MAX_PNG||btoa(raw)!==encoded)return;const b=Uint8Array.from(raw,c=>c.charCodeAt(0)),v=new DataView(b.buffer);
  if(![137,80,78,71,13,10,26,10].every((x,i)=>b[i]===x))return;
  let p=8,w=0,h=0,seenData=false,closedData=false,seenPalette=false,seenTransparency=false,colour=-1,depth=0,chunks=0;
  while(p+12<=b.length&&++chunks<=256){
   const n=v.getUint32(p);if(n>b.length-p-12)return;const type=raw.slice(p+4,p+8),data=p+8,end=data+n;
   if(crc32(b,p+4,end)!==v.getUint32(end))return;
   if(p===8){if(type!=='IHDR'||n!==13)return;w=v.getUint32(data);h=v.getUint32(data+4);depth=b[data+8]!;colour=b[data+9]!;const valid:Record<number,number[]>={0:[1,2,4,8,16],2:[8,16],3:[1,2,4,8],4:[8,16],6:[8,16]};if(!w||!h||w>2048||h>2048||w*h>1048576||!valid[colour]?.includes(depth)||b[data+10]!==0||b[data+11]!==0||b[data+12]!>1)return}
   else if(type==='PLTE'){if(seenData||seenPalette||!n||n%3!==0||n>768||colour===0||colour===4||colour===3&&n/3>2**depth)return;seenPalette=true}
   else if(type==='tRNS'){if(seenData||seenTransparency||colour===0&&n!==2||colour===2&&n!==6||colour===3&&(!seenPalette||!n||n>256)||colour===4||colour===6)return;seenTransparency=true}
   else if(type==='IDAT'){if(closedData||colour===3&&!seenPalette||!n)return;seenData=true}
   else if(type==='IEND'){if(n||!seenData||end+4!==b.length)return;return {src,width:w,height:h}}
   else if(!['sRGB','gAMA','cHRM','pHYs'].includes(type)||n!==({sRGB:1,gAMA:4,cHRM:32,pHYs:9} as Record<string,number>)[type])return;
   if(seenData&&type!=='IDAT')closedData=true;p=end+4;
  }
 }catch{return}
}
