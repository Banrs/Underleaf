use texlocal_latex::diff::{self, DiffLine};
use texlocal_latex::logparse::{aux_inputs, label_number};
use texlocal_latex::search::{Query, score};
use texlocal_latex::syntax::{Installed, TextEdit};
use texlocal_latex::utf16;

/// A diff's rows a line each, as a patch writes them: ` ` before a line in both, `-` and `+` before one taken out and
/// put in, and how many are left out between bars.
fn patch(old: &str, new: &str) -> String {
    let rows = diff::compare(old, new).into_iter().map(|row| match row {
        DiffLine::Same(line) => format!(" {line}\n"),
        DiffLine::Removed(line) => format!("-{line}\n"),
        DiffLine::Added(line) => format!("+{line}\n"),
        DiffLine::Skipped(count) => format!("|{count}|\n"),
    });
    rows.collect()
}

#[test]
fn a_diff_shows_three_lines_around_each_change() {
    let old = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj";
    let changed = "|1|\n b\n c\n d\n-e\n+E\n f\n g\n h\n|2|\n";
    assert_eq!(patch(old, &old.replace('e', "E")), changed);
    assert_eq!(patch("a\nb\nc", "a\nx\nb\nc"), " a\n+x\n b\n c\n");
    assert_eq!(patch(old, old), "");
    assert_eq!(patch("a", "a\n"), " a\n+\n");
    assert_eq!(patch("", "a\n"), "+a\n");
}

#[test]
fn a_delta_keeps_to_whole_characters() {
    assert_eq!(diff::delta("aéb", "aèb"), (1, 2, "è"));
    assert_eq!(diff::delta("same", "same"), (4, 0, ""));
    let edit = TextEdit {
        start: 4,
        length: 0,
        text: "c".into(),
    };
    assert_eq!(diff::edit_to("aé😀b", "aé😀cb"), Some(edit));
    assert_eq!(diff::edit_to("same", "same"), None);
}

#[test]
fn a_line_maps_back_across_a_change_to_the_line_it_stands_for() {
    let old = "a\nb\nc\nd";
    let map = |new: &str, lines: &[u32]| -> Vec<u32> {
        let lines = lines.iter();
        lines.map(|&line| diff::map_line(old, new, line)).collect()
    };
    assert_eq!(map(old, &[1, 2, 3, 4]), [1, 2, 3, 4]);
    assert_eq!(map("a\nB\nc\nd", &[1, 2, 3, 4]), [1, 2, 3, 4]);
    assert_eq!(map("a\nb\nx\ny\nc\nd", &[2, 3, 4, 5, 6]), [2, 3, 3, 3, 4]);
    assert_eq!(map("a\nd", &[1, 2]), [1, 4]);
    assert_eq!(map("a\nb\nc\nd\ne", &[4, 5]), [4, 4]);
}

#[test]
fn search_finds_places_in_utf16_columns() {
    let text = "Ünïcode café\n😀 Café cafés";
    let found = |query: &str, match_case, whole_word, text: &str| -> Vec<_> {
        let places = Query::new(query, match_case, whole_word).places(text);
        places
            .iter()
            .map(|p| (p.line, p.column, p.length))
            .collect()
    };
    let places = |match_case, whole_word| found("café", match_case, whole_word, text);
    assert_eq!(places(false, false), [(1, 8, 4), (2, 3, 4), (2, 8, 4)]);
    assert_eq!(places(false, true), [(1, 8, 4), (2, 3, 4)]);
    assert_eq!(places(true, false), [(1, 8, 4), (2, 8, 4)]);
    assert_eq!(found("", false, false, text), []);
    let text = "word\\footnote{a}\\footnotetext{b}";
    assert_eq!(found("\\footnote", true, true, text), [(1, 4, 9)]);
    let emoji = found("😀a", false, false, "😀A x 😀a😀A");
    assert_eq!(emoji, [(1, 0, 3), (1, 6, 3), (1, 9, 3)]);
}

#[test]
fn quick_open_scores_word_starts_above_letters_inside_words() {
    let (starts, inside) = (score("mf", "main_file.tex"), score("mf", "myfile.tex"));
    assert!(starts.unwrap() > inside.unwrap());
    assert!(score("MF", "mainFile").unwrap() >= starts.unwrap());
    assert_eq!(score("fm", "main_file.tex"), None);
}

