mod common;

use common::{apply, caret, run, scan};
use serde_json::{Value, json};
use texlocal_latex::facts::Facts;
use texlocal_latex::file_kind;
use texlocal_latex::syntax::{Installed, Source, SourceDocument, SymbolKind, Syntax, usages};
use texlocal_latex::utf16;

fn free(command: &str, args: Value) -> Value {
    Syntax::call(command, args).expect(command)
}

#[test]
fn toggling_a_comment_adds_and_removes_it() {
    let mut doc = SourceDocument::new("text");
    let added = run(
        &mut doc,
        "ToggleComment",
        json!({ "selections": [caret(0)] }),
    );
    apply(&mut doc, &added[0]);
    assert_eq!(doc.text(), "% text");
    let removed = run(
        &mut doc,
        "ToggleComment",
        json!({ "selections": [caret(3)] }),
    );
    for edit in removed.as_array().unwrap() {
        apply(&mut doc, edit);
    }
    assert_eq!(doc.text(), "text");
}

#[test]
fn a_heading_changes_level_or_becomes_text() {
    let mut doc = SourceDocument::new("\\section{Intro}");
    let deeper = run(
        &mut doc,
        "SetHeading",
        json!({ "caret": 3, "command": "subsection" }),
    );
    assert_eq!(deeper["edit"]["text"], "\\subsection{Intro}");
    let plain = run(&mut doc, "SetHeading", json!({ "caret": 3, "command": "" }));
    assert_eq!(plain["edit"]["text"], "Intro");
}

#[test]
fn an_escaped_backslash_does_not_start_a_heading() {
    let mut doc = SourceDocument::new(r"\\section{Intro}");
    let plain = run(&mut doc, "SetHeading", json!({ "caret": 3, "command": "" }));
    assert_eq!(plain["edit"]["text"], r"\\section{Intro}");
}

#[test]
fn typing_an_opener_inserts_its_closer() {
    for (typed, inserted) in [("$", "$$"), ("{", "{}"), ("(", "()")] {
        let mut doc = SourceDocument::new("a b");
        let answer = run(
            &mut doc,
            "TypeText",
            json!({ "selection": caret(1), "text": typed, "autoPair": true }),
        );
        assert_eq!(answer["edit"]["text"], inserted, "{typed}");
        assert_eq!(answer["selection"], caret(2), "{typed}");
    }
}

#[test]
fn selection_wrapping_keeps_escaped_delimiters_balanced() {
    for (typed, close) in [("(", ")"), ("[", "]"), ("{", "}")] {
        for prefix in [r"\", r"\\"] {
            let start = prefix.len() as u32;
            let slash = if start % 2 == 1 { "\\" } else { "" };
            let mut doc = SourceDocument::new(&format!("{prefix}alpha"));
            let wrapped = run(
                &mut doc,
                "TypeText",
                json!({ "selection": { "start": start, "length": 5 }, "text": typed, "autoPair": true }),
            );
            apply(&mut doc, &wrapped["edit"]);
            assert_eq!(doc.text(), format!("{prefix}{typed}alpha{slash}{close}"));
            assert_eq!(
                wrapped["selection"],
                json!({ "start": start + 1, "length": 5 })
            );
            let over = run(
                &mut doc,
                "TypeText",
                json!({ "selection": caret(start + 6), "text": close, "autoPair": true }),
            );
            assert!(over["edit"].is_null());
            assert_eq!(over["selection"], caret(start + 7 + slash.len() as u32));
            assert_eq!(over["completions"], "close");
        }
    }
}

#[test]
fn typing_over_an_inserted_closer_closes_the_completions() {
    let mut doc = SourceDocument::new("\\ref");
    let typed = run(
        &mut doc,
        "TypeText",
        json!({ "selection": caret(4), "text": "{", "autoPair": true }),
    );
    apply(&mut doc, &typed["edit"]);
    let over = run(
        &mut doc,
        "TypeText",
        json!({ "selection": caret(5), "text": "}", "autoPair": true }),
    );
    assert_eq!(over["selection"], caret(6));
    assert_eq!(over["completions"], "close");
}

#[test]
fn deleting_an_inserted_opener_deletes_its_closer() {
    let mut doc = SourceDocument::new("a");
    let typed = run(
        &mut doc,
        "TypeText",
        json!({ "selection": caret(1), "text": "{", "autoPair": true }),
    );
    apply(&mut doc, &typed["edit"]);
    let deleted = run(
        &mut doc,
        "DeleteBackward",
        json!({ "selection": caret(2), "autoPair": true }),
    );
    apply(&mut doc, &deleted["edit"]);
    assert_eq!(doc.text(), "a");
}

#[test]
fn return_after_begin_closes_the_environment() {
    let mut doc = SourceDocument::new("\\begin{itemize}");
    let answer = run(&mut doc, "InsertNewline", json!({ "selection": caret(15) }));
    apply(&mut doc, &answer["edit"]);
    assert!(doc.text().ends_with("\n\\end{itemize}"), "{}", doc.text());
}

#[test]
fn return_after_a_begin_inside_one_of_its_name_leaves_the_outer_its_end() {
    let list =
        |inner: &str| format!("\\begin{{itemize}}\n\\begin{{itemize}}{inner}\n\\end{{itemize}}\n");
    let inserted = |text: &str| {
        let mut doc = SourceDocument::new(text);
        let answer = run(&mut doc, "InsertNewline", json!({ "selection": caret(31) }));
        answer["edit"]["text"].clone()
    };
    assert_eq!(inserted(&list("")), "\n  \n\\end{itemize}");
    let document = format!("{}\\end{{document}}", list(""));
    assert_eq!(inserted(&document), "\n  \n\\end{itemize}");
    assert_eq!(inserted(&list("\n\\end{itemize}")), "\n  ");
}

