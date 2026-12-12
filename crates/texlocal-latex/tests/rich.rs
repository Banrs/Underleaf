use texlocal_latex::rich::write::{Options, latex};
use texlocal_latex::rich::{Block, Inline, Table, html};

fn pasted(html: &str) -> String {
    latex(&html::read(html), &Options { booktabs: false })
}

fn lines(lines: &[&str]) -> String {
    lines.join("\n")
}

#[test]
fn a_chrome_fragment_keeps_its_emphasis_link_and_nested_list() {
    let html = concat!(
        "<meta charset='utf-8'><p style=\"color: rgb(0, 0, 0); font-family: Times;\">Some <b>bold</b>, ",
        "<i>italic</i> and <a href=\"https://example.com/a?b=1#c\">a link</a>.</p>",
        "<ul style=\"color: rgb(0, 0, 0);\"><li>One<ul><li>Nested <strong>item</strong></li></ul></li>",
        "<li>Two</li></ul><br class=\"Apple-interchange-newline\">",
    );
    let expected = lines(&[
        "Some \\textbf{bold}, \\emph{italic} and \\href{https://example.com/a?b=1\\#c}{a link}.",
        "",
        "\\begin{itemize}",
        "  \\item One",
        "    \\begin{itemize}",
        "      \\item Nested \\textbf{item}",
        "    \\end{itemize}",
        "  \\item Two",
        "\\end{itemize}",
    ]);
    assert_eq!(pasted(html), expected);
}

#[test]
fn google_docs_formatting_comes_from_each_spans_style_inside_its_normal_weight_wrapper() {
    let span = |style: &str, text: &str| {
        format!(
            "<span style=\"font-size:11pt;font-family:Arial,sans-serif;color:#000000;{style}\
             font-variant:normal;white-space:pre;white-space:pre-wrap;\">{text}</span>"
        )
    };
    let plain = "font-weight:400;font-style:normal;text-decoration:none;vertical-align:baseline;";
    let html = [
        "<meta charset=\"utf-8\"><b style=\"font-weight:normal;\" id=\"docs-internal-guid-1f2e3d4c-7fff\">",
        "<h2 dir=\"ltr\" style=\"line-height:1.38;margin-top:18pt;\">",
        &span(plain, "Results"),
        "</h2><p dir=\"ltr\" style=\"line-height:1.38;margin-top:0pt;margin-bottom:0pt;\">",
        &span(plain, "The "),
        &span(&plain.replace("400", "700 !important"), "mean"),
        &span(plain, " was "),
        &span(&plain.replace(":normal", ":italic"), "higher"),
        &span(plain, " in "),
        &span(&plain.replace(":none", ":underline"), "every"),
        &span(plain, " trial"),
        &span(&plain.replace("baseline", "super"), "2"),
        &span(plain, "."),
        "</p><br><ul style=\"margin-top:0;margin-bottom:0;\"><li dir=\"ltr\" style=\"list-style-type:disc;\" ",
        "aria-level=\"1\"><p dir=\"ltr\" role=\"presentation\">",
        &span(plain, "A point"),
        "</p></li></ul></b>",
    ]
    .concat();
    let expected = lines(&[
        "\\subsection{Results}",
        "",
        "The \\textbf{mean} was \\emph{higher} in \\underline{every} trial\\textsuperscript{2}.",
        "",
        "\\begin{itemize}",
        "  \\item A point",
        "\\end{itemize}",
    ]);
    assert_eq!(pasted(&html), expected);
}

