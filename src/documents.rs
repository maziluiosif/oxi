//! Text and structured previews out of documents (PDF, Word, Excel, PowerPoint, OpenDocument,
//! RTF, EPUB), used both for prompt attachments and for Oxi's built-in document viewer tabs.

use std::io::{Cursor, Read};

/// A document part bigger than this is not read: a zip bomb, or not worth putting in a prompt.
const MAX_PART: u64 = 64 * 1024 * 1024;

/// One worksheet of a spreadsheet (`.xlsx`, `.ods`, `.csv`, `.tsv`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SheetData {
    pub name: String,
    pub rows: Vec<Vec<String>>,
}

/// One slide of a presentation (`.pptx`, `.odp`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlideData {
    pub number: usize,
    pub title: String,
    pub body: Vec<String>,
    pub notes: Option<String>,
}

/// The document's text, or `None` when the format is not one read here or it has no text
/// (a scanned PDF). `name` decides the format by its extension.
pub fn extract_text(name: &str, bytes: &[u8]) -> Option<String> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    let text = match ext.as_str() {
        "pdf" => pdf(bytes),
        "docx" | "docm" | "dotx" => docx(bytes),
        "doc" => legacy_doc_text(bytes, "doc"),
        "pptx" | "pptm" => pptx(bytes),
        "xlsx" | "xlsm" => xlsx(bytes),
        "odt" | "odp" => odf_text(bytes),
        "ods" => ods(bytes),
        "rtf" => rtf_text(bytes).or_else(|| legacy_doc_text(bytes, "rtf")),
        "epub" => epub_markdown(bytes),
        _ => None,
    }?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// Rich Markdown representation for in-app document reading (preserves headings, lists, and
/// tables where the underlying format carries them).
pub fn extract_rich_markdown(name: &str, bytes: &[u8]) -> Option<String> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    let md = match ext.as_str() {
        "docx" | "docm" | "dotx" => docx_markdown(bytes).or_else(|| docx(bytes)),
        "odt" => odt_markdown(bytes).or_else(|| odf_text(bytes)),
        "rtf" => rtf_text(bytes).or_else(|| legacy_doc_text(bytes, "rtf")),
        "doc" => legacy_doc_text(bytes, "doc"),
        "epub" => epub_markdown(bytes),
        "pdf" => pdf(bytes),
        _ => extract_text(name, bytes),
    }?;
    let md = md.trim();
    (!md.is_empty()).then(|| md.to_string())
}

/// Structured worksheets for in-app spreadsheet viewing.
pub fn extract_spreadsheet(name: &str, bytes: &[u8]) -> Option<Vec<SheetData>> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    let sheets = match ext.as_str() {
        "xlsx" | "xlsm" => xlsx_sheets(bytes)?,
        "ods" => ods_sheets(bytes)?,
        "csv" => vec![SheetData {
            name: name.to_string(),
            rows: parse_delimited(std::str::from_utf8(bytes).ok()?, b','),
        }],
        "tsv" => vec![SheetData {
            name: name.to_string(),
            rows: parse_delimited(std::str::from_utf8(bytes).ok()?, b'\t'),
        }],
        _ => return None,
    };
    (!sheets.is_empty()).then_some(sheets)
}

/// Structured slides for in-app presentation viewing.
pub fn extract_slides(name: &str, bytes: &[u8]) -> Option<Vec<SlideData>> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    let slides = match ext.as_str() {
        "pptx" | "pptm" => pptx_slides(bytes)?,
        "odp" => odp_slides(bytes)?,
        _ => return None,
    };
    (!slides.is_empty()).then_some(slides)
}

fn pdf(bytes: &[u8]) -> Option<String> {
    // The parser panics on some malformed files; a bad attachment must not take the turn down.
    std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem(bytes))
        .ok()?
        .map_err(|e| log::info!("documents: pdf: {e}"))
        .ok()
        .map(|text| tidy_lines(&text))
}

/// PDF text comes with runs of blank lines and trailing spaces.
fn tidy_lines(text: &str) -> String {
    let mut out = String::new();
    let mut blank = 0;
    for line in text.lines().map(str::trim_end) {
        if line.trim().is_empty() {
            blank += 1;
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank > 0 { "\n\n" } else { "\n" });
        }
        blank = 0;
        out.push_str(line);
    }
    out
}

fn open_zip(bytes: &[u8]) -> Option<zip::ZipArchive<Cursor<&[u8]>>> {
    zip::ZipArchive::new(Cursor::new(bytes)).ok()
}

fn part(zip: &mut zip::ZipArchive<Cursor<&[u8]>>, name: &str) -> Option<String> {
    let file = zip.by_name(name).ok()?;
    if file.size() > MAX_PART {
        return None;
    }
    let mut text = String::new();
    file.take(MAX_PART).read_to_string(&mut text).ok()?;
    Some(text)
}

/// Parts named `<prefix><n>.xml`, in numeric order (slide10 after slide9).
fn numbered_parts(zip: &zip::ZipArchive<Cursor<&[u8]>>, prefix: &str) -> Vec<String> {
    let mut parts: Vec<(u32, String)> = zip
        .file_names()
        .filter_map(|name| {
            let name = name.ok()?;
            let n = name
                .strip_prefix(prefix)?
                .strip_suffix(".xml")?
                .parse()
                .ok()?;
            Some((n, name.to_string()))
        })
        .collect();
    parts.sort();
    parts.into_iter().map(|(_, name)| name).collect()
}

