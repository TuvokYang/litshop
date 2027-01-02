//! Independent offscreen renderer -> trusted owner frame wire. No HTML/JS,
//! filesystem, URLs, native handles or generic app IPC; no runtime launcher.
//! The actual owner must first hold the separately admitted runtime + exact
//! InteractiveArtifactCandidate. Synthetic tests do not mint that witness.
use std::io::{self, Read};

const MAGIC:[u8;4]=*b"LAF1";
const HEADER_BYTES:usize=56;
const MAX_WIDTH:u32=1600;
const MAX_HEIGHT:u32=1200;
const MAX_FRAME_BYTES:usize=MAX_WIDTH as usize*MAX_HEIGHT as usize*4;
const MAX_CHUNK:usize=64*1024;
const MAX_FRAME_CHUNKS:usize=128;
const MAX_FRAMES_PER_OWNER:u64=9000;
const MAX_FRAME_WIRE_BYTES:usize=MAX_FRAME_BYTES+(MAX_FRAME_CHUNKS+2)*HEADER_BYTES;
type Nonce=[u8;16];

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Scope{nonce:Nonce,view_revision:u64}
impl Scope{fn valid(self)->bool{self.nonce.iter().any(|b|*b!=0)&&(1..=9_007_199_254_740_991).contains(&self.view_revision)}}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Kind{Begin=1,Chunk=2,End=3}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Header{
 kind:Kind,scope:Scope,sequence:u64,width:u32,height:u32,offset:u32,bytes:u32,
}
fn invalid()->io::Error{io::Error::new(io::ErrorKind::InvalidData,"invalid private renderer frame")}
impl Header{
 fn decode(raw:[u8;HEADER_BYTES])->io::Result<Self>{
  if raw[..4]!=MAGIC||raw[5..8]!=[0;3]{return Err(invalid())}
  let kind=match raw[4]{1=>Kind::Begin,2=>Kind::Chunk,3=>Kind::End,_=>return Err(invalid())};
  let mut nonce=[0;16];nonce.copy_from_slice(&raw[8..24]);
  let u64at=|i:usize|u64::from_le_bytes(raw[i..i+8].try_into().expect("fixed header"));
  let u32at=|i:usize|u32::from_le_bytes(raw[i..i+4].try_into().expect("fixed header"));
  let h=Self{kind,scope:Scope{nonce,view_revision:u64at(24)},sequence:u64at(32),width:u32at(40),height:u32at(44),offset:u32at(48),bytes:u32at(52)};
  if !h.scope.valid()||h.sequence==0||h.sequence>MAX_FRAMES_PER_OWNER{return Err(invalid())}
  match h.kind{
   Kind::Begin=>{if h.offset!=0||h.bytes!=0||frame_bytes(h.width,h.height).is_none(){return Err(invalid())}},
   Kind::Chunk=>{if h.width!=0||h.height!=0||h.bytes==0||h.bytes as usize>MAX_CHUNK{return Err(invalid())}},
   Kind::End=>{if h.width!=0||h.height!=0||h.offset!=0||h.bytes!=0{return Err(invalid())}},
  }
  Ok(h)
 }
 #[cfg(test)]
 fn encode(self)->[u8;HEADER_BYTES]{
  let mut out=[0;HEADER_BYTES];out[..4].copy_from_slice(&MAGIC);out[4]=self.kind as u8;out[8..24].copy_from_slice(&self.scope.nonce);
  for (i,value) in [(24,self.scope.view_revision),(32,self.sequence)]{out[i..i+8].copy_from_slice(&value.to_le_bytes())}
  for (i,value) in [(40,self.width),(44,self.height),(48,self.offset),(52,self.bytes)]{out[i..i+4].copy_from_slice(&value.to_le_bytes())}out
 }
}
fn frame_bytes(width:u32,height:u32)->Option<usize>{
 if width==0||height==0||width>MAX_WIDTH||height>MAX_HEIGHT{return None}
 let bytes=(width as usize).checked_mul(height as usize)?.checked_mul(4)?;
 (bytes<=MAX_FRAME_BYTES).then_some(bytes)
}
struct Pending{sequence:u64,width:u32,height:u32,expected:usize,chunks:usize,bgra:Vec<u8>}
#[derive(Debug,PartialEq,Eq)]
struct VerifiedFrame{sequence:u64,width:u32,height:u32,rgba:Box<[u8]>}
/// Only the trusted owner, not a decoder/child event, may create this after
/// actual reviewed native isolation. There is deliberately no production
/// constructor. Existing parent admission witness remains unconstructible.
#[allow(dead_code)]
enum VerifiedNativeRuntime{}
struct FrameIngress{
 scope:Scope,min_sequence:u64,pending:Option<Pending>,latest:Option<VerifiedFrame>,retired:bool,
}
impl FrameIngress{
 fn new(scope:Scope)->Option<Self>{scope.valid().then_some(Self{scope,min_sequence:1,pending:None,latest:None,retired:false})}
 fn retire(&mut self){self.retired=true;self.pending=None;self.latest=None;}
 fn read_next(&mut self,reader:&mut impl Read)->io::Result<bool>{
  let result=self.read_inner(reader);
  // A malformed/truncated/wrong-owner/replayed record is terminal. Do not
  // scan/resynchronize an untrusted pipe or reuse bytes from another view.
  if result.is_err(){self.retire()}
  result
 }
 fn read_inner(&mut self,reader:&mut impl Read)->io::Result<bool>{
  if self.retired{return Err(invalid())}
  let mut raw=[0;HEADER_BYTES];reader.read_exact(&mut raw)?;
  let h=Header::decode(raw)?;
  if h.scope!=self.scope||h.sequence!=self.min_sequence{return Err(invalid())}
  match h.kind{
   Kind::Begin=>{
    if self.pending.is_some(){return Err(invalid())}
    let expected=frame_bytes(h.width,h.height).ok_or_else(invalid)?;
    self.pending=Some(Pending{sequence:h.sequence,width:h.width,height:h.height,expected,chunks:0,bgra:Vec::with_capacity(expected)});
    Ok(false)
   }
   Kind::Chunk=>{
    let p=self.pending.as_mut().ok_or_else(invalid)?;
    let count=h.bytes as usize;
    if count==0||count>MAX_CHUNK||p.chunks>=MAX_FRAME_CHUNKS||h.offset as usize!=p.bgra.len()||p.bgra.len().checked_add(count).is_none_or(|end|end>p.expected){return Err(invalid())}
    let start=p.bgra.len();p.bgra.resize(start+count,0);reader.read_exact(&mut p.bgra[start..])?;p.chunks+=1;
    Ok(false)
   }
   Kind::End=>{
    let p=self.pending.take().ok_or_else(invalid)?;
    if p.bgra.len()!=p.expected||p.sequence!=h.sequence{return Err(invalid())}
    // First offscreen profile deliberately requires opaque BGRA. It avoids
    // guessing an unreviewed platform's premultiply/alpha semantics. The
    // engine must paint an opaque trusted shell or the frame is unavailable.
    let mut pixels=p.bgra;
    for pixel in pixels.chunks_exact_mut(4){if pixel[3]!=255{return Err(invalid())}pixel.swap(0,2);}
    self.min_sequence=self.min_sequence.checked_add(1).ok_or_else(invalid)?;
    self.latest=Some(VerifiedFrame{sequence:p.sequence,width:p.width,height:p.height,rgba:pixels.into_boxed_slice()});
    Ok(true)
   }
  }
 }
 /// Owner must paint only the latest complete frame; no enqueue/backlog. Bytes
 /// are inaccessible after retirement. Never give the child app IPC authority.
 fn latest(&self)->Option<&VerifiedFrame>{if self.retired{None}else{self.latest.as_ref()}}
}
#[allow(dead_code)]
fn admitted_ingress(_runtime:&VerifiedNativeRuntime,scope:Scope)->Option<FrameIngress>{FrameIngress::new(scope)}

