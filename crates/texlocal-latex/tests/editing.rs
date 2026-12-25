mod common;

use common::{Asked, ask, caret, made, range, scan};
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
    doc.make("ToggleComment", json!({ "selections": [caret(0)] }));
    assert_eq!(doc.text(), "% text");
    doc.make("ToggleComment", json!({ "selections": [caret(3)] }));
    assert_eq!(doc.text(), "text");
}

#[test]
fn a_heading_changes_level_or_becomes_text() {
    for (text, command, heading) in [
        ("\\section{Intro}", "subsection", "\\subsection{Intro}"),
        ("\\section{Intro}", "", "Intro"),
        // An escaped backslash starts no heading.
        (r"\\section{Intro}", "", r"\\section{Intro}"),
    ] {
        let args = json!({ "caret": 3, "command": command });
        let answer = ask(text, "SetHeading", args);
        assert_eq!(answer["edit"]["text"], heading);
    }
}

#[test]
fn an_opener_brings_its_closer_which_is_typed_over_or_deleted_with_it() {
    for (open, close) in [("$", "$"), ("{", "}"), ("(", ")")] {
        let mut doc = SourceDocument::new("a b");
        let pair =
            |at: u32, text: &str| json!({ "selection": caret(at), "text": text, "autoPair": true });
        let typed = doc.make("TypeText", pair(1, open));
        assert_eq!(doc.text(), format!("a{open}{close} b"));
        assert_eq!(typed["selection"], caret(2), "{open}");
        let back = json!({ "selection": caret(2), "autoPair": true });
        let deleted = doc.ask("DeleteBackward", back);
        let gone = json!({ "start": 1, "length": 2, "text": "" });
        assert_eq!(deleted["edit"], gone);
        if open == "$" {
            // A second one makes a display of the pair.
            continue;
        }
        let over = doc.ask("TypeText", pair(2, close));
        assert!(over["edit"].is_null(), "{open}");
        assert_eq!(over["selection"], caret(3), "{open}");
        assert_eq!(over["completions"], "close", "{open}");
    }
}

#[test]
fn selection_wrapping_keeps_escaped_delimiters_balanced() {
    for (typed, close) in [("(", ")"), ("[", "]"), ("{", "}")] {
        for prefix in [r"\", r"\\"] {
            let start = prefix.len() as u32;
            let slash = if start % 2 == 1 { "\\" } else { "" };
            let mut doc = SourceDocument::new(&format!("{prefix}alpha"));
            let args = |selection: Value, text: &str| json!({ "selection": selection, "text": text, "autoPair": true });
            let wrapped = doc.make("TypeText", args(range(start, 5), typed));
            assert_eq!(doc.text(), format!("{prefix}{typed}alpha{slash}{close}"));
            assert_eq!(wrapped["selection"], range(start + 1, 5));
            let over = doc.ask("TypeText", args(caret(start + 6), close));
            assert!(over["edit"].is_null());
            assert_eq!(over["selection"], caret(start + 7 + slash.len() as u32));
            assert_eq!(over["completions"], "close");
        }
    }
}

#[test]
fn return_after_a_begin_closes_it_unless_it_has_an_end_and_after_an_item_starts_another() {
    let closed = "\n  \n\\end{itemize}";
    let (one, two) = ("\\begin{itemize}", "\\begin{itemize}\n\\begin{itemize}");
    // However far the end is.
    let far = format!("\n{}\\end{{itemize}}", "word ".repeat(6000));
    for (before, after, inserted) in [
        (one, "", closed),
        (one, &far, "\n  "),
        // The only end is the outer one's.
        (two, "\n\\end{itemize}\n", closed),
        (two, "\n\\end{itemize}\n\\end{document}", closed),
        (two, "\n\\end{itemize}\n\\end{itemize}", "\n  "),
        ("\\begin{itemize}\n\\item one", "", "\n\\item "),
    ] {
        let args = json!({ "selection": caret(before.len() as u32) });
        let answer = ask(&format!("{before}{after}"), "InsertNewline", args);
        assert_eq!(answer["edit"]["text"], inserted, "{before}");
    }
}

#[test]
fn the_maths_under_the_caret_is_found() {
    let maths = |caret: u32| ask("Some $x^2$ text", "MathAt", json!({ "caret": caret }));
    let found = json!({ "start": 5, "tex": "x^2", "display": false });
    assert_eq!(maths(7), found);
    assert_eq!(maths(12), Value::Null);
}