#[test]
fn word_list_paragraphs_become_nested_lists_without_their_markers() {
    let item = |list: &str, level: u8, marker: &str, text: &str| {
        format!(
            "<p class=MsoListParagraphCxSpMiddle style='text-indent:-.25in;mso-list:{list} level{level} lfo1'>\
             <![if !supportLists]><span style='font-family:Symbol'><span style='mso-list:Ignore'>{marker}\
             <span style='font:7.0pt \"Times New Roman\"'>&nbsp;&nbsp;&nbsp; </span></span></span><![endif]>\
             {text}<o:p></o:p></p>\n"
        )
    };
    let html = [
        "<html xmlns:o=\"urn:schemas-microsoft-com:office:office\"><head><meta name=Generator content=\"Microsoft Word 15\">",
        "<style><!--\np.MsoNormal {margin:0in; font-size:12.0pt;}\n--></style>",
        "<!--[if gte mso 9]><xml><w:WordDocument><w:View>Normal</w:View></w:WordDocument></xml><![endif]-->",
        "</head><body lang=EN-US style='tab-interval:.5in'><!--StartFragment-->",
        "<h1>Introduction<o:p></o:p></h1>\n",
        "<p class=MsoNormal>Word’s <b>bold</b> and <i>italic</i> text.<o:p></o:p></p>\n",
        &item("l0", 1, "·", "First point"),
        &item("l0", 2, "o", "A <b>detail</b>"),
        &item("l0", 1, "·", "Second point"),
        "<p class=MsoNormal><o:p>&nbsp;</o:p></p>\n",
        &item("l1", 1, "1.", "Step one"),
        &item("l1", 2, "a)", "Part"),
        &item("l1", 1, "2.", "Step two"),
        "<!--EndFragment--></body></html>",
    ]
    .concat();
    let expected = lines(&[
        "\\section{Introduction}",
        "",
        "Word’s \\textbf{bold} and \\emph{italic} text.",
        "",
        "\\begin{itemize}",
        "  \\item First point",
        "    \\begin{itemize}",
        "      \\item A \\textbf{detail}",
        "    \\end{itemize}",
        "  \\item Second point",
        "\\end{itemize}",
        "",
        "\\begin{enumerate}",
        "  \\item Step one",
        "    \\begin{enumerate}",
        "      \\item Part",
        "    \\end{enumerate}",
        "  \\item Step two",
        "\\end{enumerate}",
    ]);
    assert_eq!(pasted(&html), expected);
}

#[test]
fn appkits_html_for_rich_text_reads_without_its_head() {
    let html = r#"<!DOCTYPE html PUBLIC "-//W3C//DTD HTML 4.01//EN" "http://www.w3.org/TR/html4/strict.dtd">
<html>
<head>
<meta http-equiv="Content-Type" content="text/html; charset=UTF-8">
<meta http-equiv="Content-Style-Type" content="text/css">
<title></title>
<meta name="Generator" content="Cocoa HTML Writer">
<style type="text/css">
p.p1 {margin: 0.0px 0.0px 0.0px 0.0px; font: 12.0px Helvetica}
li.li1 {margin: 0.0px 0.0px 0.0px 0.0px; font: 12.0px Helvetica}
span.s1 {font-kerning: none}
ul.ul1 {list-style-type: disc}
</style>
</head>
<body>
<p class="p1"><span class="s1">A <b>bold</b> and <i>italic</i> start.</span></p>
<ul class="ul1">
<li class="li1"><span class="s1">First</span></li>
<ul class="ul2">
<li class="li1"><span class="s1">Inner</span></li>
</ul>
<li class="li1"><span class="s1">Second</span></li>
</ul>
</body>
</html>
"#;
    let expected = lines(&[
        "A \\textbf{bold} and \\emph{italic} start.",
        "",
        "\\begin{itemize}",
        "  \\item First",
        "    \\begin{itemize}",
        "      \\item Inner",
        "    \\end{itemize}",
        "  \\item Second",
        "\\end{itemize}",
    ]);
    assert_eq!(pasted(html), expected);
}

#[test]
fn a_table_is_ruled_under_its_header_with_numbers_on_the_right() {
    let html = concat!(
        "<table><thead><tr><td>Name</td><td>Score</td></tr></thead><tbody>",
        "<tr><td>Ada</td><td>10</td></tr><tr><td><b>Bob</b> &amp; co</td><td>9.5</td></tr></tbody></table>",
    );
    let expected = lines(&[
        "\\begin{tabular}{lr}",
        "  \\toprule",
        "  Name & Score \\\\",
        "  \\midrule",
        "  Ada & 10 \\\\",
        "  \\textbf{Bob} \\& co & 9.5 \\\\",
        "  \\bottomrule",
        "\\end{tabular}",
    ]);
    assert_eq!(
        latex(&html::read(html), &Options { booktabs: true }),
        expected
    );
    let headed = "<table><tr><th>x</th><th>y</th></tr><tr><td>1<br>2</td><td>b</td></tr></table>";
    assert!(pasted(headed).contains("x & y \\\\\n  \\hline\n  1 2 & b \\\\"));
    let plain = "<table><tr><td>a</td><td>1</td></tr><tr><td>b</td><td>2</td></tr></table>";
    let expected = lines(&[
        "\\begin{tabular}{lr}",
        "  \\hline",
        "  a & 1 \\\\",
        "  b & 2 \\\\",
        "  \\hline",
        "\\end{tabular}",
    ]);
    assert_eq!(pasted(plain), expected);
}

