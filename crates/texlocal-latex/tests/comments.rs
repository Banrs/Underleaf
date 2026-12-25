mod common;

use common::{Asked, caret, made, scan};
use serde_json::{Value, json};
use texlocal_latex::facts::Place;
use texlocal_latex::project::{self, Loading, loading};
use texlocal_latex::syntax::comments::{
    self, Entry, EntryKind, TODONOTES, Thread, todonotes, without_threads,
};
use texlocal_latex::syntax::{Installed, SourceDocument, Text};

fn threads(text: &str) -> Vec<Thread> {
    comments::threads(&Text::new(text))
}

/// An entry by `Ada, 2026-12-10` or by nobody.
fn entry(kind: EntryKind, by: &str, text: &str) -> Entry {
    let (author, date) = by.split_once(", ").unzip();
    Entry {
        kind,
        author: author.map(str::to_owned),
        date: date.map(str::to_owned),
        text: text.to_owned(),
    }
}

/// The arguments of a call that writes a comment by someone.
fn said(line: u32, author: &str, text: &str) -> Value {
    json!({ "line": line, "author": author, "date": "2026-12-10", "text": text, "selections": [caret(20)] })
}

#[test]
fn a_note_and_its_replies_are_one_thread_about_the_line_under_them() {
    let text = "Intro.\n\
                % NOTE(Ada, 2026-12-10): Is this the right citation?\n\
                % REPLY(Ben, 2026-12-11): Yes, see page 4.\n\
                The paragraph starts here.\n";
    let question = "Is this the right citation?";
    let thread = Thread {
        line: 2,
        lines: 2,
        anchor: 4,
        about: "The paragraph starts here.".into(),
        entries: vec![
            entry(EntryKind::Note, "Ada, 2026-12-10", question),
            entry(EntryKind::Reply, "Ben, 2026-12-11", "Yes, see page 4."),
        ],
    };
    assert_eq!(threads(text), [thread]);
}

#[test]
fn todo_and_fixme_lines_are_threads_without_an_author() {
    let text = "% TODO: check this\n%TODO check that\n  % FIXME: and this\n% TODO\n% todo: not this\n% TODOS: nor this\nx";
    let read: Vec<(u32, Entry)> = (threads(text).into_iter())
        .map(|thread| (thread.line, thread.entries[0].clone()))
        .collect();
    let said = [
        (1, "check this"),
        (2, "check that"),
        (3, "and this"),
        (4, ""),
    ];
    let todo = |(line, text)| (line, entry(EntryKind::Todo, "", text));
    assert_eq!(read, said.map(todo));
}

#[test]
fn reading_is_strict_about_the_form_and_forgiving_about_spaces() {
    let read = |line: &str| {
        let threads = threads(&format!("{line}\nx"));
        threads.first().map(|thread| thread.entries[0].clone())
    };
    let ada = Some(entry(EntryKind::Note, "Ada, 2026-12-10", "Hi"));
    assert_eq!(read("%NOTE(Ada,2026-12-10):Hi"), ada);
    assert_eq!(read("\t%   NOTE(  Ada ,  2026-12-10  ) :  Hi  "), ada);
    for not in [
        "% NOTE (Ada, 2026-12-10): Hi",
        "% note(Ada, 2026-12-10): Hi",
        "% NOTE(Ada, 10 December): Hi",
        "% NOTE(Ada, 2026-12-10) Hi",
        "% NOTE(Ada): Hi",
        "x % NOTE(Ada, 2026-12-10): Hi",
        "\\% NOTE(Ada, 2026-12-10): Hi",
    ] {
        assert_eq!(read(not), None, "{not}");
    }
}

#[test]
fn a_comment_in_verbatim_is_not_a_thread() {
    let text = "\\begin{verbatim}\n% TODO: code\n\\end{verbatim}\n\\verb|% TODO: x|\n";
    assert_eq!(threads(text), []);
}

#[test]
fn adding_a_note_where_percent_is_literal_leaves_the_document_alone() {
    for source in [
        "\\begin{verbatim}\nshown in the PDF\n\\end{verbatim}",
        "\\begin{verbatim}\n",
        "\\url{https://example.org/\npath}",
    ] {
        let text = Text::new(source);
        let add = |line, body| comments::add(&text, line, "Ada", "2026-12-10", body);
        assert_eq!(add(2, "private"), None);
        assert!(add(1, "before").is_some());
    }
}