#[test]
fn bold_wraps_a_selection_and_reports_how_to_take_it_off() {
    let (text, _) = bold("bold word", json!([range(0, 4)]));
    assert_eq!(text, "\\textbf{bold} word");
    let styles = ask(&text, "StylesAt", json!({ "selection": range(9, 2) }));
    assert!(styles["bold"].is_array());
    assert!(styles["italic"].is_null());
}

#[test]
fn every_selection_is_wrapped_and_one_already_styled_has_its_style_taken_off() {
    let selections = json!([range(8, 4), range(14, 4)]);
    let placed = json!([range(0, 4), range(13, 4)]);
    let toggled = bold("\\textbf{bold} word", selections);
    assert_eq!(toggled, ("bold \\textbf{word}".into(), placed));
    let selections = [range(0, 3), range(4, 3)];
    let args = json!({ "selections": selections, "template": "$$0$" });
    let (wrapped, text) = made("one two", "Wrap", args);
    assert_eq!(text, "$one$ $two$");
    assert_eq!(wrapped["selections"], json!([range(1, 3), range(7, 3)]));
}

/// The text once Bold's edits are made back to front, as the app makes them, and the selections it answers.
fn bold(text: &str, selections: Value) -> (String, Value) {
    let args = json!({ "selections": selections, "style": "bold" });
    let (toggled, text) = made(text, "ToggleStyle", args);
    (text, toggled["selections"].clone())
}

#[test]
fn bold_on_or_off_leaves_each_selection_over_what_it_held() {
    let text = "a \\textbf{x} b";
    let off = |selected: Value| ("a x b".to_owned(), json!([selected]));
    assert_eq!(bold(text, json!([range(2, 10)])), off(range(2, 1)));
    assert_eq!(bold(text, json!([caret(11)])), off(caret(3)));
    let (wrapped, selections) = bold(text, json!([range(0, 14)]));
    assert_eq!(wrapped, "\\textbf{a \\textbf{x} b}");
    assert_eq!(selections, json!([range(8, 14)]));
}

#[test]
fn a_style_stays_where_a_wrap_takes_in_its_command_and_a_wrap_just_before_it_is_kept() {
    let crossing = json!([range(0, 16), range(17, 1)]);
    let (text, selections) = bold("plain \\textbf{bold}", crossing);
    assert_eq!(text, "\\textbf{plain \\textbf{bo}ld}");
    assert_eq!(selections, json!([range(8, 16), range(26, 1)]));
    let before = json!([caret(2), range(11, 1)]);
    let (text, selections) = bold("a \\textbf{bold}", before);
    assert_eq!(text, "a \\textbf{}bold");
    assert_eq!(selections, json!([caret(10), range(12, 1)]));
}

#[test]
fn a_brace_finds_its_partner() {
    let partner = ask("\\textbf{a{b}c}", "Partner", json!({ "at": 7 }));
    assert_eq!(partner, 13);
}

#[test]
fn lines_move_duplicate_and_delete() {
    let mut doc = SourceDocument::new("one\ntwo");
    let up = json!({ "selections": [caret(5)], "up": true });
    let moved = doc.ask("MoveLines", up);
    assert_eq!(moved["edits"][0]["text"], "two\none");
    let down = json!({ "selections": [range(0, 4)], "up": false });
    let down = doc.ask("MoveLines", down);
    assert_eq!(down["edits"][0]["text"], "two\none");
    assert_eq!(down["selections"], json!([range(4, 3)]));
    doc.make("DuplicateLines", json!({ "selections": [caret(0)] }));
    assert_eq!(doc.text(), "one\none\ntwo");
    doc.make("DeleteLines", json!({ "selections": [caret(0)] }));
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
        let args = json!({ "selections": [caret(at)] });
        let (deleted, kept) = made(text, "DeleteLines", args);
        assert_eq!(kept, left, "{text:?} at {at}");
        assert_eq!(deleted["selections"], json!([caret(caret_at)]));
    }
}

