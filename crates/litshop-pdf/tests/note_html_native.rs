use litshop_pdf::notes::{BlockContent, Inline, InlineMarks, NoteBlock, NoteDocument, SourceLink};
use std::{fs, process::Command};

/// Actual native MathML layout, image decoding and table layout in a
/// completely offline Chromium process. User-authored synthetic fixture.
#[test]
#[ignore = "requires trusted local Python Playwright and Chromium runtime; set LIT_TEST_PYTHON and LIT_TEST_CHROMIUM"]
fn actual_chromium_static_note_html_layout() {
    let python = std::env::var_os("LIT_TEST_PYTHON").expect("set trusted local Python path");
    let chromium = std::env::var_os("LIT_TEST_CHROMIUM").expect("set trusted local Chromium path");
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("note.html");
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, 3, 2);
        encoder.set_color(png::ColorType::Rgb);
        let mut writer = encoder.write_header().unwrap();
        writer
            .write_image_data(&[
                255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255, 20, 30, 40, 0, 0, 0,
            ])
            .unwrap();
    }
    let mut s = SourceLink::new("unit", "PDF source");
    s.attachment_id = Some("attachment".into());
    s.attachment_version = Some(1);
    s.page = Some(2);
    let mut doc = NoteDocument::new("Research note");
    doc.blocks = vec![
        NoteBlock::new(BlockContent::Table {
            headers: vec!["Header A".into(), "Header B".into()],
            rows: vec![vec!["Data A".into(), "Data B".into()]],
        }),
        NoteBlock::new(BlockContent::Formula {
            latex: r"\frac{x+1}{y^2}".into(),
        }),
        NoteBlock::new(BlockContent::Image {
            resource_id: "diagram".into(),
            alt: "Test image".into(),
            source: Some(s.clone()),
        }),
        NoteBlock::new(BlockContent::Paragraph {
            content: vec![
                Inline::Citation { source: s.clone() }.add_marks(InlineMarks {
                    bold: true,
                    italic: true,
                    strikethrough: true,
                    underline: true,
                }),
            ],
        }),
        NoteBlock::new(BlockContent::Quote {
            content: vec![Inline::Text {
                text: "Evidence".into(),
            }],
            source: Some(s),
        }),
        NoteBlock::new(BlockContent::ImportedMarkup {
            format: "html".into(),
            source: "<script>throw new Error('must not execute')</script>".into(),
        }),
    ];
    let html = doc
        .to_html_with_resources(|id| {
            assert_eq!(id, "diagram");
            Ok(png.clone())
        })
        .unwrap();
    fs::write(&path, html).unwrap();
    let script = r#"
import sys
from pathlib import Path
from playwright.sync_api import sync_playwright
chromium, html = sys.argv[1:]
with sync_playwright() as p:
    browser=p.chromium.launch(executable_path=chromium, headless=True, args=["--no-sandbox","--disable-gpu","--disable-background-networking"])
    ctx=browser.new_context(offline=True, viewport={"width":900,"height":800})
    remote=[];errors=[]
    page=ctx.new_page()
    page.on("request",lambda req: remote.append(req.url) if req.url.startswith(("http://","https://")) else None)
    page.on("pageerror",lambda error:errors.append(str(error)))
    page.goto(Path(html).resolve().as_uri(),wait_until="load")
    result=page.evaluate("""() => {
      const math=document.querySelector('math mfrac');
      const img=document.querySelector('img');
      const cells=[...document.querySelectorAll('th')].map(el=>el.getBoundingClientRect());
      const num=math.children[0].getBoundingClientRect(), den=math.children[1].getBoundingClientRect();
      const rich=document.querySelector('u s em strong a.source');
      const richStyle=getComputedStyle(rich);
      return {richWeight:richStyle.fontWeight,richItalic:richStyle.fontStyle,
              richStrike:getComputedStyle(rich.closest('s')).textDecorationLine,
              richUnderline:getComputedStyle(rich.closest('u')).textDecorationLine,
              richSource:rich.getAttribute('href'),
              imageSource:img.closest('figure').querySelector('figcaption a.source').getAttribute('href'),
numeratorY:num.top,denominatorY:den.top,numHeight:num.height,
              mathWidth:math.getBoundingClientRect().width,imageWidth:img.naturalWidth,imageHeight:img.naturalHeight,imageComplete:img.complete,
              cell0:cells[0].left,cell1:cells[1].left,rows:document.querySelectorAll('tr').length,
              scripts:document.querySelectorAll('script').length,source:document.querySelector('a.source').getAttribute('href')};
    }""")
    print(result)
    assert result['mathWidth']>0 and result['numHeight']>0 and result['denominatorY']>result['numeratorY']
    assert result['imageComplete'] and (result['imageWidth'],result['imageHeight'])==(3,2)
    assert result['cell1']>result['cell0'] and result['rows']==2
    assert result['scripts']==0 and result['source'].startswith('lit://unit/unit/')
    assert int(result['richWeight'])>=600 and result['richItalic']=='italic'
    assert 'line-through' in result['richStrike'] and 'underline' in result['richUnderline']
    assert result['richSource']==result['source']==result['imageSource']
    assert not remote and not errors, (remote,errors)
    browser.close()
"#;
    let output = Command::new(python)
        .arg("-c")
        .arg(script)
        .arg(chromium)
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "Chromium HTML smoke failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    println!("{}", String::from_utf8_lossy(&output.stdout));
}
