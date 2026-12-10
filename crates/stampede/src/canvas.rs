use std::path::{Component, Path};

use axum::{Json, extract::{Path as Param, State}, http::StatusCode, response::{IntoResponse, Response}};
use serde::Deserialize;

use crate::{AppState, chats::{self, Item}, files::{self, Failure}};

fn valid(part: &str) -> bool {
    !part.starts_with('.') && part.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

fn identify(root: &Path, path: &Path) -> Option<String> {
    let mut parts = path.strip_prefix(root).ok()?.components();
    let (Some(Component::Normal(dir)), Some(Component::Normal(name)), None) = (parts.next(), parts.next(), parts.next()) else { return None };
    let (dir, name) = (dir.to_str()?, name.to_str()?);
    if !valid(dir) || !valid(name) || !name.ends_with(".html") { return None; }
    crate::paths::wire(&Path::new(dir).join(name))
}

pub fn recognize(data_dir: &Path, cwd: &Path, item: &mut Item) {
    match item {
        Item::Edit { path, added, removed, write, .. } => {
            let root = chats::folders(data_dir);
            if let Some(canvas) = identify(&root, &cwd.join(&*path)) {
                *item = Item::Canvas { missing: !root.join(&canvas).is_file(), canvas, added: *added, removed: *removed, write: *write };
            }
        }
        Item::Subagent { items, .. } => {
            for item in items { recognize(data_dir, cwd, item); }
        }
        _ => {}
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Keep {
    project_id: String,
}

pub async fn keep(State(state): State<AppState>, Param((dir, name)): Param<(String, String)>, Json(keep): Json<Keep>) -> Result<Response, Failure> {
    let Some(stem) = name.strip_suffix(".html").filter(|_| valid(&dir) && valid(&name)) else {
        return Err((StatusCode::NOT_FOUND, "Canvas not found".to_owned()));
    };
    let stem = stem.to_owned();
    let project = files::root(&state, &keep.project_id)?;
    let source = chats::folders(state.chats.data_dir()).join(dir).join(&name);
    files::blocking(move || {
        let path = crate::artifacts::keep(&project, &stem, &source)?;
        Ok(Json(serde_json::json!({ "path": path })).into_response())
    }).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(path: &str) -> Item {
        Item::Edit { elided: false, path: path.to_owned(), diff: String::new(), added: 3, removed: 1, write: false }
    }

    #[test]
    fn edits_to_canvas_files_become_canvas_items() {
        let base = if cfg!(windows) { Path::new(r"C:\") } else { Path::new("/") };
        let data = base.join("data");
        let project = base.join("project");
        let absolute = base.join("data/canvases/0123abcd/pricing.html");
        let mut item = edit(absolute.to_str().unwrap());
        recognize(&data, &project, &mut item);
        assert_eq!(item, Item::Canvas { canvas: "0123abcd/pricing.html".to_owned(), added: 3, removed: 1, write: false, missing: true });
        let mut nested = edit("data/canvases/0123abcd/pricing.html");
        recognize(&data, base, &mut nested);
        assert!(matches!(nested, Item::Canvas { .. }));
        for path in ["data/canvases/0123abcd/notes.md", "data/canvases/0123abcd/assets/page.html", "data/canvases/.hidden/page.html", "project/page.html", "page.html"] {
            let path = base.join(path);
            let path = path.to_str().unwrap();
            let mut item = edit(path);
            recognize(&data, &project, &mut item);
            assert_eq!(item, edit(path), "{path}");
        }
        let mut item = edit("page.html");
        recognize(&data, &project, &mut item);
        assert_eq!(item, edit("page.html"));
        let data = tempfile::tempdir().unwrap();
        let page = chats::folder(data.path(), "0123abcd").join("kept.html");
        std::fs::create_dir_all(page.parent().unwrap()).unwrap();
        std::fs::write(&page, "<p>Kept</p>").unwrap();
        let mut item = edit(page.to_str().unwrap());
        recognize(data.path(), &project, &mut item);
        assert!(matches!(item, Item::Canvas { missing: false, .. }), "{item:?}");
    }
}
