mod common;

use serde_json::{Value, json};
use texlocal_latex::FileKind;
use texlocal_latex::facts::{self, Facts, Place};
use texlocal_latex::project::Scan;
use texlocal_latex::syntax::{Installed, SymbolKind, usages};
use texlocal_latex::tagging::{GraphicKind, TaggingSupport};
use texlocal_latex::{bib, project, tagging};

fn project(files: &[(&str, &str)], installed: &[&str]) -> Scan {
    let installed = Installed {
        inputs: installed.iter().map(|&input| input.to_owned()).collect(),
        ..Installed::default()
    };
    common::scan(files, installed)
}

fn found(scan: &Scan) -> Vec<(String, u32, String)> {
    let items = project::check(scan, "main.tex").into_iter();
    let item =
        |i: texlocal_latex::logparse::LogItem| (i.file.unwrap(), i.line.unwrap(), i.message.text);
    items.map(item).collect()
}

fn titles(tree: &Value) -> Vec<&str> {
    let nodes = tree.as_array().unwrap().iter();
    nodes
        .map(|node| node["heading"]["title"].as_str().unwrap())
        .collect()
}

const MAIN: &str = "\\documentclass{article}
\\begin{document}
\\section{Intro}\\label{intro}
See \\ref{intro}, \\ref{nowhere}, \\cite{known} and \\cite{unknown}.
\\input{ch}
\\input{missing}
\\bibliography{refs}
\\end{document}
";

#[test]
fn checks_find_twice_defined_and_undefined_names_and_missing_files() {
    let ch = "\\section{Chapter}\\label{intro}\n";
    let refs = "@article{known, title={A}}\n";
    let scan = project(
        &[("main.tex", MAIN), ("ch.tex", ch), ("refs.bib", refs)],
        &["size10"],
    );
    let item = |file: &str, line, message: &str| (file.to_owned(), line, message.to_owned());
    assert_eq!(
        found(&scan),
        [
            item(
                "ch.tex",
                1,
                "The label “intro” is defined already, on line 3 of main.tex."
            ),
            item("main.tex", 4, "No label “nowhere” is defined."),
            item("main.tex", 4, "No citation “unknown” is defined."),
            item("main.tex", 6, "No file “missing” is in the project."),
        ]
    );
}

#[test]
fn checks_trust_inputs_tex_has_and_skip_citations_without_their_bib() {
    let scan = project(&[("main.tex", MAIN), ("ch.tex", "")], &["missing"]);
    let found = found(&scan);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].2, "No label “nowhere” is defined.");
}

#[test]
fn checks_say_nothing_of_names_only_tex_can_know() {
    let bbl = "\\begin{document}\n\\cite{a}\n\\input{main.bbl}\n\\end{document}\n";
    let files = [("main.tex", bbl), ("main.bbl", "\\bibitem{a}")];
    assert!(found(&project(&files, &["article"])).is_empty());
    let label = "\\newcommand{\\eql}[1]{\\label{eq:#1}}\n\\eql{sum} \\ref{eq:sum}\n";
    assert!(found(&project(&[("main.tex", label)], &[])).is_empty());
}

#[test]
fn an_input_named_in_quotes_is_the_file_without_them() {
    let files = [
        ("main.tex", "\\input{\"my part\"}\n\\ref{here}\n"),
        ("my part.tex", "\\label{here}\n"),
    ];
    assert!(found(&project(&files, &["article"])).is_empty());
}

#[test]
fn checks_read_what_the_import_package_brings_in_from_the_folders_it_reads_from() {
    let main = "\\begin{document}\n\\import{a/}{sub/file}\n\\inputfrom{c}{d}\n\
        See \\ref{in-x}, \\ref{in-y} and \\ref{in-d}.\n\\end{document}\n";
    let scan = project(
        &[
            ("main.tex", main),
            ("a/sub/file.tex", "\\subimport*{b/}{x}\n\\input{y}\n"),
            ("a/b/x.tex", "\\label{in-x}\n"),
            ("a/y.tex", "\\label{in-y}\n"),
            ("c/d.tex", "\\label{in-d}\n\\subincludefrom{e/}{gone}\n"),
        ],
        &["article"],
    );
    let item = (
        "c/d.tex".to_owned(),
        2,
        "No file “gone” is in the project.".to_owned(),
    );
    assert_eq!(found(&scan), [item]);
}

#[test]
fn subfiles_resolve_sibling_inputs_before_the_projects_root() {
    let scan = project(
        &[
            ("main.tex", "\\subfile{chapter/body}\n\\ref{here}"),
            ("chapter/body.tex", "\\input{note}"),
            ("chapter/note.tex", "\\label{here}"),
            ("note.tex", "\\label{elsewhere}"),
        ],
        &["article"],
    );
    assert!(found(&scan).is_empty());
}

