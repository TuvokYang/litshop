//! Local per-original encoding choices and exact bounded reopen. Preferences
//! are host configuration, never literature/library bytes or indexed truth.
use super::*;
use litshop_publication::text_encoding::TextEncoding;
use sha2::{Digest,Sha256};
use std::{fs,io::{Read,Write},path::{Path,PathBuf}};

fn key(root:&Path,unit:&str,attachment:&str,version:u64,sha:&str)->Result<String>{
    anyhow::ensure!(version>0&&sha.len()==64&&sha.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)),"Invalid encoding source identity");
    let root=fs::canonicalize(root)?;
    let mut hash=Sha256::new();hash.update(b"litshop-reader-encoding-v1\0");
    let version=version.to_be_bytes();
    for field in [root.as_os_str().as_encoded_bytes(),unit.as_bytes(),attachment.as_bytes(),&version,sha.as_bytes()]{
        hash.update((field.len() as u64).to_be_bytes());hash.update(field);
    }
    Ok(format!("{:x}",hash.finalize()))
}
/// Validate the destination without creating it. The deepest existing
/// directory is resolved by the OS (including existing `..` and ancestor
/// aliases), then only ordinary missing component names are appended. Never
/// compare an unresolved spelling to a canonical protected library root.
pub(super) fn check_device_preference_directory(directory:&Path,canonical_library:&Path)->Result<PathBuf>{
    anyhow::ensure!(directory.is_absolute(),"Encoding preferences must use an absolute device configuration directory");
    let mut ancestor=directory;
    let mut missing=Vec::new();
    loop{
        match fs::symlink_metadata(ancestor){
            Ok(md)=>{
                anyhow::ensure!(md.is_dir()&&!preference_link(&md),"Invalid encoding preference directory ancestor");
                let mut projected=fs::canonicalize(ancestor)?;
                for name in missing.iter().rev(){projected.push(name);}
                anyhow::ensure!(!projected.starts_with(canonical_library),"Encoding preferences must stay outside the literature library");
                return Ok(projected);
            }
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{
                // A missing `..`, root, or prefix is not a normal suffix and
                // cannot be projected safely through an absent directory.
                missing.push(ancestor.file_name().context("Invalid missing encoding preference component")?.to_owned());
                ancestor=ancestor.parent().context("No encoding preference directory ancestor")?;
            }
            Err(e)=>return Err(e.into()),
        }
    }
}
pub(super) fn preference_link(md:&fs::Metadata)->bool{
    #[cfg(windows)]{
        use std::os::windows::fs::MetadataExt;
        md.file_type().is_symlink()||md.file_attributes()&0x400!=0
    }
    #[cfg(not(windows))]{md.file_type().is_symlink()}
}
struct Store{directory:PathBuf,library:PathBuf,projected:PathBuf}
impl Store{
    fn new(directory:PathBuf,root:&Path)->Result<Self>{
        let library=fs::canonicalize(root)?;
        let projected=check_device_preference_directory(&directory,&library)?;
        Ok(Self{directory,library,projected})
    }
    fn open(root:&Path)->Result<Self>{
        let directory=litshop_plugins::agent_profiles::default_registry_path()?.with_file_name("reader-encodings");
        Self::new(directory,root)
    }
    fn checked_directory(&self,create:bool)->Result<Option<PathBuf>>{
        let projected=check_device_preference_directory(&self.directory,&self.library)?;
        anyhow::ensure!(projected==self.projected,"Reader encoding preference destination changed");
        // Create only the checked resolved directory, not an unresolved path
        // containing parent components or ancestor aliases.
        if create{fs::create_dir_all(&projected)?;}
        let md=match fs::symlink_metadata(&self.directory){Ok(v)=>v,Err(e) if e.kind()==std::io::ErrorKind::NotFound&&!create=>return Ok(None),Err(e)=>return Err(e.into())};
        anyhow::ensure!(md.is_dir()&&!preference_link(&md),"Invalid reader encoding preference directory");
        let directory=fs::canonicalize(&self.directory)?;
        anyhow::ensure!(directory==projected&&!directory.starts_with(&self.library),"Reader encoding preference destination changed");
        Ok(Some(directory))
    }
    fn read(&self,key:&str)->Result<Option<TextEncoding>>{
        let Some(directory)=self.checked_directory(false)?else{return Ok(None)};
        let path=directory.join(key);
        let m=match fs::symlink_metadata(&path){Ok(m)=>m,Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(None),Err(e)=>return Err(e.into())};
        anyhow::ensure!(m.is_file()&&!preference_link(&m)&&m.len()<=64,"Invalid reader encoding preference");
        let mut text=String::new();fs::File::open(&path)?.take(65).read_to_string(&mut text)?;
        anyhow::ensure!(text.len()<=64,"Invalid reader encoding preference");
        Ok(Some(TextEncoding::parse(text.trim()).context("Unknown saved reader encoding")?))
    }
    fn write(&self,key:&str,encoding:TextEncoding)->Result<()>{
        let directory=self.checked_directory(true)?.context("Reader encoding preference directory unavailable")?;
        let target=directory.join(key);
        match fs::symlink_metadata(&target){Ok(md)=>anyhow::ensure!(md.is_file()&&!preference_link(&md),"Invalid reader encoding preference"),Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},Err(e)=>return Err(e.into())}
        let mut staging=tempfile::NamedTempFile::new_in(&directory)?;
        writeln!(staging,"{}",encoding.id())?;staging.as_file().sync_all()?;
        anyhow::ensure!(self.checked_directory(false)?.as_ref()==Some(&directory),"Reader encoding preference destination changed");
        staging.persist(&target).map_err(|e|e.error)?;
        Ok(())
    }
}
pub(super) fn preferred_encoding(root:&Path,unit:&str,attachment:&str,version:u64,sha:&str)->Result<Option<TextEncoding>>{
    Store::open(root)?.read(&key(root,unit,attachment,version,sha)?)
}
pub(super) fn remember_encoding(root:&Path,unit:&str,attachment:&str,version:u64,sha:&str,encoding:TextEncoding)->Result<()>{
    Store::open(root)?.write(&key(root,unit,attachment,version,sha)?,encoding)
}
/// Editor may call only after its real durable same-attachment commit. New
/// identity gets the exact encoding used for that successful save, without
/// moving other documents' choices or rewriting the original library files.
pub(super) fn migrate_encoding_after_save(root:&Path,unit:&str,attachment:&str,old_version:u64,old_sha:&str,new_version:u64,new_sha:&str,encoding:TextEncoding)->Result<()>{
    anyhow::ensure!(new_version>=old_version,"Saved text version moved backwards");
    let _=key(root,unit,attachment,old_version,old_sha)?;
    remember_encoding(root,unit,attachment,new_version,new_sha,encoding)
}

