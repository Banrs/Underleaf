use texlocal_latex::submission::{
    Finding, Flattened, anonymity, anonymity_as_is, flattened, used_files, without_comments,
};

/// The path of a project's file as it spells it.
fn found(files: &[(&str, &str)], path: &str) -> Option<String> {
    let path = texlocal_latex::segments(path)?.join("/");
    files.iter().any(|(file, _)| *file == path).then_some(path)
}

fn read_in(files: &[(&str, &str)]) -> Flattened {
    let read = |path: &str| {
        let path = found(files, path)?;
        let (_, text) = files.iter().find(|(file, _)| *file == path)?;
        Some((*text).to_owned())
    };
    flattened("main.tex", read, |path| found(files, path))
}

/// The line and the kind of each of some findings.
fn placed(findings: &[Finding]) -> Vec<(u32, &str)> {
    let findings = findings.iter();
    findings.map(|f| (f.line, f.message.id)).collect()
}

#[test]
fn inputs_are_read_in_where_they_stand_and_includes_keep_their_page_breaks() {
    let main = "\\begin{document}\n\\input{intro}\nSee \\input{note} here.\n\\include{chapters/one}\n\\end{document}\n";
    let files = [
        ("main.tex", main),
        ("intro.tex", "Intro, which reads \\input{deeper.tex}.\n"),
        ("deeper.tex", "deeper text\n"),
        ("note.tex", "a note"),
        ("chapters/one.tex", "Chapter one.\n"),
    ];
    let flat = read_in(&files);
    let expected = "\\begin{document}\nIntro, which reads deeper text\n.\nSee a note\n here.\n\\clearpage\nChapter one.\n\\clearpage\n\\end{document}\n";
    assert_eq!(flat.text, expected);
    assert_eq!(
        flat.files,
        [
            "main.tex",
            "intro.tex",
            "deeper.tex",
            "note.tex",
            "chapters/one.tex"
        ]
    );
    assert!(flat.left.is_empty());
}

#[test]
fn what_cant_be_read_in_is_left_as_written_and_named() {
    let main = "\\input{self}\n\\input{missing}\n\\import{parts/}{gone}\n\\newcommand\\chap[1]{\\input{#1}}\n% \\input{commented}\n";
    let files = [
        ("main.tex", main),
        ("self.tex", "\\input{self}\n"),
        ("parts/a.tex", "A\n"),
    ];
    let flat = read_in(&files);
    let expected = "\\input{self}\n\\input{missing}\n\\import{parts/}{gone}\n\\newcommand\\chap[1]{\\input{#1}}\n% \\input{commented}\n";
    assert_eq!(flat.text, expected);
    assert_eq!(flat.left, ["self", "missing", "parts/gone"]);
}

#[test]
fn an_import_is_read_in_and_what_it_names_from_its_folder_is_named_from_the_projects() {
    let main = "\\usepackage{import}\n\\import{setup/}{preamble}\n\\begin{document}\n\\import{chapters/one/}{text}\n\\subimport*{chapters/two}{text}\n\\bibliography{refs}\n\\end{document}\n";
    let preamble = "\\usepackage[final]{graphicx, house}\n";
    let one = "One \\input{more} \\includegraphics[width=1cm]{figs/plot} \\includegraphics{shared}\n\\subimport{deeper/}{part}\n";
    let part = "Part \\includegraphics{detail.png} \\includegraphics{../figs/plot} \\input{more}\n";
    let two = "Two \\includegraphics{plot} \\includegraphics{logo} \\includegraphics{\\figure}\n\\bibliography{refs}\n";
    let files = [
        ("main.tex", main),
        ("setup/preamble.tex", preamble),
        ("setup/house.sty", ""),
        ("chapters/one/text.tex", one),
        ("chapters/one/more.tex", "more of one\n"),
        ("chapters/one/deeper/part.tex", part),
        ("chapters/one/figs/plot.pdf", ""),
        ("chapters/one/deeper/detail.png", ""),
        ("shared.png", ""),
        ("chapters/two/text.tex", two),
        ("chapters/two/plot.jpg", ""),
        ("plot.eps", ""),
        // TeX tries each extension in every folder before the next, so the project's own PDF comes first.
        ("chapters/two/logo.png", ""),
        ("logo.pdf", ""),
        ("chapters/two/refs.bib", ""),
        ("refs.bib", ""),
    ];
    let flat = read_in(&files);
    let expected = "\\usepackage{import}\n\\usepackage[final]{graphicx, setup/house}\n\\begin{document}\n\
         One more of one\n \\includegraphics[width=1cm]{chapters/one/figs/plot} \\includegraphics{shared}\n\
         Part \\includegraphics{chapters/one/deeper/detail.png} \\includegraphics{chapters/one/figs/plot} more of one\n\
         Two \\includegraphics{chapters/two/plot} \\includegraphics{logo} \\includegraphics{\\figure}\n\\bibliography{refs}\n\
         \\bibliography{refs}\n\\end{document}\n";
    assert_eq!(flat.text, expected);
    assert_eq!(
        flat.files,
        [
            "main.tex",
            "setup/preamble.tex",
            "chapters/one/text.tex",
            "chapters/one/more.tex",
            "chapters/one/deeper/part.tex",
            "chapters/two/text.tex",
        ]
    );
    assert!(flat.left.is_empty());
    assert_eq!(
        used_files(&flat.text, |path| found(&files, path)),
        [
            "setup/house.sty",
            "refs.bib",
            "chapters/one/figs/plot.pdf",
            "shared.png",
            "chapters/one/deeper/detail.png",
            "chapters/two/plot.jpg",
            "logo.pdf",
        ]
    );
}

