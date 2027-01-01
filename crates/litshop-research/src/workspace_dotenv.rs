//! Owner-only, literal dotenv import. Neither the parser nor its review is an
//! Agent tool, RPC method, shell, environment loader or generic file reader.
//! All source bytes stay inside the existing reviewed-file broker and
//! zeroizing host memory. Only names and safe outcome metadata are projected.
use super::*;
use crate::study_project::StudyProject;
use sha2::{Digest,Sha256};

const MAX_ENTRIES:usize=64;
const MAX_NAME:usize=64;

#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="snake_case")]
pub enum DotenvEntryState{Ready,Empty,UnsupportedName,UnsupportedValue,AlreadyPresent}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct DotenvEntryDescriptor{pub name:String,pub state:DotenvEntryState}
struct ParsedEntry{name:String,value:Zeroizing<String>}
// No serialization/debug/clone of the private review. Retains the exact
// no-follow file descriptor and stamp for final source revalidation.
pub struct DotenvImportReview{
    project:StudyProject,project_id:Uuid,generation:u64,manager:Uuid,
    file:ReviewedOwnerFile,digest:Zeroizing<[u8;32]>,
    entries:Vec<DotenvEntryDescriptor>,
}
impl DotenvImportReview{pub fn entries(&self)->&[DotenvEntryDescriptor]{&self.entries}}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="snake_case")]
pub enum DotenvImportStatus{Imported,RolledBack,Uncertain}
#[derive(Serialize)]
pub struct DotenvImportReceipt{
    pub status:DotenvImportStatus,
    pub selected:usize,
    pub descriptors:Vec<SecretDescriptor>,
    /// Native vault rollback or catalog state could not be confirmed.
    /// Never claim success or silently switch to plaintext/session storage.
    pub rollback_unverified:usize,
}