#[test]
fn a_pasted_cell_keeps_lists_quotes_and_nested_tables_on_one_line() {
    let html = concat!(
        "<table><tr><td><ul><li>α</li><li><b>β<br>γ</b></li></ul>",
        "<blockquote>δ</blockquote><table><tr><td>一</td><td>二</td></tr></table>",
        "</td></tr></table>",
    );
    assert!(pasted(html).contains("α \\textbf{β γ} δ 一 二 \\\\"));
}

#[test]
fn latex_specials_are_escaped_and_unicode_kept() {
    assert_eq!(
        pasted("<p>100% &amp; a_b #1 $5 {x} ~ ^ \\</p>"),
        "100\\% \\& a\\_b \\#1 \\$5 \\{x\\} \\textasciitilde{} \\textasciicircum{} \\textbackslash{}"
    );
    assert_eq!(
        pasted(
            "<p>&ldquo;Café&rdquo; &#8212; &#x2019;tis&nbsp;1&hellip; &bogus; &amp;c &lt;b&gt;</p>"
        ),
        "“Café” — ’tis~1… \\&bogus; \\&c <b>"
    );
    assert_eq!(
        pasted("<p><code>a_b {}</code></p>"),
        "\\texttt{a\\_b \\{\\}}"
    );
}

#[test]
fn white_space_collapses_and_leaves_wrappers_and_paragraph_ends() {
    assert_eq!(
        pasted("<p>\n  a\n  <b>bold </b>word<i> it</i>  </p>"),
        "a \\textbf{bold} word \\emph{it}"
    );
    assert_eq!(pasted("<b>a</b><b>b</b><b></b><i> </i>c"), "\\textbf{ab} c");
    assert_eq!(
        pasted("<b>very <span>bold</span> <i>words</i></b>"),
        "\\textbf{very bold \\emph{words}}"
    );
    assert_eq!(pasted("<p>one<br>\n two<br></p>"), "one\\\\\ntwo");
    assert_eq!(
        pasted("<pre>\nfn main() {\n    x\n}\n</pre>"),
        "\\begin{verbatim}\nfn main() {\n    x\n}\n\\end{verbatim}"
    );
}

#[test]
fn headings_quotes_and_numbered_lists_take_their_environments() {
    let html = "<h1>A</h1><h3>B</h3><h5>C</h5><h6>D</h6><blockquote><p>Q</p></blockquote><ol><li>x</li></ol>";
    let expected = lines(&[
        "\\section{A}",
        "",
        "\\subsubsection{B}",
        "",
        "\\subparagraph{C}",
        "",
        "\\subparagraph{D}",
        "",
        "\\begin{quote}",
        "  Q",
        "\\end{quote}",
        "",
        "\\begin{enumerate}",
        "  \\item x",
        "\\end{enumerate}",
    ]);
    assert_eq!(pasted(html), expected);
}

#[test]
fn links_are_hrefs_or_urls_and_only_to_the_web_or_mail() {
    assert_eq!(
        pasted("<a href=\"https://example.com\">https://example.com</a>"),
        "\\url{https://example.com}"
    );
    assert_eq!(
        pasted(
            "<a href='https://ex.com/50%25{x}'><u>Fifty</u></a> <a href=mailto:a@b.org>mail</a>"
        ),
        "\\href{https://ex.com/50\\%25\\{x\\}}{Fifty} \\href{mailto:a@b.org}{mail}"
    );
    assert_eq!(
        pasted("<a href=\"#top\">top</a> <a href=\"javascript:x()\">js</a>"),
        "top js"
    );
}

