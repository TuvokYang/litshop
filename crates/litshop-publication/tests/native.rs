use litshop_publication::{
    extract_caption_index, extract_html_index, CaptionFormat, DerivedParseStatus, HTML_INDEX_SCOPE,
};
use std::{fs, process::Command};

/// Independent native browser evidence for explicit visibility rules. The
/// workbench is deliberately not a browser: class/stylesheet CSS visibility
/// is outside its declared native semantic scope. No remote request or
/// script is executed in this controlled offline comparison fixture.
#[test]
#[ignore = "requires trusted Python Playwright and actual Chromium headless runtime"]
fn actual_chromium_explicit_hidden_html_semantic_index() {
    let python = std::env::var_os("LIT_TEST_PYTHON").expect("set trusted Python");
    let chromium = std::env::var_os("LIT_TEST_CHROMIUM").expect("set trusted Chromium");
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("paper.html");
    let html = r#"<!doctype html><html><head><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'"><style>.css-only{display:none}</style></head>
<body><h2 id="heading">Visible heading</h2><p id="result">Visible evidence <b>β</b>.</p>
<p hidden>HiddenAttrToken</p><p style="display: none">HiddenInlineToken</p>
<p style="visibility:hidden">HiddenVisibilityToken</p><p class="css-only">OutsideNativeCssScope</p>
<script>document.body.append("MustNotExecute")</script><template>HiddenTemplateToken</template>
<table><tr><td>Visible table cell</td><td>Second column</td></tr></table>
<iframe src="https://example.invalid/frame">HiddenFrame</iframe></body></html>"#;
    fs::write(&path, html).unwrap();
    let derived = extract_html_index(&path, None, 64 * 1024, 64 * 1024, 1000).unwrap();
    assert!(
        derived.complete
            && derived.status == DerivedParseStatus::Complete
            && derived.scope == HTML_INDEX_SCOPE
    );
    let native = derived
        .segments
        .iter()
        .map(|s| s.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let script = r#"
import sys
from pathlib import Path
from playwright.sync_api import sync_playwright
exe,path=sys.argv[1:]
with sync_playwright() as pw:
    browser=pw.chromium.launch(executable_path=exe,headless=True,args=["--no-sandbox","--disable-gpu","--disable-background-networking"])
    ctx=browser.new_context(offline=True)
    page=ctx.new_page()
    remote=[]
    page.on("request",lambda r:remote.append(r.url) if r.url.startswith(("http://","https://")) else None)
    page.goto(Path(path).resolve().as_uri(),wait_until="load")
    print(page.locator("body").inner_text())
    assert not remote,remote
    browser.close()
"#;
    let result = Command::new(python)
        .arg("-c")
        .arg(script)
        .arg(chromium)
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let browser = String::from_utf8(result.stdout).unwrap();
    for word in [
        "Visible heading",
        "Visible evidence",
        "Visible table cell",
        "Second column",
    ] {
        assert!(native.contains(word) && browser.contains(word), "{word}");
    }
    for hidden in [
        "HiddenAttrToken",
        "HiddenInlineToken",
        "HiddenVisibilityToken",
        "HiddenTemplateToken",
        "HiddenFrame",
        "MustNotExecute",
    ] {
        assert!(
            !native.contains(hidden) && !browser.contains(hidden),
            "{hidden}"
        );
    }
    // Not a CSS computed-visibility product: this class-only hidden
    // element is present in the native semantic layout, absent in browser.
    assert!(native.contains("OutsideNativeCssScope") && !browser.contains("OutsideNativeCssScope"));
    assert_eq!(fs::read(&path).unwrap(), html.as_bytes());
    println!("Actual offline Chromium agrees on explicit hidden attrs/inline style and visible text. Class-only stylesheet visibility intentionally outside native scope: {}",derived.scope);
}

#[test]
#[ignore = "requires actual trusted local ffprobe (no media/audio generation)"]
fn actual_ffprobe_independent_caption_packet_times() {
    let d = tempfile::tempdir().unwrap();
    for (name,format,text) in [
        ("captions.vtt",CaptionFormat::WebVtt,"WEBVTT\n\n00:00.125 --> 00:01.500\nFirst supplied cue\n\n00:01.250 --> 00:02.000\nSecond supplied cue\n"),
        ("captions.srt",CaptionFormat::Srt,"1\n00:00:00,125 --> 00:00:01,500\nFirst supplied cue\n\n2\n00:00:01,250 --> 00:00:02,000\nSecond supplied cue\n"),
    ]{
        let path=d.path().join(name);
        fs::write(&path,text).unwrap();
        let result=extract_caption_index(&path,format,None,64*1024,64*1024,100).unwrap();
        assert!(result.complete && result.cues.len()==2);
        let probe=Command::new("ffprobe").args(["-v","error","-select_streams","s:0","-show_packets","-show_entries","packet=pts_time,duration_time","-of","csv=p=0"]).arg(&path).output().unwrap();
        assert!(probe.status.success(),"{}",String::from_utf8_lossy(&probe.stderr));
        let csv=String::from_utf8(probe.stdout).unwrap();
        let packets=csv.lines().filter(|l|!l.trim().is_empty()).map(|line|{
            let fields=line.split(',').collect::<Vec<_>>();
            assert_eq!(fields.len(),2);
            let ms=|s:&str| (s.parse::<f64>().unwrap()*1000.0).round() as u64;
            (ms(fields[0]),ms(fields[0])+ms(fields[1]))
        }).collect::<Vec<_>>();
        let derived=result.cues.iter().map(|c|(c.start_ms,c.end_ms)).collect::<Vec<_>>();
        assert_eq!(packets,derived);
        assert_eq!(fs::read(&path).unwrap(),text.as_bytes());
        println!("Actual ffprobe {name}: exact independently observed packet ms ranges {packets:?}; no media association or fabricated transcripts");
    }
}
