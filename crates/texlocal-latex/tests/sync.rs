use std::io::Write;
use std::ops::RangeInclusive;

use serde_json::{Value, json};
use texlocal_latex::synctex::{Shown, SyncTex};
use texlocal_latex::syntax::{SourceDocument, SyncLines, labelled_lines, sync_lines};
use texlocal_latex::wordmatch::{PdfPage, find_in_pdf, find_in_source};

const TWO_PAGES: &[u8] = include_bytes!("fixtures/two-pages.synctex");
const LABELS: &[u8] = include_bytes!("fixtures/labels.synctex");

fn at(line: u32) -> SyncLines {
    SyncLines::Within {
        line,
        range: line..=line,
    }
}

fn first_area(synctex: &SyncTex, tag: i32, lines: RangeInclusive<u32>) -> Option<Shown> {
    synctex
        .areas(tag, lines, false)
        .into_iter()
        .next()
        .map(|(area, _)| area)
}

fn pages(pages: Value) -> Vec<PdfPage> {
    serde_json::from_value(pages).unwrap()
}

fn in_pdf(line: &str, column: usize, on: &[PdfPage]) -> Value {
    json!(find_in_pdf(line, column, on))
}

#[test]
fn synctex_goes_from_a_line_to_its_page_and_back() {
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(TWO_PAGES).unwrap();
    for bytes in [TWO_PAGES.to_vec(), gz.finish().unwrap()] {
        let synctex = SyncTex::read(bytes).unwrap();
        let inputs: Vec<(i32, &str)> = synctex.inputs().collect();
        assert!(inputs.contains(&(1, "/p/./main.tex")), "{inputs:?}");
        for (line, page) in [(4, 1), (7, 2)] {
            let shown = synctex.forward(1, &at(line));
            let at = shown.first().unwrap();
            assert_eq!(at.page, page);
            for h in [at.h + 5.0, 1.0] {
                let back = synctex.inverse(page, h, at.v - at.height / 2.0);
                assert_eq!(back, Some(("/p/./main.tex", line as i32)));
            }
        }
        assert!(synctex.forward(9, &at(1)).is_empty());
    }
    assert!(SyncTex::read(b"not SyncTeX".to_vec()).is_none());
}

#[test]
fn a_synctex_deeper_than_512_boxes_is_refused() {
    for depth in [511, 512, 513] {
        let boxes = "[1,1:0,0:100,100,0\n".repeat(depth);
        let ends = "]\n".repeat(depth);
        let text = format!(
            "SyncTeX Version:1\nInput:1:main.tex\nOutput:pdf\nMagnification:1000\nUnit:1\nX Offset:0\nY Offset:0\nContent:\n{{1\n{boxes}g1,1:0,0\n{ends}}}1\n"
        );
        let synctex = SyncTex::read(text.into_bytes());
        if depth > 512 {
            assert!(synctex.is_none(), "{depth} boxes");
        } else {
            assert_eq!(
                synctex.unwrap().inverse(1, 1000.0, 1000.0),
                Some(("main.tex", 1))
            );
        }
    }
}

#[test]
fn a_live_synctex_keeps_the_inputs_read_after_one_has_ended() {
    let live = b"SyncTeX Version:1\nInput:1:sub/main.tex\nInput:2:article.cls\n/2\nInput:3:part.tex\n/3\nOutput:pdf\nMagnification:1000\nUnit:1\nX Offset:0\nY Offset:0\nContent:\n!100\n{1\n[1,4:4736287,46220575:26673152,41484288,0\n(1,4:8799519,8865055:22609920,469238,127139\ng3,1:10492314,8865055\n)\n]\n}1\nPostamble:\n";
    let synctex = SyncTex::read(live.to_vec()).unwrap();
    let inputs: Vec<(i32, &str)> = synctex.inputs().collect();
    assert_eq!(
        inputs,
        [(3, "part.tex"), (2, "article.cls"), (1, "sub/main.tex")]
    );
    assert_eq!(
        synctex.forward(3, &at(1)).first().map(|at| at.page),
        Some(1)
    );
}