#[test]
fn maths_with_a_tex_annotation_is_read_as_that_tex() {
    let html = concat!(
        "<p>So <span class=\"katex\"><span class=\"katex-mathml\"><math xmlns=\"http://www.w3.org/1998/Math/MathML\">",
        "<semantics><mrow><mi>E</mi><mo>=</mo><mi>m</mi><msup><mi>c</mi><mn>2</mn></msup></mrow>",
        "<annotation encoding=\"application/x-tex\">E=mc^2</annotation></semantics></math></span>",
        "<span class=\"katex-html\" aria-hidden=\"true\"><span class=\"base\">E=mc2</span></span></span> holds.</p>",
        "<math display=\"block\"><semantics><mi>x</mi><annotation encoding=\"application/x-tex\">\\int_0^1 x\\,dx",
        "</annotation></semantics></math><p><math><mi>y</mi></math></p>",
    );
    let expected = lines(&[
        "So $E=mc^2$ holds.",
        "",
        "\\[",
        "  \\int_0^1 x\\,dx",
        "\\]",
        "",
        "y",
    ]);
    assert_eq!(pasted(html), expected);
}

#[test]
fn the_writer_writes_what_paste_never_reads() {
    let text = |text: &str| Inline::Text(text.to_owned());
    let blocks = [
        Block::Paragraph(vec![
            text("See"),
            Inline::Footnote(vec![Block::Paragraph(vec![text("A note.")])]),
            text(" and "),
            Inline::Cite(vec!["knuth".to_owned(), "lamport".to_owned()]),
            Inline::Subscript(vec![text("2")]),
        ]),
        Block::Image {
            path: "figures/plot.pdf".to_owned(),
            caption: vec![text("A plot")],
        },
    ];
    let expected = lines(&[
        "See\\footnote{A note.} and \\cite{knuth,lamport}\\textsubscript{2}",
        "",
        "\\begin{figure}",
        "  \\centering",
        "  \\includegraphics{figures/plot.pdf}",
        "  \\caption{A plot}",
        "\\end{figure}",
    ]);
    assert_eq!(latex(&blocks, &Options { booktabs: false }), expected);
}

fn written(blocks: &[Block]) -> String {
    latex(blocks, &Options { booktabs: false })
}

fn text(text: &str) -> Inline {
    Inline::Text(text.to_owned())
}

fn note(note: &str) -> Inline {
    Inline::Footnote(vec![Block::Paragraph(vec![text(note)])])
}

#[test]
fn code_holding_the_end_of_verbatim_doesnt_end_its_verbatim_there() {
    let code = "\\begin{verbatim}\nx | y\n\\end{verbatim} done\nafter";
    let expected = lines(&[
        "\\begin{verbatim}",
        "\\begin{verbatim}",
        "x | y",
        "\\end{verbatim}",
        "\\noindent\\verb|\\end{verbatim} done|\\par",
        "\\begin{verbatim}",
        "after",
        "\\end{verbatim}",
    ]);
    assert_eq!(written(&[Block::Code(code.to_owned())]), expected);
    let barred = "a|b \\end{verbatim}|";
    assert_eq!(
        written(&[Block::Code(barred.to_owned())]),
        "\\noindent\\verb|a|\\verb+|+\\verb|b \\end{verbatim}|\\verb+|+\\par"
    );
}

#[test]
fn code_in_a_footnote_is_typewriter_lines_as_verbatim_cant_go_in_an_argument() {
    let code = Block::Code("if x {\n  y()\n\n}".to_owned());
    let noted = Inline::Footnote(vec![Block::Paragraph(vec![text("Run:")]), code]);
    let expected = lines(&[
        "See\\footnote{Run:",
        "",
        "\\noindent\\texttt{if~x~\\{}\\\\",
        "\\mbox{}\\texttt{~~y()}\\\\",
        "\\mbox{}\\\\",
        "\\texttt{\\}}}",
    ]);
    assert_eq!(
        written(&[Block::Paragraph(vec![text("See"), noted])]),
        expected
    );
}

