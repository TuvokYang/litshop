//! Independently generated large, mixed-Unicode local sources. Continuation
//! across fresh reader instances must cover the exact same semantic sequence
//! as a bounded one-shot read. No source media or network is involved.
use litshop_publication::*;
use std::{collections::BTreeMap, fs, io::Write};
use zip::{write::SimpleFileOptions, ZipWriter};

#[test]
fn epub_continuation_across_fresh_archives_preserves_every_ordered_chapter() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("large.epub");
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
    zip.start_file(
        "mimetype",
        SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
    )
    .unwrap();
    zip.write_all(b"application/epub+zip").unwrap();
    let mut opf = String::from(
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Resume fixture</dc:title></metadata><manifest>"#,
    );
    for n in 1..=128 {
        opf.push_str(&format!(
            r#"<item id="c{n}" href="chapter{n}.xhtml" media-type="application/xhtml+xml"/>"#
        ));
    }
    opf.push_str("</manifest><spine>");
    for n in 1..=128 {
        opf.push_str(&format!(r#"<itemref idref="c{n}"/>"#));
    }
    opf.push_str("</spine></package>");
    for (name, text) in [
        (
            "META-INF/container.xml",
            r#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0"><rootfiles><rootfile full-path="OPS/book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
        ),
        ("OPS/book.opf", opf.as_str()),
    ] {
        zip.start_file(name, opts).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    for n in 1..=128 {
        zip.start_file(format!("OPS/chapter{n}.xhtml"), opts)
            .unwrap();
        let source = format!("<html><body><h1>章节 {n}</h1><p>{}</p><p hidden>concealed-marker-{n}</p></body></html>", "α β gamma 中文 evidence. ".repeat(256));
        zip.write_all(source.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    let original = fs::read(&path).unwrap();
    let mut full_reader = EpubReader::open(&path).unwrap();
    let full = full_reader
        .extract_index_chapters(8 * 1024 * 1024, 128)
        .unwrap();
    assert!(full.complete && full.next_chapter.is_none());
    assert_eq!(full.chapters.len(), 128);
    assert!(full
        .chapters
        .iter()
        .all(|c| !c.text.contains("concealed-marker")));
    let mut next = Some(1);
    let mut records = Vec::new();
    let mut markup = 0;
    while let Some(start) = next {
        let part = EpubReader::open(&path)
            .unwrap()
            .extract_index_chapters_from(start, 64 * 1024, 7, 128 * 1024)
            .unwrap();
        assert!(!part.chapters.is_empty());
        assert_eq!(part.chapters[0].chapter, start);
        assert!(part.chapters.len() <= 7);
        assert_eq!(part.complete, part.next_chapter.is_none());
        markup += part.consumed_markup_bytes;
        records.extend(part.chapters);
        next = part.next_chapter;
        if let Some(cursor) = next {
            assert_eq!(cursor, records.len() as u32 + 1);
        }
    }
    assert_eq!(records, full.chapters);
    assert_eq!(markup, full.consumed_markup_bytes); // no re-reading completed chapters
    assert!(
        full_reader
            .extract_index_chapters_from(129, 0, 0, 0)
            .unwrap()
            .complete
    );
    assert!(full_reader
        .extract_index_chapters_from(130, 1024, 1, 1024)
        .is_err());
    let blocked = full_reader
        .extract_index_chapters_from(10, 1, 1, 1024 * 1024)
        .unwrap();
    assert_eq!(blocked.next_chapter, Some(10));
    assert!(!blocked.complete && blocked.chapters.is_empty());
    assert_eq!(fs::read(&path).unwrap(), original);
}

#[test]
fn large_html_utf8_continuation_has_no_dropped_or_duplicated_semantic_bytes() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("large.html");
    let mut source = String::from("<html><body><p hidden>invisible-secret</p>");
    for n in 0..48 {
        source.push_str(&format!(
            "<h2 id='section-{n}'>Chapter {n}</h2><p>{}</p>",
            "证据 Evidence αβγ with spaces. ".repeat(1100)
        ));
    }
    source.push_str("</body></html>");
    fs::write(&path, &source).unwrap();
    let full = extract_html_index(&path, None, 8 * 1024 * 1024, 8 * 1024 * 1024, 5000).unwrap();
    assert!(full.complete);
    assert!(full
        .segments
        .iter()
        .all(|s| !s.text.contains("invisible-secret")));
    fn join(segments: &[HtmlIndexSegment]) -> BTreeMap<u32, String> {
        let mut joined = BTreeMap::<u32, String>::new();
        for s in segments {
            let bytes = joined.entry(s.block_index).or_default();
            assert_eq!(bytes.len(), s.start_byte as usize);
            bytes.push_str(&s.text);
            assert_eq!(bytes.len(), s.end_byte as usize);
        }
        joined
    }
    let mut cursor = None;
    let mut all = Vec::new();
    loop {
        let batch = extract_html_index(&path, cursor, 256 * 1024, 8 * 1024 * 1024, 32).unwrap();
        assert!(batch.complete || !batch.segments.is_empty());
        all.extend(batch.segments);
        if batch.complete {
            break;
        }
        let next = batch.next_cursor.unwrap();
        assert_ne!(Some(next), cursor);
        cursor = Some(next);
    }
    assert_eq!(join(&all), join(&full.segments));
    let layout = read_html_layout(&path).unwrap();
    for (n, text) in join(&all) {
        assert_eq!(text, html_index_block_text(&layout.blocks[n as usize]));
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), source);
}

#[test]
fn supplied_caption_continuation_preserves_ordinals_ids_and_overlap() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("large.vtt");
    let mut source = String::from("WEBVTT\n\n");
    for n in 0..10_000u64 {
        let timestamp = |t: u64| {
            format!(
                "{:02}:{:02}:{:02}.{:03}",
                t / 3_600_000,
                t / 60_000 % 60,
                t / 1000 % 60,
                t % 1000
            )
        };
        source.push_str(&format!(
            "cue-{n}\n{} --> {}\n<b>Caption {n} 文献</b> αβ &amp; evidence.\n\n",
            timestamp(n * 200),
            timestamp(n * 200 + 350)
        ));
    }
    fs::write(&path, &source).unwrap();
    let full = extract_caption_index(
        &path,
        CaptionFormat::WebVtt,
        None,
        8 * 1024 * 1024,
        8 * 1024 * 1024,
        10_000,
    )
    .unwrap();
    assert!(full.complete && full.total_cues == Some(10_000));
    let mut next = None;
    let mut records = Vec::new();
    loop {
        let partial = extract_caption_index(
            &path,
            CaptionFormat::WebVtt,
            next,
            256 * 1024,
            8 * 1024 * 1024,
            500,
        )
        .unwrap();
        assert!(partial.complete || !partial.cues.is_empty());
        records.extend(partial.cues);
        if partial.complete {
            break;
        }
        assert_eq!(partial.next_cue, Some(records.len() as u32 + 1));
        next = partial.next_cue;
    }
    assert_eq!(records, full.cues);
    for (n, cue) in records.iter().enumerate() {
        assert_eq!(cue.cue, n as u32 + 1);
        assert_eq!(cue.start_ms, n as u64 * 200);
        assert_eq!(cue.end_ms, n as u64 * 200 + 350);
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), source);
}

