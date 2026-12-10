use crate::common;

use std::{
    fs,
    io::Write,
    path::Path,
    time::Duration,
};

use common::{Server, control, next, next_control, watching};
use serde_json::{Value, json};
use tokio::time::timeout;
use tokio_tungstenite::connect_async;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

fn write_docx(path: &Path, text: &str) {
    let file = fs::File::create(path).unwrap();
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    zip.start_file("[Content_Types].xml", options).unwrap();
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#,
    )
    .unwrap();
    zip.start_file("word/document.xml", options).unwrap();
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:r><w:t>{text}</w:t></w:r></w:p>
  </w:body>
</w:document>"#
    );
    zip.write_all(xml.as_bytes()).unwrap();
    zip.finish().unwrap();
}

fn write_xlsx(path: &Path, shared: &[&str], inline: &str) {
    let file = fs::File::create(path).unwrap();
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    zip.start_file("xl/sharedStrings.xml", options).unwrap();
    let items: String = shared
        .iter()
        .map(|text| format!("<si><t>{text}</t></si>"))
        .collect();
    let sst = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">{items}</sst>"#
    );
    zip.write_all(sst.as_bytes()).unwrap();
    zip.start_file("xl/worksheets/sheet1.xml", options).unwrap();
    let sheet = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="s"><v>0</v></c>
      <c r="B1" t="inlineStr"><is><t>{inline}</t></is></c>
      <c r="C1"><v>42500</v></c>
    </row>
  </sheetData>
</worksheet>"#
    );
    zip.write_all(sheet.as_bytes()).unwrap();
    zip.finish().unwrap();
}

fn write_pdf(path: &Path, text: &str) {
    let escaped = text.replace('\\', "\\\\").replace('(', "\\(").replace(')', "\\)");
    let stream = format!("BT /F1 12 Tf 72 720 Td ({escaped}) Tj ET");
    write_pdf_objects(path, &[
        "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_owned(),
        "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_owned(),
        "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>\nendobj\n".to_owned(),
        format!("4 0 obj\n<< /Length {} >>\nstream\n{stream}\nendstream\nendobj\n", stream.len()),
        "5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_owned(),
    ]);
}

fn write_self_drawing_pdf(path: &Path) {
    write_pdf_objects(path, &[
        "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_owned(),
        "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_owned(),
        "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /XObject << /X1 5 0 R >> >> >>\nendobj\n".to_owned(),
        "4 0 obj\n<< /Length 6 >>\nstream\n/X1 Do\nendstream\nendobj\n".to_owned(),
        "5 0 obj\n<< /Type /XObject /Subtype /Form /BBox [0 0 612 792] /Resources 6 0 R /Length 6 >>\nstream\n/X1 Do\nendstream\nendobj\n".to_owned(),
        "6 0 obj\n<< /XObject << /X1 5 0 R >> >>\nendobj\n".to_owned(),
    ]);
}

fn write_pdf_objects(path: &Path, objects: &[String]) {
    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = Vec::with_capacity(objects.len());
    for object in objects {
        offsets.push(pdf.len());
        pdf.push_str(object);
    }
    let xref = pdf.len();
    pdf.push_str(&format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1));
    for offset in offsets {
        pdf.push_str(&format!("{offset:010} 00000 n \n"));
    }
    pdf.push_str(&format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1));
    fs::write(path, pdf.as_bytes()).unwrap();
}

async fn run_search(
    socket: &mut tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    search_id: &str,
    project_id: &str,
    query: &str,
    include: &[&str],
    exclude: &[&str],
) -> Vec<(String, Vec<Value>)> {
    control(
        socket,
        json!({
            "type": "search.start",
            "searchId": search_id,
            "projectId": project_id,
            "query": query,
            "regex": false,
            "caseSensitive": false,
            "wholeWord": false,
            "include": include,
            "exclude": exclude,
            "includeIgnored": false,
        }),
    )
    .await;
    let mut results = Vec::new();
    timeout(Duration::from_secs(20), async {
        loop {
            let message = next(socket).await;
            if message["searchId"] != search_id {
                continue;
            }
            match message["type"].as_str().unwrap_or("") {
                "search.results" => {
                    let file = message["file"].as_str().unwrap().to_owned();
                    let matches = message["matches"].as_array().unwrap().clone();
                    results.push((file, matches));
                }
                "search.done" => {
                    assert!(message.get("error").is_none(), "search failed: {message}");
                    break;
                }
                _ => {}
            }
        }
    })
    .await
    .expect("search timed out");
    results
}

