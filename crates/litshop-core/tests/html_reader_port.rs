//! Actual library attachment ingestion and production HTML reader port.
use anyhow::Result;
use litshop_core::Library;
use litshop_publication::{HtmlReaderLayout,html_index_block_text};
use std::{fs,io::Write};

#[test]
fn stored_large_html_attachment_opens_verified_pages_and_preserves_original()->Result<()>{
    let dir=tempfile::tempdir()?;let mut lib=Library::open(dir.path().join("library"))?;
    let unit=lib.create("Large offline evidence")?;let incoming=dir.path().join("large.html");
    let mut f=fs::File::create(&incoming)?;f.write_all(b"<!doctype html><html><body><main>")?;
    let body="界".repeat(10_500);let count=600u64;
    for n in 0..count{write!(f,"<p>row-{n}:{body}</p>")?;}
    f.write_all(b"</main></body></html>")?;f.sync_all()?;drop(f);
    lib.add_attachment(&unit,&incoming)?;fs::remove_file(&incoming)?;
    let m=lib.load(&unit)?;let a=&m.attachments[0];assert!(a.size>18*1024*1024);
    let (path,reader)=lib.read_html_publication(&unit,&a.id,a.version,&a.sha256,a.size,&||true)?;
    let HtmlReaderLayout::Stream(pages)=reader else{panic!("large visible HTML did not enter stream reader")};
    assert_eq!(pages.completion().total_blocks,count);
    assert_eq!(html_index_block_text(&pages.read_page(1,&||true)?.blocks[0]),format!("row-0:{body}"));
    let last=pages.read_page(pages.page_count(),&||true)?;
    assert_eq!(html_index_block_text(last.blocks.last().unwrap()),format!("row-599:{body}"));
    assert_eq!(path,lib.verified_attachment_path(&unit,&a.id)?);
    assert_eq!(lib.load(&unit)?.revision,m.revision,"opening/reading must not change literature revision");
    assert!(lib.read_html_publication(&unit,&a.id,a.version+1,&a.sha256,a.size,&||true).is_err());
    assert!(lib.read_html_publication(&unit,&a.id,a.version,&a.sha256,a.size,&||false).is_err());
    Ok(())
}
