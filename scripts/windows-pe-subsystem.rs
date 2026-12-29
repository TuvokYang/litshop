//! Dependency-free post-link check for the Windows CMD build entrypoint.
//! The release/package gate still checks the embedded GUI manifest and exact
//! native desktop evidence, not just these PE header fields.
use std::{
    env,fs::File,io::{self,Read,Seek,SeekFrom},path::{Path,PathBuf},
};

fn check_pe(mut file:impl Read+Seek,len:u64,expected:u16)->io::Result<()>{
    fn require(ok:bool,what:&str)->io::Result<()>{
        if ok{Ok(())}else{Err(io::Error::new(io::ErrorKind::InvalidData,what))}
    }
    fn read<const N:usize>(file:&mut impl Read)->io::Result<[u8;N]>{
        let mut b=[0;N];file.read_exact(&mut b)?;Ok(b)
    }
    require(len>=64,"truncated DOS header")?;
    require(read::<2>(&mut file)?==*b"MZ","not an MZ executable")?;
    file.seek(SeekFrom::Start(0x3c))?;
    let pe=u32::from_le_bytes(read(&mut file)?) as u64;
    require(pe>=64&&pe+24<=len,"invalid PE header offset")?;
    file.seek(SeekFrom::Start(pe))?;
    require(read::<4>(&mut file)?==*b"PE\0\0","invalid PE signature")?;
    let machine=u16::from_le_bytes(read(&mut file)?);
    let sections=u16::from_le_bytes(read(&mut file)?) as u64;
    require(machine==0x8664,"expected Windows x64 PE executable")?;
    file.seek(SeekFrom::Start(pe+20))?;
    let optional_size=u16::from_le_bytes(read(&mut file)?) as u64;
    let flags=u16::from_le_bytes(read(&mut file)?);
    require(flags&2!=0&&flags&0x2000==0,"PE is not an executable image")?;
    let opt=pe+24;
    require(optional_size>=70&&opt+optional_size<=len,"truncated PE optional header")?;
    require(u16::from_le_bytes(read(&mut file)?)==0x20b,"expected PE32+ x64")?;
    file.seek(SeekFrom::Start(opt+68))?;
    let subsystem=u16::from_le_bytes(read(&mut file)?);
    require(subsystem==expected,&format!("expected PE subsystem {expected}, found {subsystem}"))?;
    require(sections>0&&opt+optional_size+sections*40<=len,"truncated PE section table")?;
    Ok(())
}
fn verify(path:&Path,expected:u16)->io::Result<()>{
    let file=File::open(path)?;
    let len=file.metadata()?.len();
    check_pe(file,len,expected)?;
    println!("{}: x64 PE subsystem {} verified",path.display(),expected);
    Ok(())
}
fn run()->io::Result<()>{
    let mut args=env::args_os().skip(1);
    let directory=PathBuf::from(args.next().ok_or_else(||io::Error::new(io::ErrorKind::InvalidInput,"provide build profile directory"))?);
    let cli_only=match args.next(){
        None=>false,
        Some(flag) if flag=="--cli-only"=>true,
        _=>return Err(io::Error::new(io::ErrorKind::InvalidInput,"unknown PE checker argument")),
    };
    if args.next().is_some(){return Err(io::Error::new(io::ErrorKind::InvalidInput,"unexpected PE checker argument"));}
    verify(&directory.join("litshop.exe"),3)?;
    if !cli_only{verify(&directory.join("litshop-gui.exe"),2)?;}
    Ok(())
}
fn main(){
    if let Err(error)=run(){eprintln!("Windows PE verification failed: {error}");std::process::exit(1);}
}

#[cfg(test)]
mod tests{
    use super::*;
    use std::io::Cursor;
    fn fixture(subsystem:u16)->Vec<u8>{
        let mut bytes=vec![0;512];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[0x3c..0x40].copy_from_slice(&128u32.to_le_bytes());
        bytes[128..132].copy_from_slice(b"PE\0\0");
        bytes[132..134].copy_from_slice(&0x8664u16.to_le_bytes());
        bytes[134..136].copy_from_slice(&1u16.to_le_bytes());
        bytes[148..150].copy_from_slice(&240u16.to_le_bytes());
        bytes[150..152].copy_from_slice(&2u16.to_le_bytes());
        bytes[152..154].copy_from_slice(&0x20bu16.to_le_bytes());
        bytes[220..222].copy_from_slice(&subsystem.to_le_bytes());
        bytes
    }
    fn check(bytes:&[u8],subsystem:u16)->io::Result<()>{check_pe(Cursor::new(bytes),bytes.len() as u64,subsystem)}
    #[test]
    fn rejects_gui_console_and_cli_gui(){
        assert!(check(&fixture(2),2).is_ok());
        assert!(check(&fixture(3),3).is_ok());
        assert!(check(&fixture(3),2).is_err());
        assert!(check(&fixture(2),3).is_err());
    }
    #[test]
    fn rejects_bad_machine_dll_truncation_offsets_and_missing_sections(){
        let mut bytes=fixture(2);bytes[132..134].copy_from_slice(&0x14cu16.to_le_bytes());assert!(check(&bytes,2).is_err());
        let mut bytes=fixture(2);bytes[150..152].copy_from_slice(&0x2002u16.to_le_bytes());assert!(check(&bytes,2).is_err());
        let mut bytes=fixture(2);bytes[0x3c..0x40].copy_from_slice(&u32::MAX.to_le_bytes());assert!(check(&bytes,2).is_err());
        let mut bytes=fixture(2);bytes[134..136].copy_from_slice(&0u16.to_le_bytes());assert!(check(&bytes,2).is_err());
        assert!(check(&fixture(2)[..223],2).is_err());
    }
}