/// Closed owner-to-child input vocabulary. No native/system shortcuts,
/// clipboard, file/drop, URL, device handle, host dispatch or arbitrary JSON.
/// Actual trusted native gesture binding is required before calling this
/// lane. These are typed local prototype values, not public browser messages.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Key{Enter,Escape,Backspace,Delete,ArrowLeft,ArrowRight,ArrowUp,ArrowDown,Home,End,Tab,Space}
#[derive(Clone,Debug,PartialEq,Eq)]
enum UserInput{
 Focus,Blur,Move{x:u32,y:u32},Press{x:u32,y:u32},Release{x:u32,y:u32},
 Wheel{x:u32,y:u32,dx:i32,dy:i32},KeyDown(Key),KeyUp(Key),Text(String),
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct DisplayWitness{scope:Scope,sequence:u64,width:u32,height:u32}
struct InputGate{scope:Scope,presented:Option<DisplayWitness>,focused:bool,pressed:bool,retired:bool}
impl InputGate{
 fn new(scope:Scope)->Option<Self>{scope.valid().then_some(Self{scope,presented:None,focused:false,pressed:false,retired:false})}
 /// Actual owner calls only after painting a verified complete frame; a
 /// proposed child frame is not input authority. Scope/geometry changes
 /// retire outstanding input. Do not supply guessed display metadata.
 fn present(&mut self,scope:Scope,frame:&VerifiedFrame)->bool{
  if self.retired||scope!=self.scope||frame_bytes(frame.width,frame.height)!=Some(frame.rgba.len())||frame.sequence==0||frame.sequence>MAX_FRAMES_PER_OWNER{return false}
  if let Some(old)=self.presented{
   if frame.sequence<=old.sequence{return false}
   if frame.width!=old.width||frame.height!=old.height{self.focused=false;self.pressed=false;}
  }
  self.presented=Some(DisplayWitness{scope,sequence:frame.sequence,width:frame.width,height:frame.height});true
 }
 fn retire(&mut self){self.retired=true;self.presented=None;self.focused=false;self.pressed=false;}
 fn admit(&mut self,witness:DisplayWitness,input:UserInput)->Option<UserInput>{
  if self.retired||self.presented!=Some(witness)||witness.scope!=self.scope{return None}
  let inside=|x:u32,y:u32|x<witness.width&&y<witness.height;
  match &input{
   UserInput::Focus=>{if self.focused{return None}self.focused=true;},
   UserInput::Blur=>{if !self.focused{return None}self.focused=false;self.pressed=false;},
   UserInput::Move{x,y}=>{if !self.focused||!inside(*x,*y){return None}},
   UserInput::Press{x,y}=>{if !self.focused||self.pressed||!inside(*x,*y){return None}self.pressed=true;},
   UserInput::Release{x,y}=>{if !self.focused||!self.pressed||!inside(*x,*y){return None}self.pressed=false;},
   UserInput::Wheel{x,y,dx,dy}=>{if !self.focused||!inside(*x,*y)||(*dx==0&&*dy==0)||dx.unsigned_abs()>1200||dy.unsigned_abs()>1200{return None}},
   UserInput::KeyDown(_)|UserInput::KeyUp(_)=>{if !self.focused{return None}},
   UserInput::Text(text)=>{if !self.focused||text.is_empty()||text.len()>256||text.chars().any(char::is_control){return None}},
  }
  Some(input)
 }
}
#[allow(dead_code)]
fn admitted_input(_runtime:&VerifiedNativeRuntime,scope:Scope)->Option<InputGate>{InputGate::new(scope)}

#[cfg(test)]
mod tests{
 use super::*;use std::io::Cursor;
 const S:Scope=Scope{nonce:[7;16],view_revision:9};
 fn header(kind:Kind,seq:u64,w:u32,h:u32,offset:u32,bytes:u32)->Header{Header{kind,scope:S,sequence:seq,width:w,height:h,offset,bytes}}
 fn wire(h:Header,body:&[u8])->Cursor<Vec<u8>>{let mut v=h.encode().to_vec();v.extend_from_slice(body);Cursor::new(v)}
 fn begin(g:&mut FrameIngress,seq:u64,w:u32,h:u32)->io::Result<bool>{g.read_next(&mut wire(header(Kind::Begin,seq,w,h,0,0),&[]))}
 fn chunk(g:&mut FrameIngress,seq:u64,offset:u32,b:&[u8])->io::Result<bool>{g.read_next(&mut wire(header(Kind::Chunk,seq,0,0,offset,b.len() as u32),b))}
 fn end(g:&mut FrameIngress,seq:u64)->io::Result<bool>{g.read_next(&mut wire(header(Kind::End,seq,0,0,0,0),&[]))}
 #[test]fn exact_opaque_frame_atomic_and_replaces_latest_without_queue(){
  let mut g=FrameIngress::new(S).unwrap();
  assert!(!begin(&mut g,1,2,1).unwrap());assert!(g.latest().is_none());
  assert!(!chunk(&mut g,1,0,&[3,2,1]).unwrap());assert!(g.latest().is_none());
  assert!(!chunk(&mut g,1,3,&[255,8,7,6,255]).unwrap());assert!(g.latest().is_none());
  assert!(end(&mut g,1).unwrap());
  assert_eq!(g.latest().unwrap().rgba.as_ref(),&[1,2,3,255,6,7,8,255]);
  assert_eq!(g.latest().unwrap().sequence,1);
  assert!(!begin(&mut g,2,1,1).unwrap());assert_eq!(g.latest().unwrap().sequence,1);
  assert!(!chunk(&mut g,2,0,&[10,20,30,255]).unwrap());assert!(end(&mut g,2).unwrap());
  assert_eq!(g.latest().unwrap().sequence,2);assert_eq!(g.latest().unwrap().rgba.as_ref(),&[30,20,10,255]);
  g.retire();assert!(g.latest().is_none());assert!(begin(&mut g,3,1,1).is_err());
 }
 #[test]fn every_malformed_header_wrong_scope_and_replay_retire(){
  for mutate in [
   |h:&mut Header|h.scope.nonce=[8;16],|h:&mut Header|h.scope.view_revision=10,
   |h:&mut Header|h.sequence=2,|h:&mut Header|h.width=MAX_WIDTH+1,
   |h:&mut Header|h.height=0,|h:&mut Header|h.offset=1,|h:&mut Header|h.bytes=1,
  ]{
   let mut g=FrameIngress::new(S).unwrap();let mut h=header(Kind::Begin,1,1,1,0,0);mutate(&mut h);
   assert!(g.read_next(&mut wire(h,&[])).is_err());assert!(g.retired);assert!(g.latest().is_none());assert!(begin(&mut g,1,1,1).is_err());
  }
  let mut g=FrameIngress::new(S).unwrap();let mut raw=header(Kind::Begin,1,1,1,0,0).encode();raw[4]=99;assert!(g.read_next(&mut Cursor::new(raw)).is_err());
  let mut g=FrameIngress::new(S).unwrap();assert!(!begin(&mut g,1,1,1).unwrap());assert!(!chunk(&mut g,1,0,&[0,0,0,255]).unwrap());assert!(end(&mut g,1).unwrap());assert!(begin(&mut g,1,1,1).is_err());assert!(g.latest().is_none());
 }
 #[test]fn sparse_reordered_truncated_oversized_or_nonopaque_bytes_fail_closed(){
  let bad=[(1,vec![1,2,3,255]),(0,vec![0;5]),(0,vec![0;MAX_CHUNK+1])];
  for (offset,bytes) in bad{let mut g=FrameIngress::new(S).unwrap();begin(&mut g,1,1,1).unwrap();assert!(chunk(&mut g,1,offset,&bytes).is_err());assert!(g.retired);}
  let mut g=FrameIngress::new(S).unwrap();begin(&mut g,1,1,1).unwrap();assert!(g.read_next(&mut wire(header(Kind::Chunk,1,0,0,0,4),&[1,2])).is_err());assert!(g.latest().is_none());
  let mut g=FrameIngress::new(S).unwrap();begin(&mut g,1,1,1).unwrap();chunk(&mut g,1,0,&[1,2,3]).unwrap();assert!(end(&mut g,1).is_err());
  let mut g=FrameIngress::new(S).unwrap();begin(&mut g,1,1,1).unwrap();chunk(&mut g,1,0,&[1,2,3,0]).unwrap();assert!(end(&mut g,1).is_err());assert!(g.latest().is_none());
 }
 #[test]fn actual_stream_reader_uses_bounded_framing_not_child_identifiers_or_generic_ipc(){
  let mut data=Vec::new();for h in [header(Kind::Begin,1,1,1,0,0),header(Kind::Chunk,1,0,0,0,4),header(Kind::End,1,0,0,0,0)]{data.extend(h.encode());if h.kind==Kind::Chunk{data.extend([1,2,3,255]);}}
  // Simulate a real OS pipe with single byte partial reads rather than
  // assuming read() returns an entire header or payload.
  struct One<R>(R);impl<R:Read> Read for One<R>{fn read(&mut self,out:&mut[u8])->io::Result<usize>{if out.is_empty(){Ok(0)}else{self.0.read(&mut out[..1])}}}
  let mut pipe=One(Cursor::new(data));let mut g=FrameIngress::new(S).unwrap();
  assert!(!g.read_next(&mut pipe).unwrap());assert!(!g.read_next(&mut pipe).unwrap());assert!(g.read_next(&mut pipe).unwrap());assert_eq!(g.latest().unwrap().rgba.as_ref(),&[3,2,1,255]);
  assert!(g.read_next(&mut pipe).is_err());assert!(g.latest().is_none());
 }
 #[cfg(unix)]
 #[test]fn actual_kernel_pipe_stream_partial_frame_and_disconnect_retirement(){
  use std::{io::Write,os::unix::net::UnixStream,thread};
  let (mut owner,mut child)=UnixStream::pair().unwrap();
  let writer=thread::spawn(move||{
   let mut raw=Vec::new();
   for h in [header(Kind::Begin,1,1,1,0,0),header(Kind::Chunk,1,0,0,0,4),header(Kind::End,1,0,0,0,0)]{
    raw.extend(h.encode());if h.kind==Kind::Chunk{raw.extend([8,7,6,255]);}
   }
   for part in raw.chunks(7){child.write_all(part).unwrap();}
   child.write_all(&header(Kind::Begin,2,1,1,0,0).encode()[..12]).unwrap();
  });
  let mut g=FrameIngress::new(S).unwrap();
  assert!(!g.read_next(&mut owner).unwrap());assert!(!g.read_next(&mut owner).unwrap());assert!(g.read_next(&mut owner).unwrap());
  assert_eq!(g.latest().unwrap().rgba.as_ref(),&[6,7,8,255]);
  assert!(g.read_next(&mut owner).is_err());assert!(g.latest().is_none());
  writer.join().unwrap();
 }

 #[test]fn physical_owner_input_is_bound_to_actual_painted_scope_frame_and_closed_vocabulary(){
  let mut stream=FrameIngress::new(S).unwrap();begin(&mut stream,1,2,1).unwrap();
  chunk(&mut stream,1,0,&[0,0,0,255,0,0,0,255]).unwrap();end(&mut stream,1).unwrap();
  let mut gate=InputGate::new(S).unwrap();let frame=stream.latest().unwrap();
  assert!(gate.present(S,frame));let witness=gate.presented.unwrap();
  assert!(gate.admit(witness,UserInput::Press{x:0,y:0}).is_none());
  assert!(gate.admit(DisplayWitness{scope:Scope{nonce:[8;16],view_revision:9},..witness},UserInput::Focus).is_none());
  assert!(gate.admit(witness,UserInput::Focus).is_some());
  assert!(gate.admit(witness,UserInput::Press{x:2,y:0}).is_none());
  assert!(gate.admit(witness,UserInput::Press{x:1,y:0}).is_some());
  assert!(gate.admit(witness,UserInput::Press{x:1,y:0}).is_none());
  assert!(gate.admit(witness,UserInput::Move{x:0,y:0}).is_some());
  assert!(gate.admit(witness,UserInput::Release{x:0,y:0}).is_some());
  assert!(gate.admit(witness,UserInput::Release{x:0,y:0}).is_none());
  assert!(gate.admit(witness,UserInput::Wheel{x:0,y:0,dx:i32::MIN,dy:0}).is_none());
  assert!(gate.admit(witness,UserInput::Wheel{x:0,y:0,dx:0,dy:120}).is_some());
  assert!(gate.admit(witness,UserInput::Text("中文".into())).is_some());
  assert!(gate.admit(witness,UserInput::Text("x\ny".into())).is_none());
  assert!(gate.admit(witness,UserInput::Text("x".repeat(257))).is_none());
  for key in [Key::Enter,Key::Escape,Key::Backspace,Key::Delete,Key::ArrowLeft,Key::ArrowRight,Key::ArrowUp,Key::ArrowDown,Key::Home,Key::End,Key::Tab,Key::Space]{
   assert!(gate.admit(witness,UserInput::KeyDown(key)).is_some());assert!(gate.admit(witness,UserInput::KeyUp(key)).is_some());
  }
  begin(&mut stream,2,1,1).unwrap();chunk(&mut stream,2,0,&[0,0,0,255]).unwrap();end(&mut stream,2).unwrap();
  assert!(gate.present(S,stream.latest().unwrap()));let next=gate.presented.unwrap();
  assert!(gate.admit(witness,UserInput::Focus).is_none());assert!(gate.admit(next,UserInput::Text("x".into())).is_none());
  assert!(gate.admit(next,UserInput::Focus).is_some());assert!(gate.admit(next,UserInput::Blur).is_some());
  assert!(gate.admit(next,UserInput::KeyDown(Key::Enter)).is_none());
  gate.retire();assert!(gate.admit(next,UserInput::Focus).is_none());assert!(!gate.present(S,stream.latest().unwrap()));
 }

 #[test]fn total_frame_bytes_fragment_count_and_owner_sequence_have_independent_caps(){
  assert_eq!(MAX_FRAME_BYTES,7_680_000);assert_eq!(MAX_FRAME_WIRE_BYTES,7_687_280);
  assert_eq!(MAX_FRAME_BYTES*2,15_360_000);
  let mut g=FrameIngress::new(S).unwrap();begin(&mut g,1,64,1).unwrap();
  for i in 0..MAX_FRAME_CHUNKS{assert!(!chunk(&mut g,1,i as u32,&[255]).unwrap());}
  assert!(chunk(&mut g,1,MAX_FRAME_CHUNKS as u32,&[255]).is_err());assert!(g.latest().is_none());
  assert!(Header::decode(header(Kind::Begin,MAX_FRAMES_PER_OWNER+1,1,1,0,0).encode()).is_err());
  let mut g=FrameIngress::new(S).unwrap();begin(&mut g,1,MAX_WIDTH,MAX_HEIGHT).unwrap();
  let block=vec![255;MAX_CHUNK];let mut offset=0;
  while offset<MAX_FRAME_BYTES{let n=(MAX_FRAME_BYTES-offset).min(MAX_CHUNK);chunk(&mut g,1,offset as u32,&block[..n]).unwrap();offset+=n;}
  assert!(end(&mut g,1).unwrap());assert_eq!(g.latest().unwrap().rgba.len(),MAX_FRAME_BYTES);
 }

}