#[test]
fn whole_html_blocks_never_split_searchable_phrase_on_budget_boundary() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("whole.html");
    let body=format!("<html><body><h2 id='one'>first heading</h2><p id='long'>{} cross block literal phrase tail</p><h2 id='last'>last searchable term</h2></body></html>","α 文献 evidence ".repeat(7000));
    fs::write(&path, &body).unwrap();
    let one = extract_html_index_whole_blocks(&path, None, 1024, 1024 * 1024, 100).unwrap();
    assert!(!one.complete && one.segments.len() == 1);
    let next = one.next_cursor.unwrap();
    assert_eq!(next.byte_offset, 0);
    // Insufficient budget yields exactly the same cursor and no records.
    let blocked =
        extract_html_index_whole_blocks(&path, Some(next), 1024, 1024 * 1024, 100).unwrap();
    assert_eq!(blocked.next_cursor, Some(next));
    assert!(blocked.segments.is_empty());
    let rest =
        extract_html_index_whole_blocks(&path, Some(next), 1024 * 1024, 1024 * 1024, 100).unwrap();
    assert!(rest.complete && rest.segments.len() == 2);
    assert!(rest.segments[0].text.len() > 64 * 1024);
    assert!(rest.segments[0]
        .text
        .contains("cross block literal phrase tail"));
    assert!(rest.segments.iter().all(|s| s.start_byte == 0));
    assert!(extract_html_index_whole_blocks(
        &path,
        Some(HtmlIndexCursor {
            block_index: 1,
            byte_offset: 1
        }),
        1024 * 1024,
        1024 * 1024,
        100
    )
    .is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), body);
}
