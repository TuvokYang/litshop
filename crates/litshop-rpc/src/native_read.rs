//! Native application read port and one background-owned daemon connection.
//! This is a real protobuf stdio client, not ACP, an HTTP listener, an Agent
//! tool or a second Library writer. GPUI may select it for display reads;
//! provider/metadata/agent/workspace mutation authority is never negotiated.
use crate::{client::{Client,SpawnOptions},*};
use anyhow::{anyhow,ensure,Context,Result};
use litshop_core::{LibraryReader,UnitManifest};
use std::{collections::BTreeSet,path::{Path,PathBuf},sync::mpsc};

fn uuid(id:&str)->bool{
    id.len()==36&&id.bytes().enumerate().all(|(i,b)|if matches!(i,8|13|18|23){b==b'-'}else{b.is_ascii_digit()||matches!(b,b'a'..=b'f')})
}
fn exact_identities(expected:&[(String,u64)])->bool{
    let mut seen=BTreeSet::new();
    expected.len()<=MAX_DESKTOP_CELL_BATCH as usize&&expected.iter().all(|(id,revision)|uuid(id)&&*revision>0&&seen.insert(id))
}
// Exact same desktop search-enrichment projection as the previous local
// UnitManifest consumer, including first creator and four Unicode date chars.
pub(crate) fn project_cell(m:&UnitManifest)->Result<DesktopCellRow>{
    ensure!(!m.deleted&&uuid(&m.id)&&m.revision>0,"Desktop revision unavailable");
    Ok(DesktopCellRow{
        identity:Some(DesktopCellIdentity{id:m.id.clone(),revision:m.revision}),
        creator:m.metadata.creators.first().cloned().unwrap_or_default(),
        year:m.metadata.date.as_deref().unwrap_or("").chars().take(4).collect(),
        publication:m.metadata.publication.clone().unwrap_or_default(),
        item_type:m.metadata.item_type.clone().unwrap_or_default(),
        attachments:u32::try_from(m.attachments.len())?,notes:u32::try_from(m.notes.len())?,
    })
}
fn exact_batch(expected:&[(String,u64)],rows:&[DesktopCellRow])->bool{
    exact_identities(expected)&&rows.len()==expected.len()&&rows.iter().zip(expected)
        .all(|(row,(id,rev))|row.identity.as_ref().is_some_and(|r|r.id==*id&&r.revision==*rev))
}
pub(crate) fn valid_cell_batch(expected:&[(String,u64)],rows:&[DesktopCellRow])->bool{
    // Metadata is untrusted display text. Preserve its exact UTF-8 contents
    // for the existing sort/renderer, without serializing raw manifests,
    // path/extra fields or silently truncating an oversized row.
    exact_batch(expected,rows)&&rows.iter().all(|r|r.creator.len()<=8192&&r.publication.len()<=8192&&r.item_type.len()<=8192
        &&r.year.chars().count()<=4&&[&r.creator,&r.publication,&r.item_type,&r.year].iter().all(|s|!s.contains('\0')))
}

