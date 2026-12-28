// Real loopback DCR/PKCE OAuth plus RPC and native callback; only owned data.
use super::*;
use litshop_core::{MetadataEditState,MetadataEditTerminal};

fn register(addr:SocketAddr,name:&str,redirect:&str)->String{
    let (status,_,body)=http(addr,"POST","/oauth/register",&[("Content-Type","application/json")],&json!({"client_name":name,"redirect_uris":[redirect],"application_type":"native","token_endpoint_auth_method":"none"}).to_string());
    assert_eq!(status,201,"{body}");
    serde_json::from_str::<Value>(&body).unwrap()["client_id"].as_str().unwrap().to_owned()
}
fn token(addr:SocketAddr,client:&str,scope:&str,redirect:&str)->String{
    let resource=format!("http://{addr}/mcp");let verifier=secret();let challenge=challenge(&verifier);
    let query=form_data(&[("client_id",client),("redirect_uri",redirect),("response_type","code"),("state","owned"),("resource",&resource),("scope",scope),("code_challenge_method","S256"),("code_challenge",&challenge)]);
    let (status,headers,_)=http(addr,"GET",&format!("/oauth/authorize?{query}"),&[],"");assert_eq!(status,302);
    let pending=Url::parse(&headers["location"]).unwrap();let p=format!("{}?{}",pending.path(),pending.query().unwrap());let deadline=Instant::now()+Duration::from_secs(8);
    let code=loop{
        assert!(Instant::now()<deadline,"OAuth approval timed out");
        let (status,headers,body)=http(addr,"GET",&p,&[],"");
        if status==302{break Url::parse(&headers["location"]).unwrap().query_pairs().find(|(k,_)|k=="code").unwrap().1.into_owned();}
        assert_eq!(status,200,"{body}");thread::sleep(Duration::from_millis(20));
    };
    let form=form_data(&[("client_id",client),("redirect_uri",redirect),("resource",&resource),("grant_type","authorization_code"),("code",&code),("code_verifier",&verifier)]);
    let (status,_,body)=http(addr,"POST","/oauth/token",&[("Content-Type","application/x-www-form-urlencoded")],&form);
    assert_eq!(status,200,"{body}");serde_json::from_str::<Value>(&body).unwrap()["access_token"].as_str().unwrap().to_owned()
}
fn assert_denied(response:(u16,Value)){assert!(response.0>=400||response.1["result"]["isError"]==true,"{:?}",response);}
fn receipt(response:(u16,Value))->Value{
    assert_eq!(response.0,200);assert_eq!(response.1["result"]["isError"],false,"{:?}",response);
    serde_json::from_str(response.1["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}
fn tool_list(addr:SocketAddr,token:&str)->String{
    let auth=format!("Bearer {token}");
    let (status,_,body)=http(addr,"POST","/mcp",&[("Authorization",&auth),("Content-Type","application/json")],r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#);
    assert_eq!(status,200);body
}
struct FixtureServer {
    stop:Arc<AtomicBool>,
    server:Option<thread::JoinHandle<Result<()>>>,
    rx:mpsc::Receiver<(MutationRequest,mpsc::SyncSender<Result<MutationResult>>)>,
    control:McpControl,
}
impl FixtureServer{
    fn start(root:&Path,store:&Path,addr:SocketAddr)->Self{
        let stop=Arc::new(AtomicBool::new(false));let worker=stop.clone();let root=root.to_owned();let store=store.to_owned();
        let (tx,rx)=mpsc::sync_channel(1);let (c_tx,c_rx)=mpsc::sync_channel(1);
        let server=thread::spawn(move||serve_mutations_with_store(&root,addr,worker,&store,
            |request|request.collections.is_empty()&&(request.write_scopes==[WRITE_BATCH_METADATA]||request.write_scopes==[WRITE_METADATA]),
            move|request|{let (reply,answer)=mpsc::sync_channel(1);tx.send((request,reply)).map_err(|_|anyhow::anyhow!("fixture UI closed"))?;answer.recv_timeout(Duration::from_secs(8)).context("fixture UI timeout")?},
            move|control|{let _=c_tx.send(control);}));
        let control=c_rx.recv_timeout(Duration::from_secs(8)).unwrap();
        Self{stop,server:Some(server),rx,control}
    }
    fn next(&self)->(MutationRequest,mpsc::SyncSender<Result<MutationResult>>){self.rx.recv_timeout(Duration::from_secs(8)).unwrap()}
}
impl Drop for FixtureServer{
    fn drop(&mut self){self.stop.store(true,Ordering::Release);if let Some(s)=self.server.take(){let result=s.join();if !thread::panicking(){result.unwrap().unwrap();}}}
}
fn run(addr:SocketAddr,token:&str,tool:&'static str,args:Value)->thread::JoinHandle<(u16,Value)>{
    let token=token.to_owned();thread::spawn(move||rpc(addr,&token,tool,args))
}
fn projection_trigger(root:&Path,id:&str,fail:bool){
    let db=rusqlite::Connection::open(root.join("library.sqlite")).unwrap();
    if fail{db.execute_batch(&format!("CREATE TRIGGER batch_mcp_fail_insert BEFORE INSERT ON items WHEN NEW.id='{}' BEGIN SELECT RAISE(ABORT,'owned test'); END; CREATE TRIGGER batch_mcp_fail_update BEFORE UPDATE ON items WHEN NEW.id='{}' BEGIN SELECT RAISE(ABORT,'owned test'); END;",id,id)).unwrap();}
    else{db.execute_batch("DROP TRIGGER batch_mcp_fail_insert; DROP TRIGGER batch_mcp_fail_update;").unwrap();}
}
#[test]
fn http_metadata_batch_scoped_review_partial_restart_resume_abort(){
    let td=tempfile::tempdir().unwrap();let root=td.path().join("library");let store=td.path().join("auth");
    let mut lib=Library::open(&root).unwrap();
    let mut meta=Metadata::default();meta.tags=vec!["old".into()];meta.extra.insert("native.private".into(),"PRIVATE-DO-NOT-RELEASE".into());
    let a=lib.create_with_metadata("Owned A",meta).unwrap();let b=lib.create("Owned B").unwrap();
    let before_a=lib.load(&a).unwrap();let before_b=lib.load(&b).unwrap();
    let addr=TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let server=FixtureServer::start(&root,&store,addr);
    let redirect="http://127.0.0.1:38444/callback";
    let client=register(addr,"Owned batch client",redirect);let client2=register(addr,"Other batch client",redirect);
    let scope=format!("{READ_SCOPE} {WRITE_BATCH_METADATA}");let token_a=token(addr,&client,&scope,redirect);let token_b=token(addr,&client2,&scope,redirect);
    let metadata_only=token(addr,&client,&format!("{READ_SCOPE} {WRITE_METADATA}"),redirect);
    assert!(parse_capability_spec(&format!("{COLLECTION_PREFIX}{} {WRITE_BATCH_METADATA}",URL_SAFE_NO_PAD.encode("Only collection"))).is_err());
    let tools=tool_list(addr,&token_a);for name in ["metadata_batch_apply","metadata_batch_status","metadata_batch_resume","metadata_batch_abort"]{assert!(tools.contains(name));}
    assert!(!tools.contains("update_item"));assert!(!tool_list(addr,&metadata_only).contains("metadata_batch_"));
    let op=uuid_for_test();
    let args=json!({"operation_id":op,"items":[{"id":a,"expected_revision":1,"fields":{"title":"New A","doi":"10.1234/owned"},"add_tags":["reviewed"],"remove_tags":["old"]},{"id":b,"expected_revision":1,"fields":{"publication":"Owned Journal"}}]});
    assert_eq!(rpc(addr,&metadata_only,"metadata_batch_apply",args.clone()).0,403);
    let bad=json!({"operation_id":uuid_for_test(),"items":[{"id":a,"expected_revision":1,"fields":{"extra":{"native.private":"changed"}}}]});
    assert_denied(rpc(addr,&token_a,"metadata_batch_apply",bad));assert!(server.rx.try_recv().is_err());
    let bad=json!({"operation_id":"../../outside","items":args["items"]});
    assert_denied(rpc(addr,&token_a,"metadata_batch_apply",bad));
    let duplicate=json!({"operation_id":uuid_for_test(),"items":[args["items"][0],args["items"][0]]});
    assert_denied(rpc(addr,&token_a,"metadata_batch_apply",duplicate));assert!(server.rx.try_recv().is_err());
    assert!(!root.join("metadata-edit-batches").exists());

    let pending=run(addr,&token_a,"metadata_batch_apply",args.clone());let (request,reply)=server.next();
    let view=serde_json::to_string(&request.plan).unwrap();
    assert!(view.contains("Owned A")&&view.contains("New A")&&view.contains("old")&&view.contains("reviewed"));
    assert!(!view.contains("PRIVATE-DO-NOT-RELEASE"));assert!(!root.join("metadata-edit-batches").exists());
    assert_denied(rpc(addr,&token_a,"metadata_batch_status",json!({"operation_id":op})));
    reply.send(Err(anyhow::anyhow!("native deny"))).unwrap();assert_denied(pending.join().unwrap());
    assert!(!root.join("metadata-edit-batches").exists());assert_eq!(lib.load(&a).unwrap(),before_a);assert_eq!(lib.load(&b).unwrap(),before_b);

    let pending=run(addr,&token_a,"metadata_batch_apply",args.clone());let (mut request,reply)=server.next();
    if let MutationPlan::MetadataBatch{review}=&mut request.plan{review.accept_equivalent=true;}else{panic!("batch plan missing");}
    let result=request.apply(&mut lib);assert!(result.is_err());reply.send(result).unwrap();assert_denied(pending.join().unwrap());
    assert!(!root.join("metadata-edit-batches").exists());

    // Real authoritative revision commits but SQLite projection deliberately
    // fails. The remaining document must remain unmodified.
    projection_trigger(&root,&a,true);
    let pending=run(addr,&token_a,"metadata_batch_apply",args.clone());let (request,reply)=server.next();
    let result=request.apply(&mut lib).unwrap();
    assert!(request.apply(&mut lib).is_err());assert_eq!(result.batch.as_ref().unwrap().entries[0].state,MetadataEditState::AuthorityCommittedProjectionPending);
    reply.send(Ok(result)).unwrap();let result=receipt(pending.join().unwrap());
    assert_eq!(result["operation_id"],op);assert_eq!(result["terminal"],Value::Null);
    assert_eq!(result["entries"][0]["state"],"authority_committed_projection_pending");assert_eq!(result["entries"][1]["state"],"pending");
    let plan_sha=result["plan_sha256"].as_str().unwrap().to_owned();
    let public=receipt(rpc(addr,&token_a,"metadata_batch_status",json!({"operation_id":op})));
    assert_eq!(public,result);let serialized=public.to_string();assert!(!serialized.contains("Owned A")&&!serialized.contains("PRIVATE-DO-NOT-RELEASE")&&!serialized.contains("Owned Journal"));
    assert_denied(rpc(addr,&token_b,"metadata_batch_status",json!({"operation_id":op})));
    assert_denied(rpc(addr,&token_b,"metadata_batch_resume",json!({"operation_id":op,"plan_sha256":plan_sha})));
    assert_denied(rpc(addr,&token_b,"metadata_batch_abort",json!({"operation_id":op,"plan_sha256":plan_sha})));
    assert_denied(rpc(addr,&token_a,"metadata_batch_apply",args.clone()));
    assert!(server.rx.try_recv().is_err());
    let after_a=lib.load(&a).unwrap();assert_eq!(after_a.revision,2);assert_eq!(after_a.title,"New A");assert_eq!(after_a.metadata.tags,["reviewed"]);assert_eq!(after_a.metadata.extra,before_a.metadata.extra);assert_eq!(lib.load(&b).unwrap(),before_b);

    // Revoking while a resume awaits approval must not publish another
    // revision or disclose previously authorized receipt metadata.
    let pending=run(addr,&token_a,"metadata_batch_resume",json!({"operation_id":op,"plan_sha256":plan_sha}));let (request,reply)=server.next();
    server.control.revoke_all().unwrap();
    let result=request.apply(&mut lib);assert!(result.is_err());reply.send(result).unwrap();assert_denied(pending.join().unwrap());assert_denied(rpc(addr,&token_a,"metadata_batch_status",json!({"operation_id":op})));assert_eq!(lib.load(&b).unwrap(),before_b);
    drop(server);drop(lib);

    // Reopen actual library and HTTP service. DCR client identity is durable;
    // old access grants are not. A fresh grant for the same client may inspect
    // and freshly approve the exact stored plan.
    projection_trigger(&root,&a,false);
    let mut lib=Library::open(&root).unwrap();
    lib.rebuild_index().unwrap();
    let server=FixtureServer::start(&root,&store,addr);let token_a=token(addr,&client,&scope,redirect);
    let status=receipt(rpc(addr,&token_a,"metadata_batch_status",json!({"operation_id":op})));assert_eq!(status["plan_sha256"],plan_sha);
    assert_denied(rpc(addr,&token_a,"metadata_batch_resume",json!({"operation_id":op,"plan_sha256":"0".repeat(64)})));assert!(server.rx.try_recv().is_err());
    let pending=run(addr,&token_a,"metadata_batch_resume",json!({"operation_id":op,"plan_sha256":plan_sha}));let (request,reply)=server.next();
    let view=serde_json::to_string(&request.plan).unwrap();assert!(view.contains("Owned Journal")&&view.contains("authority_committed_projection_pending"));
    reply.send(Err(anyhow::anyhow!("native deny resume"))).unwrap();assert_denied(pending.join().unwrap());assert_eq!(lib.load(&b).unwrap(),before_b);
    let pending=run(addr,&token_a,"metadata_batch_resume",json!({"operation_id":op,"plan_sha256":plan_sha}));let (request,reply)=server.next();
    let result=request.apply(&mut lib).unwrap();assert_eq!(result.batch.as_ref().unwrap().terminal,Some(MetadataEditTerminal::Completed));
    reply.send(Ok(result)).unwrap();let finished=receipt(pending.join().unwrap());assert_eq!(finished["terminal"],"completed");
    assert_eq!(lib.load(&a).unwrap(),after_a);assert_eq!(lib.load(&b).unwrap().revision,2);assert_eq!(lib.load(&a).unwrap().metadata.extra,before_a.metadata.extra);
    assert_eq!(lib.load_revision(&a,1).unwrap(),before_a);assert_eq!(lib.load_revision(&b,1).unwrap(),before_b);lib.verify_unit(&a).unwrap();lib.verify_unit(&b).unwrap();

    // A second independently partial plan can be aborted only after fresh
    // approval, preserving the already-published revision.
    let op2=uuid_for_test();projection_trigger(&root,&a,true);
    let payload=json!({"operation_id":op2,"items":[{"id":a,"expected_revision":2,"add_tags":["second"]},{"id":b,"expected_revision":2,"add_tags":["second"]}]});
    let pending=run(addr,&token_a,"metadata_batch_apply",payload);let (request,reply)=server.next();
    let result=request.apply(&mut lib).unwrap();reply.send(Ok(result)).unwrap();let partial=receipt(pending.join().unwrap());let digest=partial["plan_sha256"].as_str().unwrap().to_owned();
    projection_trigger(&root,&a,false);lib.rebuild_index().unwrap();
    let pending=run(addr,&token_a,"metadata_batch_abort",json!({"operation_id":op2,"plan_sha256":digest}));let (request,reply)=server.next();
    assert!(matches!(request.plan,MutationPlan::MetadataBatch{ref review} if review.action==BatchAction::Abort));reply.send(Err(anyhow::anyhow!("native deny abort"))).unwrap();assert_denied(pending.join().unwrap());
    let pending=run(addr,&token_a,"metadata_batch_abort",json!({"operation_id":op2,"plan_sha256":digest}));let (request,reply)=server.next();
    let result=request.apply(&mut lib).unwrap();reply.send(Ok(result)).unwrap();let aborted=receipt(pending.join().unwrap());
    assert_eq!(aborted["terminal"],"aborted");assert_eq!(aborted["entries"][1]["state"],"aborted_pending");assert_eq!(lib.load(&a).unwrap().revision,3);assert_eq!(lib.load(&b).unwrap().revision,2);
    let audit=serde_json::to_string(&server.control.audit(100).unwrap()).unwrap();
    assert!(audit.contains("metadata_batch_abort")&&audit.contains("batch_terminal")&&audit.contains("native_approved"));
    assert!(!audit.contains("PRIVATE-DO-NOT-RELEASE")&&!audit.contains("Owned Journal")&&!audit.contains(&digest)&&!audit.contains(&token_a));
}