#[test]
fn only_bib_files_can_receive_new_entries() {
    let main = "\\addbibresource{main.tex}\n\\bibliography{notes,refs}\n\\addbibresource{more.bib}";
    let scan = project(
        &[
            ("main.tex", main),
            ("notes", "Private notes"),
            ("refs.bib", ""),
            ("more.bib", ""),
            ("more.bib.bib", ""),
        ],
        &[],
    );
    assert_eq!(
        project::bibliographies(&scan, "main.tex"),
        ["refs.bib", "more.bib"]
    );
}

#[test]
fn directives_after_the_document_ends_do_not_affect_project_checks() {
    let main = "\\begin{document}\n\\ref{missing} \\cite{absent}\n\\end{document}\\section{Draft}\n\
        \\documentclass{article}\n\\usepackage{xr}\n\\RequirePackage{lastpage}\n\
        \\bibliography{missing}\n\\addbibresource{ignored.bib}\n";
    let scan = project(&[("main.tex", main), ("ignored.bib", "@book{one,}\n")], &[]);
    let items = found(&scan);
    let messages: Vec<_> = items
        .iter()
        .map(|(_, _, message)| message.as_str())
        .collect();
    assert_eq!(
        messages,
        [
            "No label “missing” is defined.",
            "No citation “absent” is defined."
        ]
    );
    assert!(project::bibliographies(&scan, "main.tex").is_empty());
    assert!(
        project::analyze(&scan, Some("main.tex"), None)
            .outline
            .is_empty()
    );
    let facts = &scan.facts["main.tex"];
    assert!(facts.packages.is_empty());
    assert_eq!(facts.new_package, None);
}