/// Paragraphs (`<w:p>`, `<a:p>`) of a WordprocessingML or DrawingML part, their runs'
/// `<t>` text joined, `<tab/>` and `<br/>` as whitespace.
fn paragraphs(xml: &str) -> Vec<String> {
    let Some(doc) = xml_doc(xml) else {
        return Vec::new();
    };
    doc.descendants()
        .filter(|n| n.tag_name().name() == "p")
        // A paragraph inside another (a text box in Word) is read with its outer one.
        .filter(|n| !n.ancestors().skip(1).any(|a| a.tag_name().name() == "p"))
        .map(|p| {
            let mut out = String::new();
            for n in p.descendants() {
                match n.tag_name().name() {
                    "t" => out.extend(n.children().filter_map(|c| c.text())),
                    "tab" => out.push('\t'),
                    "br" => out.push('\n'),
                    _ => {}
                }
            }
            out
        })
        .collect()
}

fn join_paragraphs(paragraphs: Vec<String>) -> String {
    paragraphs
        .into_iter()
        .filter(|p| !p.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn docx(bytes: &[u8]) -> Option<String> {
    let mut zip = open_zip(bytes)?;
    let mut sections = vec![join_paragraphs(paragraphs(&part(
        &mut zip,
        "word/document.xml",
    )?))];
    for extra in ["word/footnotes.xml", "word/endnotes.xml"] {
        if let Some(xml) = part(&mut zip, extra) {
            sections.push(join_paragraphs(paragraphs(&xml)));
        }
    }
    Some(
        sections
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"),
    )
}

fn pptx(bytes: &[u8]) -> Option<String> {
    let mut zip = open_zip(bytes)?;
    let slides = numbered_parts(&zip, "ppt/slides/slide");
    let mut out = Vec::new();
    for (i, name) in slides.iter().enumerate() {
        let Some(xml) = part(&mut zip, name) else {
            continue;
        };
        let text = join_paragraphs(paragraphs(&xml));
        let notes = name.replace("slides/slide", "notesSlides/notesSlide");
        let notes = part(&mut zip, &notes)
            .map(|xml| join_paragraphs(paragraphs(&xml)))
            .filter(|n| !n.is_empty());
        let mut slide = format!("## Slide {}\n{text}", i + 1);
        if let Some(notes) = notes {
            slide.push_str(&format!("\n\nNotes:\n{notes}"));
        }
        out.push(slide);
    }
    (!out.is_empty()).then(|| out.join("\n\n"))
}

fn xml_doc(xml: &str) -> Option<roxmltree::Document<'_>> {
    roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            ..Default::default()
        },
    )
    .ok()
}

/// The text of an element, its runs concatenated (`<si><r><t>a</t></r><r><t>b</t></r></si>`).
fn runs(node: roxmltree::Node<'_, '_>) -> String {
    node.descendants()
        .filter(|n| n.tag_name().name() == "t")
        .flat_map(|n| n.children().filter_map(|c| c.text()))
        .collect()
}

/// Sheets as tab-separated rows, each under its name.
fn xlsx(bytes: &[u8]) -> Option<String> {
    let mut zip = open_zip(bytes)?;
    let shared: Vec<String> = part(&mut zip, "xl/sharedStrings.xml")
        .and_then(|xml| {
            let doc = xml_doc(&xml)?;
            Some(
                doc.root_element()
                    .children()
                    .filter(|n| n.tag_name().name() == "si")
                    .map(runs)
                    .collect(),
            )
        })
        .unwrap_or_default();
    // Sheet names in workbook order, which is how `sheetN.xml` is usually numbered.
    let names: Vec<String> = part(&mut zip, "xl/workbook.xml")
        .and_then(|xml| {
            let doc = xml_doc(&xml)?;
            Some(
                doc.descendants()
                    .filter(|n| n.tag_name().name() == "sheet")
                    .filter_map(|n| n.attribute("name").map(str::to_string))
                    .collect(),
            )
        })
        .unwrap_or_default();
    let mut out = Vec::new();
    for (i, sheet) in numbered_parts(&zip, "xl/worksheets/sheet")
        .iter()
        .enumerate()
    {
        let Some(xml) = part(&mut zip, sheet) else {
            continue;
        };
        let Some(doc) = xml_doc(&xml) else {
            continue;
        };
        let rows: Vec<String> = doc
            .descendants()
            .filter(|n| n.tag_name().name() == "row")
            .map(|row| {
                let mut cells: Vec<String> = Vec::new();
                for c in row.children().filter(|n| n.tag_name().name() == "c") {
                    // Cells may skip empty columns: `r="D4"` says where this one goes.
                    if let Some(col) = c.attribute("r").and_then(column_index) {
                        while cells.len() < col {
                            cells.push(String::new());
                        }
                    }
                    let value = c
                        .children()
                        .find(|n| n.tag_name().name() == "v")
                        .and_then(|v| v.text())
                        .unwrap_or_default();
                    cells.push(match c.attribute("t") {
                        Some("s") => value
                            .trim()
                            .parse::<usize>()
                            .ok()
                            .and_then(|i| shared.get(i))
                            .cloned()
                            .unwrap_or_default(),
                        Some("inlineStr") => c
                            .children()
                            .find(|n| n.tag_name().name() == "is")
                            .map(runs)
                            .unwrap_or_default(),
                        Some("b") => if value == "1" { "TRUE" } else { "FALSE" }.to_string(),
                        _ => value.to_string(),
                    });
                }
                cells.join("\t").trim_end().to_string()
            })
            .filter(|r| !r.is_empty())
            .collect();
        if rows.is_empty() {
            continue;
        }
        let name = names
            .get(i)
            .cloned()
            .unwrap_or_else(|| format!("Sheet {}", i + 1));
        out.push(format!("## {name}\n{}", rows.join("\n")));
    }
    (!out.is_empty()).then(|| out.join("\n\n"))
}

/// `"D4"` → 3.
fn column_index(cell: &str) -> Option<usize> {
    let letters: String = cell.chars().take_while(char::is_ascii_alphabetic).collect();
    if letters.is_empty() {
        return None;
    }
    letters
        .chars()
        .try_fold(0usize, |n, ch| {
            Some(n * 26 + (ch.to_ascii_uppercase() as usize - 'A' as usize + 1))
        })
        .map(|n| n - 1)
}

