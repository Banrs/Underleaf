mod common;

use common::{Asked, apply, ask, caret, range, scan};
use serde_json::{Value, json};
use texlocal_latex::syntax::{HighlightKind, Installed, SourceDocument, TextRange};
use texlocal_latex::utf16;

/// The document's highlighted runs between bars, each after a mark for its kind: `C` for a command, `A` for an
/// argument, `M` for maths, `%` for a comment and `!` for what is invalid.
fn runs(doc: &mut SourceDocument) -> String {
    let text: Vec<u16> = doc.text().encode_utf16().collect();
    let runs = doc.highlights(0, text.len() as u32).into_iter();
    let run = |start: u32, length: u32| {
        String::from_utf16_lossy(&text[start as usize..][..length as usize])
    };
    let mark = |kind| match kind {
        HighlightKind::Command => 'C',
        HighlightKind::Argument => 'A',
        HighlightKind::Maths => 'M',
        HighlightKind::Comment => '%',
        HighlightKind::Invalid => '!',
    };
    let runs = runs.map(|h| format!("{} {}", mark(h.kind), run(h.start, h.length)));
    runs.collect::<Vec<_>>().join(" | ")
}

fn highlighted(text: &str) -> String {
    runs(&mut SourceDocument::new(text))
}

fn labels(answer: &Value) -> Value {
    let items = answer["items"].as_array().unwrap().iter();
    items.map(|item| item["label"].clone()).collect()
}

fn typed(doc: &mut SourceDocument, start: u32, length: u32, text: &str) {
    for mirror in doc.apply_edit(start, length, text, None, false) {
        doc.apply_edit(mirror.start, mirror.length, &mirror.text, None, true);
    }
}

fn complete(doc: &mut SourceDocument, caret: usize) -> Value {
    let args = json!({ "caret": caret, "explicit": false });
    doc.ask("Complete", args)
}

#[test]
fn highlighting_marks_commands_names_maths_comments_and_stray_closers() {
    let expected = r"C \emph | C \ref | A fig | M $ | M x | C ^ | M 2 | M $ | ! } | % % note";
    assert_eq!(highlighted(r"\emph{a} \ref{fig} $x^2$ } % note"), expected);
}

#[test]
fn a_named_argument_is_marked_after_options_and_the_options_are_not() {
    assert_eq!(
        highlighted(r"\documentclass{article} \usepackage[T1]{fontenc} \cite[see]{knuth}"),
        r"C \documentclass | A article | C \usepackage | A fontenc | C \cite | A knuth"
    );
}

#[test]
fn a_percent_in_an_address_is_not_a_comment() {
    assert_eq!(
        highlighted(r"\url{a%20b} \href{c%d}{e} \nolinkurl{f%g} \path{h%i} % note"),
        r"C \url | C \href | C \nolinkurl | C \path | % % note"
    );
}

#[test]
fn control_symbols_are_commands_in_text_and_maths() {
    let expected = r"C \' | M $ | M a | C \\ | M b | C \: | M c | M $";
    assert_eq!(highlighted(r"caf\'e $a \\ b \: c$"), expected);
}

#[test]
fn a_full_stop_in_maths_is_plain_unless_it_starts_a_number() {
    let expected = r"M \[ | M f | M x | M \] | M $ | M a | M b | M $ | M $ | M .5 | M $";
    assert_eq!(highlighted(r"\[ f(x). \] $a.b$ $.5$"), expected);
}

#[test]
fn highlighting_carries_maths_and_verbatim_across_lines_and_follows_edits() {
    let mut doc = SourceDocument::new("\\[\na\n\\]\nb");
    assert_eq!(runs(&mut doc), r"M \[ | M a | M \]");
    doc.apply_edit(0, 2, "", None, false);
    assert_eq!(runs(&mut doc), r"C \]");
    assert_eq!(
        highlighted("\\begin{verbatim}\n$x$ % no\n\\end{verbatim}"),
        r"C \begin | A verbatim | C \end | A verbatim"
    );
}