pub(super) fn encoding_choices(location:&reader_tabs::Location)->Option<&'static [TextEncoding]>{
    if matches!(location.cursor,reader_tabs::Cursor::Publication{epub:false,..}){Some(&TextEncoding::ALL)}else{None}
}

pub(super) struct Reopen{pub root:PathBuf,pub location:reader_tabs::Location,pub publication:publication_ui::Publication,pub encoding:TextEncoding}
impl Workbench{
    pub(super) fn reopen_reader_with_encoding(&mut self,location:reader_tabs::Location,encoding:TextEncoding,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.guard_switch(cx),"Finish the current reader operation before reopening");
        anyhow::ensure!(self.tabs.contains_location(&location)&&matches!(location.cursor,reader_tabs::Cursor::Publication{epub:false,..}),"Text reader tab is no longer available");
        self.profiles.require_current()?;
        if self.comparison_open(){return self.reopen_comparison_encoding(location,encoding,cx);}
        self.start_job(crate::i18n::text("reader.encoding.reopen"),true,move|lib,control|{
            let original=lib.load(&location.unit)?;
            let attachment=original.attachments.iter().find(|a|a.id==location.attachment&&a.version==location.version).context("Exact text attachment is unavailable")?;
            let publication=publication_ui::Publication::open_with_encoding(lib,&location,&attachment.sha256,encoding,&||!control.cancelled())?;
            control.check()?;
            Ok(jobs::Outcome{encoding_reopen:Some(Reopen{root:lib.root().to_owned(),location,publication,encoding}),skip_refresh:true,..Default::default()})
        },cx)
    }
    pub(super) fn finish_encoding_reopen(&mut self,reopen:Reopen,cancelled:bool,cx:&mut Context<Self>){
        if cancelled{return;}
        let result=(||->Result<()>{
            anyhow::ensure!(self.root==reopen.root&&self.tabs.contains_location(&reopen.location)&&!self.comparison_open()&&self.guard_switch(cx),"Reader changed before encoding reopen");
            self.profiles.require_current()?;
            let p=&reopen.publication;
            let m=self.lib()?.load(&p.unit_id)?;
            anyhow::ensure!(!m.deleted&&m.attachments.iter().any(|a|a.id==p.attachment_id&&a.version==p.version&&a.sha256==p.sha256),"Reader source changed before encoding reopen");
            self.prepare_reader_open(&p.unit_id,&p.attachment_id,"publication:false")?;
            if let Err(e)=self.select(p.unit_id.clone()){self.tabs.abort();return Err(e)}
            self.reader_assistant.clear();
            self.publication=Some(reopen.publication);
            self.finish_reader_open();
            // Only after accepting the actual decoded native view, save
            // the preference. Failure does not pretend the source was lost.
            if let Some(p)=&self.publication{
                remember_encoding(&self.root,&p.unit_id,&p.attachment_id,p.version,&p.sha256,reopen.encoding)
                    .context(crate::i18n::text("reader.encoding.preference-failed"))?;
            }
            Ok(())
        })();
        self.report(result,"");cx.notify();
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn preference_path_projection_rejects_library_alias_without_creation()->Result<()>{
        let td=tempfile::tempdir()?;let root=td.path().join("library");let outside=td.path().join("outside");
        fs::create_dir(&root)?;fs::create_dir(&outside)?;
        let alias=outside.join("..").join("library").join("preferences");
        assert!(Store::new(alias,&root).is_err());assert!(!root.join("preferences").exists());
        assert!(Store::new(PathBuf::from("relative"),&root).is_err());
        assert!(Store::new(outside.join("missing").join("..").join("bad"),&root).is_err());
        let good=outside.join("..").join("outside").join("config").join("reader");
        let store=Store::new(good,&root)?;
        assert_eq!(store.projected,fs::canonicalize(&outside)?.join("config").join("reader"));
        assert_eq!(store.checked_directory(false)?,None);assert!(!outside.join("config").exists());
        #[cfg(unix)]{
            use std::os::unix::fs::symlink;
            fs::create_dir(root.join("nested"))?;
            let link=outside.join("alias");symlink(&root,&link)?;
            assert!(Store::new(link.join("preferences"),&root).is_err());
            assert!(Store::new(link.join("nested").join("preferences"),&root).is_err());
            let id=key(&root,"unit","attachment",1,&"a".repeat(64))?;
            // A path accepted while absent must revalidate if an alias is
            // installed before either read or write.
            symlink(&root,outside.join("config"))?;
            assert!(store.read(&id).is_err());assert!(store.write(&id,TextEncoding::Gbk).is_err());
            assert!(!root.join("reader").exists());assert!(!root.join("preferences").exists());
        }
        Ok(())
    }
    #[test]fn preferences_are_exact_per_file_version_hash_and_device_library()->Result<()>{
        let td=tempfile::tempdir()?;let library=td.path().join("library");fs::create_dir(&library)?;
        let other=td.path().join("other");fs::create_dir(&other)?;
        let store=Store::new(td.path().join("config"),&library)?;
        let sha="a".repeat(64);let id=key(&library,"unit","attachment",1,&sha)?;
        assert_eq!(store.read(&id)?,None);
        store.write(&id,TextEncoding::Gbk)?;assert_eq!(store.read(&id)?,Some(TextEncoding::Gbk));
        for differing in [key(&other,"unit","attachment",1,&sha)?,key(&library,"unit","other",1,&sha)?,
            key(&library,"other","attachment",1,&sha)?,key(&library,"unit","attachment",2,&sha)?,key(&library,"unit","attachment",1,&"b".repeat(64))?]{
            assert_ne!(id,differing);assert_eq!(store.read(&differing)?,None);
        }
        store.write(&id,TextEncoding::Utf8Bom)?;assert_eq!(store.read(&id)?,Some(TextEncoding::Utf8Bom));
        assert!(Store::new(library.join("preferences"),&library).is_err());
        let next=key(&library,"unit","attachment",2,&"b".repeat(64))?;
        store.write(&next,TextEncoding::Utf8Bom)?;assert_eq!(store.read(&next)?,Some(TextEncoding::Utf8Bom));
        assert_eq!(store.read(&id)?,Some(TextEncoding::Utf8Bom));
        fs::write(store.directory.join(&next),"unsupported")?;assert!(store.read(&next).is_err());
        Ok(())
    }
}
