//! Read-only, exact selected PDF attachment bytes for a locally reviewed
//! reader document context. No caller-supplied paths, writes, file upload,
//! or automatic substitution of an original for a selected display delta.
use super::*;
use crate::reader_assistant::ReaderAssistantSource;

pub const MAX_READER_PDF_SOURCE_BYTES:u64=50*1024*1024;

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum ReaderPdfSourceIssue{Unavailable,Changed,TooLarge,Cancelled}
impl std::fmt::Display for ReaderPdfSourceIssue{
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{
        f.write_str(match self{
            Self::Unavailable=>"Selected PDF source unavailable",
            Self::Changed=>"Selected PDF source changed",
            Self::TooLarge=>"Selected PDF exceeds 50 MiB",
            Self::Cancelled=>"Selected PDF context cancelled",
        })
    }
}
impl std::error::Error for ReaderPdfSourceIssue{}

#[derive(PartialEq,Eq)]
struct Presence{root:String,units:String,unit:String,file:String}
/// Nonserializable local source receipt. The authoritative path and exact
/// source identity never enter a model document-context payload.
#[derive(PartialEq,Eq)]
pub struct ReaderPdfSourceProof{
    root:PathBuf,source:ReaderAssistantSource,revision:u64,stored:StoredFile,presence:Presence,
}
impl ReaderPdfSourceProof{
    pub fn size(&self)->u64{self.stored.size}
    pub fn unit_revision(&self)->u64{self.revision}
    pub fn source(&self)->&ReaderAssistantSource{&self.source}
    /// Hash the whole exact currently selected PDF again. Same-length
    /// changes, replaced roots and revoked currentness do not release a
    /// prior prepared context. This is not provider or file-upload authority.
    pub fn revalidate(&self,reader:&LibraryReader,current:&dyn Fn()->bool)->Result<()>{
        ensure!(reader.root()==self.root,ReaderPdfSourceIssue::Changed);
        let (fresh,_)=capture(reader,&self.source,false,current)?;
        ensure!(&fresh==self,ReaderPdfSourceIssue::Changed);
        Ok(())
    }
    /// Post-dispatch persistence proof only. A sole-writer note staging
    /// operation can legitimately change a directory's revision/timestamp.
    /// Require the exact previously reviewed physical source file identity
    /// and bytes from one new handle; return the fresh manifest revision so
    /// the Reader host can verify its retained metadata and stable physical
    /// root/units/unit scope. This never grants another outbound prompt.
    pub fn revalidate_save_source(&self,reader:&LibraryReader,current:&dyn Fn()->bool)->Result<u64>{
        ensure!(reader.root()==self.root,ReaderPdfSourceIssue::Changed);
        let (fresh,_)=capture(reader,&self.source,false,current)?;
        ensure!(fresh.root==self.root&&fresh.source==self.source&&fresh.stored==self.stored
            &&fresh.presence.file==self.presence.file,ReaderPdfSourceIssue::Changed);
        Ok(fresh.revision)
    }
}
/// Byte-exact, bounded in-memory native-reader input. Only the local host
/// invokes PDFium with these bytes. Consume it to discard the raw PDF after
/// extraction, retaining the nonserializable source proof.
pub struct VerifiedReaderPdfSource{proof:ReaderPdfSourceProof,bytes:Vec<u8>}
impl VerifiedReaderPdfSource{
    pub fn bytes(&self)->&[u8]{&self.bytes}
    pub fn proof(&self)->&ReaderPdfSourceProof{&self.proof}
    pub fn into_proof(self)->ReaderPdfSourceProof{self.proof}
}
fn live(current:&dyn Fn()->bool)->Result<()>{
    ensure!(current(),ReaderPdfSourceIssue::Cancelled);Ok(())
}
fn select(manifest:&UnitManifest,source:&ReaderAssistantSource)->Result<StoredFile>{
    use ReaderPdfSourceIssue as Issue;
    ensure!(manifest.id==source.unit_id&&!manifest.deleted,Issue::Changed);
    let attachment=manifest.attachments.iter()
        .find(|a|a.id==source.attachment_id&&a.version==source.attachment_version)
        .ok_or(Issue::Changed)?;
    ensure!(attachment.media_type=="application/pdf"&&attachment.resources.is_empty(),Issue::Unavailable);
    let (file,name,prefix)=if let Some(delta)=source.delta_id.as_ref(){
        let d=manifest.deltas.iter().find(|d|&d.id==delta&&d.attachment_id==source.attachment_id
            &&d.attachment_version==source.attachment_version).ok_or(Issue::Changed)?;
        (StoredFile{relative_path:d.relative_path.clone(),sha256:d.sha256.clone(),size:d.size},d.file_name.as_str(),"changes/")
    }else{(attachment.stored_file(),attachment.file_name.as_str(),"attachments/")};
    ensure!(Path::new(name).extension().is_some_and(|e|e.eq_ignore_ascii_case("pdf")),Issue::Unavailable);
    validate_stored(&file,prefix).map_err(|_|Issue::Unavailable)?;
    ensure!(file.sha256==source.sha256,Issue::Changed);
    ensure!(file.size<=MAX_READER_PDF_SOURCE_BYTES,Issue::TooLarge);
    ensure!(file.size>0,Issue::Unavailable);
    Ok(file)
}
fn file_identity(path:&Path,metadata:&fs::Metadata)->Result<String>{
    use ReaderPdfSourceIssue as Issue;
    reject_reparse(metadata).map_err(|_|Issue::Changed)?;
    ensure!(metadata.len()<=MAX_READER_PDF_SOURCE_BYTES,Issue::TooLarge);
    index::stat_identity_metadata(path,metadata,false).map_err(|_|Issue::Changed.into())
}
fn presence(root:&Path,unit:&Path,stored:&StoredFile)->Result<(Presence,PathBuf)>{
    use ReaderPdfSourceIssue as Issue;
    let units=root.join("units");
    for dir in [root,units.as_path(),unit]{
        checked_dir(dir).map_err(|_|Issue::Changed)?;
    }
    let file=checked_file(unit,&stored.relative_path).map_err(|_|Issue::Changed)?;
    let p=Presence{
        root:index::stat_identity(root,true).map_err(|_|Issue::Changed)?,
        units:index::stat_identity(&units,true).map_err(|_|Issue::Changed)?,
        unit:index::stat_identity(unit,true).map_err(|_|Issue::Changed)?,
        file:file_identity(&file,&fs::symlink_metadata(&file).map_err(|_|Issue::Changed)?)?,
    };
    Ok((p,file))
}
fn capture(reader:&LibraryReader,source:&ReaderAssistantSource,retain:bool,current:&dyn Fn()->bool)->Result<(ReaderPdfSourceProof,Vec<u8>)>{
    use ReaderPdfSourceIssue as Issue;
    live(current)?;
    source.validate().map_err(|_|Issue::Unavailable)?;
    let manifest=reader.load(&source.unit_id).map_err(|_|Issue::Unavailable)?;
    let stored=select(&manifest,source)?;
    let unit=reader.root().join("units").join(&source.unit_id);
    let (first,path)=presence(reader.root(),&unit,&stored)?;
    let mut opened=File::open(&path).map_err(|_|Issue::Changed)?;
    let md=opened.metadata().map_err(|_|Issue::Changed)?;
    ensure!(file_identity(&path,&md)?==first.file&&md.len()==stored.size,Issue::Changed);
    // No allocation or read starts for an actually oversized file, even
    // when the committed manifest claims a much smaller length.
    let mut bytes=Vec::with_capacity(if retain{stored.size as usize}else{0});
    let mut digest=Sha256::new();let mut remaining=stored.size;let mut buffer=[0u8;64*1024];
    while remaining>0{
        live(current)?;
        let n=remaining.min(buffer.len() as u64) as usize;
        opened.read_exact(&mut buffer[..n]).map_err(|_|Issue::Changed)?;
        digest.update(&buffer[..n]);
        if retain{bytes.extend_from_slice(&buffer[..n]);}
        remaining-=n as u64;
    }
    ensure!(opened.read(&mut buffer[..1]).map_err(|_|Issue::Changed)?==0
        &&hex::encode(digest.finalize())==stored.sha256,Issue::Changed);
    let after=presence(reader.root(),&unit,&stored)?;
    ensure!(after.0==first&&after.1==path&&file_identity(&path,&opened.metadata().map_err(|_|Issue::Changed)?)?==first.file,Issue::Changed);
    // Revalidate the exact current manifest and both open/named physical
    // identities after reading. Never return bytes from a stale unit.
    let latest=reader.load(&source.unit_id).map_err(|_|Issue::Changed)?;
    let final_presence=presence(reader.root(),&unit,&stored)?;
    ensure!(latest==manifest&&select(&latest,source)?==stored&&final_presence.0==first
        &&final_presence.1==path&&file_identity(&path,&opened.metadata().map_err(|_|Issue::Changed)?)?==first.file,Issue::Changed);
    live(current)?;
    Ok((ReaderPdfSourceProof{root:reader.root().to_owned(),source:source.clone(),revision:manifest.revision,
        stored,presence:first},bytes))
}
impl LibraryReader{
    /// Verify and retain current selected PDF bytes from the held library's
    /// authoritative ordinary attachment/delta. This never opens a writer,
    /// creates a display copy, accepts a path, or enables a file route.
    pub fn read_verified_reader_pdf_source(&self,source:&ReaderAssistantSource,current:&dyn Fn()->bool)->Result<VerifiedReaderPdfSource>{
        let (proof,bytes)=capture(self,source,true,current)?;
        Ok(VerifiedReaderPdfSource{proof,bytes})
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    const ORIGINAL:&[u8]=b"%PDF-1.4 synthetic source\n";
    const DELTA:&[u8]=b"%PDF-1.4 different delta!\n";
    fn fixture(t:&tempfile::TempDir)->Result<(Library,String,ReaderAssistantSource)>{
        let mut lib=Library::open(t.path().join("library"))?;
        let unit=lib.create("PDF context source fixture")?;
        let path=t.path().join("original.pdf");fs::write(&path,ORIGINAL)?;lib.add_attachment(&unit,&path)?;
        let attachment=lib.load(&unit)?.attachments[0].clone();
        let source=ReaderAssistantSource{unit_id:unit.clone(),attachment_id:attachment.id,
            attachment_version:attachment.version,delta_id:None,sha256:attachment.sha256};
        Ok((lib,unit,source))
    }
    #[test]fn exact_reader_pdf_current_original_and_delta_are_distinct()->Result<()>{
        let t=tempfile::tempdir()?;let (mut lib,unit,source)=fixture(&t)?;
        let reader=LibraryReader::open(lib.root())?;
        let selected=reader.read_verified_reader_pdf_source(&source,&||true)?;
        assert_eq!(selected.bytes(),ORIGINAL);
        assert_eq!(selected.proof().size(),ORIGINAL.len() as u64);
        let proof=selected.into_proof();proof.revalidate(&reader,&||true)?;
        let delta_file=t.path().join("display.pdf");fs::write(&delta_file,DELTA)?;
        lib.add_delta(&unit,&source.attachment_id,&delta_file)?;
        assert!(proof.revalidate(&reader,&||true).is_err(),"saved review revision changed");
        let d=lib.load(&unit)?.deltas[0].clone();
        let changed=ReaderAssistantSource{delta_id:Some(d.id),sha256:d.sha256,..source.clone()};
        assert_eq!(reader.read_verified_reader_pdf_source(&changed,&||true)?.bytes(),DELTA);
        assert_eq!(reader.read_verified_reader_pdf_source(&source,&||true)?.bytes(),ORIGINAL);
        let wrong=ReaderAssistantSource{delta_id:changed.delta_id.clone(),..source.clone()};
        assert!(reader.read_verified_reader_pdf_source(&wrong,&||true).is_err());
        assert!(reader.read_verified_reader_pdf_source(&ReaderAssistantSource{attachment_version:source.attachment_version+1,..source.clone()},&||true).is_err());
        assert!(reader.read_verified_reader_pdf_source(&source,&||false).is_err());
        assert_eq!(fs::read(lib.attachment_path(&unit,&source.attachment_id)?)?,ORIGINAL);
        Ok(())
    }
    #[test]fn reader_pdf_rejects_actual_oversize_and_same_length_tamper_before_release()->Result<()>{
        let t=tempfile::tempdir()?;let (lib,unit,source)=fixture(&t)?;
        let reader=LibraryReader::open(lib.root())?;let proof=reader.read_verified_reader_pdf_source(&source,&||true)?.into_proof();
        let physical=lib.attachment_path(&unit,&source.attachment_id)?;
        let edited=fs::metadata(&physical)?.modified()?;
        let mut bad=ORIGINAL.to_vec();bad[12]^=1;fs::write(&physical,&bad)?;
        File::options().write(true).open(&physical)?.set_times(fs::FileTimes::new().set_modified(edited))?;
        assert!(reader.read_verified_reader_pdf_source(&source,&||true).is_err());
        assert!(proof.revalidate(&reader,&||true).is_err());
        let f=File::options().write(true).open(&physical)?;f.set_len(MAX_READER_PDF_SOURCE_BYTES+1)?;
        let issue=reader.read_verified_reader_pdf_source(&source,&||true).err().expect("actual oversized source");
        assert_eq!(issue.downcast_ref::<ReaderPdfSourceIssue>(),Some(&ReaderPdfSourceIssue::TooLarge));
        assert_eq!(f.metadata()?.len(),MAX_READER_PDF_SOURCE_BYTES+1);
        Ok(())
    }
    #[test]fn reader_pdf_rejects_non_pdf_and_wrong_library()->Result<()>{
        let t=tempfile::tempdir()?;let (mut lib,unit,source)=fixture(&t)?;
        let reader=LibraryReader::open(lib.root())?;let proof=reader.read_verified_reader_pdf_source(&source,&||true)?.into_proof();
        let other=Library::open(t.path().join("other"))?;let other_reader=LibraryReader::open(other.root())?;
        assert!(proof.revalidate(&other_reader,&||true).is_err());
        let path=t.path().join("note.txt");fs::write(&path,b"not a PDF")?;lib.add_attachment(&unit,&path)?;
        let a=lib.load(&unit)?.attachments.into_iter().find(|a|a.file_name=="note.txt").unwrap();
        let not_pdf=ReaderAssistantSource{attachment_id:a.id,attachment_version:a.version,sha256:a.sha256,..source};
        assert!(reader.read_verified_reader_pdf_source(&not_pdf,&||true).is_err());Ok(())
    }
}