#[test]
fn a_maths_environment_is_maths_until_its_own_end() {
    let text =
        "\\begin{align*}\nx^2 \\end{aligned}\n\n\\end{align*} y \\begin{equation}a\\end{equation}";
    let first =
        r"C \begin | A align* | M x | C ^ | M 2 | C \end | M aligned | C \end | A align | A *";
    let second = r"C \begin | A equation | M a | C \end | A equation";
    assert_eq!(highlighted(text), format!("{first} | {second}"));
}

#[test]
fn a_spaced_maths_environment_end_restores_prose_colouring() {
    for name in ["equation", "align*"] {
        for space in [" ", "\t"] {
            let text = format!("\\begin{{{name}}}\nx\n\\end{space}{{{name}}}\nAfter");
            let runs = highlighted(&text);
            let maths = runs.split(" | ").filter(|run| run.starts_with('M'));
            assert_eq!(maths.collect::<Vec<_>>(), ["M x"], "{text:?}");
        }
    }
}

#[test]
fn inline_code_and_text_in_maths_open_and_close_maths_where_the_scanner_does() {
    for (text, command) in [
        ("\\lstinline|a$b| c", "\\lstinline"),
        ("\\lstinline*a$b* c", "\\lstinline"),
        ("\\lstinline[language=sh]{a{$}b} c", "\\lstinline"),
        ("\\mintinline{py}{a$b} c", "\\mintinline"),
        ("\\Verb|a$b| c", "\\Verb"),
        ("\\Verb*[fontsize=\\small]|a$b| c", "\\Verb*"),
    ] {
        assert_eq!(highlighted(text), format!("C {command}"));
    }
    let expected = r"M $ | M x | C \text | M $ | M y | M $ | M z | M $";
    assert_eq!(highlighted(r"$x \text{ if $y$ } z$"), expected);
}

#[test]
fn the_scanner_knows_where_maths_is() {
    let cases = [
        ("$a$ \\(", true),
        ("\\begin{align} x", true),
        ("\\url{a%b} $", true),
        ("\\path{a%b} $", true),
        ("\\Verb*|$| ", false),
        ("$a\n\n", false),
        ("$a\\\n\nb ", false),
        ("% $", false),
        ("\\verb|$| ", false),
        ("\\[ \\verb|x", true),
        ("\\begin{verbatim}$\\end{verbatim} ", false),
        ("\\[ \\text{if ", false),
    ];
    for (text, maths) in cases {
        let expected = if maths { "\\alpha" } else { "$\\alpha$" };
        let inserted = symbol(&mut SourceDocument::new(text));
        assert_eq!(inserted, expected, "{text:?}");
    }
}

/// What a symbol put in at the document's end is written as.
fn symbol(doc: &mut SourceDocument) -> Value {
    let at = range(utf16::len(&doc.text()), 0);
    let args = json!({ "command": "\\alpha", "selection": at });
    doc.ask("InsertSymbol", args)["edit"]["text"].clone()
}

#[test]
fn the_scanner_stays_right_far_into_a_long_document_after_edits() {
    let text = format!("\\begin{{align}}\n{}", "word ".repeat(2000));
    let mut doc = SourceDocument::new(&text);
    assert_eq!(symbol(&mut doc), "\\alpha");
    doc.apply_edit(5000, 0, "\\end{align}", None, false);
    assert_eq!(symbol(&mut doc), "$\\alpha$");
    doc.apply_edit(5000, 11, "", None, false);
    assert_eq!(symbol(&mut doc), "\\alpha");
}

#[test]
fn a_command_completes_from_the_project_before_the_catalogue() {
    let mut doc = SourceDocument::new("\\newcommand{\\vect}[1]{\\mathbf{#1}}\n\\ve");
    let read = scan(&[("main.tex", &doc.text())], Installed::default());
    doc.set_symbols(read.symbols);
    let answer = complete(&mut doc, 38);
    assert_eq!(answer["kind"], "command");
    assert_eq!(answer["start"], 35);
    let offered = json!(["\\vect", "\\verb", "\\vec", "\\vee"]);
    assert_eq!(labels(&answer), offered);
    let field = |start, index| json!({ "start": start, "length": 0, "index": index });
    let vect = &answer["items"][0];
    assert_eq!(vect["text"], "\\vect{}");
    assert_eq!(vect["fields"], json!([field(6, 0)]));
    let frac = &complete(&mut SourceDocument::new("\\fr"), 3)["items"][0];
    assert_eq!(frac["text"], "\\frac{}{}");
    assert_eq!(frac["fields"], json!([field(6, 0), field(8, 1)]));
    let mut doc = SourceDocument::new("one\\\\fr");
    assert_eq!(complete(&mut doc, 7), Value::Null);
}