#[test]
fn a_synctex_with_forms_syncs_as_it_would_without_them() {
    let form =
        "<1\n(1,9:0,0:100,100,0\nx1,9:10,10\n<2\n[1,9:0,0:10,10,0\n<3\nx1,9:5,5\n>\n]\n>\n)\n>\n";
    let read = |forms: &str| {
        let text = format!(
            "SyncTeX Version:1\nInput:1:main.tex\nOutput:pdf\nMagnification:1000\nUnit:1\nX Offset:0\nY Offset:0\nContent:\n{forms}{{1\n[1,4:4736287,46220575:26673152,41484288,0\n(1,4:8799519,8865055:22609920,469238,127139\nx1,4:9000000,8865055\ng1,4:10492314,8865055\n)\n]\n{forms}(1,6:8799519,20000000:22609920,469238,127139\nx1,6:9000000,20000000\n)\n}}1\nPostamble:\n"
        );
        SyncTex::read(text.into_bytes()).unwrap()
    };
    let (plain, formed) = (read(""), read(form));
    let shown = |synctex: &SyncTex, line| {
        let found = synctex.forward(1, &at(line));
        found
            .iter()
            .map(|at| (at.page, at.h, at.v, at.width, at.height))
            .collect::<Vec<_>>()
    };
    for line in [4, 6, 9] {
        assert_eq!(shown(&formed, line), shown(&plain, line), "line {line}");
    }
    assert!(shown(&formed, 9).is_empty());
    for h in (0..60).map(|i| i as f32 * 10.0) {
        for v in (0..80).map(|i| i as f32 * 10.0) {
            assert_eq!(formed.inverse(1, h, v), plain.inverse(1, h, v), "{h}, {v}");
        }
    }
}

const PICTURED: &str = "\\documentclass{article}
\\usepackage{tikz}
\\begin{document}
% a note
Some text here.
\\label{intro}

\\begin{figure}
  \\centering
  \\begin{tikzpicture}
    \\node {
      \\begin{tikzpicture}
        \\draw (0,0) -- (1,1);
      \\end{tikzpicture}
    };
  \\end{tikzpicture}
  \\caption{A}
\\end{figure}

Last words.
\\end{document}
After.
";

#[test]
fn the_preamble_the_document_lines_comments_and_blank_lines_sync_nowhere() {
    for line in [0, 1, 2, 3, 4, 7, 19, 21, 22, 23, 24] {
        assert_eq!(
            sync_lines(PICTURED, line),
            SyncLines::Nowhere,
            "line {line}"
        );
    }
}

#[test]
fn a_line_in_a_picture_syncs_the_outermost_picture_whose_begin_is_its_first_line() {
    for line in [10, 13, 16] {
        assert_eq!(
            sync_lines(PICTURED, line),
            SyncLines::Whole(10..=16),
            "line {line}"
        );
    }
}

#[test]
fn other_lines_sync_within_their_environment_or_else_their_paragraph() {
    let within = |line, range| SyncLines::Within { line, range };
    assert_eq!(sync_lines(PICTURED, 9), within(9, 8..=18));
    assert_eq!(sync_lines(PICTURED, 17), within(17, 8..=18));
    assert_eq!(sync_lines(PICTURED, 6), within(6, 4..=6));
    assert_eq!(sync_lines(PICTURED, 20), within(20, 20..=20));
    let chapter = "\\section{One}\n\\label{one}\n\nWords.\n";
    assert_eq!(sync_lines(chapter, 2), within(2, 1..=2));
    let listed = "\\begin{document}\n\\begin{figure}\n\\begin{itemize}\n\\item one\n\\end{itemize}\n\\end{figure}\n\\end{document}\n";
    assert_eq!(sync_lines(listed, 4), within(4, 3..=5));
}