#[test]
fn a_listings_label_key_defines_a_label_and_hyperref_uses_the_one_in_its_brackets() {
    let main = "\\begin{document}
\\begin{lstlisting}[caption={One, two}, label={lst:one}]
int main() {
\\end{lstlisting}
\\lstinputlisting[label=lst:two]{main.c}
\\ref{lst:one}, \\ref{lst:two}, \\hyperref[lst:one]{here} and \\hyperref[gone]{there}.
\\end{document}
";
    let scan = project(&[("main.tex", main)], &[]);
    let missing = "No label “gone” is defined.".to_owned();
    assert_eq!(found(&scan), [("main.tex".to_owned(), 6, missing)]);
    let places = |name| {
        let facts = &scan.facts["main.tex"];
        let places = usages(facts, "main.tex", SymbolKind::Label, name, |_| None).into_iter();
        places.map(|at| (at.line, at.column, at.length)).collect()
    };
    let one: Vec<_> = places("lst:one");
    assert_eq!(one, [(2, 46, 7), (6, 5, 7), (6, 40, 7)]);
    let two: Vec<_> = places("lst:two");
    assert_eq!(two, [(5, 23, 7), (6, 20, 7)]);
}

#[test]
fn a_file_written_from_the_document_is_none_of_its_text() {
    let main = "\\begin{filecontents*}{refs.bib}
@book{knuth, title={The Art of Computer Programming}}
\\section{Not a heading}
\\end{filecontents*}
\\begin{document}
Two words.
\\end{document}
";
    let scan = project(&[("main.tex", main)], &[]);
    let analysis = project::analyze(&scan, Some("main.tex"), None);
    assert!(analysis.outline.is_empty());
    assert_eq!(analysis.words(), 2);
}

#[test]
fn checks_find_unclosed_and_stray_groups() {
    let main = "\\begin{document}\n\\begin{itemize}\n\\item a}\n\\end{document}\n";
    let item = |line, message: &str| ("main.tex".to_owned(), line, message.to_owned());
    assert_eq!(
        found(&project(&[("main.tex", main)], &[])),
        [
            item(3, "This } has nothing to close."),
            item(4, "\\begin{itemize} on line 2 is ended by \\end{document}."),
        ]
    );
    let main = "\\begin{document}\n$x\n\nnext {\n\\end{document}\n";
    assert_eq!(
        found(&project(&[("main.tex", main)], &[])),
        [
            item(2, "This $ is still open where the paragraph ends."),
            item(4, "This { is never closed."),
        ]
    );
}

#[test]
fn checks_pair_environments_across_inputs_and_trust_unreadable_ones() {
    let main = "\\input{head}\nText.\n\\input{tail}\n";
    let head = "\\documentclass{article}\n\\begin{document}\n";
    let files = [
        ("main.tex", main),
        ("head.tex", head),
        ("tail.tex", "\\end{document}\n"),
    ];
    assert!(found(&project(&files, &[])).is_empty());
    let main = "\\begin{document}\n\\input{\\jobname-body}\n";
    assert!(found(&project(&[("main.tex", main)], &[])).is_empty());
}

#[test]
fn facts_read_names_packages_and_commands() {
    let text = "\\usepackage{amsmath,graphicx}\n\\newcommand{\\vect}[1]{\\mathbf{#1}}\n\\begin{document}\n\\label{eq}\n\\section{The \\emph{Start}}\\label{start}\n\\caption{A cat} \\label{cat}\n";
    let facts = Facts::read(text, FileKind::Tex);
    assert_eq!(facts.packages, ["amsmath", "graphicx"]);
    let defined = &facts.defined;
    let commands: Vec<&str> = defined.commands.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(commands, ["\\vect"]);
    assert_eq!(defined.labels[0].name, "eq");
    assert_eq!(defined.labels[0].place.line, 4);
    let details: Vec<_> = defined.labels.iter().map(|l| l.detail.as_deref()).collect();
    assert_eq!(details, [None, Some("The Start"), Some("A cat")]);
    let end_of_line_1 = Place {
        line: 1,
        column: 29,
        length: 0,
    };
    assert_eq!(facts.new_package, Some(end_of_line_1));
    let bib = Facts::read(
        "@book{a, title={A}}\n@comment{b,}\n@misc{c,}\n@article{d, author={Knuth, Donald and Leslie Lamport and Other, A}, year=1984}",
        FileKind::Bib,
    );
    let citations = &bib.defined.citations;
    let keys: Vec<&str> = citations.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(keys, ["a", "c", "d"]);
    let details: Vec<_> = citations.iter().map(|c| c.detail.as_deref()).collect();
    assert_eq!(details, [Some("A"), None, Some("Knuth et al. · 1984")]);
}

#[test]
fn the_outline_nests_headings_across_inputs_and_counts_words() {
    let main = "\\documentclass{article}\n\\begin{document}\n\\section{One}\nA b c.\n\\subsection{Two}\nD e.\n\\input{ch}\n\\end{document}\nNotes after the end.\n";
    let ch = "\\section{Three}\nF.\n";
    let scan = project(
        &[
            ("main.tex", main),
            ("ch.tex", ch),
            ("lone.tex", "\\section{Lone}\n"),
        ],
        &[],
    );
    let analysis = project::analyze(&scan, Some("main.tex"), None);
    assert_eq!(analysis.files, ["main.tex", "ch.tex"]);
    let outline = serde_json::to_value(&analysis).unwrap();
    assert_eq!(titles(&outline["tree"]), ["One", "Three"]);
    assert_eq!(titles(&outline["tree"][0]["children"]), ["Two"]);
    assert_eq!(outline["tree"][1]["heading"]["file"], "ch.tex");
    assert_eq!(outline["words"], 9);
    let lone = project::analyze(&scan, Some("main.tex"), Some("lone.tex"));
    assert_eq!(lone.files, ["lone.tex"]);
    let shown = project::analyze(&scan, Some("main.tex"), Some("ch.tex"));
    assert_eq!(shown.files, ["main.tex", "ch.tex"]);
}

#[test]
fn the_outline_has_every_heading_of_a_line_and_none_a_macro_makes() {
    let main = "\\newcommand{\\topic}[1]{\\section{#1}}\n\\chapter{One}\\section{C\\# at once}\n";
    let outline = project::analyze(&project(&[("main.tex", main)], &[]), Some("main.tex"), None);
    let titles: Vec<_> = outline
        .outline
        .iter()
        .map(|h| (&*h.title, h.line))
        .collect();
    assert_eq!(titles, [("One", 2), ("C# at once", 2)]);
}

#[test]
fn the_analysis_lists_the_packages_its_files_load_once_each() {
    let main = "\\documentclass{article}\n\\usepackage{graphicx,booktabs}\n\\input{pre}\n\\begin{document}\n\\end{document}\n";
    let scan = project(
        &[
            ("main.tex", main),
            (
                "pre.tex",
                "\\usepackage{amsmath}\n\\RequirePackage{booktabs}\n",
            ),
            ("lone.tex", "\\usepackage{tikz}\n"),
        ],
        &[],
    );
    let analysis = serde_json::to_value(project::analyze(&scan, Some("main.tex"), None)).unwrap();
    assert_eq!(
        analysis["packages"],
        serde_json::json!(["amsmath", "booktabs", "graphicx"])
    );
}

#[test]
fn a_bib_entry_reads_as_authors_title_year_and_where() {
    let bib = "@book{knuth,\n  author = {Knuth, Donald E. and Lamport, Leslie},\n  title = {The {TeX}book},\n  year = 1984,\n  publisher = {Addison-Wesley}\n}\n";
    let entry = bib::entry(bib, "knuth");
    assert_eq!(
        entry.as_deref(),
        Some("Donald E. Knuth, Leslie Lamport\nThe TeXbook\n1984\nAddison-Wesley")
    );
    assert_eq!(bib::entry(bib, "lamport"), None);
}

#[test]
fn magic_comments_name_the_root_and_program_near_the_top() {
    let text = "% !TeX root = ../main.tex\n%!TEX TS-program = xelatex\n% !TeX root = other.tex\n";
    let found = facts::magic_comments(text);
    assert_eq!(found, (Some("../main.tex".into()), Some("xelatex".into())));
    let late = format!(
        "{}% !TeX root = main.tex\n",
        "\n".repeat(facts::MAGIC_LINES)
    );
    assert_eq!(facts::magic_comments(&late), (None, None));
    assert_eq!(facts::magic_comments("% TeX root = x"), (None, None));
}

#[test]
fn macro_argument_counts_stay_within_texs_limit() {
    for (options, accepted) in [
        ("", true),
        ("[0]", true),
        ("[9]", true),
        ("[9][default]", true),
        ("[10]", false),
        ("[10][default]", false),
        ("[999999999999999999999999999999]", false),
        ("[two]", false),
    ] {
        let source = format!("\\newcommand{{\\test}}{options}{{}}");
        let facts = Facts::read(&source, FileKind::Tex);
        assert_eq!(
            facts.defined.commands.len(),
            usize::from(accepted),
            "{options}"
        );
    }
}

#[test]
fn the_index_lists_each_label_and_key_with_where_it_is_defined_and_used() {
    use texlocal_latex::project::{FileLine, index};
    let ch = "\\section{Chapter}\\label{intro}\nBack to \\ref{intro}.\n";
    let refs = "@article{known, author={Ada Lovelace}, year={1843}, title={Notes}}\n";
    let scan = project(
        &[("main.tex", MAIN), ("ch.tex", ch), ("refs.bib", refs)],
        &["size10"],
    );
    let at = |file: &str, line| FileLine {
        file: file.to_owned(),
        line,
    };
    let labels = index(&scan, SymbolKind::Label);
    let names: Vec<&str> = labels.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["intro", "nowhere"]);
    assert_eq!(labels[0].defined, [at("ch.tex", 1), at("main.tex", 3)]);
    assert_eq!(labels[0].used, [at("ch.tex", 2), at("main.tex", 4)]);
    assert!(labels[1].defined.is_empty());

    let keys = index(&scan, SymbolKind::Citation);
    let names: Vec<&str> = keys.iter().map(|k| k.name.as_str()).collect();
    assert_eq!(names, ["known", "unknown"]);
    assert_eq!(keys[0].defined, [at("refs.bib", 1)]);
    assert!(
        keys[0]
            .detail
            .as_deref()
            .is_some_and(|d| d.contains("Notes"))
    );
    assert_eq!(keys[1].used, [at("main.tex", 4)]);
    assert!(index(&scan, SymbolKind::Command).is_empty());
}

