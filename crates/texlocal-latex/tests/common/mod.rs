#![allow(dead_code)]

use std::sync::Arc;

use serde::Serialize;
use serde_json::{Value, json};
use texlocal_latex::facts::Facts;
use texlocal_latex::project::Scan;
use texlocal_latex::syntax::{Installed, Source, SourceDocument, TextEdit};
use texlocal_latex::{file_kind, is_source};

/// A document asked as the app asks one.
pub trait Asked {
    fn ask(&mut self, call: &str, args: Value) -> Value;
    /// A call's answer once the document has the edits it asks for.
    fn make(&mut self, call: &str, args: Value) -> Value;
}

impl Asked for SourceDocument {
    fn ask(&mut self, call: &str, args: Value) -> Value {
        Source::call(self, call, args).expect(call)
    }

    fn make(&mut self, call: &str, args: Value) -> Value {
        let answer = self.ask(call, args);
        for edit in edits(call, &answer).iter().rev() {
            apply(self, edit);
        }
        answer
    }
}

/// The edits an answer asks for, which the editor makes back to front.
pub fn edits(call: &str, answer: &Value) -> Vec<Value> {
    let edits = match call {
        "ToggleComment" => answer,
        _ if answer["edit"].is_object() => return vec![answer["edit"].clone()],
        _ => &answer["edits"],
    };
    edits.as_array().cloned().unwrap_or_default()
}

/// A call's answer for a document of `text`.
pub fn ask(text: &str, call: &str, args: Value) -> Value {
    SourceDocument::new(text).ask(call, args)
}

/// The same, and the text once the edits it asks for are made.
pub fn made(text: &str, call: &str, args: Value) -> (Value, String) {
    let mut doc = SourceDocument::new(text);
    (doc.make(call, args), doc.text())
}

pub fn range(start: impl Serialize, length: impl Serialize) -> Value {
    json!({ "start": start, "length": length })
}

pub fn caret(at: u32) -> Value {
    range(at, 0)
}

pub fn apply(doc: &mut SourceDocument, edit: &Value) -> Vec<TextEdit> {
    let start = edit["start"].as_u64().unwrap() as u32;
    let length = edit["length"].as_u64().unwrap() as u32;
    doc.apply_edit(start, length, edit["text"].as_str().unwrap(), None, false)
}

pub fn scan(files: &[(&str, &str)], installed: Installed) -> Scan {
    let read = |&(name, text): &(&str, &str)| {
        let facts = Facts::read(text, file_kind(name));
        (name.to_owned(), Arc::new(facts))
    };
    let names = files.iter().map(|(name, _)| (*name).to_owned()).collect();
    // As the core reads a project: every file is named, and only the sources have facts.
    let sources = files.iter().filter(|(name, _)| is_source(name));
    Scan::new(sources.map(read).collect(), names, Arc::new(installed))
}