fn name_valid(name:&str)->bool{
    let mut bytes=name.bytes();
    (1..=MAX_NAME).contains(&name.len())
        &&bytes.next().is_some_and(|b|b.is_ascii_alphabetic()||b==b'_')
        &&bytes.all(|b|b.is_ascii_alphanumeric()||b==b'_')
}
fn literal(raw:&str)->Result<Zeroizing<String>>{
    let raw=raw.trim_matches([' ','\t']);
    let mut value=Zeroizing::new(String::new());
    if let Some(quote)=raw.chars().next().filter(|c|matches!(*c,'\''|'"')){
        let mut chars=raw[quote.len_utf8()..].char_indices().peekable();
        let mut end=None;
        while let Some((i,c))=chars.next(){
            if c==quote{end=Some(quote.len_utf8()+i+c.len_utf8());break}
            // Only quote and backslash escaping in double quotes. No control
            // escape, command substitution, or interpolation is interpreted.
            if quote=='"'&&c=='\\'&&chars.peek().is_some_and(|(_,next)|matches!(*next,'"'|'\\')){
                let (_,next)=chars.next().expect("peeked");
                value.push(next);
            }else{value.push(c);}
        }
        let tail=raw[end.ok_or_else(||anyhow!("Unterminated dotenv literal"))?..].trim_start_matches([' ','\t']);
        ensure!(tail.is_empty()||tail.starts_with('#'),"Unexpected characters after dotenv literal");
    }else{
        let mut stop=raw.len();let mut previous_ws=true;
        for(i,c)in raw.char_indices(){
            if c=='#'&&previous_ws{stop=i;break}
            previous_ws=matches!(c,' '| '\t');
        }
        let v=raw[..stop].trim_end_matches([' ','\t']);
        ensure!(!v.contains(['\'','"']),"Quote in unquoted dotenv value");
        value.push_str(v);
    }
    ensure!(!value.chars().any(char::is_control),"Control character in dotenv literal");
    Ok(value)
}
fn parse(bytes:&[u8])->Result<Vec<ParsedEntry>>{
    ensure!(bytes.len()<=MAX_SECRET_FILE_BYTES,"Dotenv file exceeds size limit");
    let source=std::str::from_utf8(bytes).map_err(|_|anyhow!("Dotenv requires valid UTF-8"))?;
    let source=source.strip_prefix('\u{feff}').unwrap_or(source);
    let mut names=BTreeSet::new();let mut entries=vec![];
    for(index,line)in source.split('\n').enumerate(){
        let line=line.strip_suffix('\r').unwrap_or(line).trim_matches([' ','\t']);
        // Error messages never contain raw names, values, file paths or parser
        // input. Even an apparent invalid name may itself be a credential.
        let invalid_line=||anyhow!("Invalid dotenv declaration at line {}",index+1);
        ensure!(!line.chars().any(|c|c.is_control()&&c!='\t'),"Unsupported dotenv control characters");
        if line.is_empty()||line.starts_with('#'){continue}
        let (name,raw)=line.split_once('=').ok_or_else(||invalid_line())?;
        let name=name.trim_matches([' ','\t']);
        ensure!(name_valid(name),"Invalid dotenv variable name at line {}",index+1);
        // Case folded duplicates are rejected because Windows environment keys
        // are case-insensitive; never silently select either declaration.
        ensure!(names.insert(name.to_ascii_uppercase()),"Duplicate dotenv declaration at line {}",index+1);
        ensure!(entries.len()<MAX_ENTRIES,"Too many dotenv declarations");
        let value=literal(raw).map_err(|_|invalid_line())?;
        entries.push(ParsedEntry{name:name.into(),value});
    }
    Ok(entries)
}
fn generation(project:&StudyProject)->Result<(Uuid,u64)>{
    project.revalidate().map_err(|_|anyhow!("Research project unavailable"))?;
    let snapshot=project.snapshot().map_err(|_|anyhow!("Research project unavailable"))?;
    Ok((Uuid::parse_str(&snapshot.id).map_err(|_|invalid())?,snapshot.generation))
}
fn owner_workspace_file(project:&StudyProject,path:&Path)->Result<()>{
    ensure!(path.is_absolute()&&!path.components().any(|p|matches!(p,std::path::Component::ParentDir)),"Invalid dotenv file locator");
    // Native Windows pickers may return C:/ whereas the validated study
    // root is the corresponding verbatim path. Canonicalize for containment
    // only, never for reading bytes: the broker receives the original path
    // and independently refuses any linked/reparse ancestor or final file.
    let canonical=fs::canonicalize(path).map_err(|_|anyhow!("Selected dotenv file unavailable"))?;
    let relative=canonical.strip_prefix(project.workspace()).map_err(|_|anyhow!("Select a dotenv file inside the reviewed research workspace"))?;
    ensure!(relative.components().all(|p|matches!(p,std::path::Component::Normal(_))),"Invalid dotenv file locator");
    let name=relative.file_name().and_then(|s|s.to_str()).ok_or_else(invalid)?.to_ascii_lowercase();
    ensure!(name==".env"||name.starts_with(".env."),"Select an explicit dotenv file");
    Ok(())
}
fn alias_name(project:Uuid,variable:&str)->String{
    let id=project.simple().to_string();
    format!("dotenv-{}-{variable}",&id[..12])
}
fn source_digest(bytes:&[u8])->Zeroizing<[u8;32]>{Zeroizing::new(Sha256::digest(bytes).into())}
fn project_variable_conflict(existing:&[Entry],project:Uuid,name:&str)->bool{
    existing.iter().any(|e|e.name.eq_ignore_ascii_case(&alias_name(project,name))
        ||(e.projects.contains(&project)&&e.variable.eq_ignore_ascii_case(name)))
}
fn validate_names(entries:&[ParsedEntry],known:&SecretMatcher)->Result<()>{
    let values=entries.iter().filter(|item|(4..=MAX_SECRET_BYTES).contains(&item.value.len()))
        .map(|item|SecretValue(Zeroizing::new(item.value.to_string()))).collect::<Vec<_>>();
    let local=SecretMatcher::new(values);
    ensure!(entries.iter().all(|e|!known.contains_bytes(e.name.as_bytes())&&!local.contains_bytes(e.name.as_bytes())
        &&!looks_sensitive(&e.name)),"Dotenv variable labels contain sensitive material");
    Ok(())
}
fn describe(entries:&[ParsedEntry],existing:&[Entry],project:Uuid)->Vec<DotenvEntryDescriptor>{
    entries.iter().map(|item|{
        let state=if item.value.is_empty(){DotenvEntryState::Empty}
            else if !variable_valid(&item.name){DotenvEntryState::UnsupportedName}
            else if !(4..=MAX_SECRET_BYTES).contains(&item.value.len()){DotenvEntryState::UnsupportedValue}
            else if project_variable_conflict(existing,project,&item.name){DotenvEntryState::AlreadyPresent}
            else{DotenvEntryState::Ready};
        DotenvEntryDescriptor{name:item.name.clone(),state}
    }).collect()
}
impl SecretManager{
    /// Owner file picker selects one exact private file. Prepare reads this
    /// file once to show only variable names/eligibility; it retains neither
    /// source text nor parsed plaintext in the UI review.
    pub fn prepare_dotenv_import(&self,path:&Path,project:&StudyProject)->Result<DotenvImportReview>{
        let(project_id,generation_before)=generation(project)?;
        owner_workspace_file(project,path)?;
        let mut file=self.prepare_owner_file(path)?;
        let existing=self.entries()?;
        let known=self.matcher_for_host()?;
        let(digest,entries)=self.read_owner_file_for_parser(&mut file,true,|bytes|{
            let parsed=parse(bytes)?;
            ensure!(!parsed.is_empty(),"No dotenv declarations");
            validate_names(&parsed,&known)?;
            Ok((source_digest(bytes),describe(&parsed,&existing,project_id)))
        })?;
        ensure!(generation(project)?==(project_id,generation_before),"Research project changed during dotenv review");
        Ok(DotenvImportReview{project:project.clone(),project_id,generation:generation_before,manager:self.manager_id,file,digest,entries})
    }