#[test]
fn a_word_limit_is_set_beside_the_count_of_the_main_files_document_with_what_is_over() {
    let main = "\\documentclass{article}\n\\begin{document}\n\\section{One}\nA b c.\n\\input{ch}\n\\end{document}\n";
    let scan = project(
        &[
            ("main.tex", main),
            ("ch.tex", "\\section{Two}\nD e.\n"),
            ("lone.tex", "\\section{Lone}\nF g h.\n"),
        ],
        &[],
    );
    assert_eq!(project::words(&scan, "main.tex"), 7);
    let against = |limit, shown| {
        let analysis = project::analyze(&scan, Some("main.tex"), shown).against(limit);
        let analysis = serde_json::to_value(analysis).unwrap();
        (analysis["words"].clone(), analysis["wordLimit"].clone())
    };
    assert_eq!(against(None, None), (json!(7), Value::Null));
    assert_eq!(
        against(Some(7), None),
        (json!(7), json!({ "limit": 7, "over": 0 }))
    );
    assert_eq!(
        against(Some(5), Some("ch.tex")),
        (json!(7), json!({ "limit": 5, "over": 2 }))
    );
    // A file the main file doesn't reach is counted alone, and the limit isn't for it.
    assert_eq!(against(Some(2), Some("lone.tex")), (json!(4), Value::Null));
}