/// The native read lane does not request reverse preview/open/edit/execute
/// actions. Existing GPUI native readers remain responsible for actual local
/// presentation; only metadata is moved through this port.
struct NativeReadHost;
impl HostBridge for NativeReadHost{
    fn capabilities(&self)->HostCapabilities{HostCapabilities::default()}
    fn preview_capability(&mut self,_kind:DocumentKind)->PreviewAvailability{PreviewAvailability::Unsupported}
}
/// Direct portable typed facade. Only explicit host-selected executable and
/// reviewed library path may be passed here, never a model or RPC wire string.
pub struct NativeApplicationReadPort{client:Client}
impl NativeApplicationReadPort{
    pub fn connect(executable:PathBuf,library:PathBuf)->Result<Self>{
        let options=SpawnOptions::new(executable,library,"litshop-native-read");
        let client=Client::connect_with_host(options,Box::new(NativeReadHost))?;
        let c=client.capabilities();
        ensure!(c.library_read&&!c.mutation&&!c.research_read&&!c.research_progress&&!c.workspace_bridge&&!c.agent_runtime_bridge
            &&!c.agent_settings_owner&&!c.inbound_mcp_owner&&!c.synthetic_agent_runtime&&!c.independent_chat_read
            &&!c.independent_chat_create&&!c.independent_agent_runtime&&!c.research_archive_owner&&c.owner_session.is_empty(),
            "Application read-only capability boundary mismatch");
        Ok(Self{client})
    }
    pub fn supports_desktop_cells(&self)->bool{self.client.capabilities().desktop_cell_max_batch>0}
    pub fn list(&mut self,request:ListItems)->Result<ItemPage>{
        let limit=request.limit;
        let page=self.client.list(request)?;
        assert_page(&page,limit)?;Ok(page)
    }
    pub fn search_metadata(&mut self,request:SearchItems)->Result<ItemPage>{
        let limit=request.limit;
        let page=self.client.search(request)?;
        assert_page(&page,limit)?;Ok(page)
    }
    pub fn detail(&mut self,request:GetItem)->Result<ItemDetail>{
        let id=request.id.clone();
        let detail=self.client.get(request)?;
        ensure!(detail.summary.as_ref().is_some_and(|s|s.id==id&&valid_summary(s))&&detail.editable.is_none()&&detail.manifest_sha256.is_empty(),
            "Read-only detail identity or ownership mismatch");
        Ok(detail)
    }
    pub fn cells(&mut self,expected:&[(String,u64)])->Result<Vec<DesktopCellRow>>{
        ensure!(exact_identities(expected)&&self.supports_desktop_cells(),"Invalid exact desktop batch or unavailable read method");
        let limit=self.client.capabilities().desktop_cell_max_batch as usize;
        let mut rows=Vec::with_capacity(expected.len());
        for batch in expected.chunks(limit){self.cells_into(batch,&mut rows)?;}
        ensure!(valid_cell_batch(expected,&rows),"Read-only desktop batch mismatch");
        Ok(rows)
    }
    fn cells_into(&mut self,expected:&[(String,u64)],output:&mut Vec<DesktopCellRow>)->Result<()>{
        match self.client.read_desktop_cells(expected){
            Ok(rows)=>{output.extend(rows);Ok(())}
            Err(e) if expected.len()>1&&e.downcast_ref::<RpcError>().is_some_and(|e|e.code==-32012)=>{
                // Only an explicit representation-size denial may split,
                // never a stale revision, identity error or connection failure.
                // No partial results escape if any exact sub-batch fails.
                let (a,b)=expected.split_at(expected.len()/2);
                self.cells_into(a,output)?;self.cells_into(b,output)
            }
            Err(e)=>Err(e),
        }
    }
}
fn valid_summary(s:&ItemSummary)->bool{uuid(&s.id)&&s.revision>0&&s.title.len()<=8192&&!s.title.chars().any(char::is_control)}
fn assert_page(p:&ItemPage,limit:u32)->Result<()>{
    let mut ids=BTreeSet::new();
    ensure!((1..=MAX_PAGE).contains(&limit)&&p.items.len()<=limit as usize&&p.items.iter().all(|i|valid_summary(i)&&ids.insert(&i.id))
        &&p.next.as_ref().is_none_or(|next|p.items.last().is_some_and(|last|next.id==last.id&&next.title==last.title)),
        "Read-only library page identity mismatch");
    Ok(())
}

/// Review only the exact sibling backend of this installed executable. This
/// is not a signature verifier or sandbox; the trusted installed application
/// directory remains the trust boundary. No PATH/cwd/Agent-provided program.
fn reviewed_sibling(gui_executable:&Path)->Result<Option<PathBuf>>{
    let exe=gui_executable.canonicalize().context("Native application executable unavailable")?;
    let parent=exe.parent().context("Native application directory unavailable")?;
    let candidate=parent.join(if cfg!(windows){"litshopd.exe"}else{"litshopd"});
    let before=match std::fs::symlink_metadata(&candidate){
        Ok(m)=>m,Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(None),Err(e)=>return Err(e.into()),
    };
    ensure!(before.is_file()&&!before.file_type().is_symlink(),"Installed read backend is not a plain executable");
    #[cfg(unix)]{
        use std::os::unix::fs::MetadataExt;
        let gui=std::fs::metadata(&exe)?;
        ensure!(before.uid()==gui.uid()&&before.mode()&0o022==0&&before.mode()&0o111!=0,
            "Installed read backend has an unsafe owner or permission");
    }
    #[cfg(windows)]{
        use std::os::windows::fs::MetadataExt;
        ensure!(before.file_attributes()&0x400==0,"Installed read backend is a reparse point");
    }
    let canonical=candidate.canonicalize()?;
    ensure!(canonical==candidate&&canonical.parent()==Some(parent),"Installed read backend escaped the application directory");
    Ok(Some(canonical))
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum DesktopReadSource{ApplicationRpc,LocalMissingDaemon,LocalUnsupportedDaemon}
pub struct DesktopCellBatch{pub source:DesktopReadSource,pub rows:Vec<DesktopCellRow>}
enum Backend{Rpc(NativeApplicationReadPort),Local(DesktopReadSource),Unavailable(String)}
enum Launch{Installed,Reviewed(PathBuf)}
struct Request{expected:Vec<(String,u64)>,reply:mpsc::SyncSender<Result<DesktopCellBatch>>}

