//! Owner-operated study project commands. They deliberately do not share
//! an Agent's consent or expose a second library writer.
use anyhow::{ensure, Result};
use clap::Subcommand;
use litshop_core::LibraryReader;
use litshop_research::study_project::{default_project_base, list_project_paths, LiteratureSnapshot, StudyProject};
use litshop_research::study_scheduler::{StudyStore, TaskSpec, TaskStatus};
use std::path::{Path, PathBuf};

#[derive(Subcommand)]
pub(crate) enum StudyCommand {
    /// Discover authoring skills/workflows and approved workspace documents.
    Extensions {
        project: PathBuf,
        #[arg(long)] task: Option<String>,
        /// Show the exact document for fingerprinted local owner review.
        #[arg(long)] inspect: Option<String>,
    },
    /// Set an extension selection without changing any active session.
    ExtensionSet {
        project: PathBuf, id: String,
        #[arg(long)] digest: String,
        #[arg(long,value_enum)] scope: ExtensionLevel,
        #[arg(long)] task: Option<String>,
        #[arg(long,action=clap::ArgAction::Set,required=true)] enabled: bool,
    },
    /// Inspect implemented native literature tool definitions (not a grant).
    ToolCatalog,
    /// Inspect workspace recipes, exact dependencies, contents and approval hashes (does not execute).
    PtcList { project:PathBuf },
    /// Pin a reviewed recipe to this project and device-local Agent profile. Never adds base permissions.
    PtcEnable { project:PathBuf, profile:String, name:String, sha256:String },
    /// Forget a recipe pin for subsequent launches; does not delete the file.
    PtcDisable { project:PathBuf, profile:String, name:String },
    /// Create an independent study project outside the literature library.
    Create {
        name: String,
        #[arg(long, default_value = "")]
        description: String,
        #[arg(long)]
        base: Option<PathBuf>,
        /// Exact owner-selected workspace directory; omit to create a managed workspace.
        #[arg(long)]
        workspace: Option<PathBuf>,
    },
    /// List project roots and metadata; use a root for subsequent commands.
    List { #[arg(long)] base: Option<PathBuf> },
    /// Recover the citation snapshot even when the literature library is missing.
    Recover { project: PathBuf },
    /// Read retained association metadata and history.
    Show { project: PathBuf },
    /// Update project metadata at the reviewed generation.
    Update {
        project: PathBuf,
        #[arg(long)] generation: u64,
        #[arg(long)] name: String,
        #[arg(long, default_value = "")] description: String,
    },
    /// Link a current verified literature manifest without copying its attachments.
    Link {
        project: PathBuf,
        #[arg(long)] generation: u64,
        id: String,
        #[arg(long)] revision: u64,
    },
    /// Mark the association missing while retaining its citation snapshot.
    MarkMissing {
        project: PathBuf,
        #[arg(long)] generation: u64,
        reference: String,
    },
    /// Detach a reference without erasing its historical metadata.
    Detach {
        project: PathBuf,
        #[arg(long)] generation: u64,
        reference: String,
    },
    /// Replace an association with a verified current manifest; preserve the previous snapshot.
    Replace {
        project: PathBuf,
        #[arg(long)] generation: u64,
        reference: String,
        id: String,
        #[arg(long)] revision: u64,
    },
    /// Refresh a retained citation from a verified current revision.
    Refresh {
        project: PathBuf,
        #[arg(long)] generation: u64,
        reference: String,
        id: String,
        #[arg(long)] revision: u64,
    },
    /// Create the durable shared research task journal.
    ScheduleInit { project: PathBuf, #[arg(long, default_value = "")] goal: String },
    /// Inspect the shared task plan and current states; recover interrupted claims.
    Tasks { project: PathBuf },
    /// Add a task with optional prerequisite task IDs and parent.
    TaskAdd {
        project: PathBuf,
        title: String,
        #[arg(long)] prompt: String,
        #[arg(long = "depends-on")] dependencies: Vec<String>,
        #[arg(long)] parent: Option<String>,
    },
    /// Edit an unexecuted task at its exact revision.
    TaskEdit {
        project: PathBuf,
        task: String,
        #[arg(long)] revision: u64,
        #[arg(long)] title: String,
        #[arg(long)] prompt: String,
        #[arg(long = "depends-on")] dependencies: Vec<String>,
        #[arg(long)] parent: Option<String>,
    },
    /// Invalidate an obsolete task without deleting its history.
    TaskInvalidate { project: PathBuf, task: String, #[arg(long)] revision: u64, #[arg(long)] reason: String },
    /// Explicitly retry a failed or interrupted task with a new attempt later.
    TaskRetry { project: PathBuf, task: String, #[arg(long)] revision: u64, #[arg(long)] reason: String },
    /// Cancel a task; retain all recorded information.
    TaskCancel { project: PathBuf, task: String, #[arg(long)] revision: u64, #[arg(long)] reason: String },
    /// Record an explicitly supplied human task result; no command or Agent is launched.
    TaskFinish {
        project: PathBuf,
        task: String,
        #[arg(long)] revision: u64,
        #[arg(long)] output: String,
        #[arg(long)] failed: bool,
    },
    /// Read the append-only task history page.
    TaskHistory { project: PathBuf, #[arg(long, default_value_t = 0)] after: u64, #[arg(long, default_value_t = 100)] limit: usize },
}

#[derive(Clone,Copy,clap::ValueEnum)]
pub(crate) enum ExtensionLevel{Global,Workspace,Task}

fn print<T: serde::Serialize>(value: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn read_citation(library: &Path, id: &str, revision: u64) -> Result<LiteratureSnapshot> {
    let reader = LibraryReader::open(library)?;
    let manifest = reader.load(id)?;
    ensure!(!manifest.deleted && manifest.revision == revision,
        "literature missing, deleted, or changed; inspect current revision");
    LiteratureSnapshot::from_manifest(&manifest)
}

fn project(library: &Path, path: &Path) -> Result<StudyProject> {
    StudyProject::open(path, library)
}

fn schedule(library: &Path, path: &Path) -> Result<StudyStore> {
    let project = project(library, path)?;
    project.revalidate()?;
    StudyStore::open(&project.root().join("schedule"))
}

fn spec(title: &str, prompt: &str, dependencies: &[String], parent: &Option<String>) -> TaskSpec {
    TaskSpec {
        prompt_config: None,
        title: title.to_owned(),
        prompt: prompt.to_owned(),
        dependencies: dependencies.iter().cloned().collect(),
        parent_id: parent.clone(),
    }
}

pub(crate) fn run(library: &Path, command: &StudyCommand) -> Result<()> {
    match command {
        StudyCommand::Extensions{project:path,task,inspect}=>{
            use litshop_research::{study_extensions::*,study_workspace::WorkspaceRights};
            let p=project(library,path)?;
            let lease=p.review_workspace()?.approve(true,WorkspaceRights::READ_ONLY)?;
            let catalog=discover(&lease)?;
            if let Some(id)=inspect{
                let doc=catalog.entries.iter().find(|e|&e.id==id).ok_or_else(||anyhow::anyhow!("unknown extension"))?;
                return print(&serde_json::json!({"document":doc,"content":doc.content()}))
            }
            let policy=Policy::device()?;
            let rows=catalog.entries.iter().map(|r|Ok(serde_json::json!({"document":r,"enabled":policy.enabled(r,lease.project_id(),task.as_deref().map(str::parse).transpose()?)?}))).collect::<Result<Vec<_>>>()?;
            print(&serde_json::json!({"resources":rows,"skipped":catalog.skipped}))
        }
        StudyCommand::ExtensionSet{project:path,id,digest,scope,task,enabled}=>{
            use litshop_research::{study_extensions::*,study_workspace::WorkspaceRights};
            let p=project(library,path)?;
            let lease=p.review_workspace()?.approve(true,WorkspaceRights::READ_ONLY)?;
            let catalog=discover(&lease)?;
            let scope=match (scope,task){(ExtensionLevel::Global,None)=>Scope::Global,(ExtensionLevel::Workspace,None)=>Scope::Workspace(lease.project_id()),(ExtensionLevel::Task,Some(t))=>Scope::Task(lease.project_id(),t.parse()?),_=>anyhow::bail!("--task is required only for task scope")};
            let policy=Policy::device()?;
            policy.set(&catalog,id,scope,*enabled,digest)?;
            print(&serde_json::json!({"id":id,"enabled":enabled,"live_sessions_changed":false}))
        }
        StudyCommand::PtcList{project:path}=>print(&litshop_research::study_ptc::PtcReview::discover(&project(library,path)?)?.descriptors()),
        StudyCommand::PtcEnable{project:path,profile,name,..}|StudyCommand::PtcDisable{project:path,profile,name}=>{
            use litshop_plugins::agent_profiles::{AgentRegistry,default_registry_path};
            use litshop_research::study_ptc_pins as pins;
            let p=project(library,path)?;let id=p.snapshot()?.id;
            let reg=AgentRegistry::load(&default_registry_path()?)?;
            ensure!(reg.profiles.iter().any(|v|v.id==*profile),"unknown profile");
            let digest=if let StudyCommand::PtcEnable{sha256,..}=command{Some(sha256.as_str())}else{None};
            pins::set(&pins::default_path()?,&p,profile,name,digest)?;
            print(&serde_json::json!({"project":id,"tool":name,"enabled":matches!(command,StudyCommand::PtcEnable{..})}))
        }
        StudyCommand::ToolCatalog => {
            use litshop_research::tool_runtime::tool_registry;
            let tools = tool_registry().iter().map(|d| serde_json::json!({
                "name":d.name,"domain":format!("{:?}",d.domain),
                "group":format!("{:?}",d.group),"permission":format!("{:?}",d.permission),
                "risk":format!("{:?}",d.risk),"scope":format!("{:?}",d.scope),
                "schema":d.definition()
            })).collect::<Vec<_>>();
            print(&tools)
        }
        StudyCommand::Create { name, description, base, workspace } => {
            let base = base.clone().map(Ok).unwrap_or_else(default_project_base)?;
            let p = StudyProject::create_with_workspace(&base, library, name, description, workspace.as_deref())?;
            print(&serde_json::json!({"root":p.root(),"workspace":p.workspace(),"project":p.snapshot()?}))
        }
        StudyCommand::List { base } => {
            let base = base.clone().map(Ok).unwrap_or_else(default_project_base)?;
            let projects = list_project_paths(&base, library)?
                .into_iter()
                .map(|path| {
                    let p = project(library, &path)?;
                    Ok(serde_json::json!({"root":p.root(),"project":p.snapshot()?}))
                })
                .collect::<Result<Vec<_>>>()?;
            print(&projects)
        }
        StudyCommand::Show { project: path } => print(&project(library, path)?.snapshot()?),
        StudyCommand::Recover { project } => print(&StudyProject::recover_snapshot(project)?),
        StudyCommand::Update { project: path, generation, name, description } =>
            print(&project(library, path)?.update_metadata(*generation, name, description)?),
        StudyCommand::Link { project: path, generation, id, revision } => {
            let citation = read_citation(library, id, *revision)?;
            print(&project(library, path)?.link(*generation, citation)?)
        }
        StudyCommand::MarkMissing { project: path, generation, reference } =>
            print(&project(library, path)?.mark_missing(*generation, reference)?),
        StudyCommand::Detach { project: path, generation, reference } =>
            print(&project(library, path)?.detach(*generation, reference)?),
        StudyCommand::Replace { project: path, generation, reference, id, revision } => {
            let citation = read_citation(library, id, *revision)?;
            print(&project(library, path)?.replace(*generation, reference, citation)?)
        }
        StudyCommand::Refresh { project: path, generation, reference, id, revision } => {
            let citation = read_citation(library, id, *revision)?;
            print(&project(library, path)?.refresh(*generation, reference, citation)?)
        }
        StudyCommand::ScheduleInit { project: path, goal } => {
            let p = project(library, path)?;
            let snapshot = p.snapshot()?;
            p.revalidate()?;
            let control = p.root().join("schedule");
            std::fs::create_dir(&control)?;
            let store = StudyStore::create(&control, &snapshot.name, goal)?;
            print(&store.snapshot()?)
        }
        StudyCommand::Tasks { project } => print(&schedule(library, project)?.snapshot()?),
        StudyCommand::TaskAdd { project, title, prompt, dependencies, parent } => {
            let mut store = schedule(library, project)?;
            let id = store.add_task(spec(title, prompt, dependencies, parent))?;
            print(&serde_json::json!({"id":id,"plan":store.snapshot()?}))
        }
        StudyCommand::TaskEdit { project, task, revision, title, prompt, dependencies, parent } => {
            let mut store = schedule(library, project)?;
            store.edit_task(task, *revision, spec(title, prompt, dependencies, parent))?;
            print(&store.snapshot()?)
        }
        StudyCommand::TaskInvalidate { project, task, revision, reason } => {
            let mut store = schedule(library, project)?;
            store.invalidate(task, *revision, reason)?;
            print(&store.snapshot()?)
        }
        StudyCommand::TaskRetry { project, task, revision, reason } => {
            let mut store = schedule(library, project)?;
            store.retry(task, *revision, reason)?;
            print(&store.snapshot()?)
        }
        StudyCommand::TaskCancel { project, task, revision, reason } => {
            let mut store = schedule(library, project)?;
            store.cancel(task, *revision, reason)?;
            print(&store.snapshot()?)
        }
        StudyCommand::TaskFinish { project, task, revision, output, failed } => {
            ensure!(output.len() <= 16 * 1024 && !output.contains('\0'), "task output exceeds bounds");
            let mut store = schedule(library, project)?;
            let mut claims = store.claim_ready(1, &std::collections::BTreeMap::from([(task.clone(), *revision)]))?;
            ensure!(claims.len() == 1, "task is stale, blocked, or not pending");
            let claim = claims.pop().expect("exactly one approved task");
            store.mark_running(&claim.task.id, &claim.run_id)?;
            store.finish(&claim.task.id, &claim.run_id,
                if *failed { TaskStatus::Failed } else { TaskStatus::Succeeded }, output)?;
            print(&store.snapshot()?)
        }
        StudyCommand::TaskHistory { project, after, limit } =>
            print(&schedule(library, project)?.history(*after, *limit)?),
    }
}