#[test]
fn a_subimport_reads_from_under_the_folder_the_file_around_it_is_imported_from() {
    let main = "\\input{chapters/one}\n\\import{a/}{sub/file}\n\\import{dir1/}{outer}\n";
    let files = [
        ("main.tex", main),
        ("chapters/one.tex", "\\subimport{figs/}{f}\n"),
        ("figs/f.tex", "figs\n"),
        ("chapters/figs/f.tex", "chapters/figs\n"),
        ("a/sub/file.tex", "\\subimport{b/}{x}\n\\input{y}\n"),
        ("a/b/x.tex", "a/b/x \\input{z}\n"),
        ("a/sub/b/x.tex", "a/sub/b/x\n"),
        ("a/y.tex", "a/y\n"),
        ("y.tex", "y\n"),
        ("a/z.tex", "a/z\n"),
        ("z.tex", "z\n"),
        ("dir1/outer.tex", "\\import{dir2/}{y}\n"),
        ("dir2/y.tex", "dir2/y\n"),
        ("dir1/dir2/y.tex", "dir1/dir2/y\n"),
    ];
    let flat = read_in(&files);
    assert_eq!(flat.text, "figs\na/b/x a/z\na/y\ndir1/dir2/y\n");
    assert!(flat.left.is_empty());
}

#[test]
fn the_import_packages_other_commands_read_in_as_import_and_subimport_do() {
    let main = "\\includeonly{parts/a}\n\\inputfrom{parts}{a}\n\\includefrom{parts/}{a}\n\\subincludefrom{parts/}{b}\n\\subinputfrom{parts/}{b}\n";
    let files = [
        ("main.tex", main),
        ("parts/a.tex", "A\n"),
        ("parts/b.tex", "B\n"),
    ];
    let flat = read_in(&files);
    let expected = "\\includeonly{parts/a}\nA\n\\clearpage\nA\n\\clearpage\n\\clearpage\nB\n";
    assert_eq!(flat.text, expected);
    assert_eq!(flat.files, ["main.tex", "parts/a.tex", "parts/b.tex"]);
}

#[test]
fn includeonly_leaves_out_what_it_doesnt_list_and_a_subfile_brings_its_body() {
    let main = "\\includeonly{a}\n\\begin{document}\n\\include{a}\n\\include{b}\n\\subfile{s}\n\\end{document}\n";
    let s = "\\documentclass[main]{subfiles}\n\\begin{document}\nS\n\\end{document}\n";
    let files = [
        ("main.tex", main),
        ("a.tex", "A\n"),
        ("b.tex", "B\n"),
        ("s.tex", s),
    ];
    let flat = read_in(&files);
    let expected = "\\includeonly{a}\n\\begin{document}\n\\clearpage\nA\n\\clearpage\n\\clearpage\n\nS\n\\end{document}\n";
    assert_eq!(flat.text, expected);
    let files = [
        ("main.tex", "\\includeonly{\\parts}\n\\include{b}\n"),
        ("b.tex", "B\n"),
    ];
    let flat = read_in(&files);
    let expected = "\\includeonly{\\parts}\n\\clearpage\nB\n\\clearpage\n";
    assert_eq!(flat.text, expected);
}