    /// Select exactly the names approved in the immutable preview. The
    /// retained file is re-read and checked against its original descriptor
    /// and content digest. All syntax, scope, capacity, names and values are
    /// validated before any native vault or catalog write.
    pub fn import_reviewed_dotenv(&mut self,mut review:DotenvImportReview,selected:&[String],approved:bool,storage:StorageMode)->Result<DotenvImportReceipt>{
        ensure!(approved&&review.manager==self.manager_id&&self.storage_available(storage),"Dotenv import refused or storage unavailable");
        ensure!(generation(&review.project)?==(review.project_id,review.generation),"Research scope changed since dotenv review");
        let chosen:BTreeSet<_>=selected.iter().map(String::as_str).collect();
        ensure!(!chosen.is_empty()&&chosen.len()==selected.len()&&chosen.len()<=MAX_ENTRIES
            &&chosen.iter().all(|name|review.entries.iter().any(|e|e.name==*name&&e.state==DotenvEntryState::Ready)),"Invalid reviewed dotenv selection");
        let existing=self.entries()?;
        let known=self.matcher_for_host()?;
        let batch=self.read_owner_file_for_parser(&mut review.file,true,|bytes|{
            ensure!(*source_digest(bytes)==*review.digest,"Reviewed dotenv contents changed");
            let parsed=parse(bytes)?;
            validate_names(&parsed,&known)?;
            let current=describe(&parsed,&existing,review.project_id);
            ensure!(current==review.entries,"Dotenv eligibility changed; review again");
            parsed.into_iter().filter(|p|chosen.contains(p.name.as_str())).map(|p| {
                let draft=SecretDraft{name:alias_name(review.project_id,&p.name),purpose:"Imported dotenv credential".into(),variable:p.name,projects:vec![review.project_id]};
                Ok((draft,SecretValue::new(p.value)?))
            }).collect::<Result<Vec<_>>>()
        })?;
        ensure!(generation(&review.project)?==(review.project_id,review.generation),"Research project changed before import");
        self.insert_dotenv_batch(batch,storage,&||generation(&review.project).is_ok_and(|s|s==(review.project_id,review.generation)))
    }

