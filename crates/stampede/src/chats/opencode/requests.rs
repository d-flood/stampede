//! OpenCode's permission prompts and forms as Stampede's approval and question cards, and the user's answers as OpenCode's
//! replies.

use std::path::Path;

use serde_json::{Map, Value, json};

use super::super::{ChoiceDescription, Question, RequestKind, agent_words, relative};
use super::transcript::hunks;

/// The card for a `Permission.Request`.
pub(super) fn permission(request: &Value, cwd: &Path) -> Option<RequestKind> {
    let id = request["id"].as_str()?.to_owned();
    let resources: Vec<&str> = request["resources"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let action = request["action"].as_str().unwrap_or("act");
    Some(match action {
        "shell" | "bash" => RequestKind::Command {
            id, command: resources.join("\n"), words: resources.iter().flat_map(|command| agent_words(command)).collect(), suggestion: Vec::new(), session_prefixes: false,
            allow_rules: Some(false), powershell: cfg!(windows),
        },
        "edit" => {
            let file = &request["metadata"]["files"][0];
            let path = file["file"].as_str().or(resources.first().copied()).unwrap_or_default();
            let targets = request["metadata"]["files"].as_array().into_iter().flatten().map(|file| &file["file"])
                .chain(request["resources"].as_array().into_iter().flatten())
                .map(|path| path.as_str().unwrap_or_default().to_owned()).collect();
            RequestKind::Edit { id, path: relative(cwd, path), diff: file["patch"].as_str().map(hunks).unwrap_or_default(), targets }
        }
        _ => {
            let detail = request["message"].as_str().into_iter().chain(resources).collect::<Vec<_>>().join("\n");
            RequestKind::Other { id, title: format!("OpenCode asks permission for {action}"), detail }
        }
    })
}

fn shown(form: &Value) -> impl Iterator<Item = &Value> {
    form["fields"].as_array().into_iter().flatten().filter(|field| field["hidden"] != true)
}

fn choices(field: &Value) -> Vec<ChoiceDescription> {
    let labels: Vec<&str> = match field["type"].as_str() {
        Some("boolean") => vec!["Yes", "No"],
        Some("external") => vec!["Done"],
        _ => field["options"].as_array().into_iter().flatten().filter_map(|option| option["label"].as_str()).collect(),
    };
    labels.into_iter().map(|label| ChoiceDescription { id: String::new(), recommended: false, image: None, label: label.to_owned(), description: String::new(), preview: None }).collect()
}

/// The question card for a `Form.Info`, one question per field it shows.
pub(super) fn form(form: &Value) -> Option<RequestKind> {
    let id = form["id"].as_str()?.to_owned();
    let title = form["title"].as_str().unwrap_or_default();
    let fields: Vec<&Value> = shown(form).collect();
    let questions = fields.iter().map(|field| {
        let key = field["key"].as_str().unwrap_or_default();
        let label = field["title"].as_str().filter(|label| !label.is_empty()).unwrap_or(key);
        let question = match (field["type"].as_str(), field["url"].as_str()) {
            // OpenCode collects an external field at its URL, so the card only says where.
            (Some("external"), Some(url)) => format!("{label}: open {url} and finish there."),
            _ if fields.len() == 1 && !title.is_empty() => title.to_owned(),
            _ => label.to_owned(),
        };
        let header = if fields.len() == 1 && !title.is_empty() && question != title { title } else { label };
        Question {
            id: key.to_owned(), header: header.to_owned(), question, options: choices(field), multi_select: field["type"] == "multiselect", answer_type: None, image: None,
        }
    }).collect();
    Some(RequestKind::Question { id, questions })
}

/// OpenCode's answer to a form from the user's answer to each question its card asked, falling back to each field's
/// default. An answer OpenCode can't take as the field's type goes as typed, so OpenCode's refusal says why.
pub(super) fn answer(form: &Value, answers: &[Vec<String>]) -> Value {
    let mut answer = Map::new();
    for (field, given) in shown(form).zip(answers.iter().map(Some).chain(std::iter::repeat(None))) {
        let Some(key) = field["key"].as_str() else { continue };
        let options = field["options"].as_array().map(Vec::as_slice).unwrap_or_default();
        let value_of = |label: &str| {
            options.iter().find(|option| option["label"] == label).and_then(|option| option["value"].as_str()).unwrap_or(label).to_owned()
        };
        let given: Vec<&str> = given.into_iter().flatten().map(|text| text.trim()).filter(|text| !text.is_empty()).collect();
        let first = given.first().copied();
        let value = match field["type"].as_str() {
            Some("external") => None,
            Some("multiselect") => (!given.is_empty()).then(|| json!(given.iter().map(|label| value_of(label)).collect::<Vec<_>>())),
            Some("boolean") => first.map(|text| match text.to_lowercase().as_str() {
                "yes" | "y" | "true" => json!(true),
                "no" | "n" | "false" => json!(false),
                _ => json!(text),
            }),
            Some("number") => first.map(|text| text.parse::<f64>().map_or_else(|_| json!(text), |number| json!(number))),
            Some("integer") => first.map(|text| text.parse::<i64>().map_or_else(|_| json!(text), |number| json!(number))),
            _ => first.map(|text| json!(value_of(text))),
        };
        if let Some(value) = value.or_else(|| Some(field["default"].clone()).filter(|default| !default.is_null())) {
            answer.insert(key.to_owned(), value);
        }
    }
    for field in form["fields"].as_array().into_iter().flatten().filter(|field| field["hidden"] == true) {
        if let Some(key) = field["key"].as_str() && !field["default"].is_null() { answer.insert(key.to_owned(), field["default"].clone()); }
    }
    let applies = |field: &Value, answer: &Map<String, Value>| field["when"].as_array().into_iter().flatten().all(|when| {
        let same = when["key"].as_str().and_then(|key| answer.get(key)) == Some(&when["value"]);
        if when["op"] == "neq" { !same } else { same }
    });
    let skipped: Vec<String> = form["fields"].as_array().into_iter().flatten()
        .filter(|field| !applies(field, &answer)).filter_map(|field| field["key"].as_str().map(str::to_owned)).collect();
    for key in skipped { answer.remove(&key); }
    Value::Object(answer)
}