#[test]
fn a_forward_search_tries_its_line_then_after_then_before_and_never_leaves_its_range() {
    let synctex = SyncTex::read(TWO_PAGES.to_vec()).unwrap();
    let first = |line, range| {
        let found = synctex.forward(1, &SyncLines::Within { line, range });
        found.first().map(|at| (at.page, at.v))
    };
    // Lines 4 and 6 are on page 1, 7 and 8 on page 2, and the rest typeset nothing.
    assert_eq!(first(2, 1..=3), None);
    assert_eq!(first(3, 1..=4), first(4, 4..=4));
    assert_eq!(first(5, 4..=6), first(6, 6..=6));
    assert_eq!(first(9, 4..=9), first(8, 8..=8));
    assert_eq!(first(1, 1..=9), first(4, 4..=4));
    assert!(synctex.forward(1, &SyncLines::Nowhere).is_empty());
}

#[test]
fn a_whole_picture_is_its_largest_box_on_its_first_page() {
    // Two pages' larger box is on page 2, and the labels figure's caption comes before its larger rule.
    for (bytes, lines) in [(TWO_PAGES, 4..=8), (LABELS, 16..=21)] {
        let synctex = SyncTex::read(bytes.to_vec()).unwrap();
        let all = lines.clone().flat_map(|line| synctex.forward(1, &at(line)));
        let first = all.filter(|at| at.page == 1);
        let largest = first.map(|at| at.width * at.height).fold(0.0, f32::max);
        let whole = synctex.forward(1, &SyncLines::Whole(lines));
        let [whole] = &whole[..] else {
            panic!("one box")
        };
        assert_eq!((whole.page, whole.width * whole.height), (1, largest));
    }
}

#[test]
fn a_word_is_found_in_the_pdf_by_the_words_around_it() {
    let text = pages(json!([{ "page": 3, "text": "the world and the world turns", "near": [] }]));
    let hit = in_pdf("the \\emph{world} turns", 11, &text);
    assert_eq!(hit, json!({ "page": 3, "start": 18, "end": 23 }));
    let ligature = pages(json!([{ "page": 1, "text": "the ﬁrst", "near": [] }]));
    assert_eq!(
        in_pdf("the first", 5, &ligature),
        json!({ "page": 1, "start": 4, "end": 8 })
    );
    let short = pages(json!([{ "page": 1, "text": "world", "near": [] }]));
    assert_eq!(in_pdf("worldwide", 2, &short), Value::Null);
}

#[test]
fn a_word_twice_in_the_pdf_needs_the_box_synctex_gives() {
    let twice = json!([{ "page": 1, "text": "a cat. a cat.", "near": [] }]);
    assert_eq!(in_pdf("cat", 1, &pages(twice)), Value::Null);
    for length in [3, u32::MAX] {
        let near = pages(json!([{
            "page": 1,
            "text": "a cat. a cat.",
            "near": [{ "start": 9, "length": length }]
        }]));
        assert_eq!(
            in_pdf("cat", 1, &near),
            json!({ "page": 1, "start": 9, "end": 12 }),
            "length {length}"
        );
    }
}

#[test]
fn a_click_in_the_pdf_is_found_in_the_source_near_its_line() {
    let source = "world\nHello \\emph{world}.\nthree";
    assert_eq!(find_in_source(source, 2, "Hello world.", 7), Some((2, 13)));
    assert_eq!(find_in_source(source, 2, "Hello world.", 40), None);
}