#[test]
fn return_after_begin_keeps_an_existing_end_beyond_the_mirroring_limit() {
    let text = format!(
        "\\begin{{itemize}}\n{}\\end{{itemize}}",
        "word ".repeat(6000)
    );
    let mut doc = SourceDocument::new(&text);
    let answer = run(&mut doc, "InsertNewline", json!({ "selection": caret(15) }));
    assert_eq!(answer["edit"]["text"], "\n  ");
}

#[test]
fn return_after_an_item_starts_another() {
    let mut doc = SourceDocument::new("\\begin{itemize}\n\\item one");
    let answer = run(&mut doc, "InsertNewline", json!({ "selection": caret(25) }));
    assert_eq!(answer["edit"]["text"], "\n\\item ");
}

#[test]
fn the_maths_under_the_caret_is_found() {
    let mut doc = SourceDocument::new("Some $x^2$ text");
    let answer = run(&mut doc, "MathAt", json!({ "caret": 7 }));
    assert_eq!(
        answer,
        json!({ "start": 5, "tex": "x^2", "display": false })
    );
    assert_eq!(run(&mut doc, "MathAt", json!({ "caret": 12 })), Value::Null);
}

#[test]
fn bold_wraps_a_selection_and_reports_how_to_take_it_off() {
    let mut doc = SourceDocument::new("bold word");
    let wrapped = run(
        &mut doc,
        "ToggleStyle",
        json!({ "selections": [{ "start": 0, "length": 4 }], "style": "bold" }),
    );
    apply(&mut doc, &wrapped["edits"][0]);
    assert_eq!(doc.text(), "\\textbf{bold} word");
    let styles = run(
        &mut doc,
        "StylesAt",
        json!({ "selection": { "start": 9, "length": 2 } }),
    );
    assert!(styles["bold"].is_array());
    assert!(styles["italic"].is_null());
}

#[test]
fn every_selection_is_wrapped_and_one_already_styled_has_its_style_taken_off() {
    let selections = json!([{ "start": 8, "length": 4 }, { "start": 14, "length": 4 }]);
    let placed = json!([{ "start": 0, "length": 4 }, { "start": 13, "length": 4 }]);
    let toggled = bold("\\textbf{bold} word", selections);
    assert_eq!(toggled, ("bold \\textbf{word}".into(), placed));
    let mut doc = SourceDocument::new("one two");
    let selections = json!([{ "start": 0, "length": 3 }, { "start": 4, "length": 3 }]);
    let args = json!({ "selections": selections, "template": "$$0$" });
    let wrapped = run(&mut doc, "Wrap", args);
    for edit in wrapped["edits"].as_array().unwrap().iter().rev() {
        apply(&mut doc, edit);
    }
    assert_eq!(doc.text(), "$one$ $two$");
    let placed = json!([{ "start": 1, "length": 3 }, { "start": 7, "length": 3 }]);
    assert_eq!(wrapped["selections"], placed);
}

/// The text once Bold's edits are made back to front, as the app makes them, and the selections it answers.
fn bold(text: &str, selections: Value) -> (String, Value) {
    let mut doc = SourceDocument::new(text);
    let args = json!({ "selections": selections, "style": "bold" });
    let toggled = run(&mut doc, "ToggleStyle", args);
    for edit in toggled["edits"].as_array().unwrap().iter().rev() {
        apply(&mut doc, edit);
    }
    (doc.text(), toggled["selections"].clone())
}

#[test]
fn bold_on_or_off_leaves_each_selection_over_what_it_held() {
    let text = "a \\textbf{x} b";
    let off = |selected: Value| ("a x b".to_owned(), json!([selected]));
    let group = json!([{ "start": 2, "length": 10 }]);
    assert_eq!(bold(text, group), off(json!({ "start": 2, "length": 1 })));
    assert_eq!(bold(text, json!([caret(11)])), off(caret(3)));
    let (wrapped, selections) = bold(text, json!([{ "start": 0, "length": 14 }]));
    assert_eq!(wrapped, "\\textbf{a \\textbf{x} b}");
    assert_eq!(selections, json!([{ "start": 8, "length": 14 }]));
}

#[test]
fn a_style_stays_where_a_wrap_takes_in_its_command_and_a_wrap_just_before_it_is_kept() {
    let crossing = json!([{ "start": 0, "length": 16 }, { "start": 17, "length": 1 }]);
    let (text, selections) = bold("plain \\textbf{bold}", crossing);
    assert_eq!(text, "\\textbf{plain \\textbf{bo}ld}");
    let placed = json!([{ "start": 8, "length": 16 }, { "start": 26, "length": 1 }]);
    assert_eq!(selections, placed);
    let before = json!([caret(2), { "start": 11, "length": 1 }]);
    let (text, selections) = bold("a \\textbf{bold}", before);
    assert_eq!(text, "a \\textbf{}bold");
    assert_eq!(selections, json!([caret(10), { "start": 12, "length": 1 }]));
}

#[test]
fn a_brace_finds_its_partner() {
    let mut doc = SourceDocument::new("\\textbf{a{b}c}");
    assert_eq!(run(&mut doc, "Partner", json!({ "at": 7 })), 13);
}

