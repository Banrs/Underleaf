use texlocal_latex::rich::write::{Engine, Script};
use texlocal_latex::rich::{Block, Document, Inline, pandoc, write};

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
    assert_eq!(write::document(&document, true).text, expected);
    let left = [("Page numbers and notes in citations", 2), ("Raw HTML", 2)];
    assert_eq!(left_out(&document), left);
}

#[test]
fn an_untitled_document_keeps_its_authors_and_date_and_uses_their_script() {
    let json = r#"{"pandoc-api-version":[1,23,1],"meta":{
        "author":{"t":"MetaString","c":"שירה"},"date":{"t":"MetaString","c":"2026"}
    },"blocks":[]}"#;
    let document = pandoc::read(json, |_| None).unwrap();
    let main = write::document(&document, false);
    assert_eq!(main.engine, Engine::Lualatex);
    assert!(
        main.text
            .contains("\\title{}\n\\author{שירה}\n\\date{2026}")
    );
    assert!(main.text.contains("\\maketitle"));
}

#[test]
fn without_a_bibliography_or_anything_needing_a_package_a_main_file_is_bare() {
    let document = pandoc::read(&fixture("everything.json"), |_| None).unwrap();
    let written = write::document(&document, false).text;
    assert!(!written.contains("\\bibliography"));
    assert!(!written.contains("graphicx"));
    let json = r#"{"pandoc-api-version":[1,23,1],"meta":{},"blocks":[{"t":"Para","c":[{"t":"Str","c":"Hi"}]}]}"#;
    let document = pandoc::read(json, |_| None).unwrap();
    let expected = "\\documentclass{article}\n\\usepackage[T1]{fontenc}\n\n\\begin{document}\n\nHi\n\n\\end{document}\n";
    assert_eq!(write::document(&document, true).text, expected);
}

fn main_file(text: &str) -> (String, Engine, Vec<Script>) {
    let document = Document {
        title: Vec::new(),
        authors: Vec::new(),
        date: Vec::new(),
        r#abstract: Vec::new(),
        blocks: vec![Block::Paragraph(vec![Inline::Text(text.to_owned())])],
        left_out: Vec::new(),
    };
    let written = write::document(&document, false);
    let preamble = written.text.split("\n\n").next().unwrap();
    let preamble = preamble.strip_prefix("\\documentclass{article}\n").unwrap();
    (preamble.to_owned(), written.engine, written.lacking)
}

#[test]
fn a_main_file_is_written_for_pdflatex_while_its_fonts_have_every_character() {
    let (preamble, engine, lacking) = main_file("Café, naïve Œuvre: “quoted” – 5 € © Łódź ǎ");
    assert_eq!(preamble, "\\usepackage[T1]{fontenc}");
    assert_eq!((engine, lacking), (Engine::Pdflatex, vec![]));
    // Spaces and breaks no font has a glyph for are written as the commands that make them.
    let document = "A\u{2009}thin, a\u{202f}narrow, an\u{2002}en, an\u{2003}em, a\u{200b}zero, soft\u{ad}hyphen\u{feff}.";
    let (_, engine, _) = main_file(document);
    assert_eq!(engine, Engine::Pdflatex);
    let blocks = [Block::Paragraph(vec![Inline::Text(document.to_owned())])];
    let expected =
        "A\\,thin, a\\,narrow, an\\enspace{}en, an\\quad{}em, a\\hspace{0pt}zero, soft\\-hyphen.";
    assert_eq!(write::latex(&blocks, true), expected);
}

#[test]
fn a_main_file_with_characters_pdflatex_lacks_is_written_for_an_engine_that_takes_any_font() {
    // Latin Modern has this letter, so no font is looked for.
    let (preamble, engine, lacking) = main_file("Għajn");
    assert_eq!(preamble, "\\usepackage{fontspec}");
    assert_eq!((engine, lacking), (Engine::Xelatex, vec![]));

    let (preamble, engine, lacking) = main_file("Ελληνικά, Привет and ✓");
    let expected = "\\usepackage{fontspec}\n\
         % Latin Modern lacks some of this text's characters: name a font that has them.\n\
         \\IfFontExistsTF{FreeSerif}{\\setmainfont{FreeSerif}}{%\n  \\IfFontExistsTF{FreeSerif.otf}{\\setmainfont{FreeSerif.otf}}{}}";
    assert_eq!(preamble, expected);
    assert_eq!(engine, Engine::Xelatex);
    assert_eq!(lacking, [Script::Greek, Script::Cyrillic, Script::Other]);

    let (preamble, engine, lacking) = main_file("日本語の文章");
    let expected = "\\usepackage{fontspec}\n\
         \\XeTeXlinebreaklocale \"ja\"\n\\XeTeXlinebreakskip = 0pt plus 1pt\n\
         % Latin Modern lacks this text's characters: name a font that has them.\n\
         % \\setmainfont{}";
    assert_eq!(preamble, expected);
    assert_eq!(
        (engine, lacking),
        (Engine::Xelatex, vec![Script::Han, Script::Kana])
    );
}

#[test]
fn a_main_file_with_hebrew_or_arabic_letters_is_written_for_lualatex_with_babel_ordering_them() {
    let (preamble, engine, lacking) = main_file("שלום, مرحبا and 한국어");
    let expected = "\\usepackage{fontspec}\n\
         \\usepackage[bidi=basic]{babel}\n\
         \\babelprovide[import, onchar=ids fonts]{hebrew}\n\
         \\babelprovide[import, onchar=ids fonts]{arabic}\n\
         \\babelprovide[import, onchar=ids fonts]{korean}\n\
         % Latin Modern lacks some of this text's characters: name a font that has them.\n\
         \\IfFontExistsTF{FreeSerif}{\\setmainfont{FreeSerif}}{%\n  \\IfFontExistsTF{FreeSerif.otf}{\\setmainfont{FreeSerif.otf}}{}}";
    assert_eq!(preamble, expected);
    assert_eq!(engine, Engine::Lualatex);
    assert_eq!(lacking, [Script::Hebrew, Script::Arabic, Script::Hangul]);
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
    let latex = write::latex(&document.blocks, true);
    assert_eq!(latex, expected.join("\n"));
    assert_eq!(left_out(&document), [("Merged table cells", 2)]);
}

#[test]
fn an_empty_equation_as_word_leaves_one_is_left_out() {
    let json = r#"{"pandoc-api-version":[1,23,1],"meta":{},"blocks":[{"t":"Para","c":[
        {"t":"Str","c":"A"},{"t":"Space"},{"t":"Math","c":[{"t":"InlineMath"},""]},{"t":"Space"},{"t":"Str","c":"b"},
        {"t":"Math","c":[{"t":"DisplayMath"}," "]}]}]}"#;
    let document = pandoc::read(json, |_| None).unwrap();
    assert_eq!(write::latex(&document.blocks, true), "A b");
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
    let expected = "Importing needs Pandoc 3.1.6 or later, and this Pandoc gave its document tree as version 1.22.2.1.";
    assert_eq!(refused.text, expected);
    assert!(pandoc::read("[1,", |_| None).is_err());
    let nested = "{\"t\":\"Div\",\"c\":[[\"\",[],[]],[".repeat(100_000);
    assert!(pandoc::read(&nested, |_| None).is_err());
}
