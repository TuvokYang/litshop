//! Actual byte-stream protocol peer. Neither an external language server
//! nor an installed tool is launched. All responses are controlled fixtures.
use litshop_lsp::*;
use anyhow::{ensure,Result};
use serde_json::{json,Value};
use std::io::Cursor;

fn encoded(value:Value)->Result<Cursor<Vec<u8>>>{
    let mut bytes=Vec::new();write_frame(&mut bytes,&value)?;Ok(Cursor::new(bytes))
}
#[test]
fn wrong_encoding_or_response_id_retires_connection()->Result<()>{
    let mut client=LspClient::new(None);let mut writer=Vec::new();
    let id=client.initialize(&mut writer)?;
    let mut bad=encoded(json!({"jsonrpc":"2.0","id":id.to_value(),"result":{"capabilities":{"positionEncoding":"utf-8"}}}))?;
    assert!(client.receive(&mut bad,&mut writer).is_err());assert_eq!(client.phase(),LspPhase::Failed);
    let mut client=LspClient::new(None);client.initialize(&mut writer)?;
    let mut wrong=encoded(json!({"jsonrpc":"2.0","id":999,"result":{"capabilities":{}}}))?;
    assert!(client.receive(&mut wrong,&mut writer).is_err());assert_eq!(client.phase(),LspPhase::Failed);Ok(())
}

#[cfg(unix)]
#[test]
fn actual_stdio_byte_stream_lifecycle_revision_cancellation_diagnostics_and_semantics()->Result<()>{
    use std::{net::Shutdown,os::unix::net::UnixStream,path::Path,thread,time::Duration};
    let (client_socket,server_socket)=UnixStream::pair()?;
    for socket in [&client_socket,&server_socket]{socket.set_read_timeout(Some(Duration::from_secs(10)))?;socket.set_write_timeout(Some(Duration::from_secs(10)))?;}
    let mut reader=client_socket.try_clone()?;let mut writer=client_socket;
    let peer=thread::spawn(move||->Result<()>{
        let mut rx=server_socket.try_clone()?;let mut tx=server_socket;
        let request=|rx:&mut UnixStream,method:&str|->Result<(RpcId,Option<Value>)>{
            match read_frame(rx)?{Some(Message::Request{id,method:m,params}) if m==method=>Ok((id,params)),_=>anyhow::bail!("Unexpected mock LSP request")}
        };
        let notify=|rx:&mut UnixStream,method:&str|->Result<Option<Value>>{
            match read_frame(rx)?{Some(Message::Notification{method:m,params}) if m==method=>Ok(params),_=>anyhow::bail!("Unexpected mock LSP notification")}
        };
        let (init,params)=request(&mut rx,"initialize")?;
        let params=params.unwrap();
        assert_eq!(params["capabilities"]["general"]["positionEncodings"],json!(["utf-16"]));
        assert!(params["capabilities"].get("workspace").is_none(),"No workspace edit/execute capability");
        write_frame(&mut tx,&json!({"jsonrpc":"2.0","id":init.to_value(),"result":{"capabilities":{
            "positionEncoding":"utf-16","textDocumentSync":{"openClose":true,"change":2},
            "semanticTokensProvider":{"legend":{"tokenTypes":["variable","keyword"],"tokenModifiers":["readonly"]},"full":{"delta":true}},
            "diagnosticProvider":{"interFileDependencies":false,"workspaceDiagnostics":false}
        }}}))?;
        notify(&mut rx,"initialized")?;
        let open=notify(&mut rx,"textDocument/didOpen")?.unwrap();let uri=open["textDocument"]["uri"].as_str().unwrap().to_owned();
        let old_version=open["textDocument"]["version"].as_i64().unwrap();
        assert_eq!(open["textDocument"]["text"],"a😀b\n");
        let diag=|version:Option<i64>|{
            let mut p=json!({"uri":uri,"diagnostics":[{"range":{"start":{"line":0,"character":1},"end":{"line":0,"character":3}},"severity":1,"message":"Actual error"}]});
            if let Some(v)=version{p["version"]=json!(v);}json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":p})
        };
        write_frame(&mut tx,&diag(Some(old_version)))?;
        let (old_request,_)=request(&mut rx,"textDocument/semanticTokens/full")?;
        let cancel=notify(&mut rx,"$/cancelRequest")?.unwrap();
        assert_eq!(cancel["id"],old_request.to_value());
        let change=notify(&mut rx,"textDocument/didChange")?.unwrap();let new_version=change["textDocument"]["version"].as_i64().unwrap();
        assert!(new_version>old_version);
        assert_eq!(change["contentChanges"][0]["range"]["end"],json!({"line":1,"character":0}));
        assert_eq!(change["contentChanges"][0]["text"],"甲😀\r\nB");
        // Old response and unversioned notification never become highlights.
        write_frame(&mut tx,&json!({"jsonrpc":"2.0","id":old_request.to_value(),"result":{"data":[0,0,1,0,0]}}))?;
        write_frame(&mut tx,&diag(None))?;
        write_frame(&mut tx,&diag(Some(old_version)))?;
        write_frame(&mut tx,&diag(Some(new_version)))?;
        let (semantic,_)=request(&mut rx,"textDocument/semanticTokens/full")?;
        write_frame(&mut tx,&json!({"jsonrpc":"2.0","id":semantic.to_value(),"result":{"resultId":"exact1","data":[0,1,2,1,1]}}))?;
        let (pull,_)=request(&mut rx,"textDocument/diagnostic")?;
        write_frame(&mut tx,&json!({"jsonrpc":"2.0","id":pull.to_value(),"result":{"kind":"full","items":[]}}))?;
        // Malicious/unapproved server request cannot mutate owner files.
        write_frame(&mut tx,&json!({"jsonrpc":"2.0","id":"server-edit","method":"workspace/applyEdit","params":{"edit":{"changes":{"file:///not-owner/other":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"newText":"no"}]}}}}))?;
        assert!(matches!(read_frame(&mut rx)?,Some(Message::Response{id:RpcId::String(s),result:Err(e)}) if s=="server-edit"&&e.code==-32601));
        notify(&mut rx,"textDocument/didClose")?;
        let (shutdown,_)=request(&mut rx,"shutdown")?;
        write_frame(&mut tx,&json!({"jsonrpc":"2.0","id":shutdown.to_value(),"result":null}))?;
        notify(&mut rx,"exit")?;
        tx.shutdown(Shutdown::Both)?;Ok(())
    });
    let root=DocumentUri::from_absolute_path(Path::new("/tmp/lsp-owner"))?;
    let uri=DocumentUri::from_absolute_path(Path::new("/tmp/lsp-owner/file #中文.py"))?;
    let mut client=LspClient::new(Some(root));client.initialize(&mut writer)?;
    assert!(matches!(client.receive(&mut reader,&mut writer)?,LspEvent::Initialized(c) if c.text_sync==TextSync::Incremental&&c.pull_diagnostics&&c.semantic_legend.is_some()));
    let first=client.did_open(&mut writer,uri,"python",1,"a😀b\n".into())?;
    assert!(matches!(client.receive(&mut reader,&mut writer)?,LspEvent::Diagnostics{stamp,items} if stamp==first&&items[0].severity==Some(Severity::Error)&&items[0].bytes==OffsetRange{start:1,end:5}));
    client.request_semantic_tokens(&mut writer,&first)?;
    let second=client.did_change(&mut writer,&first,2,"甲😀\r\nB".into())?;
    assert!(!client.is_current(&first)&&client.is_current(&second));
    assert_eq!(client.receive(&mut reader,&mut writer)?,LspEvent::Stale);
    assert_eq!(client.receive(&mut reader,&mut writer)?,LspEvent::Unavailable{stamp:second.clone(),feature:Feature::Diagnostics,reason:ProjectionUnavailable::Unversioned});
    assert_eq!(client.receive(&mut reader,&mut writer)?,LspEvent::Stale);
    assert!(matches!(client.receive(&mut reader,&mut writer)?,LspEvent::Diagnostics{stamp,items} if stamp==second&&items[0].bytes==OffsetRange{start:3,end:7}));
    client.request_semantic_tokens(&mut writer,&second)?;
    assert!(matches!(client.receive(&mut reader,&mut writer)?,LspEvent::SemanticTokens{stamp,result} if stamp==second&&result.result_id.as_deref()==Some("exact1")&&result.tokens[0].token_type=="keyword"&&result.tokens[0].bytes==OffsetRange{start:3,end:7}));
    client.request_diagnostics(&mut writer,&second)?;
    assert!(matches!(client.receive(&mut reader,&mut writer)?,LspEvent::Diagnostics{stamp,items} if stamp==second&&items.is_empty()));
    assert_eq!(client.receive(&mut reader,&mut writer)?,LspEvent::ServerRequestDenied{method:"workspace/applyEdit".into()});
    client.did_close(&mut writer,&second)?;assert!(!client.is_current(&second));
    client.shutdown(&mut writer)?;assert_eq!(client.receive(&mut reader,&mut writer)?,LspEvent::Shutdown);
    client.exit(&mut writer)?;assert_eq!(client.phase(),LspPhase::Exited);
    peer.join().map_err(|_|anyhow::anyhow!("Mock LSP peer panicked"))??;
    Ok(())
}