#[test]
fn lines_move_duplicate_and_delete() {
    let mut doc = SourceDocument::new("one\ntwo");
    let moved = run(
        &mut doc,
        "MoveLines",
        json!({ "selections": [caret(5)], "up": true }),
    );
    assert_eq!(moved["edits"][0]["text"], "two\none");
    let line = json!({ "start": 0, "length": 4 });
    let down = run(
        &mut doc,
        "MoveLines",
        json!({ "selections": [line], "up": false }),
    );
    assert_eq!(down["edits"][0]["text"], "two\none");
    assert_eq!(down["selections"], json!([{ "start": 4, "length": 3 }]));
    let duplicated = run(
        &mut doc,
        "DuplicateLines",
        json!({ "selections": [caret(0)] }),
    );
    apply(&mut doc, &duplicated["edits"][0]);
    assert_eq!(doc.text(), "one\none\ntwo");
    let deleted = run(&mut doc, "DeleteLines", json!({ "selections": [caret(0)] }));
    apply(&mut doc, &deleted["edits"][0]);
    assert_eq!(doc.text(), "one\ntwo");
}

#[test]
fn deleting_the_last_line_of_text_leaves_the_line_break_that_ends_the_one_above() {
    for (text, at, left, caret_at) in [
        ("one\ntwo\n", 5, "one\n", 4),
        ("one\ntwo", 5, "one", 3),
        ("one\n", 4, "one", 3),
        ("one\n", 0, "", 0),
    ] {
        let mut doc = SourceDocument::new(text);
        let args = json!({ "selections": [caret(at)] });
        let deleted = run(&mut doc, "DeleteLines", args);
        apply(&mut doc, &deleted["edits"][0]);
        assert_eq!(doc.text(), left, "{text:?} at {at}");
        assert_eq!(deleted["selections"], json!([caret(caret_at)]));
    }
}

#[test]
fn a_caret_inside_a_crlf_moved_to_the_last_line_stays_inside_the_text() {
    let mut doc = SourceDocument::new("one\r\ntwo");
    let moved = run(
        &mut doc,
        "MoveLines",
        json!({ "selections": [caret(4)], "up": false }),
    );
    assert_eq!(moved["edits"][0]["text"], "two\r\none");
    assert_eq!(moved["selections"], json!([caret(8)]));
    let copy = run(
        &mut doc,
        "DuplicateLines",
        json!({ "selections": [caret(8)] }),
    );
    assert_eq!(copy["edits"][0]["text"], "two\r\n");
}

#[test]
fn tab_indents_and_shift_tab_outdents_every_selected_line() {
    for (text, step, tabbed) in [("a\nb", 1, "  a\n  b"), ("    a\n\tb", -1, "  a\n  b")] {
        let mut doc = SourceDocument::new(text);
        let selection = json!({ "start": 0, "length": text.len() });
        let args = json!({ "selections": [selection], "step": step });
        let answer = run(&mut doc, "InsertTab", args);
        for edit in answer["edits"].as_array().unwrap().iter().rev() {
            apply(&mut doc, edit);
        }
        assert_eq!(doc.text(), tabbed, "step {step}");
    }
}

#[test]
fn a_selection_is_a_commands_name_after_a_backslash_that_is_not_escaped() {
    let mut doc = SourceDocument::new("\\section{a} \\\\word");
    let mut selects = |start: u32, length: u32| {
        let selection = json!({ "start": start, "length": length });
        run(
            &mut doc,
            "SelectsCommand",
            json!({ "selection": selection }),
        )
    };
    assert_eq!(selects(1, 7), true);
    assert_eq!(selects(0, 1), true);
    assert_eq!(selects(9, 1), false);
    assert_eq!(selects(14, 4), false);
}

#[test]
fn a_section_folds_to_the_next_heading() {
    let mut doc = SourceDocument::new("\\section{A}\ntext\n\\section{B}\nmore\n");
    assert_eq!(
        run(&mut doc, "Folds", json!({})),
        json!([{ "line": 1, "end": 2, "hidden": { "start": 12, "length": 5 } }, { "line": 3, "end": 4, "hidden": { "start": 29, "length": 5 } }])
    );
}

#[test]
fn a_heading_folds_when_its_argument_starts_on_the_next_line() {
    let text = "\\section\n{Title}\nbody";
    let found = scan(&[("main.tex", text)], Installed::default());
    let outline = texlocal_latex::project::analyze(&found, Some("main.tex"), None).outline;
    assert_eq!((outline[0].title.as_str(), outline[0].line), ("Title", 1));
    let mut doc = SourceDocument::new(text);
    assert_eq!(
        run(&mut doc, "Folds", json!({})),
        json!([{ "line": 1, "end": 3, "hidden": { "start": 9, "length": 12 } }])
    );
}

#[test]
fn a_reference_leads_to_its_label_once_a_scan_has_read_it() {
    let text = "\\label{a} \\ref{a}";
    let mut doc = SourceDocument::named(text, "main.tex");
    let at = json!({ "at": 15 });
    assert_eq!(run(&mut doc, "DefinitionAt", at.clone()), Value::Null);
    doc.set_symbols(scan(&[("main.tex", text)], Installed::default()).symbols);
    let answer = run(&mut doc, "DefinitionAt", at);
    assert_eq!(answer["places"][0]["column"], 7);
}

#[test]
fn a_bibtex_cross_reference_after_a_blank_line_leads_to_its_parent() {
    let text = "@book{child,
  title={Child},

  crossref={parent}
}