#[test]
fn a_caret_inside_a_crlf_moved_to_the_last_line_stays_inside_the_text() {
    let mut doc = SourceDocument::new("one\r\ntwo");
    let down = json!({ "selections": [caret(4)], "up": false });
    let moved = doc.ask("MoveLines", down);
    assert_eq!(moved["edits"][0]["text"], "two\r\none");
    assert_eq!(moved["selections"], json!([caret(8)]));
    let copy = doc.ask("DuplicateLines", json!({ "selections": [caret(8)] }));
    assert_eq!(copy["edits"][0]["text"], "two\r\n");
}

#[test]
fn tab_indents_and_shift_tab_outdents_every_selected_line() {
    for (text, step, tabbed) in [("a\nb", 1, "  a\n  b"), ("    a\n\tb", -1, "  a\n  b")] {
        let args = json!({ "selections": [range(0, text.len())], "step": step });
        assert_eq!(made(text, "InsertTab", args).1, tabbed, "step {step}");
    }
}

#[test]
fn a_selection_is_a_commands_name_after_a_backslash_that_is_not_escaped() {
    let mut doc = SourceDocument::new("\\section{a} \\\\word");
    for (start, length, selects) in [(1, 7, true), (0, 1, true), (9, 1, false), (14, 4, false)] {
        let args = json!({ "selection": range(start, length) });
        assert_eq!(doc.ask("SelectsCommand", args), selects);
    }
}

#[test]
fn a_section_folds_to_the_next_heading() {
    let folds = ask(
        "\\section{A}\ntext\n\\section{B}\nmore\n",
        "Folds",
        json!({}),
    );
    let first = json!({ "line": 1, "end": 2, "hidden": range(12, 5) });
    let second = json!({ "line": 3, "end": 4, "hidden": range(29, 5) });
    assert_eq!(folds, json!([first, second]));
}

#[test]
fn a_heading_folds_when_its_argument_starts_on_the_next_line() {
    let text = "\\section\n{Title}\nbody";
    let found = scan(&[("main.tex", text)], Installed::default());
    let outline = texlocal_latex::project::analyze(&found, Some("main.tex"), None).outline;
    assert_eq!((outline[0].title.as_str(), outline[0].line), ("Title", 1));
    let fold = json!([{ "line": 1, "end": 3, "hidden": range(9, 12) }]);
    assert_eq!(ask(text, "Folds", json!({})), fold);
}

#[test]
fn a_reference_leads_to_its_label_once_a_scan_has_read_it() {
    let text = "\\label{a} \\ref{a}";
    let at = json!({ "at": 15 });
    assert_eq!(ask(text, "DefinitionAt", at.clone()), Value::Null);
    let answer = scanned(&[("main.tex", text)], 0).ask("DefinitionAt", at);
    assert_eq!(answer["places"][0]["column"], 7);
}

/// The document of the file `shown` among a project's, with what a scan of them all reads.
fn scanned(files: &[(&str, &str)], shown: usize) -> SourceDocument {
    let (path, text) = files[shown];
    let mut doc = SourceDocument::named(text, path);
    doc.set_symbols(scan(files, Installed::default()).symbols);
    doc
}

#[test]
fn a_bibtex_cross_reference_after_a_blank_line_leads_to_its_parent() {
    let text = "@book{child,
  title={Child},

  crossref={parent}
}

@book{parent, title={Parent}}";
    let at = json!({ "at": text.find("parent").unwrap() + 1 });
    let answer = scanned(&[("refs.bib", text)], 0).ask("DefinitionAt", at);
    let parent = json!([{ "file": "refs.bib", "line": 7, "column": 6, "length": 6 }]);
    assert_eq!(answer["places"], parent);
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
        let places = places.iter().map(|at| (at.line, at.column, at.length));
        let places: Vec<_> = places.collect();
        assert_eq!(places, [(1, 6, 6), (2, 56, 6)], "{title}");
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
            let answer = doc.ask("SymbolAt", json!({ "at": at }));
            assert_eq!(answer, read.unwrap_or_default(), "{text:?} at {at}");
        }
    }
    let mut doc = SourceDocument::named(text, "main.tex");
    let at = |find: &str| json!({ "at": text.find(find).unwrap() + 1 });
    let label = json!({ "kind": "label", "name": "fig:a" });
    assert_eq!(doc.ask("SymbolAt", at("fig:a")), label);
    let lamport = json!({ "kind": "citation", "name": "lamport" });
    assert_eq!(doc.ask("SymbolAt", at("lamport")), lamport);
    assert_eq!(doc.ask("SymbolAt", at("Intro")), Value::Null);
    let key = |find: &str| range(text.find(find).unwrap(), find.len());
    for find in ["one", "fig:a", "knuth", "lamport"] {
        assert_eq!(doc.ask("ReferenceAt", at(find)), key(find), "{find}");
    }
    for find in ["Intro", "ref", "ch}"] {
        let reference = doc.ask("ReferenceAt", at(find));
        assert_eq!(reference, Value::Null, "{find}");
    }
}