/// OpenDocument text and presentations: headings and paragraphs in order.
fn odf_text(bytes: &[u8]) -> Option<String> {
    let mut zip = open_zip(bytes)?;
    let xml = part(&mut zip, "content.xml")?;
    let doc = xml_doc(&xml)?;
    let lines: Vec<String> = doc
        .descendants()
        .filter(|n| matches!(n.tag_name().name(), "p" | "h"))
        .filter(|n| {
            !n.ancestors()
                .skip(1)
                .any(|a| matches!(a.tag_name().name(), "p" | "h"))
        })
        .map(odf_paragraph)
        .filter(|p| !p.trim().is_empty())
        .collect();
    Some(lines.join("\n"))
}

fn odf_paragraph(p: roxmltree::Node<'_, '_>) -> String {
    let mut out = String::new();
    for n in p.descendants().skip(1) {
        if let Some(text) = n.is_text().then(|| n.text()).flatten() {
            out.push_str(text);
        }
        match n.tag_name().name() {
            "tab" => out.push('\t'),
            "line-break" => out.push('\n'),
            "s" => {
                let count = n
                    .attributes()
                    .find(|a| a.name() == "c")
                    .and_then(|a| a.value().parse().ok())
                    .unwrap_or(1);
                out.extend(std::iter::repeat_n(' ', count));
            }
            _ => {}
        }
    }
    out
}

/// OpenDocument spreadsheets: each table as tab-separated rows.
fn ods(bytes: &[u8]) -> Option<String> {
    let mut zip = open_zip(bytes)?;
    let xml = part(&mut zip, "content.xml")?;
    let doc = xml_doc(&xml)?;
    let mut out = Vec::new();
    for table in doc.descendants().filter(|n| n.tag_name().name() == "table") {
        let name = table
            .attributes()
            .find(|a| a.name() == "name")
            .map(|a| a.value().to_string())
            .unwrap_or_default();
        let rows: Vec<String> = table
            .descendants()
            .filter(|n| n.tag_name().name() == "table-row")
            .map(|row| {
                let mut cells = Vec::new();
                for cell in row
                    .children()
                    .filter(|n| n.tag_name().name() == "table-cell")
                {
                    let text = cell
                        .children()
                        .filter(|n| n.tag_name().name() == "p")
                        .map(odf_paragraph)
                        .collect::<Vec<_>>()
                        .join(" ");
                    // Empty cells repeat for the rest of a row: don't expand those.
                    let repeat = cell
                        .attributes()
                        .find(|a| a.name() == "number-columns-repeated")
                        .and_then(|a| a.value().parse::<usize>().ok())
                        .unwrap_or(1);
                    let repeat = if text.is_empty() {
                        repeat.min(1)
                    } else {
                        repeat.min(100)
                    };
                    cells.extend(std::iter::repeat_n(text, repeat));
                }
                cells.join("\t").trim_end().to_string()
            })
            .filter(|r| !r.is_empty())
            .collect();
        if !rows.is_empty() {
            out.push(format!("## {name}\n{}", rows.join("\n")));
        }
    }
    (!out.is_empty()).then(|| out.join("\n\n"))
}

fn docx_markdown(bytes: &[u8]) -> Option<String> {
    let mut zip = open_zip(bytes)?;
    let xml = part(&mut zip, "word/document.xml")?;
    let doc = xml_doc(&xml)?;
    let body = doc
        .descendants()
        .find(|n| n.tag_name().name() == "body")
        .unwrap_or_else(|| doc.root_element());

    let mut blocks = Vec::new();
    for child in body.children() {
        match child.tag_name().name() {
            "p" => {
                let text = word_paragraph_text(child);
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Some(level) = word_heading_level(child) {
                    blocks.push(format!("{} {}", "#".repeat(level), trimmed));
                } else if word_is_list_item(child) {
                    blocks.push(format!("- {trimmed}"));
                } else {
                    blocks.push(trimmed.to_string());
                }
            }
            "tbl" => {
                if let Some(md_table) = word_table_markdown(child) {
                    blocks.push(md_table);
                }
            }
            _ => {}
        }
    }
    for (extra, label) in [
        ("word/footnotes.xml", "Footnotes"),
        ("word/endnotes.xml", "Endnotes"),
    ] {
        if let Some(extra_xml) = part(&mut zip, extra) {
            let extra_text = join_paragraphs(paragraphs(&extra_xml));
            if !extra_text.is_empty() {
                blocks.push(format!("---\n\n### {label}\n\n{extra_text}"));
            }
        }
    }
    (!blocks.is_empty()).then(|| blocks.join("\n\n"))
}

fn word_paragraph_text(p: roxmltree::Node<'_, '_>) -> String {
    let mut out = String::new();
    for n in p.descendants() {
        match n.tag_name().name() {
            "t" => out.extend(n.children().filter_map(|c| c.text())),
            "tab" => out.push('\t'),
            "br" => out.push('\n'),
            _ => {}
        }
    }
    out
}

fn word_heading_level(p: roxmltree::Node<'_, '_>) -> Option<usize> {
    let p_style = p
        .children()
        .find(|n| n.tag_name().name() == "pPr")?
        .children()
        .find(|n| n.tag_name().name() == "pStyle")?
        .attributes()
        .find(|a| a.name() == "val")?
        .value();
    let lower = p_style.to_ascii_lowercase();
    if lower == "title" {
        return Some(1);
    }
    if lower == "subtitle" {
        return Some(2);
    }
    if let Some(rest) = lower.strip_prefix("heading") {
        let level: usize = rest.trim().parse().ok()?;
        return Some(level.clamp(1, 6));
    }
    None
}