@book{parent, title={Parent}}";
    let path = "refs.bib";
    let mut doc = SourceDocument::named(text, path);
    doc.set_symbols(scan(&[(path, text)], Installed::default()).symbols);
    let answer = run(
        &mut doc,
        "DefinitionAt",
        json!({ "at": text.find("parent").unwrap() + 1 }),
    );
    assert_eq!(
        answer["places"],
        json!([{ "file": path, "line": 7, "column": 6, "length": 6 }])
    );
}

#[test]
fn citation_rename_ignores_crossref_text_inside_field_values() {
    for title in [
        "{É 😀 {A}, crossref=parent}",
        "\"É 😀 {A}, crossref=parent\"",
    ] {
        let text = format!(
            "@book{{parent,title={{Parent}}}}\n@book{{child,title={title},crossref={{parent}}}}"
        );
        let facts = Facts::read(&text, file_kind("refs.bib"));
        let places = usages(&facts, "refs.bib", SymbolKind::Citation, "parent", |_| None);
        assert_eq!(
            places
                .iter()
                .map(|place| (place.line, place.column, place.length))
                .collect::<Vec<_>>(),
            [(1, 6, 6), (2, 56, 6)],
            "{title}"
        );
    }
}

#[test]
fn the_symbol_under_the_caret_is_read_from_its_paragraph_alone() {
    let text = "Intro \\ref{one}.\n\n\\label{fig:a} see \\cite{knuth,\n  lamport} é\n\nPlain \\input{ch} text.";
    for text in [
        text,
        "\\begin{verbatim}\nx\n\n\\ref{y}\n\\end{verbatim}\n",
        "\\begin{comment}\nx\n\n\\ref{y}\n\\end{comment}\n",
        "\\begin{verbatim}\n\n\\ref{y}\n\\end{verbatim}\n\\ref{z}",
        "\\begin{verbatim}\n\n\\ref{y}\n\\end{verbatim}\\ref{z}",
        "\\begin{verbatim}\n\n\\ref{y}\\end{verbatim}\\ref{z}",
    ] {
        let mut doc = SourceDocument::named(text, "main.tex");
        let whole = Facts::read(text, file_kind("main.tex"));
        for at in 0..=text.encode_utf16().count() as u32 {
            let read = doc
                .symbol_in(&whole, 0, at)
                .map(|found| json!({ "kind": found.kind, "name": found.name }));
            let answer = run(&mut doc, "SymbolAt", json!({ "at": at }));
            assert_eq!(answer, read.unwrap_or_default(), "{text:?} at {at}");
        }
    }
    let mut doc = SourceDocument::named(text, "main.tex");
    let at = |find: &str| json!({ "at": text.find(find).unwrap() + 1 });
    let label = json!({ "kind": "label", "name": "fig:a" });
    assert_eq!(run(&mut doc, "SymbolAt", at("fig:a")), label);
    let lamport = json!({ "kind": "citation", "name": "lamport" });
    assert_eq!(run(&mut doc, "SymbolAt", at("lamport")), lamport);
    assert_eq!(run(&mut doc, "SymbolAt", at("Intro")), Value::Null);
    let key = |find: &str| json!({ "start": text.find(find).unwrap(), "length": find.len() });
    for find in ["one", "fig:a", "knuth", "lamport"] {
        assert_eq!(run(&mut doc, "ReferenceAt", at(find)), key(find), "{find}");
    }
    for find in ["Intro", "ref", "ch}"] {
        let reference = run(&mut doc, "ReferenceAt", at(find));
        assert_eq!(reference, Value::Null, "{find}");
    }
}

#[test]
fn a_key_joins_the_citation_the_caret_is_in_else_gets_its_own() {
    let cite = |before: &str, after: &str| {
        let mut doc = SourceDocument::new(&format!("{before}{after}"));
        let at = utf16::len(before) as u32;
        let cited = run(
            &mut doc,
            "Cite",
            json!({ "key": "k", "selection": caret(at) }),
        );
        let (past, text) = (
            cited["edit"]["start"].as_u64().unwrap() - u64::from(at),
            &cited["edit"]["text"],
        );
        assert_eq!(cited["edit"]["length"], 0);
        assert_eq!(
            cited["caret"],
            u64::from(at) + past + utf16::len(text.as_str().unwrap()) as u64
        );
        match past {
            0 => text.as_str().unwrap().to_owned(),
            past => format!("{past} {}", text.as_str().unwrap()),
        }
    };
    assert_eq!(cite("as shown ", ""), "\\cite{k}");
    assert_eq!(cite("as shown", "here"), "\\cite{k}");
    assert_eq!(cite("\\cite{", "}"), "k");
    assert_eq!(cite("\\citep[p.~3]{a", "}"), ",k");
    assert_eq!(cite("\\parencite{a, ", "}"), "k");
    assert_eq!(cite("\\textcite*{a,", "}"), "k");
    assert_eq!(cite("\\cite{a} and ", ""), "\\cite{k}");
    // Before a key, between two, inside one, and over lines.
    assert_eq!(cite("\\cite{", "old}"), "k,");
    assert_eq!(cite("\\cite{first,", "old}"), "k,");
    assert_eq!(cite("\\cite{first, ", " old}"), "k,");
    assert_eq!(cite("\\cite{fi", "rst,old}"), "3 ,k");
    assert_eq!(cite("\\cite{a,\n  ", "b}"), "k,");
    assert_eq!(cite("\\cite{a\n", "}"), ",k");
    assert_eq!(cite("\\cite{a,\n\n", ""), "\\cite{k}");
    // Only a citation's braces hold keys, and a line break's second backslash begins no command.
    assert_eq!(cite("\\emph{", "}"), "\\cite{k}");
    assert_eq!(cite("\\\\cite{", "}"), "\\cite{k}");
    let mut doc = SourceDocument::new("See \\cite{first,old}.");
    let selection = json!({ "start": 16, "length": 3 });
    let cited = run(
        &mut doc,
        "Cite",
        json!({ "key": "new", "selection": selection }),
    );
    let replaced = json!({ "start": 16, "length": 3, "text": "new" });
    assert_eq!((&cited["edit"], &cited["caret"]), (&replaced, &json!(19)));
}

