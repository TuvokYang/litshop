// Deterministic, valid PDF with real text streams and a correct cross-reference
// table. The returned page strings are the exact authored text, supplied to
// Core's normal PageText API (not a claim of PDFium extraction timing).
pub fn write_text_pdf(
    path: &std::path::Path,
    pages: usize,
    lines_per_page: usize,
) -> std::io::Result<Vec<String>> {
    use std::io::Write as _;
    assert!(pages > 0 && lines_per_page > 0);
    let mut objects = Vec::<Vec<u8>>::new();
    objects.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    let kids = (0..pages)
        .map(|i| format!("{} 0 R", 4 + 2 * i))
        .collect::<Vec<_>>()
        .join(" ");
    objects.push(format!("<< /Type /Pages /Kids [{kids}] /Count {pages} >>").into_bytes());
    objects.push(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec());
    let mut extracted = Vec::new();
    for i in 0..pages {
        let content_id = 5 + 2 * i;
        objects.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents {content_id} 0 R >>").into_bytes());
        let mut lines = Vec::new();
        let mut stream = String::from("BT /F1 9 Tf 40 750 Td 11 TL\n");
        for n in 0..lines_per_page {
            let text=format!("pagebenchmark{:04} line{:03} reproducible research evidence unique experiment results ordinary science",i+1,n+1);
            stream.push_str(&format!("({text}) Tj T*\n"));
            lines.push(text);
        }
        stream.push_str("ET\n");
        let mut obj = format!("<< /Length {} >>\nstream\n", stream.len()).into_bytes();
        obj.extend_from_slice(stream.as_bytes());
        obj.extend_from_slice(b"endstream");
        objects.push(obj);
        extracted.push(lines.join("\n"));
    }
    let mut pdf = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::new();
    for (idx, obj) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        writeln!(&mut pdf, "{} 0 obj", idx + 1)?;
        pdf.extend_from_slice(obj);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let xref = pdf.len();
    writeln!(
        &mut pdf,
        "xref\n0 {}\n0000000000 65535 f ",
        objects.len() + 1
    )?;
    for off in offsets {
        writeln!(&mut pdf, "{off:010} 00000 n ")?;
    }
    writeln!(
        &mut pdf,
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF",
        objects.len() + 1
    )?;
    std::fs::write(path, pdf)?;
    Ok(extracted)
}