#[test]
fn code_in_a_list_or_a_quote_keeps_its_lines_as_they_are() {
    let code = || Block::Code("a\n  b".to_owned());
    let list = Block::List {
        ordered: false,
        items: vec![
            vec![Block::Paragraph(vec![text("Run")]), code()],
            vec![code()],
        ],
    };
    let expected = lines(&[
        "\\begin{itemize}",
        "  \\item Run",
        "",
        "    \\begin{verbatim}",
        "a",
        "  b",
        "\\end{verbatim}",
        "  \\item \\begin{verbatim}",
        "a",
        "  b",
        "\\end{verbatim}",
        "\\end{itemize}",
        "",
        "\\begin{quote}",
        "  \\begin{verbatim}",
        "a",
        "  b",
        "\\end{verbatim}",
        "\\end{quote}",
    ]);
    assert_eq!(written(&[list, Block::Quote(vec![code()])]), expected);
    let pasted = pasted("<ul><li>Run<pre>a\n  b</pre></li></ul>");
    assert!(pasted.contains("\\begin{verbatim}\na\n  b\n\\end{verbatim}"));
}

#[test]
fn a_bracket_or_a_star_after_an_item_or_a_line_break_isnt_read_as_its_argument() {
    let item = |item: &str| vec![Block::Paragraph(vec![text(item)])];
    let list = Block::List {
        ordered: true,
        items: vec![item("[draft] one"), item("*two"), item("three")],
    };
    let broken = [
        text("a"),
        Inline::LineBreak,
        text("[b]"),
        Inline::LineBreak,
        text("*c"),
        Inline::LineBreak,
        text("d"),
    ];
    let row = |cells: [&str; 2]| cells.iter().map(|cell| vec![text(cell)]).collect();
    let table = Block::Table(Table {
        rows: vec![row(["[1]", "x"]), row(["*", "y"]), row(["", "[z]"])],
        header: false,
        caption: Vec::new(),
    });
    let expected = lines(&[
        "\\begin{enumerate}",
        "  \\item{} [draft] one",
        "  \\item *two",
        "  \\item three",
        "\\end{enumerate}",
        "",
        "a\\\\{}",
        "[b]\\\\{}",
        "*c\\\\",
        "d",
        "",
        "\\begin{tabular}{ll}",
        "  \\hline",
        "  {}[1] & x \\\\",
        "  {}* & y \\\\",
        "  & [z] \\\\",
        "  \\hline",
        "\\end{tabular}",
    ]);
    assert_eq!(
        written(&[list, Block::Paragraph(broken.to_vec()), table]),
        expected
    );
}

#[test]
fn a_footnote_in_a_heading_a_caption_or_a_cell_keeps_its_text() {
    let heading = Block::Heading {
        level: 1,
        inlines: vec![text("Aims]"), note("Revised.")],
    };
    let table = |caption: Vec<Inline>| {
        Block::Table(Table {
            rows: vec![vec![
                vec![text("a"), note("One.")],
                vec![text("b"), note("Two.")],
            ]],
            header: false,
            caption,
        })
    };
    let image = Block::Image {
        path: "plot.pdf".to_owned(),
        caption: vec![text("A plot"), note("From 2020.")],
    };
    let mark = |n: u8| format!("\\footnotemark[\\numexpr\\value{{footnote}}+{n}\\relax]");
    let expected = [
        "\\section[{Aims]}]{Aims]\\footnote{Revised.}}".to_owned(),
        String::new(),
        "\\begin{tabular}{ll}".to_owned(),
        "  \\hline".to_owned(),
        format!("  a{} & b{} \\\\", mark(1), mark(2)),
        "  \\hline".to_owned(),
        "\\end{tabular}".to_owned(),
        "\\stepcounter{footnote}\\footnotetext{One.}".to_owned(),
        "\\stepcounter{footnote}\\footnotetext{Two.}".to_owned(),
        String::new(),
        "\\begin{table}".to_owned(),
        "  \\centering".to_owned(),
        format!("  \\caption[{{Counts}}]{{Counts{}}}", mark(1)),
        "  \\begin{tabular}{ll}".to_owned(),
        "    \\hline".to_owned(),
        format!("    a{} & b{} \\\\", mark(2), mark(3)),
        "    \\hline".to_owned(),
        "  \\end{tabular}".to_owned(),
        "\\end{table}".to_owned(),
        "\\stepcounter{footnote}\\footnotetext{Source.}".to_owned(),
        "\\stepcounter{footnote}\\footnotetext{One.}".to_owned(),
        "\\stepcounter{footnote}\\footnotetext{Two.}".to_owned(),
        String::new(),
        "\\begin{figure}".to_owned(),
        "  \\centering".to_owned(),
        "  \\includegraphics{plot.pdf}".to_owned(),
        format!("  \\caption[{{A plot}}]{{A plot{}}}", mark(1)),
        "\\end{figure}".to_owned(),
        "\\stepcounter{footnote}\\footnotetext{From 2020.}".to_owned(),
    ];
    let captioned = table(vec![text("Counts"), note("Source.")]);
    assert_eq!(
        written(&[heading, table(Vec::new()), captioned, image]),
        expected.join("\n")
    );
}