#[test]
fn the_projects_symbols_reach_the_engine_as_data() {
    let files = [
        ("ch.tex", "\\label{sum} \\newcommand{\\R}{\\mathbb{R}}"),
        ("main.tex", "\\ref{sum} $\\R$"),
        ("refs.bib", "@book{knuth, title={TAOCP}}"),
    ];
    let symbols = scan(&files, Installed::default()).symbols;
    let mut doc = SourceDocument::named(files[1].1, "main.tex");
    doc.set_symbols(symbols);
    let answer = run(&mut doc, "DefinitionAt", json!({ "at": 6 }));
    assert_eq!(
        answer["places"],
        json!([{ "file": "ch.tex", "line": 1, "column": 7, "length": 3 }])
    );
    let math = run(&mut doc, "MathAt", json!({ "caret": 13 }));
    assert!(math["tex"].as_str().unwrap().starts_with("\\def\\R{"));
    doc.edit(0, 16, "\\cite{");
    let cited = run(
        &mut doc,
        "Complete",
        json!({ "caret": 6, "explicit": false }),
    );
    assert_eq!(cited["items"][0]["label"], "knuth");
}

#[test]
fn selections_move_with_the_edits_before_them() {
    let mut doc = SourceDocument::new("");
    let mapped = run(
        &mut doc,
        "MapSelections",
        json!({
            "edits": [{ "start": 0, "length": 1, "text": "abc" }, { "start": 4, "length": 2, "text": "" }],
            "selections": [caret(2), { "start": 3, "length": 4 }, caret(5), caret(8)],
        }),
    );
    assert_eq!(
        mapped,
        json!([caret(4), { "start": 5, "length": 2 }, caret(6), caret(8)])
    );
}

#[test]
fn unknown_commands_and_bad_arguments_are_refused() {
    let mut doc = SourceDocument::new("");
    assert!(Source::call(&mut doc, "NoSuchCommand", json!({})).is_err());
    assert!(Source::call(&mut doc, "Partner", json!({ "at": "x" })).is_err());
    assert!(Source::call(&mut doc, "Partner", json!({ "at": 0, "more": 1 })).is_err());
}

#[test]
fn maths_renders_as_svg_or_nothing() {
    let drawn = |tex: &str| {
        free(
            "RenderMath",
            json!({ "tex": tex, "display": false, "size": 13 }),
        )
    };
    for tex in [
        "x^2",
        r"\alpha + \text{é}",
        r"\ce{H2O}",
        r"\pu{12 kg}",
        r"x\tag*{A}",
        r"x\tag*{$x^2$}",
    ] {
        let image = drawn(tex);
        let svg = image["svg"].as_str().expect(tex);
        assert!(svg.starts_with("<svg") && svg.contains("<path"), "{tex}");
        assert!(!svg.contains("<text"), "{tex}");
        assert!(image["width"].as_f64().unwrap() > 0.0, "{tex}");
    }
    assert_eq!(drawn(r"x\tag*{A}"), drawn(r"x\tag*{\text{A}}"));
    for tex in [
        "\\frac{",
        "\\text{中}",
        "😀",
        "x + \\text{Ω😀}",
        r"x\tag*{x^2}",
    ] {
        assert_eq!(drawn(tex), Value::Null, "{tex}");
    }
    for tag in [r"\tag{\text{A}}", r"\tag {\text{A}}", r"\tag{10}"] {
        let mut doc = SourceDocument::new(&format!("$x{tag}$"));
        let math = run(&mut doc, "MathAt", json!({ "caret": 1 }));
        let tex = math["tex"].as_str().unwrap();
        assert_eq!(tex, "x", "{tag}");
        assert_eq!(drawn(tex), drawn("x"), "{tag}");
    }
    let sane = |tex: &str| {
        let svg = drawn(tex);
        let (width, height) = (svg["width"].as_f64()?, svg["height"].as_f64()?);
        let sane = |v: f64| v > 0.0 && v < 1000.0;
        assert!(sane(width) && sane(height), "{tex}: {width} by {height}");
        Some(())
    };
    for tex in [
        "\\begin{aligned} a &= b \\\\ c &= d \\end{aligned}",
        "\\begin{cases} 1 & x > 0 \\\\ 0 & \\text{otherwise} \\end{cases}",
        "\\begin{gathered} a + b \\\\ c \\end{gathered}",
    ] {
        assert!(sane(tex).is_some(), "{tex}");
    }
    let mut doc = SourceDocument::new("\\begin{alignat*}{2} a &= b & c &= d \\end{alignat*}");
    let math = run(&mut doc, "MathAt", json!({ "caret": 22 }));
    let tex = math["tex"].as_str().unwrap();
    assert_eq!(tex, "\\begin{alignedat}{2} a &= b & c &= d\\end{alignedat}");
    assert!(sane(tex).is_some(), "{tex}");
    let text = "\\newcommand{\\pair}[2][0]{(#1, #2)} \\newcommand{\\R}{\\mathbb{R}} $\\pair{x} + \\pair[y]{z} \\in \\R$";
    let symbols = scan(&[("main.tex", text)], Installed::default()).symbols;
    let mut doc = SourceDocument::named(text, "main.tex");
    doc.set_symbols(symbols);
    let caret = text.find("+ ").unwrap();
    let math = run(&mut doc, "MathAt", json!({ "caret": caret }));
    let tex = math["tex"].as_str().unwrap();
    assert!(tex.contains("\\texlocal@optional"), "{tex}");
    assert!(sane(tex).is_some(), "{tex}");
}