#[test]
fn a_bad_date_cannot_break_a_note_or_reply_out_of_its_comment() {
    let text = Text::new("% TODO: check\nPara");
    for date in ["December", "2026-12-10): text", "2026-12-10\nvisible"] {
        assert_eq!(comments::add(&text, 1, "Ada", date, "why?"), None);
        assert_eq!(comments::reply(&text, 1, "Ada", date, "why?"), None);
    }
}

#[test]
fn a_reply_with_no_note_above_is_a_thread_of_its_own_and_threads_above_one_another_share_an_anchor()
{
    let text =
        "% REPLY(Ben, 2026-12-11): Orphan\n% NOTE(Ada, 2026-12-10): One\n% TODO: Two\nPara\n";
    assert_eq!(placed(text), [(1, 1, 4), (2, 1, 4), (3, 1, 4)]);
    assert!(threads(text).iter().all(|thread| thread.about == "Para"));
}

/// The line, the number of lines and the anchor of each of a text's threads.
fn placed(text: &str) -> Vec<(u32, u32, u32)> {
    let threads = threads(text).into_iter();
    threads.map(|t| (t.line, t.lines, t.anchor)).collect()
}

#[test]
fn a_thread_at_the_end_of_a_file_is_about_its_end() {
    for text in ["x\n% TODO: last", "x\n% TODO: last\n"] {
        let thread = &threads(text)[0];
        assert_eq!((thread.line, thread.anchor, &*thread.about), (2, 3, ""));
    }
}

#[test]
fn crlf_lines_and_non_ascii_names_are_read() {
    let text =
        "% NOTE(Zoë Ólafsdóttir, 2026-12-10): Ça va ?\r\n% REPLY(李, 2026-12-11): 好\r\nPara\r\n";
    let thread = &threads(text)[0];
    assert_eq!((thread.lines, thread.anchor), (2, 3));
    assert_eq!(thread.about, "Para");
    assert_eq!(thread.entries[0].author.as_deref(), Some("Zoë Ólafsdóttir"));
    assert_eq!(thread.entries[0].text, "Ça va ?");
    assert_eq!(thread.entries[1].author.as_deref(), Some("李"));
}

#[test]
fn a_comment_is_added_above_a_line_at_its_indentation_and_read_back() {
    let mut doc = SourceDocument::new("\\begin{itemize}\n  \\item One\n\\end{itemize}\n");
    let args = said(2, "Ada, Lovelace (UCL)", "Is this\nright?");
    let change = doc.make("AddComment", args);
    let note = "  % NOTE(Ada Lovelace (UCL, 2026-12-10): Is this right?\n";
    let noted = format!("\\begin{{itemize}}\n{note}  \\item One\n\\end{{itemize}}\n");
    assert_eq!(doc.text(), noted);
    assert_eq!(change["selections"][0]["start"], 20 + note.len());
    let read = doc.ask("Threads", json!({}));
    assert_eq!(read[0]["entries"][0]["author"], "Ada Lovelace (UCL");
    assert_eq!(read[0]["anchor"], 3);
    assert_eq!(read[0]["about"], "\\item One");
}

#[test]
fn a_reply_goes_under_the_thread_and_resolving_restores_the_text_exactly() {
    for text in ["First.\nPara.\n", "First.\r\nPara.\r\n", "Para."] {
        let line = if text.starts_with("Para") { 1 } else { 2 };
        let mut doc = SourceDocument::new(text);
        doc.make("AddComment", said(line, "Ada", "Why?"));
        doc.make("ReplyComment", said(line, "Ben", "Because."));
        doc.make("ReplyComment", said(line, "Ada", "Thanks."));
        let thread = &threads(&doc.text())[0];
        assert_eq!((thread.line, thread.lines), (line, 3));
        let texts: Vec<&str> = thread.entries.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["Why?", "Because.", "Thanks."]);
        assert!(!text.contains('\r') || !doc.text().replace("\r\n", "").contains('\n'));
        let args = json!({ "line": line + 1, "selections": [] });
        doc.make("ResolveComment", args);
        assert_eq!(doc.text(), text);
    }
}

#[test]
fn a_todo_line_is_replied_to_without_being_rewritten() {
    let args = said(1, "Ben", "Done");
    let (_, text) = made("% TODO: tighten\nPara\n", "ReplyComment", args);
    let replied = "% TODO: tighten\n% REPLY(Ben, 2026-12-10): Done\nPara\n";
    assert_eq!(text, replied);
}