#[test]
fn utf16_offsets_fall_between_whole_characters() {
    assert_eq!(utf16::len("a😀b"), 4);
    let offsets = [0, 1, 2, 3, 4, 5].map(|units| utf16::byte_offset("a😀b", units));
    assert_eq!(offsets, [Some(0), Some(1), None, Some(5), Some(6), None]);
    let units: Vec<u16> = "aé😀".encode_utf16().collect();
    assert_eq!(utf16::lossy(&units), "aé😀");
    assert_eq!(utf16::lossy(&[0xD800, 0x61]), "\u{FFFD}a");
}

#[test]
fn a_label_is_numbered_from_the_aux_files() {
    let aux =
        "\\newlabel{fig}{{2.1}{4}{Caption}{figure.2}{}}\n\\@input{ch.aux}\n\\@input{app.aux}\n";
    assert_eq!(label_number(aux, "fig").as_deref(), Some("2.1 on page 4"));
    assert_eq!(label_number(aux, "fi"), None);
    assert_eq!(aux_inputs(aux).collect::<Vec<_>>(), ["ch.aux", "app.aux"]);
}

#[test]
fn ls_r_lists_what_tex_and_bibtex_can_load() {
    let ls_r = "% ls-R -- filename database\n./tex/latex/amsmath:\namsthm.sty\namsmath.sty\n./tex/latex/base:\narticle.cls\nsize10.clo\n./bibtex/bst/base:\nplain.bst\n./doc/latex/foo:\nfoo.sty\n./tex/plain/base:\nplain.tex\n";
    let installed = Installed {
        packages: vec!["amsmath".into(), "amsthm".into()],
        classes: vec!["article".into()],
        styles: vec!["plain".into()],
        inputs: vec!["plain".into()],
    };
    assert_eq!(Installed::from_ls_r(ls_r), installed);
}

#[test]
fn a_diff_keeps_unchanged_lines_between_distant_edits() {
    let old: String = (0..3000).map(|i| format!("line {i}\n")).collect();
    let new = old
        .replacen("line 0\n", "first\n", 1)
        .replace("line 2999\n", "last\n");
    let first = "-line 0\n+first\n line 1\n line 2\n line 3\n|2992|\n";
    let last = " line 2996\n line 2997\n line 2998\n-line 2999\n+last\n";
    assert_eq!(patch(&old, &new), format!("{first}{last}"));
}

#[test]
fn a_diff_can_replace_every_line_of_a_large_file() {
    let old = "old\n".repeat(2100);
    let new = "new\n".repeat(2100);
    let rows = "-old\n".repeat(2100) + &"+new\n".repeat(2100);
    assert_eq!(patch(&old, &new), rows);
}

#[test]
fn short_diffs_reconstruct_both_texts_with_the_fewest_edits() {
    let mut texts = vec![vec![]];
    for len in 1..=4 {
        for bits in 0..1 << len {
            let letter = |i| if bits & (1 << i) == 0 { "a" } else { "b" };
            texts.push((0..len).map(letter).collect());
        }
    }
    for a in &texts {
        for b in &texts {
            let rows = patch(&a.join("\n"), &b.join("\n"));
            if a == b {
                assert!(rows.is_empty());
                continue;
            }
            let mut lengths = vec![vec![0usize; b.len() + 1]; a.len() + 1];
            for (i, x) in a.iter().enumerate() {
                for (j, y) in b.iter().enumerate() {
                    lengths[i + 1][j + 1] = if x == y {
                        lengths[i][j] + 1
                    } else {
                        lengths[i][j + 1].max(lengths[i + 1][j])
                    };
                }
            }
            let side = |without: char| {
                let kept = rows.lines().filter(|row| !row.starts_with(without));
                kept.map(|row| &row[1..]).collect::<Vec<_>>()
            };
            assert_eq!(&side('+'), a);
            assert_eq!(&side('-'), b);
            // Four-line inputs need no folded context.
            let edits = rows.lines().filter(|row| !row.starts_with(' ')).count();
            assert_eq!(edits, a.len() + b.len() - 2 * lengths[a.len()][b.len()]);
        }
    }
}