/// The daemon/client is owned by one background worker; dropping a UI
/// handle closes a channel, never joins or waits in rendering. A fixed
/// library root cannot be changed after construction.
pub struct NativeDesktopReadBridge{root:PathBuf,send:mpsc::SyncSender<Request>}
impl NativeDesktopReadBridge{
    pub fn installed(root:PathBuf)->Result<Self>{Self::start(root,Launch::Installed)}
    /// Explicit host-reviewed executable for integration/portable embedders.
    /// Not an RPC command, never takes an arbitrary server/model program.
    pub fn reviewed(backend:PathBuf,root:PathBuf)->Result<Self>{Self::start(root,Launch::Reviewed(backend))}
    fn start(root:PathBuf,launch:Launch)->Result<Self>{
        ensure!(root.is_absolute(),"Stable absolute library read root required");
        let (send,recv)=mpsc::sync_channel::<Request>(1);
        let bound=root.clone();
        std::thread::Builder::new().name("native-application-read".into()).spawn(move||{
            let open=||->Result<Backend>{
                let executable=match launch{Launch::Installed=>reviewed_sibling(&std::env::current_exe()?)?,Launch::Reviewed(path)=>Some(path)};
                let Some(executable)=executable else{return Ok(Backend::Local(DesktopReadSource::LocalMissingDaemon))};
                let port=NativeApplicationReadPort::connect(executable,bound.clone())?;
                if port.supports_desktop_cells(){Ok(Backend::Rpc(port))}else{Ok(Backend::Local(DesktopReadSource::LocalUnsupportedDaemon))}
            };
            let mut backend=open().unwrap_or_else(|e|Backend::Unavailable(format!("{e:#}")));
            for request in recv{
                let result=(||->Result<DesktopCellBatch>{
                    ensure!(exact_identities(&request.expected),"Invalid exact desktop batch");
                    let (source,rows)=match &mut backend{
                        Backend::Rpc(port)=>(DesktopReadSource::ApplicationRpc,port.cells(&request.expected)?),
                        Backend::Local(source)=>{
                            let reader=LibraryReader::open(&bound)?;
                            let m=reader.load_many_exact(&request.expected,None,None)?;
                            let rows=m.iter().map(project_cell).collect::<Result<Vec<_>>>()?;
                            (*source,rows)
                        }
                        Backend::Unavailable(message)=>return Err(anyhow!("Application read backend unavailable: {message}")),
                    };
                    ensure!(exact_batch(&request.expected,&rows),"Desktop cell response does not match requested revisions");
                    Ok(DesktopCellBatch{source,rows})
                })();
                let _=request.reply.send(result);
            }
            // Client stops and joins its own protocol threads here, not UI.
        })?;
        Ok(Self{root,send})
    }
    pub fn root(&self)->&Path{&self.root}
    /// Blocking only on a bounded background lane. The caller owns its UI
    /// generation and applies results only while that exact root remains live.
    pub fn read_cells(&self,expected:Vec<(String,u64)>)->Result<DesktopCellBatch>{
        ensure!(exact_identities(&expected),"Invalid exact desktop batch");
        let (reply,recv)=mpsc::sync_channel(1);
        self.send.send(Request{expected,reply}).map_err(|_|anyhow!("Native application read worker closed"))?;
        recv.recv().map_err(|_|anyhow!("Native application read worker closed"))?
    }
}

#[cfg(all(test,unix))]
mod installed_locator_tests{
    use super::*;
    use std::os::unix::fs::{symlink,PermissionsExt};
    #[test]
    fn only_plain_same_install_sibling_is_reviewable()->Result<()>{
        let fixture=tempfile::tempdir()?;
        let gui=fixture.path().join("litshop-gui");
        let daemon=fixture.path().join("litshopd");
        std::fs::write(&gui,b"fixture location")?;
        assert!(reviewed_sibling(&gui)?.is_none());
        symlink(&gui,&daemon)?;
        assert!(reviewed_sibling(&gui).is_err());
        std::fs::remove_file(&daemon)?;
        std::fs::write(&daemon,b"fixture location, not executed")?;
        std::fs::set_permissions(&daemon,std::fs::Permissions::from_mode(0o777))?;
        assert!(reviewed_sibling(&gui).is_err());
        std::fs::set_permissions(&daemon,std::fs::Permissions::from_mode(0o700))?;
        assert_eq!(reviewed_sibling(&gui)?,Some(daemon.canonicalize()?));
        Ok(())
    }
}