/// What the one word count counts, as `docs/handoff.md` says it for a person comparing with a journal's count.
#[test]
fn the_word_count_takes_the_text_a_reader_sees_and_leaves_out_what_only_latex_reads() {
    let words = |body: &str| {
        let main =
            format!("\\documentclass{{article}}\n\\begin{{document}}\n{body}\n\\end{{document}}\n");
        project::words(&project(&[("main.tex", &main)], &[]), "main.tex")
    };
    assert_eq!(words("Plain words here."), 3);
    assert_eq!(words("\\section[Short]{Long title}"), 3);
    assert_eq!(words("\\caption{A cat} text\\footnote{One more}"), 5);
    assert_eq!(words("\\begin{abstract}\nWe show it.\n\\end{abstract}"), 3);
    assert_eq!(
        words("\\begin{tabular}{ll}\nName & Value \\\\\n\\end{tabular}"),
        2
    );
    assert_eq!(
        words("\\begin{tabularx}{10cm}[t]{Xr}A & B\\end{tabularx}"),
        2
    );
    assert_eq!(words("\\import{chapters/}{intro}\\subinputfrom{a/}{b}"), 0);
    assert_eq!(words("$x + y$ and \\[ a = b \\]"), 1);
    assert_eq!(words("$x \\text{if so}$"), 2);
    assert_eq!(words("% a comment\nText % and another"), 1);
    assert_eq!(
        words("\\begin{verbatim}\nnot counted\n\\end{verbatim}\n\\verb|nor this|"),
        0
    );
    assert_eq!(words("\\label{sec:one} \\ref{sec:one} \\cite{key2020}"), 0);
    assert_eq!(words("\\includegraphics[width=3cm]{figure}"), 0);
    assert_eq!(words("In 2024 we met."), 3);
    assert_eq!(words("A well-known state-of-the-art method don't fail."), 6);
    assert_eq!(words("na\\\"ive so~on"), 4);
    assert_eq!(words("\\url{https://example.org/a}"), 1);
    let whole = "\\documentclass[11pt]{article}\n\\usepackage[utf8]{inputenc}\n\\title{My Paper}\n\\begin{document}\nBody.\n\\end{document}\nNotes after the end.\n";
    assert_eq!(
        project::words(&project(&[("main.tex", whole)], &[]), "main.tex"),
        3
    );
}

#[test]
fn the_tagging_report_lists_each_listed_package_once_and_the_graphics_with_no_alternative_text() {
    let main = "\\documentclass{article}\n\\usepackage{graphicx,caption}\n\\usepackage{bidi}\n\\input{pre}\n\\begin{document}\n\\includegraphics{a}\n\\includegraphics[width=3cm, alt={A cat}]{b}\n\\includegraphics[artifact]{c}\n\\input{fig}\n\\end{document}\n\\includegraphics{after}\n";
    let pre = "\\usepackage{amsmath}\n\\RequirePackage{caption}\n";
    let fig = "\\begin{tikzpicture}\n\\end{tikzpicture}\n\\begin{tikzpicture}[alt={A graph}]\n\\end{tikzpicture}\n\\tikz \\draw (0,0) -- (1,1);\n\\begin{picture}(10,10)\n\\end{picture}\n\\includegraphics[actualtext=A]{d}\n";
    let lone = "\\usepackage{arabtex}\n\\includegraphics{x}\n";
    let scan = project(
        &[
            ("main.tex", main),
            ("pre.tex", pre),
            ("fig.tex", fig),
            ("lone.tex", lone),
        ],
        &[],
    );
    let found = tagging::untagged(&scan, "main.tex");
    let packages = found.packages.iter();
    let packages: Vec<_> = packages
        .map(|package| (&*package.name, package.status, &*package.file, package.line))
        .collect();
    assert_eq!(
        packages,
        [
            (
                "caption",
                TaggingSupport::CurrentlyIncompatible,
                "main.tex",
                2
            ),
            ("bidi", TaggingSupport::NoSupport, "main.tex", 3),
        ]
    );
    let figures = found.figures.iter();
    let figures: Vec<_> = figures
        .map(|figure| (figure.kind, &*figure.file, figure.line))
        .collect();
    assert_eq!(
        figures,
        [
            (GraphicKind::Image, "main.tex", 6),
            (GraphicKind::Tikz, "fig.tex", 1),
            (GraphicKind::Tikz, "fig.tex", 5),
            (GraphicKind::Picture, "fig.tex", 6),
        ]
    );
}
