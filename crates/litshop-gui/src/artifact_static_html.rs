//! Inert HTML *document projection*, not a WebView. Reuse the native
//! publication parser, but strip every resource, navigation, anchor,
//! metadata and link field before the artifact owner view sees it.
//! No path/URL resolver is reachable through this DTO.
use anyhow::{ensure,Result};
use litshop_publication::{parse_html_layout,LayoutKind};
const MAX_BLOCKS:usize=512;
const MAX_TEXT_BYTES:usize=64*1024;
const MAX_BLOCK_TEXT:usize=16*1024;
const MAX_CELLS:usize=512;
const MAX_COLS:usize=12;
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(crate) enum TextKind{Paragraph,Heading(u8),Quote,Code,ListItem,Formula}
#[derive(Debug,Clone,PartialEq,Eq)]
pub(crate) struct Cell{
    pub text:String,
    pub header:bool,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub(crate) enum Block{
    Text{kind:TextKind,text:String},
    TableRow(Vec<Cell>),
    Divider,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub(crate) struct StaticHtmlDocument{
    pub blocks:Vec<Block>,
    /// Media/image resource descriptors intentionally discarded, never loaded.
    pub omitted_resources:usize,
}
pub(crate) fn parse(bytes:&[u8])->Result<StaticHtmlDocument>{
    ensure!(bytes.len()<=litshop_research::workspace_artifact::MAX_ARTIFACT_BYTES,"HTML artifact exceeds preview bound");
    // A synthetic constant, not the file's workspace path. This API parses
    // in-memory markup; it does not access resources. The projected DTO
    // never retains an image/media path or link action.
    let layout=parse_html_layout(bytes,"artifact.html")?;
    ensure!(layout.blocks.len()<=MAX_BLOCKS,"HTML artifact block budget exceeded");
    let mut doc=StaticHtmlDocument{blocks:Vec::new(),omitted_resources:0};
    let mut total=0usize;let mut cells=0usize;
    let mut count_text=|text:&str|->Result<()>{
        ensure!(text.len()<=MAX_BLOCK_TEXT,"HTML artifact text block exceeds budget");
        total=total.checked_add(text.len()).ok_or_else(||anyhow::anyhow!("HTML text size overflow"))?;
        ensure!(total<=MAX_TEXT_BYTES,"HTML artifact text exceeds budget");Ok(())
    };
    for block in layout.blocks{
        let kind=match block.kind{
            LayoutKind::Paragraph=>TextKind::Paragraph,
            LayoutKind::Heading{level}=>TextKind::Heading(level),
            LayoutKind::Quote=>TextKind::Quote,
            LayoutKind::Code=>TextKind::Code,
            // The source parser exposes order style, not original start/value;
            // render an inert list marker rather than invent ordinal numbers.
            LayoutKind::ListItem{..}=>TextKind::ListItem,
            LayoutKind::Formula{expression,..}=>{
                count_text(&expression)?;
                doc.blocks.push(Block::Text{kind:TextKind::Formula,text:expression});
                continue
            }
            LayoutKind::Divider=>{doc.blocks.push(Block::Divider);continue;}
            LayoutKind::Image{..}|LayoutKind::Media{..}=>{
                doc.omitted_resources+=1;continue;
            }
            LayoutKind::TableRow=>{
                ensure!(!block.table_cells.is_empty()&&block.table_cells.len()<=MAX_COLS,
                    "HTML artifact table exceeds column budget");
                cells=cells.checked_add(block.table_cells.len()).ok_or_else(||anyhow::anyhow!("HTML table size overflow"))?;
                ensure!(cells<=MAX_CELLS,"HTML artifact table exceeds total cell budget");
                let mut row=Vec::new();
                for cell in block.table_cells{
                    // Do not present merged rows/columns as a false ordinary
                    // data grid. This static subset refuses them entirely.
                    ensure!(cell.col_span==1&&cell.row_span==1,"HTML table spanning cells require full renderer");
                    count_text(&cell.text)?;
                    row.push(Cell{text:cell.text,header:cell.header});
                }
                doc.blocks.push(Block::TableRow(row));continue;
            }
        };
        let text=block.runs.into_iter().map(|r|r.text).collect::<String>();
        count_text(&text)?;
        if !text.trim().is_empty(){doc.blocks.push(Block::Text{kind,text});}
    }
    // Native rows are painted in source order. Require equal column count
    // within each contiguous table run; the parser does not preserve enough
    // layout identity here to safely guess where irregular columns belong.
    let mut columns=None;
    for block in &doc.blocks{
        match block{
            Block::TableRow(row)=>{
                ensure!(columns.is_none_or(|n|n==row.len()),"HTML table rows have inconsistent columns");
                columns=Some(row.len());
            }
            _=>columns=None
        }
    }
    Ok(doc)
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn artifact_html_static_projection_ignores_active_and_resource_routes(){
        let doc=parse(br#"<!doctype html><html><head><title>hidden metadata</title>
        <meta http-equiv="refresh" content="0;url=https://private.invalid"/>
        <style>p{background:url(file:///private/secret)}</style></head><body>
        <h1>Research &amp; validation</h1><p>Exact <b>text</b> <a href="https://private.invalid/token">label</a></p>
        <script>fetch('https://private.invalid/SECRET_SCRIPT');document.body.innerText='EXECUTED'</script>
        <iframe src="file:///PRIVATE_FRAME">PRIVATE_FRAME</iframe>
        <form action="https://private.invalid"><input value="PRIVATE_FORM"><p>PRIVATE_FORM</p></form>
        <div hidden>PRIVATE_HIDDEN</div><div aria-hidden="true">PRIVATE_ARIA</div>
        <div style="display:none">PRIVATE_CSS</div><img src="assets/plot.svg" alt="inert diagram">
        <ol><li>First finding</li><li>Second finding</li></ol><pre>let x = 1;\nlet y = 2;</pre>
        <table><tr><th>Sample</th><th>Value</th></tr><tr><td>A</td><td>3.14</td></tr></table>
        </body></html>"#).unwrap();
        assert!(doc.blocks.contains(&Block::Text{kind:TextKind::Heading(1),text:"Research & validation".into()}));
        assert!(doc.blocks.iter().any(|b|matches!(b,Block::Text{kind:TextKind::Paragraph,text} if text.trim()=="Exact text label")));
        assert!(doc.blocks.contains(&Block::TableRow(vec![Cell{text:"A".into(),header:false},Cell{text:"3.14".into(),header:false}])));
        assert_eq!(doc.omitted_resources,1);
        let debug=format!("{doc:?}");
        for denied in ["private.invalid","file:///","assets/plot.svg","SECRET_SCRIPT","EXECUTED","PRIVATE_FRAME","PRIVATE_FORM","PRIVATE_HIDDEN","PRIVATE_ARIA","PRIVATE_CSS","hidden metadata"]{
            assert!(!debug.contains(denied),"{denied} was retained in native preview DTO");
        }
    }
    #[test]fn artifact_html_static_bounds_and_fidelity(){
        assert!(parse(b"<table><tr><td colspan='2'>merged</td></tr></table>").is_err());
        assert!(parse(b"<table><tr><td>a</td></tr><tr><td>a</td><td>b</td></tr></table>").is_err());
        assert!(parse(format!("<p>{}</p>","x".repeat(MAX_BLOCK_TEXT+1)).as_bytes()).is_err());
        assert!(parse("<p>x</p>".repeat(MAX_BLOCKS+1).as_bytes()).is_err());
        assert!(parse(&vec![b'a';litshop_research::workspace_artifact::MAX_ARTIFACT_BYTES+1]).is_err());
        let doc=parse(b"<script>document.body.innerText='not rendered'</script>").unwrap();
        assert!(doc.blocks.is_empty());
    }
}