#[test]
fn nested_subfiles_find_inputs_and_graphics_in_their_own_folders() {
    let article = "\\begin{document}\n\\subfile{part/one}\n\\end{document}\n";
    let one = "\\input{note} \\includegraphics{plot}\n";
    let files = [
        ("main.tex", "\\subfile{chapters/article}\n"),
        ("chapters/article.tex", article),
        ("chapters/part/one.tex", one),
        ("chapters/part/note.tex", "Chapter note.\n"),
        ("note.tex", "Unrelated note.\n"),
        ("chapters/part/plot.pdf", ""),
    ];
    let flat = read_in(&files);
    assert!(flat.left.is_empty());
    let expected = "\nChapter note.\n \\includegraphics{chapters/part/plot}\n";
    assert_eq!(flat.text, expected);
    assert_eq!(flat.files.last().unwrap(), "chapters/part/note.tex");
}

#[test]
fn files_named_after_the_document_are_not_packaged() {
    let main = "\\begin{document}Public.\\end{document}\n\\input{notes}\\includegraphics{draft}";
    let files = [
        ("main.tex", main),
        ("notes.tex", "Private notes."),
        ("draft.pdf", ""),
    ];
    let flat = read_in(&files);
    assert_eq!(flat.files, ["main.tex"]);
    assert!(!flat.text.contains("Private notes."));
    assert!(used_files(&flat.text, |path| found(&files, path)).is_empty());
}

#[test]
fn a_file_read_in_ends_at_its_endinput_unless_a_condition_decides() {
    let guard = "\\ifdefined\\once\n\\endinput\n\\fi\n\\def\\once{}\n";
    let main = "\\input{guarded}\n\\input{a}\nMore.\n\\endinput\nNotes.\n";
    let a = "\\ifdraft\\endinput\\fi\nText.\n\\endinput % the end\n\\input{b}\nScraps.\n";
    let files = [
        ("main.tex", main),
        ("guarded.tex", guard),
        ("a.tex", a),
        ("b.tex", "B\n"),
    ];
    let flat = read_in(&files);
    let expected = format!("{guard}\\ifdraft\\endinput\\fi\nText.\nMore.\n\\endinput\nNotes.\n");
    assert_eq!(flat.text, expected);
    assert_eq!(flat.files, ["main.tex", "guarded.tex", "a.tex"]);
}

#[test]
fn an_input_cannot_read_itself_through_an_alias() {
    let files = [("main.tex", "Once.\\input{./main}\n")];
    let flat = read_in(&files);
    assert_eq!(flat.text, files[0].1);
    assert_eq!(flat.files, ["main.tex"]);
    assert_eq!(flat.left, ["./main"]);
}

#[test]
fn a_comment_goes_and_its_percent_stays_only_where_the_line_end_would_otherwise_be_a_space() {
    let cases = [
        ("% a whole line\nText\n", "Text\n"),
        ("  % indented\r\nText\r\n", "Text\r\n"),
        ("Text% joined\nmore\n", "Text%\nmore\n"),
        ("{%\n", "{%\n"),
        ("Text   % after spaces\n", "Text\n"),
        ("\\foo% after a command\n", "\\foo\n"),
        ("\\\\% after a line break\n", "\\\\%\n"),
        ("50\\% off\n", "50\\% off\n"),
        ("\\url{a%b}\n", "\\url{a%b}\n"),
        (
            "\\begin{verbatim}\n% kept\n\\end{verbatim}\n",
            "\\begin{verbatim}\n% kept\n\\end{verbatim}\n",
        ),
        (
            "A\n\\begin{comment}\nNo % x\n\\end{comment} % y\nB\n",
            "A\nB\n",
        ),
        ("A \\begin{comment}\nNo\n\\end{comment}\nB", "A \nB"),
        (
            "\\newenvironment{comment}{\\em}{}\n\\begin{comment}\nShown\n\\end{comment}\n",
            "\\newenvironment{comment}{\\em}{}\n\\begin{comment}\nShown\n\\end{comment}\n",
        ),
        ("Last % no line end", "Last"),
        ("A\n% last line", "A\n"),
        ("Ünïcode % c\r\n", "Ünïcode\r\n"),
    ];
    for (text, kept) in cases {
        assert_eq!(without_comments(text), kept, "{text:?}");
    }
}

