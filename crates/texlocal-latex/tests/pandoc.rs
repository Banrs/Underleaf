use texlocal_latex::rich::{Block, Inline, pandoc, write};

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/pandoc/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(path).unwrap()
}

fn left_out(document: &texlocal_latex::rich::Document) -> Vec<(&str, usize)> {
    let left_out = document.left_out.iter();
    left_out
        .map(|(what, count)| (what.text.as_str(), *count))
        .collect()
}

#[test]
fn a_document_with_every_construct_pandoc_reads_from_markdown_is_written_as_a_main_file() {
    // everything.md, read by `pandoc --sandbox everything.md --to json`, which leaves its image unread.
    let figure = |src: &str| (src == "red.png").then(|| "figures/red.png".to_owned());
    let document = pandoc::read(&fixture("everything.json"), figure).unwrap();
    let expected = r#"\documentclass{article}
\usepackage[T1]{fontenc}
\usepackage{amsmath, amssymb}
\usepackage{graphicx}
\usepackage{booktabs}
\usepackage{hyperref}

\title{The \emph{Title}\\
A subtitle}
\author{Ann One \and Bob Two}
\date{1 May 2026}

\begin{document}

\maketitle

\begin{abstract}
  A short \textbf{summary}.
\end{abstract}

\section{Introduction}

Some \emph{emphasis}, \textbf{strong}, \underline{under}, x\textsuperscript{2}, H\textsubscript{2}O, struck, Small, “double” and ‘single’, \texttt{code}, \href{https://example.com}{a link}, back, a note\footnote{The note’s text.}, $x^2$ and
\[
  E = mc^2
\]
then on. Cited \cite{knuth84,doe2020} and \cite{knuth84} and \cite{bad}.

\begin{figure}
  \centering
  \includegraphics{figures/red.png}
  \caption{A red square}
\end{figure}

Inline image.

\begin{figure}
  \centering
  \includegraphics{figures/red.png}
\end{figure}

\subsection{Lists}

\begin{itemize}
  \item One
    \begin{enumerate}
      \item Inner
    \end{enumerate}
  \item Two
\end{itemize}

\begin{quote}
  Quoted text.
\end{quote}

\begin{verbatim}
print("hi")
\end{verbatim}

\textbf{Term}

Its definition.

Line one\\
Line two

\newpage

Raw \LaTeX and html.

\begin{table}
  \centering
  \caption{A caption}
  \begin{tabular}{lr}
    \toprule
    Name & Value \\
    \midrule
    a & 1 \\
    \bottomrule
  \end{tabular}
\end{table}

Inside a div.

\bibliographystyle{plain}
\bibliography{references}

\end{document}
"#;
    assert_eq!(write::document(&document, true), expected);
    let left = [("Page numbers and notes in citations", 2), ("Raw HTML", 2)];
    assert_eq!(left_out(&document), left);
}

#[test]
fn without_a_bibliography_or_anything_needing_a_package_a_main_file_is_bare() {
    let document = pandoc::read(&fixture("everything.json"), |_| None).unwrap();
    let written = write::document(&document, false);
    assert!(!written.contains("\\bibliography"));
    assert!(!written.contains("graphicx"));
    let json = r#"{"pandoc-api-version":[1,23,1],"meta":{},"blocks":[{"t":"Para","c":[{"t":"Str","c":"Hi"}]}]}"#;
    let document = pandoc::read(json, |_| None).unwrap();
    let expected = "\\documentclass{article}\n\\usepackage[T1]{fontenc}\n\n\\begin{document}\n\nHi\n\n\\end{document}\n";
    assert_eq!(write::document(&document, true), expected);
}

#[test]
fn a_merged_cells_text_is_in_its_first_cell_and_the_merge_is_counted() {
    let document = pandoc::read(&fixture("merged.json"), |_| None).unwrap();
    let expected = [
        "\\begin{tabular}{lll}",
        "  \\toprule",
        "  Wide & & C \\\\",
        "  \\midrule",
        "  Tall & b1 & c1 \\\\",
        "  & b2 & c2 \\\\",
        "  \\bottomrule",
        "\\end{tabular}",
    ];
    let latex = write::latex(&document.blocks, &write::Options { booktabs: true });
    assert_eq!(latex, expected.join("\n"));
    assert_eq!(left_out(&document), [("Merged table cells", 2)]);
}

#[test]
fn what_the_model_has_no_place_for_is_counted_by_kind() {
    let json = r#"{"pandoc-api-version":[1,23,1],"meta":{},"blocks":[
        {"t":"RawBlock","c":["html","<hr>"]},
        {"t":"Fancy","c":[]},
        {"t":"Para","c":[
            {"t":"Cite","c":[[{"citationId":"a b","citationPrefix":[],"citationSuffix":[],
                "citationMode":{"t":"NormalCitation"},"citationNoteNum":0,"citationHash":0}],
                [{"t":"Str","c":"(Doe)"}]]},
            {"t":"Image","c":[["",[],[]],[],["https://example.com/a.png",""]]},
            {"t":"Sparkle","c":[]},
            {"t":"RawInline","c":["html","<br>"]}]}]}"#;
    let document = pandoc::read(json, |_| None).unwrap();
    let text = vec![Inline::Text("(Doe)".into())];
    assert_eq!(document.blocks, [Block::Paragraph(text)]);
    let left = [
        ("Raw HTML", 2),
        ("Content Pandoc calls Fancy", 1),
        ("Images not stored in the document", 1),
        ("Content Pandoc calls Sparkle", 1),
    ];
    assert_eq!(left_out(&document), left);
}

#[test]
fn a_tree_from_before_pandoc_3_is_refused_naming_its_version_and_one_nested_without_end_unread() {
    let json = r#"{"pandoc-api-version":[1,22,2,1],"meta":{},"blocks":[]}"#;
    let refused = pandoc::read(json, |_| None).unwrap_err();
    assert_eq!(
        refused.text,
        "Importing needs Pandoc 3.1.6 or later, and this Pandoc gave its document tree as version 1.22.2.1."
    );
    assert!(pandoc::read("[1,", |_| None).is_err());
    let nested = "{\"t\":\"Div\",\"c\":[[\"\",[],[]],[".repeat(100_000);
    assert!(pandoc::read(&nested, |_| None).is_err());
}