#[test]
fn the_tenth_equation_renders_like_an_explicit_ten() {
    let first_nine = r"x\\".repeat(9);
    let render = |tag: &str| {
        let tex = format!(r"\begin{{gather}}{first_nine}x{tag}\end{{gather}}");
        let image = free(
            "RenderMath",
            json!({ "tex": tex, "display": true, "size": 13 }),
        );
        image["svg"]
            .as_str()
            .expect("numbered equations")
            .to_owned()
    };
    let numbered = render("");
    assert_eq!(numbered, render(r"\tag{10}"));
    assert_ne!(numbered, render(r"\tag{1}"));
}

#[test]
fn a_dropped_figure_is_included_only_where_tex_reads_it() {
    let include =
        |path: &str, into: &str| free("IncludeGraphics", json!({ "path": path, "into": into }));
    assert_eq!(
        include("figs/plot.png", "main.tex"),
        "\\includegraphics{figs/plot.png}"
    );
    assert_eq!(
        include("Shot.JPG", "ch/intro.tex"),
        "\\includegraphics{Shot.JPG}"
    );
    assert_eq!(include("a.pdf", "main.tex"), "\\includegraphics{a.pdf}");
    assert_eq!(
        include("a b_{c}.png", "main.tex"),
        "\\includegraphics{a b_{c}.png}"
    );
    assert_eq!(include("a.pdf", "refs.bib"), Value::Null);
    for path in [
        "logo.svg", "ch1.tex", "png", "50%.png", "a#1.png", "a\\b.png", "a}{.png", "a{.png",
    ] {
        assert_eq!(include(path, "main.tex"), Value::Null, "{path}");
    }
}

fn table(cells: &str) -> Value {
    let mut doc = SourceDocument::new("");
    run(
        &mut doc,
        "PasteTable",
        json!({ "selection": caret(0), "cells": cells, "booktabs": false }),
    )["edits"][0]["text"]
        .clone()
}

fn lines(lines: &[&str]) -> Value {
    Value::from(lines.join("\n"))
}

#[test]
fn spreadsheet_cells_become_a_tabular_ruled_under_its_header_with_numbers_on_the_right() {
    let tabular = lines(&[
        "\\begin{tabular}{lr}",
        "  \\hline",
        "  Name & Score \\\\",
        "  \\hline",
        "  Ada & 10 \\\\",
        "  Bob & 9.5 \\\\",
        "  \\hline",
        "\\end{tabular}",
    ]);
    assert_eq!(table("Name\tScore\nAda\t10\nBob\t9.5"), tabular);
    assert_eq!(table("Name\tScore\nAda\t10\nBob\t9.5\n"), tabular);
    assert_eq!(table("Name\tScore\r\nAda\t10\r\nBob\t9.5\r\n"), tabular);
    assert_eq!(table("Name\tScore\rAda\t10\rBob\t9.5\r"), tabular);
    assert_eq!(table("\n\nName\tScore\nAda\t10\nBob\t9.5\n\t\n\n"), tabular);
}

#[test]
fn spreadsheet_cells_paste_on_lines_of_their_own_at_the_current_lines_indentation() {
    let cells = "Name\tScore\r\nAda\t10\r\n";
    let table = |indent: &str, rules: [&str; 3]| {
        [
            "\\begin{tabular}{lr}",
            &format!("  {}", rules[0]),
            "  Name & Score \\\\",
            &format!("  {}", rules[1]),
            "  Ada & 10 \\\\",
            &format!("  {}", rules[2]),
            "\\end{tabular}",
        ]
        .join(&format!("\n{indent}"))
    };
    let ruled = table("  ", ["\\hline", "\\hline", "\\hline"]);
    let booktabs = table("    ", ["\\toprule", "\\midrule", "\\bottomrule"]);
    let paste = |at: u32, length: u32, cells: &str, booktabs: bool| {
        let selection = json!({ "start": at, "length": length });
        let args = json!({ "selection": selection, "cells": cells, "booktabs": booktabs });
        run(&mut SourceDocument::new("  x\n    "), "PasteTable", args)
    };
    for (at, length, booktabs, pasted) in [
        (3, 0, false, format!("\n  {ruled}")),
        (2, 0, false, format!("{ruled}\n  ")),
        (8, 0, true, booktabs),
        (2, 1, false, ruled.clone()),
        (2, 4, false, ruled),
    ] {
        let caret = caret(at + utf16::len(&pasted) as u32);
        let edit = json!({ "start": at, "length": length, "text": pasted });
        assert_eq!(
            paste(at, length, cells, booktabs),
            json!({ "edits": [edit], "selections": [caret] })
        );
    }
    assert_eq!(paste(8, 0, "one column\nonly", false), Value::Null);
}