#[test]
fn what_gives_an_anonymous_submission_away_is_found_on_its_line() {
    let text = "\\author{Ada Lovelace\\thanks{Funded by Babbage}}\n\
        \\affiliation{Analytical Engines Ltd}\n\
        \\hypersetup{pdftitle={T}, pdfauthor={Ada}}\n\
        \\includegraphics{/Users/ada/figures/a.pdf}\n\
        \\section*{Acknowledgments}\n\
        \\begin{acks}\n\\end{acks}\n\
        % \\author{In a comment}\n\
        \\email{}\n\
        Read C:\\Users\\ada\\notes.txt.\n\
        \\authorsnames[1,2]{Ada Lovelace, Charles Babbage}\n\
        \\authorsaffiliations{{London}, {Cambridge}}\n\
        \\authornote{Write to ada@example.org}\n\
        \\ead{ada@example.org}\n\
        \\authorrunning{A. Lovelace}\n";
    assert_eq!(
        placed(&anonymity(text)),
        [
            (1, "authors_named"),
            (1, "thanks_note"),
            (2, "where_authors_are"),
            (3, "pdf_author"),
            (4, "home_folder"),
            (5, "acknowledgements"),
            (6, "acknowledgements"),
            (10, "home_folder"),
            (11, "authors_named"),
            (12, "where_authors_are"),
            (13, "where_authors_are"),
            (14, "where_authors_are"),
            (15, "authors_named"),
        ]
    );
}

#[test]
fn a_file_taken_as_it_is_is_read_for_a_pdf_author_and_a_home_folder_in_its_comments_too() {
    let package = "\\def\\thanks{\\protect\\thanks@warning}\n\\newcommand{\\email}[1]{\\texttt{#1}}\n\
        % Kept in /home/ada/texmf/tex/latex/macros.sty\n\\hypersetup{pdfauthor={Ada Lovelace}}\n";
    let named = [(3, "home_folder"), (4, "pdf_author")];
    assert_eq!(placed(&anonymity_as_is(package)), named);
    let bib = "@article{lovelace1843,\n  author = {Ada Lovelace},\n  \
        file = {C:\\Users\\ada\\Zotero\\storage\\notes.pdf}\n}\n";
    assert_eq!(placed(&anonymity_as_is(bib)), [(3, "home_folder")]);
    let author = "@book{knuth1984, author = {Donald Knuth}}\n";
    assert_eq!(anonymity_as_is(author), []);
    let address = "@misc{k, url = {https://example.org/Users/guide/intro}}\nSee example.org/home/news/item.\n";
    assert_eq!(anonymity_as_is(address), []);
}

#[test]
fn an_anonymous_placeholder_and_an_empty_pdf_author_give_nothing_away() {
    let text = "\\author{Anonymous Author(s)}\n\\author{}\n\\hypersetup{pdfauthor={}}\n\\usepackage[pdfauthor=]{hyperref}\n";
    assert_eq!(anonymity(text), []);
}

#[test]
fn anonymous_does_not_hide_other_authors_in_the_same_argument() {
    let found = anonymity("\\author{Anonymous \\and Ada Lovelace}\n");
    assert_eq!(placed(&found), [(1, "authors_named")]);
}

#[test]
fn graphics_use_the_current_search_path_and_try_each_extension_in_every_folder() {
    let files = [
        "plot.png",
        "one/plot.pdf",
        "two/plot.pdf",
        "two/diagram.png",
    ];
    let found = |path: &str| files.contains(&path).then(|| path.to_owned());
    let text = "\\includegraphics{plot}\n\\includegraphics{diagram}\n\
        \\graphicspath{{one/}}\\includegraphics{plot}\n\
        \\graphicspath{{two/}}\\includegraphics{plot}\n";
    let expected = ["plot.png", "one/plot.pdf", "two/plot.pdf"];
    assert_eq!(used_files(text, found), expected);
}

#[test]
fn the_files_a_document_uses_are_found_as_the_build_finds_them() {
    let files = [
        "figures/plot.png",
        "figures/plot.eps",
        "logo.pdf",
        "refs.bib",
        "more.bib",
        "style.bst",
        "paper.cls",
        "macros.sty",
        "unused.png",
        "code/fit.py",
        "figures/form.pdf",
        "raw.txt",
    ];
    let found = |path: &str| {
        let mut files = files.iter();
        let file = files.find(|file| file.eq_ignore_ascii_case(path));
        file.map(|file| file.to_string())
    };
    let text = "\\documentclass{paper}\n\\usepackage{amsmath,macros}\n\\graphicspath{{figures/}}\n\
        \\includegraphics[width=2cm]{plot}\n\\includegraphics{LOGO}\n\\includegraphics{logo}\n\
        \\bibliographystyle{style}\n\\bibliography{refs,more}\n\\includegraphics{\\path}\n\
        \\lstinputlisting[firstline=2]{code/fit.py}\\verbatiminput{raw.txt}\\includepdf[pages=-]{form}\n";
    assert_eq!(
        used_files(text, found),
        [
            "paper.cls",
            "macros.sty",
            "style.bst",
            "refs.bib",
            "more.bib",
            "code/fit.py",
            "raw.txt",
            "figures/plot.png",
            "logo.pdf",
            "figures/form.pdf",
        ]
    );
}