fn word_is_list_item(p: roxmltree::Node<'_, '_>) -> bool {
    p.children()
        .find(|n| n.tag_name().name() == "pPr")
        .is_some_and(|pr| pr.children().any(|n| n.tag_name().name() == "numPr"))
}

fn word_table_markdown(tbl: roxmltree::Node<'_, '_>) -> Option<String> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    for tr in tbl.children().filter(|n| n.tag_name().name() == "tr") {
        let row: Vec<String> = tr
            .children()
            .filter(|n| n.tag_name().name() == "tc")
            .map(|tc| {
                tc.descendants()
                    .filter(|n| n.tag_name().name() == "p")
                    .map(|p| word_paragraph_text(p).trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ")
                    .replace('|', "\\|")
                    .replace('\n', " ")
            })
            .collect();
        if !row.is_empty() {
            rows.push(row);
        }
    }
    rows_to_markdown_table(&rows)
}

fn rows_to_markdown_table(rows: &[Vec<String>]) -> Option<String> {
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if rows.is_empty() || cols == 0 {
        return None;
    }
    let mut out = Vec::with_capacity(rows.len() + 1);
    for (i, row) in rows.iter().enumerate() {
        let mut line = String::from("|");
        for c in 0..cols {
            let cell = row.get(c).map(String::as_str).unwrap_or("");
            line.push(' ');
            line.push_str(cell);
            line.push_str(" |");
        }
        out.push(line);
        if i == 0 {
            let sep = format!("|{}", " --- |".repeat(cols));
            out.push(sep);
        }
    }
    Some(out.join("\n"))
}

fn odt_markdown(bytes: &[u8]) -> Option<String> {
    let mut zip = open_zip(bytes)?;
    let xml = part(&mut zip, "content.xml")?;
    let doc = xml_doc(&xml)?;
    let text_root = doc
        .descendants()
        .find(|n| n.tag_name().name() == "text")
        .unwrap_or_else(|| doc.root_element());
    let mut blocks = Vec::new();
    for child in text_root.children() {
        match child.tag_name().name() {
            "h" => {
                let text = odf_paragraph(child);
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    let level = child
                        .attributes()
                        .find(|a| a.name() == "outline-level")
                        .and_then(|a| a.value().parse::<usize>().ok())
                        .unwrap_or(1)
                        .clamp(1, 6);
                    blocks.push(format!("{} {trimmed}", "#".repeat(level)));
                }
            }
            "p" => {
                let text = odf_paragraph(child);
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    blocks.push(trimmed.to_string());
                }
            }
            "list" => {
                for item in child
                    .descendants()
                    .filter(|n| n.tag_name().name() == "list-item")
                {
                    let text: String = item
                        .children()
                        .filter(|n| matches!(n.tag_name().name(), "p" | "h"))
                        .map(odf_paragraph)
                        .collect::<Vec<_>>()
                        .join(" ");
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        blocks.push(format!("- {trimmed}"));
                    }
                }
            }
            "table" => {
                let rows: Vec<Vec<String>> = child
                    .descendants()
                    .filter(|n| n.tag_name().name() == "table-row")
                    .map(|row| {
                        row.children()
                            .filter(|n| n.tag_name().name() == "table-cell")
                            .map(|cell| {
                                cell.children()
                                    .filter(|n| n.tag_name().name() == "p")
                                    .map(odf_paragraph)
                                    .collect::<Vec<_>>()
                                    .join(" ")
                                    .replace('|', "\\|")
                            })
                            .collect()
                    })
                    .filter(|r: &Vec<String>| r.iter().any(|c| !c.trim().is_empty()))
                    .collect();
                if let Some(md) = rows_to_markdown_table(&rows) {
                    blocks.push(md);
                }
            }
            _ => {}
        }
    }
    (!blocks.is_empty()).then(|| blocks.join("\n\n"))
}

fn xlsx_sheets(bytes: &[u8]) -> Option<Vec<SheetData>> {
    let mut zip = open_zip(bytes)?;
    let shared: Vec<String> = part(&mut zip, "xl/sharedStrings.xml")
        .and_then(|xml| {
            let doc = xml_doc(&xml)?;
            Some(
                doc.root_element()
                    .children()
                    .filter(|n| n.tag_name().name() == "si")
                    .map(runs)
                    .collect(),
            )
        })
        .unwrap_or_default();
    let names: Vec<String> = part(&mut zip, "xl/workbook.xml")
        .and_then(|xml| {
            let doc = xml_doc(&xml)?;
            Some(
                doc.descendants()
                    .filter(|n| n.tag_name().name() == "sheet")
                    .filter_map(|n| n.attribute("name").map(str::to_string))
                    .collect(),
            )
        })
        .unwrap_or_default();
    let mut out = Vec::new();
    for (i, sheet) in numbered_parts(&zip, "xl/worksheets/sheet")
        .iter()
        .enumerate()
    {
        let Some(xml) = part(&mut zip, sheet) else {
            continue;
        };
        let Some(doc) = xml_doc(&xml) else {
            continue;
        };
        let rows: Vec<Vec<String>> = doc
            .descendants()
            .filter(|n| n.tag_name().name() == "row")
            .map(|row| {
                let mut cells: Vec<String> = Vec::new();
                for c in row.children().filter(|n| n.tag_name().name() == "c") {
                    if let Some(col) = c.attribute("r").and_then(column_index) {
                        let col = col.min(256);
                        while cells.len() < col {
                            cells.push(String::new());
                        }
                    }
                    let value = c
                        .children()
                        .find(|n| n.tag_name().name() == "v")
                        .and_then(|v| v.text())
                        .unwrap_or_default();
                    cells.push(match c.attribute("t") {
                        Some("s") => value
                            .trim()
                            .parse::<usize>()
                            .ok()
                            .and_then(|idx| shared.get(idx))
                            .cloned()
                            .unwrap_or_default(),
                        Some("inlineStr") => c
                            .children()
                            .find(|n| n.tag_name().name() == "is")
                            .map(runs)
                            .unwrap_or_default(),
                        Some("b") => if value == "1" { "TRUE" } else { "FALSE" }.to_string(),
                        _ => value.to_string(),
                    });
                }
                while cells.last().is_some_and(|c| c.is_empty()) {
                    cells.pop();
                }
                cells
            })
            .filter(|r| !r.is_empty())
            .collect();
        let name = names
            .get(i)
            .cloned()
            .unwrap_or_else(|| format!("Sheet {}", i + 1));
        out.push(SheetData { name, rows });
    }
    (!out.is_empty()).then_some(out)
}