#[cfg(unix)]
#[test]
#[ignore="explicit local controlled Python stdio fixture; not an installed or production language server"]
fn actual_controlled_process_stdio_lsp_exchange()->Result<()>{
    use std::{io::BufReader,path::Path,process::{Command,Stdio}};
    // Fixed repo fixture and fixed local interpreter, test-only. No shell,
    // download, discovery, project plugin or arbitrary executable argument.
    let fixture=Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mock_stdio_peer.py");
    let mut child=Command::new("/usr/bin/python3").arg(fixture)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn()?;
    let mut writer=child.stdin.take().unwrap();let mut reader=BufReader::new(child.stdout.take().unwrap());
    let result=(||->Result<()>{
        let mut client=LspClient::new(None);
        client.initialize(&mut writer)?;
        assert!(matches!(client.receive(&mut reader,&mut writer)?,LspEvent::Initialized(c) if c.text_sync==TextSync::Full));
        let uri=DocumentUri::from_absolute_path(Path::new("/tmp/controlled-中文.py"))?;
        let stamp=client.did_open(&mut writer,uri,"python",1,"中文😀".into())?;
        assert!(matches!(client.receive(&mut reader,&mut writer)?,LspEvent::Diagnostics{stamp:actual,items} if actual==stamp&&items[0].message=="警告"&&items[0].bytes==OffsetRange{start:6,end:10}));
        client.request_semantic_tokens(&mut writer,&stamp)?;
        assert!(matches!(client.receive(&mut reader,&mut writer)?,LspEvent::SemanticTokens{stamp:actual,result} if actual==stamp&&result.tokens[0].bytes==OffsetRange{start:6,end:10}));
        client.did_close(&mut writer,&stamp)?;client.shutdown(&mut writer)?;
        assert_eq!(client.receive(&mut reader,&mut writer)?,LspEvent::Shutdown);
        client.exit(&mut writer)?;Ok(())
    })();
    drop(writer);
    if result.is_err(){let _=child.kill();}
    let status=child.wait()?;result?;ensure!(status.success(),"Controlled peer exited unsuccessfully");Ok(())
}