#[tokio::test]
async fn searches_documents_and_rebuilds_deleted_index() {
    let server = Server::start("project-search").await;
    let searched = server.root.path().join("searched");
    let unsearched = server.root.path().join("unsearched");
    fs::create_dir_all(searched.join("docs")).unwrap();
    fs::create_dir_all(&unsearched).unwrap();

    write_docx(&searched.join("docs/proposal.docx"), "The saffron lantern illuminates the northern harbor.");
    write_xlsx(&searched.join("budget.xlsx"), &["saffron lantern revenue"], "harbor forecast");
    write_pdf(&searched.join("brief.pdf"), "Summary of saffron lantern audit");
    fs::write(searched.join("corrupt.pdf"), b"%PDF-1.4\nnot a valid pdf body").unwrap();
    write_self_drawing_pdf(&searched.join("recursive.pdf"));
    fs::write(searched.join("notes.txt"), "saffron lantern in plain text\n").unwrap();
    write_docx(&unsearched.join("untouched.docx"), "saffron lantern should stay unindexed");

    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{}/ws", server.port)).await.unwrap();
    control(&mut socket, json!({ "type": "hello", "deviceId": "search-device" })).await;
    next_control(&mut socket, "hello").await;

    control(&mut socket, json!({ "type": "project.open", "path": searched })).await;
    let searched_id = next_control(&mut socket, "project.opened").await["projectId"].as_str().unwrap().to_owned();
    control(&mut socket, json!({ "type": "project.open", "path": unsearched })).await;
    let unsearched_id = next_control(&mut socket, "project.opened").await["projectId"].as_str().unwrap().to_owned();

    let searched_db = server.root.path().join("data/search").join(format!("{searched_id}.sqlite"));
    let unsearched_db = server.root.path().join("data/search").join(format!("{unsearched_id}.sqlite"));
    assert!(!searched_db.exists(), "Project should not be indexed before it is searched");
    assert!(!unsearched_db.exists(), "Unsearched Project should have no index");

    let first = run_search(&mut socket, "s1", &searched_id, "saffron lantern", &[], &[]).await;
    let mut files: Vec<&str> = first.iter().map(|(file, _)| file.as_str()).collect();
    files.sort();
    assert_eq!(files, vec!["brief.pdf", "budget.xlsx", "docs/proposal.docx", "notes.txt"]);
    for (file, matches) in &first {
        assert!(!matches.is_empty(), "{file} should have matches");
        let preview = matches[0]["preview"].as_str().unwrap();
        assert!(preview.to_ascii_lowercase().contains("saffron lantern"), "unexpected snippet for {file}: {preview}");
        if file == "notes.txt" {
            assert_eq!(matches[0]["line"], json!(1));
        } else {
            assert!(matches[0].get("line").is_none(), "document match should omit line: {matches:?}");
        }
    }
    assert!(searched_db.is_file(), "index database should live under <data dir>/search/<project id>.sqlite");
    assert!(!unsearched_db.exists(), "never-searched Project must still have no index database");

    // Include/exclude globs apply to document results too.
    let filtered = run_search(&mut socket, "s2", &searched_id, "saffron lantern", &["docs/**"], &[]).await;
    let filtered_files: Vec<&str> = filtered.iter().map(|(file, _)| file.as_str()).collect();
    assert_eq!(filtered_files, vec!["docs/proposal.docx"]);

    // Deleting the index database and searching again rebuilds it and returns the same results.
    fs::remove_file(&searched_db).unwrap();
    assert!(!searched_db.exists());
    let rebuilt = run_search(&mut socket, "s3", &searched_id, "saffron lantern", &[], &[]).await;
    let mut rebuilt_files: Vec<&str> = rebuilt.iter().map(|(file, _)| file.as_str()).collect();
    rebuilt_files.sort();
    assert_eq!(rebuilt_files, vec!["brief.pdf", "budget.xlsx", "docs/proposal.docx", "notes.txt"]);
    assert!(searched_db.is_file());

    // Watcher updates re-index changed documents.
    watching(&mut socket, &searched).await;
    write_docx(&searched.join("docs/proposal.docx"), "Updated cobalt compass directive.");
    timeout(Duration::from_secs(10), async {
        loop {
            let changed = next_control(&mut socket, "fs.changed").await;
            if changed["projectId"] == searched_id
                && changed["paths"].as_array().unwrap().iter().any(|path| path == "docs/proposal.docx")
            {
                break;
            }
        }
    })
    .await
    .expect("watcher never reported updated docx");

    timeout(Duration::from_secs(10), async {
        for attempt in 0..40 {
            let hits = run_search(&mut socket, &format!("u{attempt}"), &searched_id, "cobalt compass", &[], &[]).await;
            if hits.iter().any(|(file, _)| file == "docs/proposal.docx") {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("updated docx never appeared in search results");
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn agent_finds_word_document_in_its_project() {
    use crate::chat_opencode::{calls_of, open, start};

    let config = "edition = 'work'\n[[rig]]\nname = 'Searcher'\nagent = 'opencode'\nenv = { STAMPEDE_FAKE_FIXTURE = 'project-search' }";
    let (server, mut socket, project) = start(config, Vec::new()).await;
    let home = server.root.path().join("home");
    fs::create_dir(home.join("docs")).unwrap();
    write_docx(&home.join("docs/proposal.docx"), "The saffron lantern illuminates the northern harbor.");

    let (chat, _) = open(&mut socket, &project, "Searcher").await;
    common::chat_turn(&mut socket, chat["id"].as_str().unwrap(), &chat["status"], "Find the saffron lantern.").await;
    let calls = calls_of(&server, "search_project");
    let result = &calls[0]["result"];
    assert_eq!(result["isError"], false, "{result}");
    let hits: Value = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(hits[0]["path"], "docs/proposal.docx");
    assert!(hits[0]["snippet"].as_str().unwrap().contains("saffron lantern"));
}