#[test]
fn an_argument_completes_what_the_command_takes() {
    let tex = "\\label{fig:plot} \\label{eq:sum}";
    let bib = "@book{knuth, title={The Art of Computer Programming}, author={Knuth}}\n@misc{lamport, title={LaTeX}}";
    let files = [
        ("main.tex", tex),
        ("ch/intro.tex", ""),
        ("fig.png", ""),
        ("refs.bib", bib),
    ];
    let installed = Installed {
        packages: vec!["amsmath".into(), "amsthm".into(), "graphicx".into()],
        ..Installed::default()
    };
    let symbols = scan(&files, installed).symbols;
    let completed = |text: &str| {
        let mut doc = SourceDocument::new(text);
        doc.set_symbols(symbols.clone());
        complete(&mut doc, utf16::len(text))
    };
    let offered = |text: &str| {
        let answer = completed(text);
        json!([answer["kind"], labels(&answer)])
    };
    assert_eq!(offered("\\ref{fig"), json!(["label", ["fig:plot"]]));
    assert_eq!(offered("\\cite{lam"), json!(["citation", ["lamport"]]));
    assert_eq!(offered("\\cite{art"), json!(["citation", ["knuth"]]));
    let lamport = json!(["citation", ["lamport"]]);
    assert_eq!(offered("\\cite[see]{lam"), lamport);
    assert_eq!(offered("\\citep[see][p.~5]{lam"), lamport);
    assert_eq!(offered("\\parencite[a][b]{lam"), lamport);
    assert_eq!(completed("a\\\\cite{lam"), Value::Null);
    // A run of backslashes that the window read before the caret would cut is still counted whole.
    let far = |slashes: usize, typed: &str| {
        let (run, keys) = ("\\".repeat(slashes), "x,".repeat(120));
        completed(&format!("a{run}cite{{{keys}{typed}"))
    };
    assert_eq!(far(3, "lam")["items"][0]["label"], "lamport");
    assert_eq!(far(2, " lam"), Value::Null);
    let packages = json!(["file", ["amsmath", "amsthm"]]);
    assert_eq!(offered("\\usepackage{ams"), packages);
    assert_eq!(offered("\\input{"), json!(["file", ["main", "ch/intro"]]));
    assert_eq!(offered("\\includegraphics{"), json!(["file", ["fig.png"]]));
    let end = offered("\\begin{itemize}\n\\begin{enumerate}\n\\end{");
    assert_eq!(end[1][0], "enumerate");
    let mut doc = SourceDocument::named("@art", "refs.bib");
    assert_eq!(labels(&complete(&mut doc, 4)), json!(["@article"]));
    let mut doc = SourceDocument::named("@a", "main.tex");
    assert_eq!(complete(&mut doc, 2), Value::Null);
}

#[test]
fn words_leave_out_commands_names_maths_and_comments() {
    let text = "See \\cite{knuth} and \\ref{fig} on $x^2$ % a note\n";
    let words = |text: &str, start: usize, end: usize| {
        let args = json!({ "selection": range(start, end - start) });
        ask(text, "Words", args)
    };
    assert_eq!(words(text, 0, utf16::len(text)), 3);
    assert_eq!(words(text, 0, 8), 1);
    let text = format!("{}\\cite{{alpha,beta}} two words", "word ".repeat(818));
    assert_eq!(words(&text, 4096, utf16::len(&text)), 2);
}

#[test]
fn code_ranges_leave_prose_to_the_checkers() {
    let ranges = |start: u32, length: u32, checker: &str| {
        let args = json!({ "selection": range(start, length), "checker": checker });
        ask("\\emph{word} and $x$ % note", "CodeRanges", args)
    };
    let (command, maths, comment) = (range(0, 5), range(16, 3), range(20, 6));
    let code = json!([command, maths]);
    assert_eq!(ranges(0, 26, "spelling"), code);
    let with_comment = json!([command, maths, comment]);
    assert_eq!(ranges(0, 26, "writingTools"), with_comment);
    assert_eq!(ranges(6, 13, "spelling"), json!([maths]));
}