#[test]
fn a_table_put_in_by_rows_and_columns_is_empty_in_a_pasted_ones_style_with_the_caret_in_its_first_cell()
 {
    let insert = |text: &str, at: u32, rows: u32, columns: u32, booktabs: bool| {
        let selection = caret(at);
        let args = json!({ "selection": selection, "rows": rows, "columns": columns, "booktabs": booktabs });
        run(&mut SourceDocument::new(text), "InsertTable", args)
    };
    let ruled = [
        "\\begin{tabular}{lll}",
        "  \\hline",
        "  & & \\\\",
        "  \\hline",
        "  & & \\\\",
        "  & & \\\\",
        "  \\hline",
        "\\end{tabular}",
    ]
    .join("\n");
    let first = ruled.find("& &").unwrap() as u32;
    let edit = json!({ "start": 0, "length": 0, "text": ruled });
    assert_eq!(
        insert("", 0, 3, 3, false),
        json!({ "edits": [edit], "selections": [caret(first)] })
    );
    let pasted = table("qa\tqb\tqc\nqd\tqe\tqf\nqg\tqh\tqi");
    let mut emptied = pasted.as_str().unwrap().to_owned();
    for cell in 'a'..='i' {
        emptied = emptied.replace(&format!("q{cell} "), "");
    }
    assert_eq!(emptied, ruled);

    let booktabs = [
        "\\begin{tabular}{l}",
        "      \\toprule",
        "      \\\\",
        "      \\bottomrule",
        "    \\end{tabular}",
    ]
    .join("\n");
    let first = 8 + booktabs.find("\\\\").unwrap() as u32;
    let edit = json!({ "start": 8, "length": 0, "text": booktabs });
    assert_eq!(
        insert("  x\n    ", 8, 1, 1, true),
        json!({ "edits": [edit], "selections": [caret(first)] })
    );
    let apart = insert("  x\n    ", 3, 1, 2, false);
    let text = apart["edits"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("\n  \\begin{tabular}{ll}\n    \\hline\n    & \\\\\n"));
    let first = 3 + text.find("& ").unwrap() as u32;
    assert_eq!(apart["selections"], json!([caret(first)]));

    for (rows, columns) in [(0, 3), (3, 0), (101, 3), (3, 101)] {
        assert_eq!(insert("", 0, rows, columns, false), Value::Null);
    }
    assert_ne!(insert("", 0, 100, 100, false), Value::Null);
}

#[test]
fn the_grid_takes_over_a_table_put_in_by_rows_and_columns_at_its_caret() {
    let mut doc = SourceDocument::new("Before.\n\nAfter.\n");
    let args = json!({ "selection": caret(8), "rows": 2, "columns": 3, "booktabs": true });
    let change = run(&mut doc, "InsertTable", args);
    apply(&mut doc, &change["edits"][0]);
    let selection = change["selections"][0].clone();
    let grid = run(&mut doc, "TableAt", json!({ "selection": selection }));
    assert_eq!(grid["refused"], Value::Null);
    assert_eq!(grid["columns"].as_array().unwrap().len(), 3);
    let rows = grid["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let empty = |row: &Value| {
        let cells = row["cells"].as_array().unwrap();
        cells.len() == 3 && cells.iter().all(|cell| cell["text"] == "")
    };
    assert!(rows.iter().all(empty), "{grid}");
    assert_eq!(rows[0]["cells"][0]["range"], selection);
    let args = json!({ "selection": selection, "row": 0, "cell": 0, "text": "Name" });
    let set = run(&mut doc, "SetTableCell", args);
    apply(&mut doc, &set["edits"][0]);
    assert!(
        doc.text()
            .contains("  \\toprule\n  Name & & \\\\\n  \\midrule\n")
    );
}

#[test]
fn a_table_uses_the_surrounding_line_breaks_and_a_utf16_caret() {
    let mut doc = SourceDocument::new("🙂\r\n  ");
    let args = json!({ "selection": caret(6), "rows": 2, "columns": 1, "booktabs": false });
    let change = run(&mut doc, "InsertTable", args);
    apply(&mut doc, &change["edits"][0]);
    let text = doc.text();
    assert!(!text.replace("\r\n", "").contains(['\r', '\n']));
    let cell = text.find(r"\\").unwrap();
    assert_eq!(
        change["selections"][0],
        caret(utf16::len(&text[..cell]) as u32)
    );
}

#[test]
fn a_table_replacing_multiple_lines_separates_the_surviving_suffix() {
    for (length, ending) in [
        (3, "\\end{tabular}\nd"),
        (2, "\\end{tabular}\ncd"),
        (4, "\\end{tabular}"),
    ] {
        let mut doc = SourceDocument::new("ab\ncd");
        let change = run(
            &mut doc,
            "PasteTable",
            json!({ "selection": { "start": 1, "length": length }, "cells": "x\ty", "booktabs": false }),
        );
        apply(&mut doc, &change["edits"][0]);
        assert!(doc.text().ends_with(ending), "{}", doc.text());
    }
}

#[test]
fn a_single_row_is_ruled_above_and_below_and_aligned_by_its_own_cells() {
    let tabular = lines(&[
        "\\begin{tabular}{rl}",
        "  \\hline",
        "  1 & x \\\\",
        "  \\hline",
        "\\end{tabular}",
    ]);
    assert_eq!(table("1\tx\n"), tabular);
}

