use std::io::{Cursor, Read, Write};

use quick_xml::events::Event;
use quick_xml::Reader;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::error::{AppError, AppResult, ErrorCategory};

/// Reads the first worksheet of an `.xlsx` workbook into rows of JSON values.
pub fn read_xlsx_bytes(bytes: &[u8]) -> AppResult<Vec<Vec<serde_json::Value>>> {
    let cursor = Cursor::new(bytes);
    let mut archive = ZipArchive::new(cursor).map_err(|e| {
        AppError::new(
            ErrorCategory::ImportExportError,
            "Invalid XLSX archive format.",
        )
        .with_detail(e.to_string())
    })?;

    // 1. Load optional sharedStrings.xml
    let mut shared_strings = Vec::new();
    if let Ok(mut ss_file) = archive.by_name("xl/sharedStrings.xml") {
        let mut xml = String::new();
        let _ = ss_file.read_to_string(&mut xml);
        let mut reader = Reader::from_str(&xml);
        let mut in_t = false;
        let mut current = String::new();
        loop {
            match reader.read_event() {
                Ok(Event::Start(e)) if e.local_name().as_ref() == b"t" => {
                    in_t = true;
                    current.clear();
                }
                Ok(Event::Text(t)) if in_t => {
                    if let Ok(unesc) = t.unescape() {
                        current.push_str(&unesc);
                    }
                }
                Ok(Event::End(e)) if e.local_name().as_ref() == b"t" => {
                    in_t = false;
                    shared_strings.push(current.clone());
                }
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
    }

    // 2. Find first worksheet (`xl/worksheets/sheet1.xml` or any `xl/worksheets/*.xml`)
    let mut sheet_name = None;
    for i in 0..archive.len() {
        if let Ok(file) = archive.by_index(i) {
            let name = file.name().to_string();
            if name == "xl/worksheets/sheet1.xml" {
                sheet_name = Some(name);
                break;
            }
            if name.starts_with("xl/worksheets/sheet") && name.ends_with(".xml") && sheet_name.is_none() {
                sheet_name = Some(name);
            }
        }
    }

    let target_sheet = sheet_name.ok_or_else(|| {
        AppError::new(
            ErrorCategory::ImportExportError,
            "No worksheet found inside XLSX file.",
        )
    })?;

    let mut sheet_xml = String::new();
    archive
        .by_name(&target_sheet)
        .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?
        .read_to_string(&mut sheet_xml)
        .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;

    let mut rows: Vec<Vec<serde_json::Value>> = Vec::new();
    let mut current_row: Vec<serde_json::Value> = Vec::new();
    let mut cell_type = String::new();
    let mut cell_col_idx: usize = 0;
    let mut in_v = false;
    let mut in_inline_t = false;
    let mut val_buf = String::new();

    let mut reader = Reader::from_str(&sheet_xml);
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                b"row" => {
                    current_row = Vec::new();
                }
                b"c" => {
                    cell_type.clear();
                    val_buf.clear();
                    cell_col_idx = current_row.len();
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == b"t" {
                            cell_type = String::from_utf8_lossy(&attr.value).to_string();
                        } else if attr.key.as_ref() == b"r" {
                            let ref_str = String::from_utf8_lossy(&attr.value);
                            if let Some(col_idx) = parse_excel_col_index(&ref_str) {
                                cell_col_idx = col_idx;
                            }
                        }
                    }
                }
                b"v" => in_v = true,
                b"t" => in_inline_t = true,
                _ => {}
            },
            Ok(Event::Text(t)) => {
                if in_v || in_inline_t {
                    if let Ok(unesc) = t.unescape() {
                        val_buf.push_str(&unesc);
                    }
                }
            }
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                b"v" => in_v = false,
                b"t" => in_inline_t = false,
                b"c" => {
                    while current_row.len() < cell_col_idx {
                        current_row.push(serde_json::Value::Null);
                    }
                    let parsed_val = if val_buf.is_empty() {
                        serde_json::Value::Null
                    } else if cell_type == "s" {
                        let idx = val_buf.parse::<usize>().unwrap_or(0);
                        shared_strings
                            .get(idx)
                            .cloned()
                            .map(serde_json::Value::String)
                            .unwrap_or(serde_json::Value::Null)
                    } else if cell_type == "b" {
                        serde_json::Value::Bool(val_buf == "1" || val_buf.eq_ignore_ascii_case("true"))
                    } else if cell_type == "inlineStr" || cell_type == "str" {
                        serde_json::Value::String(val_buf.clone())
                    } else if let Ok(i) = val_buf.parse::<i64>() {
                        serde_json::Value::Number(i.into())
                    } else if let Ok(f) = val_buf.parse::<f64>() {
                        serde_json::Number::from_f64(f)
                            .map(serde_json::Value::Number)
                            .unwrap_or_else(|| serde_json::Value::String(val_buf.clone()))
                    } else {
                        serde_json::Value::String(val_buf.clone())
                    };
                    current_row.push(parsed_val);
                }
                b"row" => {
                    if current_row.iter().any(|v| !v.is_null()) {
                        rows.push(current_row.clone());
                    }
                }
                _ => {}
            },
            Ok(Event::Empty(e)) => {
                if e.local_name().as_ref() == b"c" {
                    let mut idx = current_row.len();
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == b"r" {
                            let ref_str = String::from_utf8_lossy(&attr.value);
                            if let Some(col_idx) = parse_excel_col_index(&ref_str) {
                                idx = col_idx;
                            }
                        }
                    }
                    while current_row.len() <= idx {
                        current_row.push(serde_json::Value::Null);
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    Ok(rows)
}

fn parse_excel_col_index(cell_ref: &str) -> Option<usize> {
    let letters: String = cell_ref
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect();
    if letters.is_empty() {
        return None;
    }
    let mut col: usize = 0;
    for ch in letters.chars() {
        col = col * 26 + ((ch.to_ascii_uppercase() as u8 - b'A') as usize + 1);
    }
    Some(col.saturating_sub(1))
}

fn col_index_to_excel_name(mut index: usize) -> String {
    let mut name = String::new();
    loop {
        let rem = index % 26;
        name.insert(0, (b'A' + rem as u8) as char);
        if index < 26 {
            break;
        }
        index = index / 26 - 1;
    }
    name
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Writes headers and rows into a valid OpenXML `.xlsx` Excel workbook buffer.
pub fn write_xlsx_bytes(headers: &[String], rows: &[Vec<serde_json::Value>]) -> AppResult<Vec<u8>> {
    let cursor = Cursor::new(Vec::new());
    let mut zip = ZipWriter::new(cursor);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    zip.start_file("[Content_Types].xml", opts)
        .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
</Types>"#,
    )
    .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;

    zip.start_file("_rels/.rels", opts)
        .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#,
    )
    .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;

    zip.start_file("xl/workbook.xml", opts)
        .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="Data" sheetId="1" r:id="rId1"/>
  </sheets>
</workbook>"#,
    )
    .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;

    zip.start_file("xl/_rels/workbook.xml.rels", opts)
        .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