#[test]
fn a_key_joins_the_citation_the_caret_is_in_else_gets_its_own() {
    let cite = |before: &str, after: &str| {
        let at = utf16::len(before);
        let args = json!({ "key": "k", "selection": range(at, 0) });
        let cited = ask(&format!("{before}{after}"), "Cite", args);
        let (edit, text) = (&cited["edit"], cited["edit"]["text"].as_str().unwrap());
        let start = edit["start"].as_u64().unwrap() as usize;
        assert_eq!(edit["length"], 0);
        assert_eq!(cited["caret"], start + utf16::len(text));
        match start - at {
            0 => text.to_owned(),
            past => format!("{past} {text}"),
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
    let args = json!({ "key": "new", "selection": range(16, 3) });
    let cited = ask("See \\cite{first,old}.", "Cite", args);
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
    let mut doc = scanned(&files, 1);
    let answer = doc.ask("DefinitionAt", json!({ "at": 6 }));
    let label = json!([{ "file": "ch.tex", "line": 1, "column": 7, "length": 3 }]);
    assert_eq!(answer["places"], label);
    let math = doc.ask("MathAt", json!({ "caret": 13 }));
    assert!(math["tex"].as_str().unwrap().starts_with("\\def\\R{"));
    doc.edit(0, 16, "\\cite{");
    let cited = doc.ask("Complete", json!({ "caret": 6, "explicit": false }));
    assert_eq!(cited["items"][0]["label"], "knuth");
}

#[test]
fn selections_move_with_the_edits_before_them() {
    let edits = json!([
        { "start": 0, "length": 1, "text": "abc" },
        { "start": 4, "length": 2, "text": "" }
    ]);
    let selections = [caret(2), range(3, 4), caret(5), caret(8)];
    let args = json!({ "edits": edits, "selections": selections });
    let moved = json!([caret(4), range(5, 2), caret(6), caret(8)]);
    assert_eq!(ask("", "MapSelections", args), moved);
}

#[test]
fn unknown_commands_and_bad_arguments_are_refused() {
    let mut doc = SourceDocument::new("");
    assert!(Source::call(&mut doc, "NoSuchCommand", json!({})).is_err());
    assert!(Source::call(&mut doc, "Partner", json!({ "at": "x" })).is_err());
    assert!(Source::call(&mut doc, "Partner", json!({ "at": 0, "more": 1 })).is_err());
}

fn drawn(tex: &str, display: bool) -> Value {
    let args = json!({ "tex": tex, "display": display, "size": 13 });
    free("RenderMath", args)
}

#[test]
fn maths_renders_as_svg_or_nothing() {
    let drawn = |tex: &str| drawn(tex, false);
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
    let undrawn = [r"\frac{", r"\text{中}", "😀", r"x + \text{Ω😀}"];
    for tex in undrawn.into_iter().chain([r"x\tag*{x^2}"]) {
        assert_eq!(drawn(tex), Value::Null, "{tex}");
    }
    let tex_at = |doc: &mut SourceDocument, caret: usize| {
        let math = doc.ask("MathAt", json!({ "caret": caret }));
        math["tex"].as_str().unwrap().to_owned()
    };
    for tag in [r"\tag{\text{A}}", r"\tag {\text{A}}", r"\tag{10}"] {
        let tex = tex_at(&mut SourceDocument::new(&format!("$x{tag}$")), 1);
        assert_eq!(tex, "x", "{tag}");
    }
    let sane = |tex: &str| {
        let svg = drawn(tex);
        let side = |name: &str| svg[name].as_f64().expect(tex);
        let (width, height) = (side("width"), side("height"));
        let sane = |v: f64| v > 0.0 && v < 1000.0;
        assert!(sane(width) && sane(height), "{tex}: {width} by {height}");
    };
    for tex in [
        "\\begin{aligned} a &= b \\\\ c &= d \\end{aligned}",
        "\\begin{cases} 1 & x > 0 \\\\ 0 & \\text{otherwise} \\end{cases}",
        "\\begin{gathered} a + b \\\\ c \\end{gathered}",
    ] {
        sane(tex);
    }
    let text = "\\begin{alignat*}{2} a &= b & c &= d \\end{alignat*}";
    let tex = tex_at(&mut SourceDocument::new(text), 22);
    assert_eq!(tex, "\\begin{alignedat}{2} a &= b & c &= d\\end{alignedat}");
    sane(&tex);
    let text = "\\newcommand{\\pair}[2][0]{(#1, #2)} \\newcommand{\\R}{\\mathbb{R}} $\\pair{x} + \\pair[y]{z} \\in \\R$";
    let mut doc = scanned(&[("main.tex", text)], 0);
    let tex = tex_at(&mut doc, text.find("+ ").unwrap());
    assert!(tex.contains("\\texlocal@optional"), "{tex}");
    sane(&tex);
}

#[test]
fn the_tenth_equation_renders_like_an_explicit_ten() {
    let first_nine = r"x\\".repeat(9);
    let render = |tag: &str| {
        let tex = format!(r"\begin{{gather}}{first_nine}x{tag}\end{{gather}}");
        let image = drawn(&tex, true);
        image["svg"].as_str().expect("equations").to_owned()
    };
    let numbered = render("");
    assert_eq!(numbered, render(r"\tag{10}"));
    assert_ne!(numbered, render(r"\tag{1}"));
}

#[test]
fn a_dropped_figure_is_included_only_where_tex_reads_it() {
    let include =
        |path: &str, into: &str| free("IncludeGraphics", json!({ "path": path, "into": into }));
    for (path, into) in [
        ("figs/plot.png", "main.tex"),
        ("Shot.JPG", "ch/intro.tex"),
        ("a.pdf", "main.tex"),
        ("a b_{c}.png", "main.tex"),
    ] {
        assert_eq!(include(path, into), format!("\\includegraphics{{{path}}}"));
    }
    assert_eq!(include("a.pdf", "refs.bib"), Value::Null);
    for path in [
        "logo.svg", "ch1.tex", "png", "50%.png", "a#1.png", "a\\b.png", "a}{.png", "a{.png",
    ] {
        assert_eq!(include(path, "main.tex"), Value::Null, "{path}");
    }
}

fn paste_table(text: &str, selection: Value, cells: &str, booktabs: bool) -> (Value, String) {
    let args = json!({ "selection": selection, "cells": cells, "booktabs": booktabs });
    made(text, "PasteTable", args)
}

/// The table some cells paste as, none being empty.
fn table(cells: &str) -> String {
    paste_table("", caret(0), cells, false).1
}

#[test]
fn spreadsheet_cells_become_a_tabular_ruled_under_its_header_with_numbers_on_the_right() {
    let tabular = r"\begin{tabular}{lr}
  \hline
  Name & Score \\
  \hline
  Ada & 10 \\
  Bob & 9.5 \\
  \hline
\end{tabular}";
    for cells in [
        "Name\tScore\nAda\t10\nBob\t9.5",
        "Name\tScore\nAda\t10\nBob\t9.5\n",
        "Name\tScore\r\nAda\t10\r\nBob\t9.5\r\n",
        "Name\tScore\rAda\t10\rBob\t9.5\r",
        "\n\nName\tScore\nAda\t10\nBob\t9.5\n\t\n\n",
    ] {
        assert_eq!(table(cells), tabular, "{cells:?}");
    }
}

/// A change that puts `text` over a range, leaving the caret `caret_in` it.
fn put(start: u32, length: u32, text: &str, caret_in: usize) -> Value {
    let edit = json!({ "start": start, "length": length, "text": text });
    let at = caret(start + caret_in as u32);
    json!({ "edits": [edit], "selections": [at] })
}

#[test]
fn spreadsheet_cells_paste_on_lines_of_their_own_at_the_current_lines_indentation() {
    let cells = "Name\tScore\r\nAda\t10\r\n";
    let table = |indent: &str, [top, middle, bottom]: [&str; 3]| {
        let rows = format!(
            "\\begin{{tabular}}{{lr}}\n  {top}\n  Name & Score \\\\\n  {middle}\n  Ada & 10 \\\\\n  {bottom}\n\\end{{tabular}}"
        );
        rows.replace('\n', &format!("\n{indent}"))
    };
    let ruled = table("  ", ["\\hline", "\\hline", "\\hline"]);
    let booktabs = table("    ", ["\\toprule", "\\midrule", "\\bottomrule"]);
    let paste = |at: u32, length: u32, cells: &str, booktabs: bool| {
        paste_table("  x\n    ", range(at, length), cells, booktabs).0
    };
    for (at, length, booktabs, pasted) in [
        (3, 0, false, format!("\n  {ruled}")),
        (2, 0, false, format!("{ruled}\n  ")),
        (8, 0, true, booktabs),
        (2, 1, false, ruled.clone()),
        (2, 4, false, ruled),
    ] {
        let change = put(at, length, &pasted, utf16::len(&pasted));
        assert_eq!(paste(at, length, cells, booktabs), change);
    }
    assert_eq!(paste(8, 0, "one column\nonly", false), Value::Null);
}

#[test]
fn a_table_put_in_by_rows_and_columns_is_empty_in_a_pasted_ones_style_with_the_caret_in_its_first_cell()
 {
    let insert = |text: &str, at: u32, rows: u32, columns: u32, booktabs: bool| {
        let args = json!({ "selection": caret(at), "rows": rows, "columns": columns, "booktabs": booktabs });
        ask(text, "InsertTable", args)
    };
    let ruled = r"\begin{tabular}{lll}
  \hline
  & & \\
  \hline
  & & \\
  & & \\
  \hline
\end{tabular}";
    let change = put(0, 0, ruled, ruled.find("& &").unwrap());
    assert_eq!(insert("", 0, 3, 3, false), change);
    let mut emptied = table("qa\tqb\tqc\nqd\tqe\tqf\nqg\tqh\tqi");
    for cell in 'a'..='i' {
        emptied = emptied.replace(&format!("q{cell} "), "");
    }
    assert_eq!(emptied, ruled);

    let booktabs = r"\begin{tabular}{l}
      \toprule
      \\
      \bottomrule
    \end{tabular}";
    let change = put(8, 0, booktabs, booktabs.find("\\\\").unwrap());
    assert_eq!(insert("  x\n    ", 8, 1, 1, true), change);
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
    let selection = doc.make("InsertTable", args)["selections"][0].clone();
    let grid = doc.ask("TableAt", json!({ "selection": selection }));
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
    doc.make("SetTableCell", args);
    let named = "  \\toprule\n  Name & & \\\\\n  \\midrule\n";
    assert!(doc.text().contains(named));
}

#[test]
fn a_table_uses_the_surrounding_line_breaks_and_a_utf16_caret() {
    let args = json!({ "selection": caret(6), "rows": 2, "columns": 1, "booktabs": false });
    let (change, text) = made("🙂\r\n  ", "InsertTable", args);
    assert!(!text.replace("\r\n", "").contains(['\r', '\n']));
    let cell = &text[..text.find(r"\\").unwrap()];
    assert_eq!(change["selections"][0], range(utf16::len(cell), 0));
}

#[test]
fn a_table_replacing_multiple_lines_separates_the_surviving_suffix() {
    for (length, ending) in [
        (3, "\\end{tabular}\nd"),
        (2, "\\end{tabular}\ncd"),
        (4, "\\end{tabular}"),
    ] {
        let (_, text) = paste_table("ab\ncd", range(1, length), "x\ty", false);
        assert!(text.ends_with(ending), "{text}");
    }
}

#[test]
fn a_single_row_is_ruled_above_and_below_and_aligned_by_its_own_cells() {
    let tabular = "\\begin{tabular}{rl}\n  \\hline\n  1 & x \\\\\n  \\hline\n\\end{tabular}";
    assert_eq!(table("1\tx\n"), tabular);
}

#[test]
fn a_cells_latex_specials_are_escaped() {
    let tabular = table("a & b\t50% of $5 for #1_x\n{y}\t~ ^ \\ end\n");
    let rows: Vec<&str> = tabular.lines().collect();
    assert_eq!(rows[2], r"  a \& b & 50\% of \$5 for \#1\_x \\");
    let second = r"  \{y\} & \textasciitilde{} \textasciicircum{} \textbackslash{} end \\";
    assert_eq!(rows[4], second);
}

#[test]
fn ragged_rows_are_padded_and_empty_cells_leave_no_doubled_space() {
    let tabular = r"\begin{tabular}{lll}
  \hline
  a & b & c \\
  \hline
  d & & \\
  & & \\
  & e & \\
  \hline
\end{tabular}";
    assert_eq!(table("a\tb\tc\nd\n\t\t\n  \t e \t\n"), tabular);
}

#[test]
fn quoted_fields_keep_their_separators_and_quotes_and_line_breaks_become_a_space() {
    let csv = "name,note\n\"Smith, J.\",\"said \"\"hi\"\"\nthen\tleft\"\r\nLee,\"\"\n";
    let tabular = r#"\begin{tabular}{ll}
  \hline
  name & note \\
  \hline
  Smith, J. & said "hi" then left \\
  Lee & \\
  \hline
\end{tabular}"#;
    assert_eq!(table(csv), tabular);
    let excel = table("a\t\"two\nlines\"\nb\t\"x\ty\"\n");
    let rows = "  a & two lines \\\\\n  \\hline\n  b & x y \\\\";
    assert!(excel.contains(rows), "{excel}");
}

#[test]
fn tabs_separate_cells_before_commas_do() {
    let tabular = table("x, y\tz\n1,5\t2\n");
    assert!(tabular.starts_with("\\begin{tabular}{rr}"), "{tabular}");
    assert!(tabular.contains("  x, y & z \\\\"), "{tabular}");
}

fn paste_rich(text: &str, at: u32, length: u32, html: &str) -> (Value, String) {
    let args = json!({ "selection": range(at, length), "html": html, "booktabs": false });
    made(text, "PasteRich", args)
}

#[test]
fn a_single_pasted_paragraph_replaces_the_selection_in_line() {
    let pasted = "\\textbf{big} \\& \\emph{bold}";
    let html = "<b>big</b> &amp; <i>bold</i>";
    let (change, _) = paste_rich("Say hello now", 4, 5, html);
    assert_eq!(change, put(4, 5, pasted, utf16::len(pasted)));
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
        let (change, _) = paste_rich("  x\n    ", at, length, html);
        assert_eq!(change, put(at, length, &pasted, utf16::len(&pasted)));
    }
    // Pasting before the indentation leaves the original line's spaces in place.
    let (_, text) = paste_rich("  x", 0, 0, "<h1>Title</h1>");
    assert_eq!(text, "\\section{Title}\n  x");
}

#[test]
fn html_with_nothing_in_it_pastes_nothing() {
    let (change, _) = paste_rich("x", 0, 0, "<meta charset='utf-8'><p> </p>");
    assert_eq!(change, Value::Null);
}

#[test]
fn a_column_is_numeric_when_every_filled_cell_below_the_header_is_a_number() {
    let columns = |cells: &[&str]| {
        let rows: Vec<String> = cells.iter().map(|cell| format!("{cell}\tx")).collect();
        let tabular = table(&format!("Head\tx\n{}", rows.join("\n")));
        tabular["\\begin{tabular}{".len()..][..2].to_owned()
    };
    for (cells, aligned) in [
        (
            &["-1,234.5", "12%", "$3", "1e-3", "\u{2212}2", ".5", "+7"][..],
            "rl",
        ),
        (&["1", "", "2"], "rl"),
        (&["€4.00", "£5", "1E6"], "rl"),
        (&["1", "N/A"], "ll"),
        (&["", ""], "ll"),
        (&["2024-01-05"], "ll"),
        (&["12:30"], "ll"),
        (&["-"], "ll"),
        (&["e5"], "ll"),
        (&["1e"], "ll"),
        (&["5 kg"], "ll"),
    ] {
        assert_eq!(columns(cells), aligned, "{cells:?}");
    }
}

#[test]
fn text_of_fewer_than_two_columns_is_no_table() {
    for text in ["", "\n\n", "one line", "one\ntwo\n", "\"a,b\"\n\"c\td\"\n"] {
        let (change, _) = paste_table("", caret(0), text, false);
        assert_eq!(change, Value::Null, "{text:?}");
    }
}