#[test]
fn adding_inside_a_thread_starts_a_new_one_above_it() {
    let text = "% NOTE(Ada, 2026-12-10): One\n% REPLY(Ben, 2026-12-10): Two\nPara\n";
    let (_, text) = made(text, "AddComment", said(2, "Cy", "New"));
    assert_eq!(placed(&text), [(1, 1, 4), (2, 2, 4)]);
}

#[test]
fn a_line_with_no_thread_or_past_the_end_changes_nothing() {
    let mut doc = SourceDocument::new("Para\n");
    for (call, line) in [
        ("ReplyComment", 1),
        ("ResolveComment", 1),
        ("AddComment", 3),
        ("AddComment", 0),
    ] {
        let args = match call {
            "ResolveComment" => json!({ "line": line, "selections": [] }),
            _ => said(line, "A", "x"),
        };
        assert_eq!(doc.ask(call, args), Value::Null, "{call} {line}");
    }
    assert_eq!(todonotes("Para\n", 1), None);
}

#[test]
fn a_thread_becomes_todonotes_with_its_authors_and_escaped_text() {
    let text = "Intro.\n  % NOTE(Ada, 2026-12-10): 50% of $x_1$?\n  % REPLY(Ben, 2026-12-11): Yes.\n  % TODO: cite\n  Para\n";
    let notes = "  \\todo[author={Ada}]{50\\% of \\$x\\_1\\$?}%\n  \\todo[author={Ben}]{Yes.}%";
    let place = Place {
        line: 2,
        column: 0,
        length: "  % NOTE(Ada, 2026-12-10): 50% of $x_1$?\n  % REPLY(Ben, 2026-12-11): Yes.".len()
            as u32,
    };
    assert_eq!(todonotes(text, 3), Some((place, notes.to_owned())));
}

#[test]
fn a_package_goes_in_the_preamble_of_the_document_a_file_is_part_of_unless_it_loads_it() {
    let loaded = |files: &[(&str, &str)], main, file| {
        let read = scan(files, Installed::default());
        loading(&read, main, file, TODONOTES)
    };
    let add_to = |file: &str| Loading::AddTo(file.to_owned());
    let main = "\\documentclass{article}\n\\begin{document}\n\\input{ch}\n\\end{document}\n";
    let alone = "\\documentclass{article}\n\\begin{document}\nA letter.\n\\end{document}\n";
    let files = [
        ("main.tex", main),
        ("ch.tex", "Text.\n"),
        ("letter.tex", alone),
        ("notes.tex", "Loose.\n"),
    ];
    let of = |file| loaded(&files, Some("main.tex"), file);
    assert_eq!(of("ch.tex"), add_to("main.tex"));
    assert_eq!(of("letter.tex"), add_to("letter.tex"));
    assert_eq!(of("notes.tex"), Loading::NoPreamble);
    assert_eq!(loaded(&files, None, "ch.tex"), Loading::NoPreamble);

    let main = "\\input{preamble}\n\\begin{document}\n\\input{ch}\n\\end{document}\n";
    for (package, expected) in [
        ("{amsmath}", add_to("preamble.tex")),
        ("[obeyFinal]{todonotes}", Loading::Loaded),
    ] {
        let preamble = format!("\\documentclass{{article}}\n\\usepackage{package}\n");
        let files = [
            ("main.tex", main),
            ("preamble.tex", &preamble),
            ("ch.tex", "Text.\n"),
        ];
        assert_eq!(loaded(&files, Some("main.tex"), "ch.tex"), expected);
    }
}

#[test]
fn a_files_facts_hold_its_threads_and_the_project_lists_files_with_any() {
    let files = [("a.tex", "% TODO: a\nx"), ("b.tex", "% just a comment\nx")];
    let listed = project::threads(&scan(&files, Installed::default()).facts);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].file, "a.tex");
    assert_eq!(listed[0].threads[0].anchor, 2);
}

#[test]
fn without_threads_leaves_no_trace_of_them_and_keeps_other_comments() {
    let text = "% NOTE(Ada, 2026-12-10): x\n% REPLY(Ben, 2026-12-11): y\nPara % TODO: inline stays\n% plain\n% TODO: end";
    let expected = Some("Para % TODO: inline stays\n% plain");
    assert_eq!(without_threads(text).as_deref(), expected);
    assert_eq!(without_threads("% plain\nx"), None);
    let source = "% TODO: first\r\nα\r\n% TODO: middle\r\n📖\r\n% TODO: last\r\n% FIXME: end";
    assert_eq!(without_threads(source).as_deref(), Some("α\r\n📖"));
    assert_eq!(without_threads("% TODO\n% FIXME").as_deref(), Some(""));
}