#[test]
fn a_cells_latex_specials_are_escaped() {
    let tabular = table("a & b\t50% of $5 for #1_x\n{y}\t~ ^ \\ end\n");
    let row = |n: usize| tabular.as_str().unwrap().lines().nth(n).unwrap().to_owned();
    assert_eq!(row(2), "  a \\& b & 50\\% of \\$5 for \\#1\\_x \\\\");
    assert_eq!(
        row(4),
        "  \\{y\\} & \\textasciitilde{} \\textasciicircum{} \\textbackslash{} end \\\\"
    );
}

#[test]
fn ragged_rows_are_padded_and_empty_cells_leave_no_doubled_space() {
    let tabular = lines(&[
        "\\begin{tabular}{lll}",
        "  \\hline",
        "  a & b & c \\\\",
        "  \\hline",
        "  d & & \\\\",
        "  & & \\\\",
        "  & e & \\\\",
        "  \\hline",
        "\\end{tabular}",
    ]);
    assert_eq!(table("a\tb\tc\nd\n\t\t\n  \t e \t\n"), tabular);
}

#[test]
fn quoted_fields_keep_their_separators_and_quotes_and_line_breaks_become_a_space() {
    let csv = "name,note\n\"Smith, J.\",\"said \"\"hi\"\"\nthen\tleft\"\r\nLee,\"\"\n";
    let tabular = lines(&[
        "\\begin{tabular}{ll}",
        "  \\hline",
        "  name & note \\\\",
        "  \\hline",
        "  Smith, J. & said \"hi\" then left \\\\",
        "  Lee & \\\\",
        "  \\hline",
        "\\end{tabular}",
    ]);
    assert_eq!(table(csv), tabular);
    let excel = table("a\t\"two\nlines\"\nb\t\"x\ty\"\n");
    let rows = "  a & two lines \\\\\n  \\hline\n  b & x y \\\\";
    assert!(excel.as_str().unwrap().contains(rows), "{excel}");
}

#[test]
fn tabs_separate_cells_before_commas_do() {
    let tabular = table("x, y\tz\n1,5\t2\n");
    let tabular = tabular.as_str().unwrap();
    assert!(tabular.starts_with("\\begin{tabular}{rr}"), "{tabular}");
    assert!(tabular.contains("  x, y & z \\\\"), "{tabular}");
}

fn paste_rich(text: &str, at: u32, length: u32, html: &str) -> Value {
    let selection = json!({ "start": at, "length": length });
    let args = json!({ "selection": selection, "html": html, "booktabs": false });
    run(&mut SourceDocument::new(text), "PasteRich", args)
}

#[test]
fn a_single_pasted_paragraph_replaces_the_selection_in_line() {
    let pasted = "\\textbf{big} \\& \\emph{bold}";
    let edit = json!({ "start": 4, "length": 5, "text": pasted });
    let caret = caret(4 + utf16::len(pasted) as u32);
    assert_eq!(
        paste_rich("Say hello now", 4, 5, "<b>big</b> &amp; <i>bold</i>"),
        json!({ "edits": [edit], "selections": [caret] })
    );
}

#[test]
fn pasted_blocks_go_on_lines_of_their_own_at_the_current_lines_indentation() {
    let html = "<p>One</p><ul><li>a</li></ul>";
    let blocks = "One\n\n  \\begin{itemize}\n    \\item a\n  \\end{itemize}";
    for (at, length, pasted) in [
        (3, 0, format!("\n  {blocks}")),
        (2, 0, format!("{blocks}\n  ")),
        (8, 0, blocks.replace("\n  ", "\n    ")),
        (2, 1, blocks.to_owned()),
    ] {
        let caret = caret(at + utf16::len(&pasted) as u32);
        let edit = json!({ "start": at, "length": length, "text": pasted });
        assert_eq!(
            paste_rich("  x\n    ", at, length, html),
            json!({ "edits": [edit], "selections": [caret] })
        );
    }
    // Pasting before the indentation leaves the original line's spaces in place.
    let mut doc = SourceDocument::new("  x");
    let change = paste_rich(&doc.text(), 0, 0, "<h1>Title</h1>");
    apply(&mut doc, &change["edits"][0]);
    assert_eq!(doc.text(), "\\section{Title}\n  x");
}

#[test]
fn html_with_nothing_in_it_pastes_nothing() {
    assert_eq!(
        paste_rich("x", 0, 0, "<meta charset='utf-8'><p> </p>"),
        Value::Null
    );
}

#[test]
fn a_column_is_numeric_when_every_filled_cell_below_the_header_is_a_number() {
    let columns = |cells: &[&str]| {
        let rows: Vec<String> = cells.iter().map(|cell| format!("{cell}\tx")).collect();
        let tabular = table(&format!("Head\tx\n{}", rows.join("\n")));
        tabular.as_str().unwrap()["\\begin{tabular}{".len()..][..2].to_owned()
    };
    for numbers in [
        &["-1,234.5", "12%", "$3", "1e-3", "\u{2212}2", ".5", "+7"][..],
        &["1", "", "2"],
        &["€4.00", "£5", "1E6"],
    ] {
        assert_eq!(columns(numbers), "rl", "{numbers:?}");
    }
    for words in [
        &["1", "N/A"][..],
        &["", ""],
        &["2024-01-05"],
        &["12:30"],
        &["-"],
        &["e5"],
        &["1e"],
        &["5 kg"],
    ] {
        assert_eq!(columns(words), "ll", "{words:?}");
    }
}

#[test]
fn text_of_fewer_than_two_columns_is_no_table() {
    for text in ["", "\n\n", "one line", "one\ntwo\n", "\"a,b\"\n\"c\td\"\n"] {
        assert_eq!(table(text), Value::Null, "{text:?}");
    }
}