fn ods_sheets(bytes: &[u8]) -> Option<Vec<SheetData>> {
    let mut zip = open_zip(bytes)?;
    let xml = part(&mut zip, "content.xml")?;
    let doc = xml_doc(&xml)?;
    let mut out = Vec::new();
    for (i, table) in doc
        .descendants()
        .filter(|n| n.tag_name().name() == "table")
        .enumerate()
    {
        let name = table
            .attributes()
            .find(|a| a.name() == "name")
            .map(|a| a.value().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("Sheet {}", i + 1));
        let rows: Vec<Vec<String>> = table
            .descendants()
            .filter(|n| n.tag_name().name() == "table-row")
            .map(|row| {
                let mut cells = Vec::new();
                for cell in row
                    .children()
                    .filter(|n| n.tag_name().name() == "table-cell")
                {
                    let text = cell
                        .children()
                        .filter(|n| n.tag_name().name() == "p")
                        .map(odf_paragraph)
                        .collect::<Vec<_>>()
                        .join(" ");
                    let repeat = cell
                        .attributes()
                        .find(|a| a.name() == "number-columns-repeated")
                        .and_then(|a| a.value().parse::<usize>().ok())
                        .unwrap_or(1);
                    let repeat = if text.is_empty() {
                        repeat.min(1)
                    } else {
                        repeat.min(100)
                    };
                    cells.extend(std::iter::repeat_n(text, repeat));
                }
                while cells.last().is_some_and(|c| c.is_empty()) {
                    cells.pop();
                }
                cells
            })
            .filter(|r| !r.is_empty())
            .collect();
        if !rows.is_empty() {
            out.push(SheetData { name, rows });
        }
    }
    (!out.is_empty()).then_some(out)
}

fn parse_delimited(text: &str, sep: u8) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_quotes {
            if b == b'"' {
                if bytes.get(i + 1) == Some(&b'"') {
                    field.push('"');
                    i += 2;
                    continue;
                }
                in_quotes = false;
                i += 1;
            } else {
                let ch = text[i..].chars().next().unwrap();
                field.push(ch);
                i += ch.len_utf8();
            }
        } else if b == b'"' && field.is_empty() {
            in_quotes = true;
            i += 1;
        } else if b == sep {
            row.push(std::mem::take(&mut field));
            i += 1;
        } else if b == b'\r' || b == b'\n' {
            row.push(std::mem::take(&mut field));
            if row.iter().any(|c| !c.is_empty()) {
                rows.push(std::mem::take(&mut row));
            } else {
                row.clear();
            }
            if b == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                i += 2;
            } else {
                i += 1;
            }
        } else {
            let ch = text[i..].chars().next().unwrap();
            field.push(ch);
            i += ch.len_utf8();
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        if row.iter().any(|c| !c.is_empty()) {
            rows.push(row);
        }
    }
    rows
}

fn pptx_slides(bytes: &[u8]) -> Option<Vec<SlideData>> {
    let mut zip = open_zip(bytes)?;
    let slides = numbered_parts(&zip, "ppt/slides/slide");
    let mut out = Vec::new();
    for (i, name) in slides.iter().enumerate() {
        let Some(xml) = part(&mut zip, name) else {
            continue;
        };
        let mut lines: Vec<String> = paragraphs(&xml)
            .into_iter()
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect();
        let title = if lines.is_empty() {
            format!("Slide {}", i + 1)
        } else {
            lines.remove(0)
        };
        let notes_path = name.replace("slides/slide", "notesSlides/notesSlide");
        let notes = part(&mut zip, &notes_path)
            .map(|xml| join_paragraphs(paragraphs(&xml)))
            .filter(|n| !n.is_empty());
        out.push(SlideData {
            number: i + 1,
            title,
            body: lines,
            notes,
        });
    }
    (!out.is_empty()).then_some(out)
}

fn odp_slides(bytes: &[u8]) -> Option<Vec<SlideData>> {
    let mut zip = open_zip(bytes)?;
    let xml = part(&mut zip, "content.xml")?;
    let doc = xml_doc(&xml)?;
    let mut out = Vec::new();
    for (i, page) in doc
        .descendants()
        .filter(|n| n.tag_name().name() == "page")
        .enumerate()
    {
        let mut lines = Vec::new();
        let mut notes = Vec::new();
        for node in page.descendants() {
            if matches!(node.tag_name().name(), "p" | "h")
                && !node
                    .ancestors()
                    .skip(1)
                    .any(|a| matches!(a.tag_name().name(), "p" | "h"))
            {
                let text = odf_paragraph(node);
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let in_notes = node.ancestors().any(|a| a.tag_name().name() == "notes");
                if in_notes {
                    notes.push(trimmed.to_string());
                } else {
                    lines.push(trimmed.to_string());
                }
            }
        }
        let title = if lines.is_empty() {
            format!("Slide {}", i + 1)
        } else {
            lines.remove(0)
        };
        let notes_text = (!notes.is_empty()).then(|| notes.join("\n"));
        out.push(SlideData {
            number: i + 1,
            title,
            body: lines,
            notes: notes_text,
        });
    }
    (!out.is_empty()).then_some(out)
}

