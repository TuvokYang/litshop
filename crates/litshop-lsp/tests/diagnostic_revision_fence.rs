//! Fortls-like delayed diagnostics must not become current editor evidence.
//! No external server is started by these controlled protocol negatives.
use anyhow::Result;
use litshop_lsp::*;
use serde_json::{Value,json};
use std::{io::Cursor,path::Path};

fn receive(client:&mut LspClient,writer:&mut Vec<u8>,value:Value)->Result<LspEvent>{
    let mut frame=Vec::new();
    write_frame(&mut frame,&value)?;
    client.receive(&mut Cursor::new(frame),writer)
}

#[test]
fn delayed_unversioned_fortran_push_with_valid_current_coordinates_is_not_current()->Result<()>{
    let mut client=LspClient::new(None);
    let mut writer=Vec::new();
    let id=client.initialize(&mut writer)?;
    assert!(matches!(receive(&mut client,&mut writer,json!({
        "jsonrpc":"2.0","id":id.to_value(),"result":{"capabilities":{
            "textDocumentSync":{"openClose":true,"change":1,"save":{"includeText":false}}
        }}
    }))?,LspEvent::Initialized(c) if !c.pull_diagnostics));
    let uri=DocumentUri::from_absolute_path(Path::new(if cfg!(windows){r"C:\fixture\probe.f90"}else{"/tmp/fixture/probe.f90"}))?;
    let old="program probe\n  integer :: item\n  integer :: item\nend program probe\n";
    let new="program probe\n  integer :: item\n  integer :: next\nend program probe\n";
    let first=client.did_open(&mut writer,uri.clone(),"fortran",1,old.into())?;
    let second=client.did_change(&mut writer,&first,2,new.into())?;
    let rows=json!([{"range":{"start":{"line":2,"character":13},"end":{"line":2,"character":17}},
        "severity":1,"message":"Duplicate declaration"}]);
    // The old diagnostic range is still valid (same coordinate shape),
    // so rejecting it cannot be credited to a malformed range.
    assert_eq!(normalize_diagnostics(&TextSnapshot::from_text(new.into())?,&rows)?.len(),1);
    let push=|version:Option<Value>,diagnostics:Value|{
        let mut params=json!({"uri":uri.as_str(),"diagnostics":diagnostics});
        if let Some(v)=version{params["version"]=v;}
        json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":params})
    };
    let unavailable=LspEvent::Unavailable{stamp:second.clone(),feature:Feature::Diagnostics,reason:ProjectionUnavailable::Unversioned};
    assert_eq!(receive(&mut client,&mut writer,push(None,rows.clone()))?,unavailable);
    assert_eq!(receive(&mut client,&mut writer,push(Some(Value::Null),rows.clone()))?,unavailable);
    assert_eq!(receive(&mut client,&mut writer,push(Some(json!(first.version)),rows.clone()))?,LspEvent::Stale);
    // Even an unversioned *empty* array is not proof of zero errors.
    assert_eq!(receive(&mut client,&mut writer,push(None,json!([])))?,unavailable);
    assert!(client.request_diagnostics(&mut writer,&second).is_err());
    // Only an actual exact wire version can project these push coordinates.
    assert!(matches!(receive(&mut client,&mut writer,push(Some(json!(second.version)),json!([])))?,
        LspEvent::Diagnostics{stamp,items} if stamp==second&&items.is_empty()));
    client.did_close(&mut writer,&second)?;
    let reopened=client.did_open(&mut writer,uri.clone(),"fortran",3,new.into())?;
    assert!(reopened.version>second.version);
    assert_eq!(receive(&mut client,&mut writer,push(Some(json!(second.version)),rows.clone()))?,LspEvent::Stale);
    assert_eq!(receive(&mut client,&mut writer,push(None,rows))?,LspEvent::Unavailable{
        stamp:reopened,feature:Feature::Diagnostics,reason:ProjectionUnavailable::Unversioned});
    Ok(())
}

#[test]
fn semantic_full_only_peer_never_receives_delta_even_with_actual_result_id()->Result<()>{
    let mut client=LspClient::new(None);let mut writer=Vec::new();
    let id=client.initialize(&mut writer)?;
    assert!(matches!(receive(&mut client,&mut writer,json!({
        "jsonrpc":"2.0","id":id.to_value(),"result":{"capabilities":{"textDocumentSync":1,
         "semanticTokensProvider":{"legend":{"tokenTypes":["variable"],"tokenModifiers":[]},"full":true}}}
    }))?,LspEvent::Initialized(c) if c.semantic_legend.is_some()&&!c.semantic_delta));
    let uri=DocumentUri::from_absolute_path(Path::new(if cfg!(windows){r"C:\fixture\probe.f90"}else{"/tmp/fixture/probe.f90"}))?;
    let stamp=client.did_open(&mut writer,uri,"fortran",1,"a".into())?;
    let prior=client.request_semantic_tokens(&mut writer,&stamp)?;
    assert!(matches!(receive(&mut client,&mut writer,json!({"jsonrpc":"2.0","id":prior.to_value(),
        "result":{"resultId":"base","data":[0,0,1,0,0]}}))?,LspEvent::SemanticTokens{..}));
    writer.clear();
    let id=client.request_semantic_tokens(&mut writer,&stamp)?;
    assert!(matches!(read_frame(&mut Cursor::new(writer.clone()))?,Some(Message::Request{id:actual,method,params}) if actual==id
        && method=="textDocument/semanticTokens/full"&&params.as_ref().is_some_and(|p|p.get("previousResultId").is_none())));
    assert_eq!(receive(&mut client,&mut writer,json!({"jsonrpc":"2.0","id":id.to_value(),"result":null}))?,
        LspEvent::Unavailable{stamp,feature:Feature::SemanticTokens,reason:ProjectionUnavailable::NoResult});
    Ok(())
}