    /// Dedicated explicit owner export: only empty declarations are allowed.
    /// Comments and source formatting are never returned (they may contain
    /// secrets). A filename ending in example is not evidence of emptiness.
    pub fn export_reviewed_empty_dotenv_template(&self,path:&Path,project:&StudyProject,approved:bool)->Result<String>{
        ensure!(approved,"Dotenv template export refused");
        let before=generation(project)?;
        owner_workspace_file(project,path)?;
        let mut file=self.prepare_owner_file(path)?;
        let known=self.matcher_for_host()?;
        let text=self.read_owner_file_for_parser(&mut file,true,|bytes|{
            let parsed=parse(bytes)?;
            ensure!(parsed.iter().all(|p|p.value.is_empty()),"Template has nonempty values");
            validate_names(&parsed,&known)?;
            Ok(parsed.iter().map(|e|format!("{}=\n",e.name)).collect::<String>())
        })?;
        ensure!(generation(project)?==before,"Research project changed during dotenv export");
        Ok(text)
    }

    fn insert_dotenv_batch(&mut self,batch:Vec<(SecretDraft,SecretValue)>,storage:StorageMode,guard:&dyn Fn()->bool)->Result<DotenvImportReceipt>{
        let selected=batch.len();
        let existing=self.entries()?;
        ensure!(selected>0&&selected<=MAX_ENTRIES&&existing.len()+selected<=MAX_SECRETS&&guard()
            &&self.storage_available(storage),"Dotenv import capacity or scope unavailable");
        let mut all=existing.clone();
        let mut new=Vec::with_capacity(selected);
        let mut variables=BTreeSet::new();
        for(draft,value)in batch{
            ensure!(storage!=StorageMode::OsVault||value.bytes().len()<=2560,"OS vault value exceeds supported limit");
            let project=*draft.projects.first().ok_or_else(invalid)?;
            ensure!(draft.projects.len()==1&&!project_variable_conflict(&existing,project,&draft.variable)
                &&variables.insert((project,draft.variable.clone())),"Dotenv variable already present");
            let e=Entry{id:Uuid::new_v4(),revision:1,name:draft.name,purpose:draft.purpose,
                variable:draft.variable,projects:draft.projects,enabled:true,storage,locator_hash:None,literature_service:None};
            e.validate()?;
            ensure!(!all.iter().any(|old|old.name.eq_ignore_ascii_case(&e.name)),"Dotenv alias already present");
            let body=serde_json::to_vec(&e).map_err(|_|invalid())?;
            all.push(e.clone());
            new.push((e,value,body));
        }
        // Avoid cross-value metadata leaks within this batch as well as
        // conflicts with any previously stored owner-secret values.
        self.check_metadata(&all,None)?;
        let matcher=SecretMatcher::new(new.iter().map(|(_,v,_)|v.duplicate()).collect());
        ensure!(!all.iter().flat_map(Entry::text).any(|s|matcher.contains_bytes(s.as_bytes())),"Dotenv value cannot appear in metadata");
        ensure!(guard(),"Research scope changed before credential publication");
        let mut attempted=Vec::new();
        let rollback=|this:&Self,ids:&[Uuid]|->usize{
            ids.iter().filter(|id|{
                let _=this.vault.delete(**id);
                !matches!(this.vault.read(**id),Ok(None))
            }).count()
        };
        let failed=|unverified:usize|DotenvImportReceipt{status:if unverified==0{DotenvImportStatus::RolledBack}else{DotenvImportStatus::Uncertain},selected,descriptors:vec![],rollback_unverified:unverified};
        if storage==StorageMode::OsVault{
            for(e,value,_)in &new{
                if !guard(){return Ok(failed(rollback(self,&attempted)))}
                attempted.push(e.id);
                if self.vault.put(e.id,value).is_err()
                    ||!self.vault.read(e.id).is_ok_and(|v|v.is_some_and(|x|x.bytes()==value.bytes())){
                    return Ok(failed(rollback(self,&attempted)));
                }
            }
        }
        if !guard(){return Ok(failed(rollback(self,&attempted)))}
        let written=(||->Result<()>{
            let tx=self.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|_|invalid())?;
            for(e,_,body)in &new{
                ensure!(guard(),"Research scope changed during import");
                tx.execute("INSERT INTO secret(id,body) VALUES(?1,?2)",params![e.id.to_string(),body]).map_err(|_|invalid())?;
            }
            ensure!(guard(),"Research scope changed during import");
            tx.commit().map_err(|_|invalid())?;Ok(())
        })();
        if written.is_err(){
            // Never delete a native credential if its catalog transaction may
            // actually have committed. Confirm absence first.
            let perhaps_committed=self.entries().map(|entries|entries.iter().any(|x|new.iter().any(|(e,_,_)|e.id==x.id)));
            if !matches!(perhaps_committed,Ok(false)){
                return Ok(DotenvImportReceipt{status:DotenvImportStatus::Uncertain,selected,descriptors:vec![],rollback_unverified:attempted.len()})
            }
            return Ok(failed(rollback(self,&attempted)));
        }
        let mut descriptors=vec![];
        for(e,value,_)in new{
            if storage==StorageMode::SessionOnly{self.session.insert(e.id,value);}
            descriptors.push(self.descriptor(e));
        }
        let verified=self.secure.verify().is_ok()&&descriptors.iter().all(|d|d.status==SecretStatus::Available);
        Ok(DotenvImportReceipt{status:if verified{DotenvImportStatus::Imported}else{DotenvImportStatus::Uncertain},
            selected,descriptors,rollback_unverified:0})
    }
}