/// Pure-Rust RTF text extractor: strips control words, skips metadata groups (`fonttbl`,
/// `colortbl`, `stylesheet`, `pict`, etc.), and decodes `\'hh` and `\uN` escapes.
fn rtf_text(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes)
        .ok()
        .map(std::borrow::Cow::Borrowed)
        .unwrap_or_else(|| String::from_utf8_lossy(bytes));
    if !text.trim_start().starts_with("{\\rtf") {
        return None;
    }
    const SKIP_DESTS: &[&str] = &[
        "fonttbl",
        "colortbl",
        "stylesheet",
        "info",
        "pict",
        "object",
        "header",
        "footer",
        "headerl",
        "headerr",
        "headerf",
        "footerl",
        "footerr",
        "footerf",
        "listtable",
        "listoverridetable",
        "revtbl",
        "rsidtbl",
        "mmathPr",
        "themedata",
        "colorschememapping",
        "datastore",
    ];
    let raw = text.as_bytes();
    let mut out = String::new();
    let mut skip_depth: Vec<bool> = Vec::new();
    let mut uc_skip: usize = 1;
    let mut i = 0;
    while i < raw.len() {
        let skipping = skip_depth.last().copied().unwrap_or(false);
        match raw[i] {
            b'{' => {
                skip_depth.push(skipping);
                i += 1;
            }
            b'}' => {
                skip_depth.pop();
                i += 1;
            }
            b'\r' | b'\n' => {
                i += 1;
            }
            b'\\' => {
                i += 1;
                if i >= raw.len() {
                    break;
                }
                match raw[i] {
                    b'\\' | b'{' | b'}' => {
                        if !skipping {
                            out.push(raw[i] as char);
                        }
                        i += 1;
                    }
                    b'~' => {
                        if !skipping {
                            out.push(' ');
                        }
                        i += 1;
                    }
                    b'-' | b'_' => {
                        if !skipping {
                            out.push('-');
                        }
                        i += 1;
                    }
                    b'*' => {
                        if let Some(last) = skip_depth.last_mut() {
                            *last = true;
                        }
                        i += 1;
                    }
                    b'\'' => {
                        if i + 2 < raw.len() {
                            if !skipping
                                && let Ok(hex) = std::str::from_utf8(&raw[i + 1..i + 3])
                                && let Ok(byte) = u8::from_str_radix(hex, 16)
                            {
                                out.push(byte as char);
                            }
                            i += 3;
                        } else {
                            i += 1;
                        }
                    }
                    c if c.is_ascii_alphabetic() => {
                        let start = i;
                        while i < raw.len() && raw[i].is_ascii_alphabetic() {
                            i += 1;
                        }
                        let word = &text[start..i];
                        let param_start = i;
                        if i < raw.len() && raw[i] == b'-' {
                            i += 1;
                        }
                        while i < raw.len() && raw[i].is_ascii_digit() {
                            i += 1;
                        }
                        let param: Option<i32> = text[param_start..i].parse().ok();
                        if i < raw.len() && raw[i] == b' ' {
                            i += 1;
                        }
                        if SKIP_DESTS.contains(&word) {
                            if let Some(last) = skip_depth.last_mut() {
                                *last = true;
                            }
                        } else if word == "uc" {
                            if let Some(n) = param
                                && n >= 0
                            {
                                uc_skip = n as usize;
                            }
                        } else if !skipping {
                            match word {
                                "par" | "line" => out.push('\n'),
                                "tab" => out.push('\t'),
                                "emdash" => out.push('—'),
                                "endash" => out.push('–'),
                                "lquote" => out.push('‘'),
                                "rquote" => out.push('’'),
                                "ldblquote" => out.push('“'),
                                "rdblquote" => out.push('”'),
                                "bullet" => out.push_str("• "),
                                "u" => {
                                    if let Some(code) = param {
                                        let u = if code < 0 {
                                            (code + 65536) as u32
                                        } else {
                                            code as u32
                                        };
                                        if let Some(ch) = char::from_u32(u) {
                                            out.push(ch);
                                        }
                                        // Skip fallback replacement characters after `\uN`.
                                        for _ in 0..uc_skip {
                                            if i >= raw.len() {
                                                break;
                                            }
                                            if raw[i] == b'\\' && raw.get(i + 1) == Some(&b'\'') {
                                                i = (i + 4).min(raw.len());
                                            } else if raw[i] != b'{' && raw[i] != b'}' {
                                                i += 1;
                                            } else {
                                                break;
                                            }
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {
                        i += 1;
                    }
                }
            }
            _ => {
                let ch = text[i..].chars().next().unwrap();
                if !skipping {
                    out.push(ch);
                }
                i += ch.len_utf8();
            }
        }
    }
    let cleaned = tidy_lines(&out);
    (!cleaned.is_empty()).then_some(cleaned)
}

/// Extract readable Markdown from an EPUB archive by walking its spine XHTML documents.
fn epub_markdown(bytes: &[u8]) -> Option<String> {
    let mut zip = open_zip(bytes)?;
    let mut chapter_paths: Vec<String> = Vec::new();
    if let Some(container_xml) = part(&mut zip, "META-INF/container.xml")
        && let Some(container_doc) = xml_doc(&container_xml)
        && let Some(opf_path) = container_doc
            .descendants()
            .find(|n| n.tag_name().name() == "rootfile")
            .and_then(|n| n.attribute("full-path"))
            .map(str::to_string)
        && let Some(opf_xml) = part(&mut zip, &opf_path)
        && let Some(opf_doc) = xml_doc(&opf_xml)
    {
        let base_dir = opf_path
            .rsplit_once('/')
            .map(|(dir, _)| format!("{dir}/"))
            .unwrap_or_default();
        let mut manifest = std::collections::HashMap::new();
        for item in opf_doc
            .descendants()
            .filter(|n| n.tag_name().name() == "item")
        {
            if let (Some(id), Some(href)) = (item.attribute("id"), item.attribute("href")) {
                manifest.insert(id.to_string(), format!("{base_dir}{href}"));
            }
        }
        for itemref in opf_doc
            .descendants()
            .filter(|n| n.tag_name().name() == "itemref")
        {
            if let Some(idref) = itemref.attribute("idref")
                && let Some(href) = manifest.get(idref)
            {
                chapter_paths.push(href.clone());
            }
        }
    }
    if chapter_paths.is_empty() {
        let mut fallback: Vec<String> = zip
            .file_names()
            .filter_map(|name| {
                let name = name.ok()?;
                let lower = name.to_ascii_lowercase();
                (lower.ends_with(".xhtml") || lower.ends_with(".html") || lower.ends_with(".htm"))
                    .then(|| name.to_string())
            })
            .collect();
        fallback.sort();
        chapter_paths = fallback;
    }

    let mut sections = Vec::new();
    for path in chapter_paths {
        let Some(html) = part(&mut zip, &path) else {
            continue;
        };
        let md = html_to_markdown(&html);
        if !md.is_empty() {
            sections.push(md);
        }
    }
    (!sections.is_empty()).then(|| sections.join("\n\n---\n\n"))
}

fn html_to_markdown(html: &str) -> String {
    if let Some(doc) = xml_doc(html) {
        let body = doc
            .descendants()
            .find(|n| n.tag_name().name().eq_ignore_ascii_case("body"))
            .unwrap_or_else(|| doc.root_element());
        let mut blocks = Vec::new();
        collect_html_blocks(body, &mut blocks);
        if !blocks.is_empty() {
            return blocks.join("\n\n");
        }
    }
    // Fallback strip-tags for non-XML HTML.
    let mut out = String::new();
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    tidy_lines(&out)
}

fn collect_html_blocks(node: roxmltree::Node<'_, '_>, blocks: &mut Vec<String>) {
    for child in node.children() {
        let tag = child.tag_name().name().to_ascii_lowercase();
        match tag.as_str() {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level = tag[1..].parse::<usize>().unwrap_or(1);
                let text = collapse_ws(&node_inline_text(child));
                if !text.is_empty() {
                    blocks.push(format!("{} {text}", "#".repeat(level)));
                }
            }
            "p" | "blockquote" | "pre" => {
                let text = collapse_ws(&node_inline_text(child));
                if !text.is_empty() {
                    if tag == "blockquote" {
                        blocks.push(format!("> {text}"));
                    } else {
                        blocks.push(text);
                    }
                }
            }
            "li" => {
                let text = collapse_ws(&node_inline_text(child));
                if !text.is_empty() {
                    blocks.push(format!("- {text}"));
                }
            }
            "script" | "style" | "head" => {}
            _ => collect_html_blocks(child, blocks),
        }
    }
}

fn node_inline_text(node: roxmltree::Node<'_, '_>) -> String {
    let mut out = String::new();
    for d in node.descendants() {
        if d.is_text()
            && let Some(t) = d.text()
        {
            out.push_str(t);
        } else if d.tag_name().name().eq_ignore_ascii_case("br") {
            out.push('\n');
        }
    }
    out
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// On macOS, `textutil` ships with the OS and converts legacy binary `.doc` (and complex `.rtf`)
/// to plain UTF-8 text without external dependencies.
#[cfg(target_os = "macos")]
fn legacy_doc_text(bytes: &[u8], ext: &str) -> Option<String> {
    let tmp = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-doc", ext);
    crate::fsutil::write_atomic(&tmp, bytes).ok()?;
    let output = std::process::Command::new("textutil")
        .args(["-convert", "txt", "-stdout"])
        .arg(&tmp)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok();
    let _ = std::fs::remove_file(&tmp);
    let output = output?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let cleaned = tidy_lines(&text);
    (!cleaned.is_empty()).then_some(cleaned)
}

#[cfg(not(target_os = "macos"))]
fn legacy_doc_text(_bytes: &[u8], _ext: &str) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_of(files: &[(&str, &str)]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, content) in files {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(content.as_bytes()).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;

    #[test]
    fn word_paragraphs_runs_and_tabs() {
        let doc = format!(
            r#"<w:document {W}><w:body>
                <w:p><w:r><w:t>Hello </w:t></w:r><w:r><w:t>world</w:t></w:r></w:p>
                <w:p></w:p>
                <w:p><w:r><w:t>a</w:t><w:tab/><w:t>b</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let bytes = zip_of(&[("word/document.xml", &doc)]);
        assert_eq!(
            extract_text("Report.DOCX", &bytes).unwrap(),
            "Hello world\na\tb"
        );
    }

    #[test]
    fn slides_in_numeric_order_with_notes() {
        let a = r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main""#;
        let slide = |t: &str| {
            format!(r#"<p:sld xmlns:p="p" {a}><a:p><a:r><a:t>{t}</a:t></a:r></a:p></p:sld>"#)
        };
        let bytes = zip_of(&[
            ("ppt/slides/slide10.xml", &slide("ten")),
            ("ppt/slides/slide2.xml", &slide("two")),
            ("ppt/notesSlides/notesSlide2.xml", &slide("say hi")),
        ]);
        assert_eq!(
            extract_text("deck.pptx", &bytes).unwrap(),
            "## Slide 1\ntwo\n\nNotes:\nsay hi\n\n## Slide 2\nten"
        );
    }

    #[test]
    fn sheets_with_shared_strings_and_gaps() {
        let ns = r#"xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main""#;
        let shared = format!(
            r#"<sst {ns}><si><t>Name</t></si><si><r><t>Ana</t></r><r><t> M</t></r></si></sst>"#
        );
        let book = format!(r#"<workbook {ns}><sheets><sheet name="People"/></sheets></workbook>"#);
        let sheet = format!(
            r#"<worksheet {ns}><sheetData>
                <row><c r="A1" t="s"><v>0</v></c><c r="C1"><v>42</v></c></row>
                <row><c r="A2" t="s"><v>1</v></c><c r="B2" t="b"><v>1</v></c></row>
            </sheetData></worksheet>"#
        );
        let bytes = zip_of(&[
            ("xl/sharedStrings.xml", &shared),
            ("xl/workbook.xml", &book),
            ("xl/worksheets/sheet1.xml", &sheet),
        ]);
        assert_eq!(
            extract_text("data.xlsx", &bytes).unwrap(),
            "## People\nName\t\t42\nAna M\tTRUE"
        );
    }

    #[test]
    fn opendocument_text_and_sheets() {
        let ns = r#"xmlns:office="o" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="t""#;
        let odt = format!(
            r#"<office:document-content {ns}><office:body><office:text>
                <text:h>Title</text:h><text:p>one<text:s text:c="2"/>two</text:p>
            </office:text></office:body></office:document-content>"#
        );
        assert_eq!(
            extract_text("notes.odt", &zip_of(&[("content.xml", &odt)])).unwrap(),
            "Title\none  two"
        );
        let ods = format!(
            r#"<office:document-content {ns}><office:body><office:spreadsheet>
                <table:table table:name="S"><table:table-row>
                    <table:table-cell><text:p>x</text:p></table:table-cell>
                    <table:table-cell table:number-columns-repeated="1000"/>
                </table:table-row></table:table>
            </office:spreadsheet></office:body></office:document-content>"#
        );
        assert_eq!(
            extract_text("t.ods", &zip_of(&[("content.xml", &ods)])).unwrap(),
            "## S\nx"
        );
    }

    /// A one-page PDF saying `text`, with a correct cross-reference table.
    fn pdf_of(text: &str) -> Vec<u8> {
        let stream = format!("BT /F1 12 Tf 72 720 Td ({text}) Tj ET");
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>".to_string(),
            format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        ];
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend(format!("{} 0 obj\n{body}\nendobj\n", i + 1).bytes());
        }
        let xref = pdf.len();
        pdf.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        for offset in offsets {
            pdf.extend(format!("{offset:010} 00000 n \n").bytes());
        }
        pdf.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .bytes(),
        );
        pdf
    }

    #[test]
    fn pdf_text() {
        assert_eq!(
            extract_text("Invoice.PDF", &pdf_of("Total due: 42 EUR")).unwrap(),
            "Total due: 42 EUR"
        );
    }

    #[test]
    fn unknown_or_broken_files_have_no_text() {
        assert!(extract_text("photo.heic", b"...").is_none());
        assert!(extract_text("noext", b"...").is_none());
        assert!(extract_text("broken.docx", b"not a zip").is_none());
        assert!(extract_text("broken.pdf", b"%PDF-1.4 garbage").is_none());
    }

    #[test]
    fn column_letters() {
        assert_eq!(column_index("A1"), Some(0));
        assert_eq!(column_index("D4"), Some(3));
        assert_eq!(column_index("AA10"), Some(26));
        assert_eq!(column_index("12"), None);
    }

    #[test]
    fn docx_rich_markdown_preserves_headings_lists_and_tables() {
        let doc = format!(
            r#"<w:document {W}><w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Overview</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr/></w:pPr><w:r><w:t>First item</w:t></w:r></w:p>
                <w:tbl>
                    <w:tr><w:tc><w:p><w:r><w:t>Col A</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Col B</w:t></w:r></w:p></w:tc></w:tr>
                    <w:tr><w:tc><w:p><w:r><w:t>1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>2</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
            </w:body></w:document>"#
        );
        let bytes = zip_of(&[("word/document.xml", &doc)]);
        let md = extract_rich_markdown("spec.docx", &bytes).unwrap();
        assert!(md.contains("# Overview"));
        assert!(md.contains("- First item"));
        assert!(md.contains("| Col A | Col B |"));
        assert!(md.contains("| 1 | 2 |"));
    }

    #[test]
    fn rtf_and_epub_and_structured_sheets_and_slides() {
        let rtf = br"{\rtf1\ansi{\fonttbl{\f0 Helvetica;}}Hello {\b world}\par Second line}";
        assert_eq!(
            extract_text("note.rtf", rtf).unwrap(),
            "Hello world\nSecond line"
        );

        let epub = zip_of(&[(
            "OEBPS/ch1.xhtml",
            r#"<html><body><h1>Chapter 1</h1><p>Once upon a time.</p></body></html>"#,
        )]);
        let md = extract_rich_markdown("book.epub", &epub).unwrap();
        assert!(md.contains("# Chapter 1"));
        assert!(md.contains("Once upon a time."));

        let sheets = extract_spreadsheet("table.csv", b"Name,Score\n\"Ana, M\",99\n").unwrap();
        assert_eq!(sheets.len(), 1);
        assert_eq!(sheets[0].rows[0], vec!["Name", "Score"]);
        assert_eq!(sheets[0].rows[1], vec!["Ana, M", "99"]);

        let a = r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main""#;
        let slide_xml = format!(
            r#"<p:sld xmlns:p="p" {a}><a:p><a:r><a:t>Intro</a:t></a:r></a:p><a:p><a:r><a:t>Bullet 1</a:t></a:r></a:p></p:sld>"#
        );
        let slides = extract_slides(
            "deck.pptx",
            &zip_of(&[("ppt/slides/slide1.xml", &slide_xml)]),
        )
        .unwrap();
        assert_eq!(slides.len(), 1);
        assert_eq!(slides[0].title, "Intro");
        assert_eq!(slides[0].body, vec!["Bullet 1"]);
    }
}