/// Starts a snippet at `at` of an answer's fields, answering its first field.
fn start(doc: &mut SourceDocument, fields: &Value, at: u32) -> Value {
    let args = json!({ "fields": fields, "at": at });
    doc.ask("StartSnippet", args)
}

/// Types a command at `at` and takes its completion, answering the first field.
fn completed(doc: &mut SourceDocument, at: u32, command: &str) -> Value {
    typed(doc, at, 0, command);
    let item = complete(doc, at as usize + command.len())["items"][0].clone();
    assert_eq!(item["label"], command);
    let edit = json!({ "start": at, "length": command.len(), "text": item["text"] });
    apply(doc, &edit);
    start(doc, &item["fields"], at)
}

#[test]
fn a_snippet_tabs_from_field_to_field_until_it_ends() {
    let mut doc = SourceDocument::new("");
    let args = json!({ "id": "figure", "selection": caret(0) });
    let block = doc.make("InsertBlock", args);
    assert!(doc.text().starts_with("\\begin{figure}"));
    let fields = &block["fields"];
    assert_eq!(fields.as_array().unwrap().len(), 3);
    let place = |i: usize| json!({ "start": fields[i]["start"], "length": fields[i]["length"] });
    let first = start(&mut doc, fields, 0);
    assert_eq!(first, place(0));
    let tab = |doc: &mut SourceDocument, step: i64| {
        doc.ask("InsertTab", json!({ "selections": [first], "step": step }))
    };
    assert_eq!(tab(&mut doc, 1)["field"], place(1));
    assert_eq!(tab(&mut doc, -1)["field"], place(0));
    assert_eq!(doc.ask("EndSnippet", json!({})), true);
    assert_eq!(doc.ask("EndSnippet", json!({})), false);
    assert_eq!(tab(&mut doc, 1)["field"], Value::Null);
}

#[test]
fn a_single_field_completion_preserves_the_enclosing_snippet() {
    let mut doc = SourceDocument::new("");
    for (at, text) in [(0, "\\frac"), (6, "\\sqrt")] {
        assert_eq!(completed(&mut doc, at, text), caret(at + 6));
    }
    let tab = doc.ask("InsertTab", json!({ "selections": [caret(12)], "step": 1 }));
    assert_eq!(tab, json!({ "field": caret(15), "edits": [] }));
    assert_eq!(doc.text(), "\\frac{\\sqrt{}}{}");
}

#[test]
fn typing_in_a_completed_environment_mirrors_its_name() {
    let mut doc = SourceDocument::new("");
    let first = completed(&mut doc, 0, "\\begin");
    assert_eq!(first, range(7, 3));
    typed(&mut doc, 7, 3, "itemize");
    assert_eq!(doc.text(), "\\begin{itemize}\n  \n\\end{itemize}");
}

#[test]
fn renaming_an_environment_at_either_end_renames_the_other() {
    let list = "\\begin{itemize}\n\\item a\n\\end{itemize}";
    let long = list.replace("\\item a", &"word ".repeat(6000));
    // A `\begin` typed inside another of its name, whose `\end` stays the other's.
    let inner = "\\begin{itemize}\n\\begin{itemize}\n\\end{itemize}";
    let renamed = inner.replace("\n\\begin{itemize}", "\n\\begin{enumerate}");
    for (text, selected, name, renamed) in [
        (list, &[9][..], 7, list.replace("itemize", "enumerate")),
        (list, &[9, 31], 29, list.replace("itemize", "enumerate")),
        (&long, &[9], 7, long.replacen("itemize", "enumerate", 1)),
        (inner, &[25], 23, renamed),
    ] {
        let mut doc = SourceDocument::new(text);
        for &start in selected {
            doc.select(TextRange { start, length: 0 }, false);
        }
        typed(&mut doc, name, 7, "enumerate");
        assert_eq!(doc.text(), renamed);
    }
}
