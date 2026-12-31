//! Real private stdio owner transport plus synthetic HTTP on 127.0.0.1 only.
//! No external authorization server/client, credentials, network destination,
//! user library or real native UI is involved.
use anyhow::{Context, Result};
use litshop_rpc::{
    application_request::Method, application_response::Result as Reply, frame::Direction,
    host_request::Method as HostMethod, host_response::Result as HostReply,
    inbound_mcp_entry::Value as Entry, *,
};
use serde_json::{json,Value};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::{TcpListener,TcpStream},
    path::{Path,PathBuf},
    process::{Child,ChildStdin,ChildStdout,Command,Stdio},
    time::{Duration,Instant},
};

struct Peer {
    child: Child,
    input:Option<ChildStdin>,
    output:ChildStdout,
    id:u64,
    session:String,
    reviews:u64,
}
impl Drop for Peer {
    fn drop(&mut self) {
        self.input.take();
        let deadline=Instant::now()+Duration::from_secs(5);
        loop {
            if self.child.try_wait().ok().flatten().is_some(){return}
            if Instant::now()>=deadline{let _=self.child.kill();let _=self.child.wait();return}
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
impl Peer {
    fn spawn(lib:&Path,store:Option<&Path>,port:u16,claims:bool)->Result<Self>{
        let mut cmd=Command::new(env!("CARGO_BIN_EXE_litshopd"));
        cmd.arg("--library").arg(lib);
        if let Some(store)=store{cmd.arg("--inbound-mcp-owner-store").arg(store).arg("--inbound-mcp-owner-port").arg(port.to_string());}
        let mut child=cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let input=child.stdin.take();let output=child.stdout.take().context("output")?;
        let mut peer=Self{child,input,output,id:0,session:String::new(),reviews:0};
        let Reply::Capabilities(c)=peer.request(Method::Initialize(Initialize{protocol_version:1,client_name:"synthetic-native-owner".into(),host:Some(HostCapabilities{inbound_mcp_review:claims,..Default::default()})}),None)? else{panic!("capabilities missing")};
        assert_eq!(c.inbound_mcp_owner,store.is_some()&&claims);
        assert!(!c.mutation&&!c.agent_settings_owner&&!c.research_read&&!c.agent_runtime_bridge);
        assert_eq!(c.inbound_mcp_session.is_empty(),!c.inbound_mcp_owner);
        peer.session=c.inbound_mcp_session;Ok(peer)
    }
    // None forbids receiving any reverse request. Some((approved,corrupt))
    // returns only the actual exact challenge; corrupt exercises confusion.
    fn request(&mut self,method:Method,review:Option<(bool,bool)>)->Result<Reply>{
        self.id+=1;
        let input=self.input.as_mut().context("owner closed")?;
        write_frame(input,&Frame{direction:Some(Direction::ApplicationRequest(ApplicationRequest{request_id:self.id,method:Some(method.clone())}))})?;
        let frame=read_frame(&mut self.output)?.context("response")?;
        let frame=if let Some(Direction::HostRequest(ref host))=frame.direction{
            let (confirmed,corrupt)=review.expect("unexpected reverse review");
            self.reviews+=1;assert_eq!(host.request_id,self.reviews);
            let Some(HostMethod::ReviewInboundMcpControl(challenge))=host.method.clone() else{panic!("unknown Host review")};
            let Method::InboundMcpControl(ref requested)=method else{panic!("unrelated review")};
            assert_eq!(challenge.requested.as_ref(),Some(requested));
            assert!(challenge.resource.starts_with("http://127.0.0.1:"));
            let mut challenged=challenge;
            if corrupt{challenged.review_id="wrong-nonce".into();}
            write_frame(input,&Frame{direction:Some(Direction::HostResponse(HostResponse{request_id:host.request_id,result:Some(HostReply::InboundMcpControlDecision(InboundMcpControlDecision{reviewed:Some(challenged),confirmed}))}))})?;
            read_frame(&mut self.output)?.context("owner result")?
        } else {assert!(review.is_none(),"missing native owner confirmation");frame};
        let Some(Direction::ApplicationResponse(response))=frame.direction else{panic!("invalid response")};
        assert_eq!(response.request_id,self.id);Ok(response.result.context("result")?)
    }
    fn status_req(&self)->Method{
        Method::InboundMcpStatus(InboundMcpStatusRequest{owner_session:self.session.clone(),after_id:String::new(),limit:16})
    }
    fn status(&mut self)->Result<InboundMcpStatus>{
        match self.request(self.status_req(),None)?{Reply::InboundMcpStatus(v)=>Ok(v),other=>anyhow::bail!("status unavailable: {other:?}")}
    }
    fn op(&self,v:&InboundMcpStatus,op:InboundMcpOperation,target:&str)->Method{
        Method::InboundMcpControl(InboundMcpControlRequest{owner_session:self.session.clone(),view_id:v.view_id.clone(),operation:op as i32,target_id:target.into()})
    }
    fn action(&mut self,v:&InboundMcpStatus,op:InboundMcpOperation,target:&str,confirmed:bool,corrupt:bool)->Result<Reply>{
        self.request(self.op(v,op,target),Some((confirmed,corrupt)))
    }
    fn await_view(&mut self,f:impl Fn(&InboundMcpStatus)->bool)->Result<InboundMcpStatus>{
        let deadline=Instant::now()+Duration::from_secs(6);
        loop{let v=self.status()?;if f(&v){return Ok(v)};assert!(Instant::now()<deadline,"state not reached: {:?}",v.state);std::thread::sleep(Duration::from_millis(20));}
    }
    fn close(&mut self)->Result<()> {
        self.input.take();let deadline=Instant::now()+Duration::from_secs(6);
        loop{if let Some(status)=self.child.try_wait()?{assert!(status.success());return Ok(())}
            assert!(Instant::now()<deadline,"daemon failed to close");std::thread::sleep(Duration::from_millis(20));}
    }
}
fn fixture()->Result<(tempfile::TempDir,PathBuf,PathBuf,u16)>{
    let tmp=tempfile::tempdir()?;let lib=tmp.path().join("synthetic-library");drop(litshop_core::Library::open(&lib)?);
    let store=tmp.path().join("private-authorization");
    let mut maker=std::fs::DirBuilder::new();
    #[cfg(unix)] {use std::os::unix::fs::DirBuilderExt;maker.mode(0o700);}
    maker.create(&store)?;
    let port=TcpListener::bind(("127.0.0.1",0))?.local_addr()?.port();
    Ok((tmp,lib,store,port))
}
fn accepted(reply:Reply,yes:bool){assert!(matches!(reply,Reply::InboundMcpControlResult(v) if v.accepted==yes));}
fn status(reply:Reply,code:i32){assert!(matches!(reply,Reply::Error(e) if e.code==code));}
fn state(v:&InboundMcpStatus,s:InboundMcpState)->bool{v.state==s as i32}
fn unavailable_listener(port:u16)->bool{TcpStream::connect_timeout(&([127,0,0,1],port).into(),Duration::from_millis(200)).is_err()}

#[test]
fn ordinary_forgery_and_unconfirmed_owner_cannot_bind_listener()->Result<()> {
    let (_tmp,lib,store,port)=fixture()?;
    {
        let mut peer=Peer::spawn(&lib,None,port,true)?;
        status(peer.request(peer.status_req(),None)?,-32090);
        let request=Method::InboundMcpControl(InboundMcpControlRequest{owner_session:"forged".into(),view_id:"forged".into(),operation:InboundMcpOperation::Start as i32,target_id:String::new()});
        status(peer.request(request,None)?,-32090);assert_eq!(peer.reviews,0);
        peer.close()?;
    }
    {
        let mut peer=Peer::spawn(&lib,Some(&store),port,false)?;
        status(peer.request(peer.status_req(),None)?,-32090);peer.close()?;
    }
    let mut peer=Peer::spawn(&lib,Some(&store),port,true)?;
    let initial=peer.status()?;assert!(state(&initial,InboundMcpState::Stopped));
    assert!(unavailable_listener(port));assert_eq!(std::fs::read_dir(&store)?.count(),0);
    let stale=peer.op(&initial,InboundMcpOperation::Start,"");
    accepted(peer.action(&initial,InboundMcpOperation::Start,"",false,false)?,false);
    status(peer.request(stale,None)?,-32091);
    let v=peer.status()?;
    status(peer.action(&v,InboundMcpOperation::Start,"",true,true)?,-32091);
    assert!(unavailable_listener(port));assert_eq!(std::fs::read_dir(&store)?.count(),0);
    peer.close()?;Ok(())
}

fn http(port:u16,method:&str,path:&str,headers:&[(&str,&str)],body:&str)->Result<(u16,BTreeMap<String,String>,String)>{
    let mut conn=TcpStream::connect(("127.0.0.1",port))?;
    conn.set_read_timeout(Some(Duration::from_secs(4)))?;conn.set_write_timeout(Some(Duration::from_secs(4)))?;
    write!(conn,"{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Length: {}\r\n",body.len())?;
    for (k,v) in headers{write!(conn,"{k}: {v}\r\n")?;}
    write!(conn,"\r\n{body}")?;conn.flush()?;
    let mut response=String::new();conn.read_to_string(&mut response)?;
    let (head,body)=response.split_once("\r\n\r\n").context("HTTP response")?;
    let mut lines=head.lines();let code=lines.next().context("status line")?.split_whitespace().nth(1).context("status")?.parse()?;
    let headers=lines.filter_map(|s|s.split_once(':')).map(|(k,v)|(k.trim().to_ascii_lowercase(),v.trim().to_owned())).collect();
    Ok((code,headers,body.to_owned()))
}
const REDIRECT:&str="http://127.0.0.1:38444/callback";
const VERIFIER:&str="dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CHALLENGE:&str="E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
fn encode(s:&str)->String {
    s.bytes().map(|b|if b.is_ascii_alphanumeric()||b"-._~".contains(&b){(b as char).to_string()}else{format!("%{b:02X}")}).collect()
}
fn form(fields:&[(&str,&str)])->String{fields.iter().map(|(k,v)|format!("{}={}",encode(k),encode(v))).collect::<Vec<_>>().join("&")}
fn register(port:u16)->Result<String>{
    let (code,_,body)=http(port,"POST","/oauth/register",&[("Content-Type","application/json")],&json!({"client_name":"Synthetic MCP client","redirect_uris":[REDIRECT],"grant_types":["authorization_code","refresh_token"],"token_endpoint_auth_method":"none","application_type":"native"}).to_string())?;
    assert_eq!(code,201);Ok(serde_json::from_str::<Value>(&body)?["client_id"].as_str().context("registration")?.into())
}
fn begin(port:u16,client:&str,resource:&str,scope:&str)->Result<String>{
    let q=form(&[("client_id",client),("redirect_uri",REDIRECT),("response_type","code"),("state","synthetic-secret-state"),
        ("resource",resource),("scope",scope),("code_challenge_method","S256"),("code_challenge",CHALLENGE)]);
    let (status,headers,_)=http(port,"GET",&format!("/oauth/authorize?{q}"),&[],"")?;
    assert_eq!(status,302);
    let origin=format!("http://127.0.0.1:{port}");
    Ok(headers["location"].strip_prefix(&origin).context("local pending URI")?.into())
}
fn callback(port:u16,pending:&str)->Result<String>{
    let deadline=Instant::now()+Duration::from_secs(4);
    loop {let (status,h,_)=http(port,"GET",pending,&[],"")?;if status==302{return Ok(h["location"].clone())}
        assert_eq!(status,200);assert!(Instant::now()<deadline,"native callback not resolved");std::thread::sleep(Duration::from_millis(20));}
}
fn token(port:u16,client:&str,resource:&str,code:&str,verifier:&str)->Result<(u16,String)>{
    let body=form(&[("grant_type","authorization_code"),("code",code),("client_id",client),("redirect_uri",REDIRECT),("resource",resource),("code_verifier",verifier)]);
    let (status,_,body)=http(port,"POST","/oauth/token",&[("Content-Type","application/x-www-form-urlencoded")],&body)?;
    Ok((status,body))
}
fn code(location:&str)->&str{
    location.split_once('?').unwrap().1.split('&').find_map(|p|p.strip_prefix("code=")).expect("authorization code")
}
fn pending_view(peer:&mut Peer)->Result<InboundMcpStatus>{
    peer.await_view(|v|v.entries.iter().any(|row|matches!(row.value,Some(Entry::Pending(_)))))
}
fn pending_id(view:&InboundMcpStatus)->String{view.entries.iter().find(|v|matches!(v.value,Some(Entry::Pending(_)))).unwrap().id.clone()}
fn start(peer:&mut Peer)->Result<InboundMcpStatus>{
    let v=peer.status()?;accepted(peer.action(&v,InboundMcpOperation::Start,"",true,false)?,true);
    peer.await_view(|v|state(v,InboundMcpState::Running))
}
#[test]
fn actual_loopback_oauth_exact_owner_review_pkce_revoke_disconnect()->Result<()> {
    let (_tmp,lib,store,port)=fixture()?;
    let mut peer=Peer::spawn(&lib,Some(&store),port,true)?;
    let ready=start(&mut peer)?;let resource=ready.resource;
    let client=register(port)?;
    let scope="library:read offline_access";
    let denied=begin(port,&client,&resource,scope)?;
    let view=pending_view(&mut peer)?;let row=pending_id(&view);
    assert_eq!(view.pending_count,1);
    let entry=view.entries.iter().find(|e|e.id==row).unwrap();
    let Some(Entry::Pending(p))=&entry.value else{panic!("pending")};
    assert_eq!(p.client_name,"Synthetic MCP client");assert_eq!(p.redirect_uri,REDIRECT);
    assert!(p.refresh_allowed);assert!(!p.attachment_read_allowed);
    assert!(p.scope.contains("library:read")&&p.scope.contains("offline_access"));
    let projected=format!("{view:?}");
    assert!(!projected.contains(denied.split_once("request_id=").unwrap().1));
    assert!(!projected.contains("synthetic-secret-state")&&!projected.contains(CHALLENGE));
    assert!(!projected.contains(lib.to_str().unwrap())&&!projected.contains(store.to_str().unwrap()));
    assert_eq!(http(port,"GET",&denied,&[],"")?.0,200);
    status(peer.action(&view,InboundMcpOperation::Approve,&row,true,true)?,-32091);
    assert_eq!(http(port,"GET",&denied,&[],"")?.0,200);
    let view=pending_view(&mut peer)?;
    accepted(peer.action(&view,InboundMcpOperation::Deny,&row,true,false)?,true);
    assert!(callback(port,&denied)?.contains("error=access_denied"));
    let wrong=begin(port,&client,&resource,scope)?;let view=pending_view(&mut peer)?;let id=pending_id(&view);
    accepted(peer.action(&view,InboundMcpOperation::Approve,&id,true,false)?,true);
    let wrong_callback=callback(port,&wrong)?;
    assert_eq!(token(port,&client,&resource,code(&wrong_callback),"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx")?.0,400);
    let approved=begin(port,&client,&resource,scope)?;let view=pending_view(&mut peer)?;let id=pending_id(&view);
    accepted(peer.action(&view,InboundMcpOperation::Approve,&id,true,false)?,true);
    let good_callback=callback(port,&approved)?;
    let (token_status,body)=token(port,&client,&resource,code(&good_callback),VERIFIER)?;
    assert_eq!(token_status,200);
    let access=serde_json::from_str::<Value>(&body)?["access_token"].as_str().context("access token")?.to_owned();
    let auth=format!("Bearer {access}");
    let req=r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}}"#;
    let headers=[("Content-Type","application/json"),("Accept","application/json, text/event-stream"),("Authorization",auth.as_str())];
    assert_eq!(http(port,"POST","/mcp",&headers,req)?.0,200);
    let view=peer.await_view(|v|v.entries.iter().any(|e|matches!(&e.value,Some(Entry::Grant(g)) if !g.revoked)))?;
    assert!(!format!("{view:?}").contains(&access));
    let grant=view.entries.iter().find(|e|matches!(&e.value,Some(Entry::Grant(g)) if !g.revoked)).unwrap().id.clone();
    accepted(peer.action(&view,InboundMcpOperation::Revoke,&grant,true,false)?,true);
    assert_eq!(http(port,"POST","/mcp",&headers,req)?.0,401);
    // Two concurrent callbacks from the same registration must not share
    // consent. The scopes are distinct; the browser state remains private.
    let another=begin(port,&client,&resource,"library:read")?;
    let waiting=begin(port,&client,&resource,scope)?;
    let both=peer.await_view(|v|v.pending_count==2)?;
    let first=both.entries.iter().find(|r|matches!(&r.value,Some(Entry::Pending(p)) if !p.refresh_allowed)).unwrap().id.clone();
    let second=both.entries.iter().find(|r|matches!(&r.value,Some(Entry::Pending(p)) if p.refresh_allowed)).unwrap().id.clone();
    assert_ne!(first,second);
    accepted(peer.action(&both,InboundMcpOperation::Deny,&first,true,false)?,true);
    assert!(callback(port,&another)?.contains("error=access_denied"));
    assert_eq!(http(port,"GET",&waiting,&[],"")?.0,200);
    // An unapproved browser still awaiting consent cannot survive owner EOF.
    let remaining=peer.await_view(|v|v.pending_count==1)?;
    assert_eq!(pending_id(&remaining),second);
    peer.close()?;assert!(unavailable_listener(port));
    Ok(())
}

#[test]
fn replaced_reviewed_store_stops_actual_loopback_before_new_consent()->Result<()> {
    let (tmp,lib,store,port)=fixture()?;let mut peer=Peer::spawn(&lib,Some(&store),port,true)?;
    let _=start(&mut peer)?;
    std::fs::rename(&store,tmp.path().join("preserved-auth"))?;
    std::fs::create_dir(&store)?;
    let deadline=Instant::now()+Duration::from_secs(6);
    while !unavailable_listener(port){assert!(Instant::now()<deadline,"listener retained stale store");std::thread::sleep(Duration::from_millis(20));}
    status(peer.request(peer.status_req(),None)?,-32090);
    assert_eq!(std::fs::read_dir(&store)?.count(),0);
    peer.close()?;Ok(())
}