#[test]
fn a_documents_lines_read_on_from_its_checkpoints_match_a_scan_of_its_whole_text() {
    let (preamble, body) = PICTURED.split_once("\\begin{document}\n").unwrap();
    let body = body.split_once("\\end{document}").unwrap().0.repeat(4);
    let items = "\\item one\n\n% a note\n\\item two\n".repeat(140);
    let verbatim = "\\begin{verbatim}\n\n\\end{verbatim}";
    let long = format!(
        "{preamble}\\begin{{document}}\n{body}\\begin{{itemize}}\n{items}\\end{{itemize}}\n{verbatim}\nEnd.\n\\end{{document}}\nAfter.\n"
    );
    let chapter = "\\section{One}\n\\label{one}\n\nWords.\n";
    let unclosed = "\\begin{document}\nWords.\n\\begin{itemize}\n\\item one\n";
    let same = |doc: &mut SourceDocument, text: &str| {
        for line in (0..=text.lines().count() as u32 + 1).rev() {
            assert_eq!(doc.sync_lines(line), sync_lines(text, line), "line {line}");
        }
    };
    for text in [PICTURED, &long, chapter, unclosed] {
        let mut doc = SourceDocument::new(text);
        same(&mut doc, text);
        doc.edit(text.len() as u32 / 2, 0, "\n\\begin{quote}\n");
        let edited = doc.text();
        same(&mut doc, &edited);
    }
}

#[test]
fn a_label_names_its_innermost_environment_its_item_or_its_heading() {
    let text = "\\begin{document}\n\\section{Intro}\n\\label{sec:intro}\nText.\n\\begin{figure}\n\\begin{center}\n\\begin{subfigure}{.5\\textwidth}\n\\includegraphics{a}\\label{sub:a}\n\\end{subfigure}\n\\caption{A}\\label{fig:a}\n\\end{center}\n\\end{figure}\n\\begin{equation}\\label{eq:e}\nE = mc^2\n\\end{equation}\n\\begin{enumerate}\n\\item First\\label{it:one}\n\\end{enumerate}\nSee \\label{p:here} this.\n\\end{document}\n";
    assert_eq!(labelled_lines(text, 3), 2..=3);
    assert_eq!(labelled_lines(text, 8), 7..=9);
    assert_eq!(labelled_lines(text, 10), 5..=12);
    assert_eq!(labelled_lines(text, 13), 13..=15);
    assert_eq!(labelled_lines(text, 17), 17..=17);
    assert_eq!(labelled_lines(text, 19), 19..=19);
    assert_eq!(labelled_lines("\\label{x}", 1), 1..=1);
    let listing = "\\begin{lstlisting}[label=l]\nx\n\\end{lstlisting}";
    assert_eq!(labelled_lines(listing, 1), 1..=3);
}

#[test]
fn an_area_joins_every_box_typeset_from_its_lines_on_their_first_page() {
    let synctex = SyncTex::read(TWO_PAGES.to_vec()).unwrap();
    let one = first_area(&synctex, 1, 4..=4).unwrap();
    let line = synctex.forward(1, &at(4)).remove(0);
    assert_eq!((one.page, one.h, one.v), (line.page, line.h, line.v));
    assert_eq!(first_area(&synctex, 1, 1..=9).unwrap().page, 1);
    assert!(first_area(&synctex, 1, 900..=901).is_none());
    let labels = SyncTex::read(LABELS.to_vec()).unwrap();
    let boxes = (16..=21).flat_map(|line| labels.forward(1, &at(line)));
    let tallest = boxes.map(|at| at.height).fold(0.0, f32::max);
    let figure = first_area(&labels, 1, 16..=21).unwrap();
    assert!(figure.height > tallest, "{figure:?} is one box");
}

#[test]
fn areas_follow_page_order_when_tex_typesets_source_lines_out_of_order() {
    let text = b"SyncTeX Version:1\nInput:1:main.tex\nOutput:pdf\n\
        Magnification:1000\nUnit:1\nX Offset:0\nY Offset:0\nContent:\n\
        {1\n[1,3:0,100:100,100,0\n(1,2:0,20:100,10,0\ng1,2:10,20\n)\n]\n}1\n\
        {2\n[1,3:0,100:100,100,0\n(1,1:0,20:100,10,0\ng1,1:10,20\n)\n]\n}2\n\
        Postamble:\n";
    let synctex = SyncTex::read(text.to_vec()).unwrap();
    let areas = synctex.areas(1, 1..=2, false);
    let pages: Vec<_> = areas.iter().map(|(area, _)| area.page).collect();
    assert_eq!(pages, [1, 2]);
}