</Relationships>"#,
    )
    .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;

    let mut sheet = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
    );

    // Header row (row 1)
    sheet.push_str(r#"<row r="1">"#);
    for (c_idx, h) in headers.iter().enumerate() {
        let col_ref = format!("{}1", col_index_to_excel_name(c_idx));
        sheet.push_str(&format!(
            r#"<c r="{}" t="inlineStr"><is><t>{}</t></is></c>"#,
            col_ref,
            xml_escape(h)
        ));
    }
    sheet.push_str("</row>");

    // Data rows (row 2..)
    for (r_idx, row) in rows.iter().enumerate() {
        let excel_row = r_idx + 2;
        sheet.push_str(&format!(r#"<row r="{}">"#, excel_row));
        for (c_idx, val) in row.iter().enumerate() {
            let col_ref = format!("{}{}", col_index_to_excel_name(c_idx), excel_row);
            match val {
                serde_json::Value::Null => {}
                serde_json::Value::Number(n) => {
                    sheet.push_str(&format!(r#"<c r="{}"><v>{}</v></c>"#, col_ref, n));
                }
                serde_json::Value::Bool(b) => {
                    sheet.push_str(&format!(
                        r#"<c r="{}" t="b"><v>{}</v></c>"#,
                        col_ref,
                        if *b { 1 } else { 0 }
                    ));
                }
                serde_json::Value::String(s) => {
                    sheet.push_str(&format!(
                        r#"<c r="{}" t="inlineStr"><is><t>{}</t></is></c>"#,
                        col_ref,
                        xml_escape(s)
                    ));
                }
                other => {
                    sheet.push_str(&format!(
                        r#"<c r="{}" t="inlineStr"><is><t>{}</t></is></c>"#,
                        col_ref,
                        xml_escape(&other.to_string())
                    ));
                }
            }
        }
        sheet.push_str("</row>");
    }

    sheet.push_str("</sheetData></worksheet>");

    zip.start_file("xl/worksheets/sheet1.xml", opts)
        .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;
    zip.write_all(sheet.as_bytes())
        .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;

    let finished = zip
        .finish()
        .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;
    Ok(finished.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_xlsx_write_and_read_roundtrip() {
        let headers = vec!["id".to_string(), "name".to_string(), "active".to_string()];
        let rows = vec![
            vec![
                serde_json::json!(1),
                serde_json::json!("Alice & Co"),
                serde_json::json!(true),
            ],
            vec![
                serde_json::json!(2),
                serde_json::json!("Bob"),
                serde_json::json!(false),
            ],
        ];
        let bytes = write_xlsx_bytes(&headers, &rows).unwrap();
        let parsed = read_xlsx_bytes(&bytes).unwrap();
        assert_eq!(parsed.len(), 3); // header + 2 rows
        assert_eq!(parsed[0][1], serde_json::json!("name"));
        assert_eq!(parsed[1][0], serde_json::json!(1));
        assert_eq!(parsed[1][1], serde_json::json!("Alice & Co"));
        assert_eq!(parsed[2][2], serde_json::json!(false));
    }
}