#[cfg(all(test,target_os="linux"))]
mod tests{
    use super::*;
    use std::{os::unix::fs::{DirBuilderExt,PermissionsExt,symlink},sync::{Arc,Mutex}};
    struct Fixture{_tmp:tempfile::TempDir,manager_root:PathBuf,project:StudyProject,file:PathBuf}
    impl Fixture{
        fn new()->Result<Self>{
            let t=tempfile::tempdir_in(std::env::current_dir()?)?;
            let root=t.path().canonicalize()?;
            let security=root.join("security");fs::DirBuilder::new().mode(0o700).create(&security)?;
            let library=root.join("library");litshop_core::Library::open(&library)?;
            let project=StudyProject::create(&root.join("studies"),&library,"Fixture","")?;
            let file=project.workspace().join(".env");
            Ok(Self{_tmp:t,manager_root:security,project,file})
        }
        fn write(&self,text:&str)->Result<()>{
            fs::write(&self.file,text)?;fs::set_permissions(&self.file,fs::Permissions::from_mode(0o600))?;Ok(())
        }
        fn manager(&self)->Result<SecretManager>{
            SecretManager::open_secure(SecureDirectory::open(&self.manager_root)?,Box::new(NativeVault))
        }
    }
    #[test]
    fn parser_literal_quotes_no_eval_interpolation_or_duplicates()->Result<()>{
        let input=b"\xef\xbb\xbf# comment\r\nFIRST='literal # $HOME'\nSECOND=\"a\\\"b\\\\c${VAR}\"\nTHIRD=abc#def # comment\nEMPTY= # comment\nFOURTH=$(touch forbidden)\n";
        // The parser never expands '$', evaluates commands or interprets a
        // shell token. These are inert synthetic test literals.
        let parsed=parse(input)?;
        assert!(parsed[0].value.as_str()=="literal # $HOME");
        assert!(parsed[1].value.as_str()=="a\"b\\c${VAR}");
        assert!(parsed[2].value.as_str()=="abc#def");
        assert!(parsed[3].value.is_empty());
        assert!(parsed[4].value.as_str()=="$(touch forbidden)");
        for bad in ["export API_KEY=abc","A='unterminated","A='x' command","A=x\nA=y","Path=x\nPATH=y","bad-name=x","A='x'\nnot assignment","A=x\rY=y"]{
            assert!(parse(bad.as_bytes()).is_err());
        }
        Ok(())
    }
    #[test]
    fn actual_owner_file_preview_exact_import_template_and_reopen()->Result<()>{
        let f=Fixture::new()?;
        let original="RESEARCH_API_KEY='SYNTHETIC-KEY-7A91'\nSECOND_SECRET=\"SYNTHETIC-SECOND-9B31\"\nEMPTY=\nPATH=/tmp/unsafe\nPORT=80\n";
        f.write(original)?;
        let mut m=f.manager()?;
        let selected=vec!["RESEARCH_API_KEY".into(),"SECOND_SECRET".into()];
        let outside=f.manager_root.join(".env");fs::write(&outside,b"OUTSIDE=notimported")?;
        fs::set_permissions(&outside,fs::Permissions::from_mode(0o600))?;
        assert!(m.prepare_dotenv_import(&outside,&f.project).is_err());
        fs::set_permissions(&f.file,fs::Permissions::from_mode(0o644))?;
        assert!(m.prepare_dotenv_import(&f.file,&f.project).is_err());
        fs::set_permissions(&f.file,fs::Permissions::from_mode(0o600))?;
        let review=m.prepare_dotenv_import(&f.file,&f.project)?;
        let public=serde_json::to_string(review.entries())?;
        assert!(!public.contains("SYNTHETIC")&&!public.contains("/tmp/unsafe")&&!public.contains("80"));
        assert_eq!(review.entries()[2].state,DotenvEntryState::Empty);
        assert_eq!(review.entries()[3].state,DotenvEntryState::UnsupportedName);
        assert_eq!(review.entries()[4].state,DotenvEntryState::UnsupportedValue);
        assert!(m.import_reviewed_dotenv(review,&selected,false,StorageMode::SessionOnly).is_err());
        assert!(m.descriptors()?.is_empty());
        let review=m.prepare_dotenv_import(&f.file,&f.project)?;
        f.write("NEW_SECRET=changed-value")?;
        assert!(m.import_reviewed_dotenv(review,&selected,true,StorageMode::SessionOnly).is_err());
        assert!(m.descriptors()?.is_empty());
        f.write(original)?;
        let review=m.prepare_dotenv_import(&f.file,&f.project)?;
        let receipt=m.import_reviewed_dotenv(review,&selected,true,StorageMode::SessionOnly)?;
        assert_eq!(receipt.status,DotenvImportStatus::Imported);
        assert_eq!(receipt.descriptors.len(),2);
        assert!(!serde_json::to_string(&receipt)?.contains("SYNTHETIC"));
        let project_id=Uuid::parse_str(&f.project.snapshot()?.id)?;
        for d in &receipt.descriptors{
            assert!(m.descriptor_for_alias(Uuid::new_v4(),&d.alias).is_err());
            assert_eq!(m.descriptor_for_alias(project_id,&d.alias)?.status,SecretStatus::Available);
        }
        assert!(m.matcher_for_host()?.contains_bytes(b"SYNTHETIC-KEY-7A91"));
        assert_eq!(fs::read_to_string(&f.file)?,original);
        let review=m.prepare_dotenv_import(&f.file,&f.project)?;
        assert_eq!(review.entries()[0].state,DotenvEntryState::AlreadyPresent);
        assert!(m.import_reviewed_dotenv(review,&selected,true,StorageMode::SessionOnly).is_err());
        assert!(m.export_reviewed_empty_dotenv_template(&f.file,&f.project,true).is_err());
        let example=f.project.workspace().join(".env.example");
        fs::write(&example,b"# SYNTHETIC sensitive comment\nRESEARCH_API_KEY=\nEMPTY=\"\"\n")?;
        fs::set_permissions(&example,fs::Permissions::from_mode(0o600))?;
        assert_eq!(m.export_reviewed_empty_dotenv_template(&example,&f.project,true)?,"RESEARCH_API_KEY=\nEMPTY=\n");
        fs::write(&example,b"RESEARCH_API_KEY=notempty")?;
        assert!(m.export_reviewed_empty_dotenv_template(&example,&f.project,true).is_err());
        let link=f.project.workspace().join(".env.link");symlink(&f.file,&link)?;
        assert!(m.prepare_dotenv_import(&link,&f.project).is_err());
        let hard=f.project.workspace().join(".env.hard");fs::hard_link(&f.file,&hard)?;
        assert!(m.prepare_dotenv_import(&f.file,&f.project).is_err());
        fs::remove_file(hard)?;
        drop(m);
        let m=f.manager()?;
        assert!(m.descriptors()?.iter().all(|d|d.status==SecretStatus::Missing));
        for e in fs::read_dir(&f.manager_root)?{
            let e=e?;
            if e.file_type()?.is_file(){assert!(!fs::read(e.path())?.windows(b"SYNTHETIC-KEY-7A91".len()).any(|b|b==b"SYNTHETIC-KEY-7A91"))}
        }
        Ok(())
    }
    #[derive(Default)]
    struct FakeState{puts:usize,values:BTreeMap<Uuid,SecretValue>,rollback_fails:bool}
    struct FailingVault(Arc<Mutex<FakeState>>);
    impl CredentialProvider for FailingVault{
        fn available(&self)->bool{true}
        fn put(&self,id:Uuid,value:&SecretValue)->Result<()>{
            let mut s=self.0.lock().unwrap();s.puts+=1;
            s.values.insert(id,value.duplicate());
            ensure!(s.puts!=2,"synthetic vault failed after partial write");
            Ok(())
        }
        fn read(&self,id:Uuid)->Result<Option<SecretValue>>{Ok(self.0.lock().unwrap().values.get(&id).map(SecretValue::duplicate))}
        fn delete(&self,id:Uuid)->Result<()>{
            let mut s=self.0.lock().unwrap();ensure!(!s.rollback_fails,"synthetic rollback denied");s.values.remove(&id);Ok(())
        }
    }
    #[test]
    fn failed_vault_batch_is_rolled_back_or_explicitly_uncertain()->Result<()>{
        for blocked in [false,true]{
            let f=Fixture::new()?;
            f.write("FIRST_SECRET=SYNTHETIC-FIRST-7301\nSECOND_SECRET=SYNTHETIC-SECOND-7302\n")?;
            let fake=Arc::new(Mutex::new(FakeState{rollback_fails:blocked,..Default::default()}));
            let mut manager=SecretManager::open_secure(SecureDirectory::open(&f.manager_root)?,Box::new(FailingVault(fake.clone())))?;
            let r=manager.prepare_dotenv_import(&f.file,&f.project)?;
            let receipt=manager.import_reviewed_dotenv(r,&["FIRST_SECRET".into(),"SECOND_SECRET".into()],true,StorageMode::OsVault)?;
            assert_eq!(receipt.status,if blocked{DotenvImportStatus::Uncertain}else{DotenvImportStatus::RolledBack});
            assert_eq!(receipt.rollback_unverified,if blocked{2}else{0});
            assert!(receipt.descriptors.is_empty()&&manager.descriptors()?.is_empty());
            assert_eq!(fake.lock().unwrap().values.len(),if blocked{2}else{0});
        }
        Ok(())
    }
}