#[test]
fn a_paragraph_over_a_page_break_has_an_area_on_each_page_running_over_where_its_line_does() {
    // The log: Overfull \hbox (55.00122pt too wide) in paragraph at lines 5--14, the line on page 2.
    let synctex = SyncTex::read(include_bytes!("fixtures/overfull.synctex").to_vec()).unwrap();
    let areas = synctex.areas(1, 5..=14, true);
    let pages: Vec<(i32, f32)> = areas
        .iter()
        .map(|(area, over)| (area.page, *over))
        .collect();
    assert!(
        matches!(pages[..], [(1, first), (2, second)] if first < 0.5 && (second - 55.0).abs() < 1.0),
        "{areas:?}"
    );
    let width = |page: usize| areas[page].0.width;
    assert!((width(1) - width(0) - pages[1].1).abs() < 0.5, "{areas:?}");
    assert_eq!(first_area(&synctex, 1, 5..=14).unwrap().page, 1);
}

#[test]
fn a_bad_paragraphs_area_leaves_out_a_pages_foot_and_its_own_footnote() {
    // The log: Underfull \hbox (badness 10000) in paragraph at lines 7--8. TeX ships page 1 on line 8, and the
    // paragraph is the first of page 2, with another between it and its footnote.
    let synctex = SyncTex::read(include_bytes!("fixtures/underfull.synctex").to_vec()).unwrap();
    let areas = synctex.areas(1, 7..=8, true);
    assert!(
        matches!(&areas[..], [(area, _)] if area.page == 2 && area.height < 40.0),
        "{areas:?}"
    );
    let kept = first_area(&synctex, 1, 7..=8).unwrap();
    assert!(kept.page == 2 && kept.height > 400.0, "{kept:?}");
}

#[test]
fn a_labels_area_holds_what_it_names_and_not_its_neighbours() {
    let synctex = SyncTex::read(LABELS.to_vec()).unwrap();
    let text = include_str!("fixtures/labels.tex");
    let area = |line| first_area(&synctex, 1, labelled_lines(text, line)).unwrap();
    let top = |shown: &Shown| shown.v - shown.height;
    let paragraph = synctex.forward(1, &at(8)).remove(0);
    let equation = area(10);
    assert!(
        top(&equation) > paragraph.v,
        "{equation:?} reaches up to the paragraph before it"
    );
    assert!(equation.height < 30.0, "{equation:?}");
    let figure = area(20);
    assert!(
        figure.height > 56.0,
        "{figure:?} misses the rule or the caption"
    );
    let theorem = area(22);
    assert!(
        top(&theorem) > figure.v,
        "{theorem:?} reaches up to the figure before it"
    );
    let heading = area(6);
    assert!(
        heading.v < equation.v && heading.height < 20.0,
        "{heading:?}"
    );
}

#[test]
fn a_page_lists_the_lines_it_typesets_from_each_input() {
    let synctex = SyncTex::read(TWO_PAGES.to_vec()).unwrap();
    let on = |page| synctex.page_lines(page).unwrap();
    let main = |lines: &[(&str, i32, i32)]| {
        let (_, first, last) = *lines
            .iter()
            .find(|(name, ..)| *name == "/p/./main.tex")
            .unwrap();
        (first, last)
    };
    let (first, last) = main(&on(1));
    assert!(first <= 4 && (4..7).contains(&last), "{:?}", on(1));
    let (first, last) = main(&on(2));
    assert!(first <= 7 && 7 <= last, "{:?}", on(2));
    assert!(synctex.page_lines(3).is_none());
}