#[test]
fn text_a_page_hides_isnt_pasted() {
    let html = concat!(
        "<p>Seen<span style=\"display:none\">a</span><span style='color:red; DISPLAY: None !important'>b</span>",
        "<span style=\"mso-hide:all\">c</span><span hidden>d</span><b hidden=\"until-found\">e</b>",
        "<template><i>f</i></template><noscript>g</noscript><span style=\"display:inline\"> too</span>.</p>",
        "<div hidden><p>h</p></div>",
    );
    assert_eq!(pasted(html), "Seen too.");
    let structural = concat!(
        "<ul><li hidden>omit</li><li>keep</li></ul>",
        "<table><thead hidden><tr><th>omit</th></tr></thead>",
        "<tr style='display:none'><td>omit</td></tr>",
        "<tr><td aria-hidden='true'>omit</td><td>keep</td></tr></table>",
        "<pre>k<span hidden>omit</span>eep</pre>",
    );
    let result = pasted(structural);
    assert!(!result.contains("omit"), "{result}");
    assert_eq!(result.matches("keep").count(), 3);
}

#[test]
fn adjacent_bold_runs_merge_once_even_with_varying_emphasis_inside() {
    let html = "<b>a<i>b</i></b>".repeat(4_000);
    assert_eq!(
        pasted(&html),
        format!("\\textbf{{{}}}", "a\\emph{b}".repeat(4_000))
    );
}

#[test]
fn many_style_and_script_blocks_are_passed_without_reading_what_follows_each_again() {
    let html = format!(
        "{}<p>text</p>",
        "<style>p { margin: 0 }</STYLE><script>let a = '<p>';</script>".repeat(40_000)
    );
    assert_eq!(pasted(&html), "text");
}

#[test]
fn html_with_nothing_to_paste_reads_as_no_blocks() {
    for html in [
        "",
        "<meta charset='utf-8'>",
        "<p> </p><br><b></b>",
        "<!-- x -->",
        "<p><o:p>&nbsp;</o:p></p>",
    ] {
        assert_eq!(html::read(html), [], "{html}");
    }
}

#[test]
fn elements_nested_without_end_are_read_without_exhausting_the_stack() {
    let html = format!("{}deep", "<b><i>".repeat(100_000));
    assert_eq!(pasted(&html), "\\textbf{\\emph{deep}}");
}

#[test]
fn word_list_markers_opened_without_end_are_read_without_exhausting_the_stack() {
    for marker in ["<![if !supportLists]>", "<!--[if !supportLists]-->"] {
        let html = format!("<p>kept</p>{}marker", marker.repeat(100_000));
        assert_eq!(pasted(&html), "kept");
    }
}

#[test]
fn truncated_or_garbled_html_never_panics() {
    let html = concat!(
        "<!DOCTYPE html><html><head><style>p > b { }</style></head><body><!--StartFragment-->",
        "<p class=MsoNormal style='mso-list:l0 level1 lfo1'><![if !supportLists]>1.<![endif]>é&amp;&#x2014;",
        "<a href=\"https://x.org\" title='a>b'>x</a><table><tr><th>h<td>c</table><math><annotation ",
        "encoding=\"application/x-tex\">x</annotation></math><pre>\n a</pre></p><ul><li>a</ul></b></i>",
        "< p>&#xZZ; &#99999999; &</br>",
    );
    for end in (0..=html.len()).filter(|&end| html.is_char_boundary(end)) {
        let blocks = html::read(&html[..end]);
        latex(&blocks, &Options { booktabs: false });
        latex(&html::read(&html[end..]), &Options { booktabs: true });
    }
}
