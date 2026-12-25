mod common;

use common::{caret, edits, made, range};
use serde_json::{Value, json};
use texlocal_latex::syntax::{Source, SourceDocument};
use texlocal_latex::utf16;

/// The text without its `‸`, and the place it marked, or else the start of the table's second line.
fn placed(text: &str) -> (String, u32) {
    if let Some(at) = text.find('‸') {
        return (text.replace('‸', ""), utf16::len(&text[..at]) as u32);
    }
    let begin = ["\\begin{tabular", "\\begin{array", "\\begin{longtable"]
        .iter()
        .find_map(|begin| text.find(begin))
        .unwrap();
    let line = begin + text[begin..].find('\n').unwrap() + 1;
    (text.to_owned(), utf16::len(&text[..line]) as u32)
}

fn grid(text: &str) -> Value {
    called(text, "TableAt", json!({})).0
}

fn rows(grid: &Value) -> &Vec<Value> {
    grid["rows"].as_array().unwrap()
}

fn cells(text: &str) -> Vec<Vec<String>> {
    let written = |cell: &Value| cell["text"].as_str().unwrap().to_owned();
    let row = |row: &Value| {
        let cells = row["cells"].as_array().unwrap().iter();
        cells.map(written).collect()
    };
    rows(&grid(text)).iter().map(row).collect()
}

fn called(text: &str, call: &str, mut args: Value) -> (Value, String) {
    let (text, at) = placed(text);
    args["selection"] = caret(at);
    made(&text, call, args)
}

/// The text once a call's change is made.
fn edited(text: &str, call: &str, args: Value) -> String {
    called(text, call, args).1
}

/// The selected text once a call's change is made, and the line it is on.
fn selected(text: &str, call: &str, args: Value) -> (usize, String) {
    let (change, text) = called(text, call, args);
    let at = |end: &str| change["selections"][0][end].as_u64().unwrap() as usize;
    let units: Vec<u16> = text.encode_utf16().collect();
    let (before, after) = units.split_at(at("start"));
    let line = before.iter().filter(|&&u| u == b'\n' as u16).count();
    (line, String::from_utf16_lossy(&after[..at("length")]))
}

fn set(table: &str, row: u32, cell: u32, text: &str) -> String {
    let args = json!({ "row": row, "cell": cell, "text": text });
    edited(table, "SetTableCell", args)
}

fn insert_row(table: &str, row: u32, below: bool) -> String {
    let args = json!({ "row": row, "below": below });
    edited(table, "InsertTableRow", args)
}

fn delete_row(table: &str, row: u32) -> String {
    edited(table, "DeleteTableRow", json!({ "row": row }))
}

fn insert_column(table: &str, column: u32, right: bool) -> String {
    let args = json!({ "column": column, "right": right });
    edited(table, "InsertTableColumn", args)
}

fn delete_column(table: &str, column: u32) -> String {
    edited(table, "DeleteTableColumn", json!({ "column": column }))
}

fn align(table: &str, column: u32, align: &str) -> String {
    let args = json!({ "column": column, "align": align });
    edited(table, "AlignTableColumn", args)
}

/// `table` with `line` put in above the one that starts with `next`.
fn above(table: &str, next: &str, line: &str) -> String {
    table.replacen(&format!("\n{next}"), &format!("\n{line}\n{next}"), 1)
}

/// `table` without the lines that have one of `marks` in them.
fn without(table: &str, marks: &[&str]) -> String {
    let marked = |line: &&str| marks.iter().any(|mark| line.contains(mark));
    let kept = table.split('\n').filter(|line| !marked(line));
    kept.collect::<Vec<_>>().join("\n")
}

/// The id of the error a call is refused with.
fn refused(table: &str, call: &str, mut args: Value) -> &'static str {
    let (text, at) = placed(table);
    args["selection"] = caret(at);
    let refused = Source::call(&mut SourceDocument::new(&text), call, args);
    refused.unwrap_err().id
}

fn refusal(text: &str) -> String {
    let refused = &grid(text)["refused"]["id"];
    refused.as_str().unwrap_or_default().to_owned()
}

/// A table with its first column padded again for `Baseline` in place of `Base`.
fn with_baseline(table: &str) -> String {
    let wider = table.replace("Model & ", "Model    & ");
    let wider = wider.replace("Base  & ", "Baseline & ");
    wider.replace("Large & ", "Large    & ")
}

/// A table with its second column padded again for `P` in place of `Params`.
fn with_p(table: &str) -> String {
    let narrower = table.replace("Params & ", "P    & ");
    let narrower = narrower.replace("110M   & ", "110M & ");
    narrower.replace("340M   & ", "340M & ")
}

const BOOKTABS: &str = r"\begin{table}
  \centering
  \begin{tabular}{@{}lrr@{}}
    \toprule
    Model & Params & Score \\
    \midrule
    Base  & 110M   & 81.2  \\
    Large & 340M   & 84.6  \\
    \bottomrule
  \end{tabular}
\end{table}";

const RULED: &str = r"\begin{tabular}{|l|c|r|}
\hline
Name & Age & City \\ \hline
Ada & 36 & London \\ \hline
Bob & 41 & Paris \\ \hline
\end{tabular}";

const SPANNED: &str = r"\begin{tabular}{lcccc}
\toprule
 & \multicolumn{2}{c}{Train} & \multicolumn{2}{c}{Test} \\
\cmidrule(lr){2-3} \cmidrule(lr){4-5}
Model & Acc & F1 & Acc & F1 \\
\midrule
A & 0.9 & 0.8 & 0.7 & 0.6 \\
\bottomrule
\end{tabular}";

const COMMENTED: &str = r"\begin{tabular}{lr}
  % the header
  Item & Cost \\ % in pounds
  Tea & 3 \\
  % a gap
  Cake & 5
\end{tabular}";

const NEWLINED: &str = r"\begin{tabular}{|l|l|}
\hline
Name & City\tabularnewline
\hline
Ada & London\tabularnewline[2pt]
Bob & Paris\tabularnewline*
\hline
\end{tabular}";

const LONG: &str = r"\begin{longtable}{lrr}
  \caption{Results}\label{tab:results} \\
  \toprule
  Model & Params & Score \\
  \midrule
  \endfirsthead
  \caption[]{Results, continued} \\
  \toprule
  Model & Params & Score \\
  \midrule
  \endhead
  \midrule
  \multicolumn{3}{r}{Continued on the next page} \\
  \endfoot
  \bottomrule
  \endlastfoot
  Base  & 110M   & 81.2  \\
  Large & 340M   & 84.6  \\
\end{longtable}";

const LONG_RULED: &str = r"\begin{longtable}{|l|r|}
\hline
Name & Age \\ \hline \endhead
\hline \endfoot
Ada & 36 \\ \hline
Bob & 41 \\ \hline
\caption{People}
\end{longtable}";

const TIGHT: &str = "\\begin{tabular}{ll}\n\t\ta&b\\\\\n   c&d\\\\\n\\end{tabular}";

#[test]
fn a_booktabs_table_reads_as_columns_rows_and_the_rules_between_them() {
    let grid = grid(BOOKTABS);
    assert_eq!(grid["environment"], "tabular");
    assert_eq!(grid["range"], range(29, 174));
    let column = |align: &str, spec: &str| json!({ "align": align, "width": null, "spec": spec });
    let right = column("right", "r");
    assert_eq!(grid["columns"], json!([column("left", "l"), right, right]));
    assert_eq!(grid["rules"], json!(["@{}", "", "", "@{}"]));
    let rows = rows(&grid);
    assert_eq!(rows[0]["before"], json!([r"\toprule"]));
    assert_eq!(rows[1]["before"], json!([r"\midrule"]));
    assert_eq!(rows[2]["before"], json!([]));
    assert_eq!(rows[0]["end"], r"\\");
    assert_eq!(grid["after"], json!([r"\bottomrule"]));
    let cell = json!({ "text": "110M", "range": range(124, 4), "columns": 1 });
    assert_eq!(rows[1]["cells"][1], cell);
    assert_eq!(grid["refused"], Value::Null);
    let read = [
        ["Model", "Params", "Score"],
        ["Base", "110M", "81.2"],
        ["Large", "340M", "84.6"],
    ];
    assert_eq!(cells(BOOKTABS), read);
}

#[test]
fn outside_a_table_there_is_no_grid() {
    let text = "Text ‸here.\n\\begin{tabular}{l}\na\n\\end{tabular}";
    assert_eq!(grid(text), Value::Null);
    let args = json!({ "row": 0, "cell": 0, "text": "x" });
    assert_eq!(called(text, "SetTableCell", args).0, Value::Null);
}

#[test]
fn rules_after_a_rows_end_on_its_line_go_with_that_row() {
    let grid = grid(RULED);
    let rows = rows(&grid);
    assert_eq!(rows[0]["before"], json!([r"\hline"]));
    assert_eq!(rows[0]["after"], json!([r"\hline"]));
    assert_eq!(rows[1]["before"], json!([]));
    assert_eq!(grid["rules"], json!(["|", "|", "|", "|"]));
}

#[test]
fn paragraph_columns_keep_their_widths_and_what_comes_before_them() {
    let text = r"\begin{tabular}{p{3cm}>{\raggedright\arraybackslash}p{5cm}}
Term & Definition \\
Grid & Cells that each hold their own \LaTeX{}. \\
\end{tabular}";
    let columns = json!([
        { "align": null, "width": "3cm", "spec": "p{3cm}" },
        { "align": null, "width": "5cm", "spec": r">{\raggedright\arraybackslash}p{5cm}" },
    ]);
    assert_eq!(grid(text)["columns"], columns);
    let read = ["Grid", r"Cells that each hold their own \LaTeX{}."];
    assert_eq!(cells(text)[1], read);
}

#[test]
fn a_multicolumn_cell_spans_its_columns() {
    let grid = grid(SPANNED);
    let header = grid["rows"][0]["cells"].as_array().unwrap();
    let spans: Vec<&Value> = header.iter().map(|cell| &cell["columns"]).collect();
    assert_eq!(spans, [1, 2, 2]);
    assert_eq!(header[1]["text"], r"\multicolumn{2}{c}{Train}");
    let rules = json!([r"\cmidrule(lr){2-3}", r"\cmidrule(lr){4-5}"]);
    assert_eq!(grid["rows"][1]["before"], rules);
}

#[test]
fn ampersands_and_row_ends_count_only_at_the_tables_own_level() {
    let text = r"\begin{tabular}{ll}
R\&D & 5\% of $x$ \\
$\begin{aligned} a &= b \\ c &= d \end{aligned}$ & {x & y} \\
\verb|&| & \begin{tabular}{c} in \\ out \end{tabular} \\
\end{tabular}";
    let maths = r"$\begin{aligned} a &= b \\ c &= d \end{aligned}$";
    let nested = r"\begin{tabular}{c} in \\ out \end{tabular}";
    let read = [
        [r"R\&D", r"5\% of $x$"],
        [maths, "{x & y}"],
        [r"\verb|&|", nested],
    ];
    assert_eq!(cells(text), read);
    let inner = text.replace("{c} in", "{c} i‸n");
    assert_eq!(cells(&inner), [["in"], ["out"]]);
}

#[test]
fn comments_between_rows_and_a_last_row_without_its_end_are_read() {
    let grid = grid(COMMENTED);
    let rows = rows(&grid);
    assert_eq!(rows[0]["before"], json!(["% the header"]));
    assert_eq!(rows[0]["after"], json!(["% in pounds"]));
    assert_eq!(rows[2]["before"], json!(["% a gap"]));
    assert_eq!(rows[2]["end"], "");
    let read = [["Item", "Cost"], ["Tea", "3"], ["Cake", "5"]];
    assert_eq!(cells(COMMENTED), read);
}

#[test]
fn tabularx_array_and_repeated_columns_read_too() {
    let text = "\\begin{tabularx}{\\linewidth}{lX}\nKey & Value \\\\[2pt]\n\\end{tabularx}";
    let tabularx = grid(text);
    assert_eq!(tabularx["environment"], "tabularx");
    assert_eq!(tabularx["columns"][1]["spec"], "X");
    assert_eq!(tabularx["rows"][0]["end"], r"\\[2pt]");
    let array = "\\[\n  \\begin{array}{cc}\n    1 & 2 \\\\\n    3 & 4\n  \\end{array}\n\\]";
    assert_eq!(cells(array), [["1", "2"], ["3", "4"]]);
    let starred = "\\begin{tabular}{|*{3}{c|}}\na & b & c \\\\\n\\end{tabular}";
    assert_eq!(grid(starred)["rules"], json!(["|", "|", "|", "|"]));
    assert_eq!(cells(TIGHT), [["a", "b"], ["c", "d"]]);
}

#[test]
fn repeated_columns_that_would_write_out_too_long_are_refused_before_they_are_written() {
    let table = |spec: &str| format!("\\begin{{tabular}}{{{spec}}}\na & b \\\\\n\\end{{tabular}}");
    let nested = |levels: usize, inner: &str| {
        (0..levels).fold(inner.to_owned(), |spec, _| format!("*{{2}}{{{spec}}}"))
    };
    for spec in [
        "*{1000000000000000}{c}".to_owned(),
        "*{18446744073709551615}{cc}".to_owned(),
        // Each level alone writes out little, and together they double sixty times.
        nested(60, "c"),
        nested(60, "*{0}{c}"),
        "l*{500}{c}*{500}{c}".to_owned(),
    ] {
        assert_eq!(refusal(&table(&spec)), "table_columns_unread", "{spec}");
    }
    for (spec, columns) in [("*{2}{*{2}{l}}", 4), ("*{0}{c}l*{1}{r}", 2)] {
        let grid = grid(&table(spec));
        assert_eq!(grid["columns"].as_array().unwrap().len(), columns);
    }
}

#[test]
fn a_star_in_column_material_is_not_a_repetition() {
    let table = r"\begin{tabular}{*{2}{l@{\hspace*{1em}}}r}
a & b & c \\
\end{tabular}";
    let written_out = r"l@{\hspace*{1em}}c@{\hspace*{1em}}";
    let centred = table.replace(r"*{2}{l@{\hspace*{1em}}}", written_out);
    assert_eq!(align(table, 1, "center"), centred);
}

#[test]
fn a_table_the_grid_cant_fully_read_is_refused_with_the_reason() {
    let table =
        |spec: &str, body: &str| format!("\\begin{{tabular}}{{{spec}}}\n{body}\n\\end{{tabular}}");
    let two = |body: &str| table("ll", body);
    let long = |body: &str| format!("\\begin{{longtable}}{{ll}}\n{body}\n\\end{{longtable}}");
    let too_wide = r"a & \multicolumn{18446744073709551615}{l}{b} \\";
    let coloured = r"\rowcolor{gray}\multicolumn{2}{c}{Head} \\";
    let headed = "A & B \\\\\n\\endhead\na & b \\\\";
    // The optional argument must not extend a row into text after the table.
    let outside = two(r"a & b \\[2pt") + "\nOutside ]";
    let unended = "\\begin{tabular}{ll}\na & b \\\\\n".to_owned();
    for (text, reason) in [
        (two(r"a & b & c \\"), "table_row_too_long"),
        (two(too_wide), "table_row_too_long"),
        (two(r"\multicolumn{3}{c}{a} \\"), "table_row_too_long"),
        (table("l>{a}<{b}l", r"a & b \\"), "table_columns_unread"),
        (table("lS", r"a & 1.5 \\"), "table_columns_unread"),
        (two(r"\multicolumn{two}{c}{a} \\"), "table_columns_unread"),
        (two(coloured), "table_columns_unread"),
        (two(r"\multirow{2}{*}{a} & b \\ & c \\"), "table_multirow"),
        (
            two(r"\multicolumn{2}{c}{\multirow{2}{*}{a}} \\"),
            "table_multirow",
        ),
        (two(r"a & {b \\"), "table_unbalanced"),
        (outside, "table_unbalanced"),
        (unended, "never_ended"),
        (two(r"a & b \cr c \\"), "table_rows_made"),
        (two(r"\input{rows}"), "table_rows_made"),
        (two(headed), "table_rows_made"),
        (two("\\caption{People} \\\\\na & b \\\\"), "table_rows_made"),
        (long("A & B \\endhead\na & b \\\\"), "table_rows_made"),
        (long("a & \\caption{People} \\\\"), "table_rows_made"),
        (long("\\caption{People} & b \\\\"), "table_rows_made"),
        (long("{\\endhead}\na & b \\\\"), "table_rows_made"),
        (long("a & b \\kill\nc & d \\\\"), "table_rows_made"),
    ] {
        assert_eq!(refusal(&text), reason, "{text}");
        assert_eq!(grid(&text)["rows"], json!([]), "{text}");
        let args = json!({ "row": 0, "below": true });
        assert_eq!(refused(&text, "InsertTableRow", args), reason, "{text}");
    }
    let nested = r"\begin{tabular}{l} \multirow{2}{*}{a} \end{tabular} \\";
    assert_eq!(refusal(&table("l", nested)), "");
}

#[test]
fn setting_a_cell_changes_only_its_text() {
    let set = |row, cell, text: &str| set(RULED, row, cell, text);
    assert_eq!(set(1, 2, "Cambridge"), RULED.replace("London", "Cambridge"));
    assert_eq!(set(1, 0, "Q&A"), RULED.replace("Ada", r"Q\&A"));
    assert_eq!(set(1, 0, r"R\&D"), RULED.replace("Ada", r"R\&D"));
    for text in ["[n]", "*"] {
        let table = self::set(TIGHT, 1, 0, text);
        assert_eq!(table, TIGHT.replace("c&d", &format!("{{}}{text}&d")));
    }
    let maths = r"$\begin{aligned} a &= b \end{aligned}$";
    assert_eq!(set(1, 0, maths), RULED.replace("Ada", maths));
    assert_eq!(set(1, 1, ""), RULED.replace("Ada & 36 &", "Ada & &"));
    assert_eq!(set(1, 0, ""), RULED.replace("Ada & 36", "& 36"));
    let typing = RULED.replacen("Ada", "Ad‸a", 1);
    let args = json!({ "row": 1, "cell": 0, "text": "Q&A" });
    let after = RULED.find("Ada").unwrap() + r"Q\&A".len();
    let (change, _) = called(&typing, "SetTableCell", args);
    assert_eq!(change["selections"][0], caret(after as u32));
}

#[test]
fn text_set_in_a_cell_is_escaped_or_refused_where_it_would_reach_past_the_cell() {
    let set = |text: &str| set(RULED, 1, 1, text);
    let written = |text: &str| RULED.replace("36", text);
    assert_eq!(set("50% & more"), written(r"50\% \& more"));
    assert_eq!(set(r"\textbf{5%}"), written(r"\textbf{5\%}"));
    assert_eq!(set("% % 100%"), written(r"\% \% 100\%"));
    assert_eq!(set("a % one\nb%"), written("a % one\nb\\%"));
    for kept in [
        r"5\% of R\&D",
        r"\url{a.org/x%20y} \href{b.org/%7Ec}{c}",
        r"\verb|50% & \\|",
        r"\shortstack{a \\ b} $\begin{array}{c} 1 & 2 \\ 3 & 4 \end{array}$",
    ] {
        assert_eq!(set(kept), written(kept));
        let cells = cells(&set(kept));
        assert_eq!(cells[1], ["Ada", kept, "London"]);
        assert_eq!(cells.len(), 3);
    }
    let wrapped = "\\begin{tabular}{ll}\nTea % hot\n  & 3 \\\\\nMilk & 1\n\\end{tabular}";
    let set = |row, text: &str| self::set(wrapped, row, row, text);
    assert_eq!(set(0, "Coffee % hot"), wrapped.replace("Tea", "Coffee"));
    assert_eq!(set(1, "2 % or so"), wrapped.replace("& 1", "& 2 % or so"));
    let refused = |text: &str| {
        let args = json!({ "row": 1, "cell": 1, "text": text });
        refused(RULED, "SetTableCell", args)
    };
    for text in [r"a \cr b", r"\crcr", r"a \\ b", r"36 \\", r"\\[2pt] \hline"] {
        assert_eq!(refused(text), "table_cell_ends_row", "{text}");
    }
    let (verbatim, centred) = (r"\begin{verbatim}", r"\begin{center}");
    let ended = [r"\end{tabular}", r"{\end{tabular}}"];
    let open = [
        "{", "a}", "$5", r"\(x", r"\verb|a", "a\\", verbatim, centred,
    ];
    for text in open.into_iter().chain(ended) {
        assert_eq!(refused(text), "table_cell_unbalanced", "{text}");
    }
}

#[test]
fn text_set_in_an_empty_cell_gets_the_tables_spaces() {
    let text = "\\begin{tabular}{lll}\na & & c \\\\\n& b & \\\\\n\\end{tabular}";
    let set = |row, cell| set(text, row, cell, "x");
    assert_eq!(set(0, 1), text.replace("a & & c", "a & x & c"));
    assert_eq!(set(1, 0), text.replace("& b & \\", "x & b & \\"));
    assert_eq!(set(1, 2), text.replace("& b & \\", "& b & x \\"));
    let tight = self::set(TIGHT, 1, 0, "");
    assert_eq!(tight, TIGHT.replace("   c&d", "   &d"));
    let padded = r"\begin{tabular}{ll}
  ab & c \\
  a  & d \\
     & e \\
\end{tabular}";
    let set = |text: &str| self::set(padded, 2, 0, text);
    assert_eq!(set("x"), padded.replace("     & e", "  x  & e"));
    assert_eq!(set("wide"), widened(padded, "     & e", "  wide & e"));
}

/// `padded`, whose first column holds `ab` and `a`, once it is padded for a wider cell, which has `row` for `empty`.
fn widened(padded: &str, empty: &str, row: &str) -> String {
    let wide = padded.replace("ab &", "ab   &").replace("a  &", "a    &");
    wide.replace(empty, row)
}

#[test]
fn a_column_padded_into_alignment_is_padded_again() {
    let set = |row, cell, text: &str| set(BOOKTABS, row, cell, text);
    assert_eq!(set(1, 0, "Baseline"), with_baseline(BOOKTABS));
    let longer = BOOKTABS.replace("84.6  \\\\", "84.65 \\\\");
    assert_eq!(set(2, 2, "84.65"), longer);
    assert_eq!(set(0, 1, "P"), with_p(BOOKTABS));
    // Re-padding a different row shouldn't move the caret out of its cell.
    let table = BOOKTABS.replace("Model", "Mo‸del");
    let args = json!({ "row": 1, "cell": 0, "text": "Baseline" });
    let (change, _) = called(&table, "SetTableCell", args);
    assert_eq!(change["selections"][0], caret(placed(&table).1));
}

#[test]
fn adding_a_single_cell_after_an_unterminated_row_keeps_a_visible_blank_row() {
    let table = "\\begin{tabular}{l}\n  a‸\n\\end{tabular}";
    let (change, text) = called(table, "NextTableCell", json!({ "step": 1 }));
    assert_eq!(cells(&text), [["a"], [""]]);
    let added = grid(&text)["rows"][1]["cells"][0]["range"].clone();
    assert_eq!(added, change["selections"][0]);
    assert_eq!(cells(&set(table, 0, 0, "")), [[""]]);
}

#[test]
fn a_trailing_comment_does_not_swallow_an_added_separator() {
    let table = "\\begin{tabular}{ll}\na & b % note\n\\end{tabular}";
    let more = insert_column(table, 1, true);
    assert_eq!(cells(&more), [["a", "b % note", ""]]);
    let more = insert_row(table, 0, true);
    assert_eq!(cells(&more), [["a", "b % note"], ["", ""]]);
    let literal = table.replace("% note", r"\%");
    let more = literal.replace("{ll}", "{lll}").replace(r"\%", r"\% &");
    assert_eq!(insert_column(&literal, 1, true), more);
}

#[test]
fn a_row_is_put_in_at_the_rows_indentation_and_in_their_style() {
    let ruled = above(RULED, "Ada", r"& & \\ \hline");
    assert_eq!(insert_row(RULED, 0, true), ruled);
    assert_eq!(insert_row(RULED, 1, false), ruled);
    let booktabs = above(BOOKTABS, "    Large", r"          &        &       \\");
    assert_eq!(insert_row(BOOKTABS, 1, true), booktabs);
    let tight = above(TIGHT, "   c&d", "\t\t&\\\\");
    assert_eq!(insert_row(TIGHT, 0, true), tight);
    let last = COMMENTED.replace("Cake & 5\n", "Cake & 5 \\\\\n  &\n");
    assert_eq!(insert_row(COMMENTED, 2, true), last);
    let cake = above(COMMENTED, "  Cake", r"  & \\");
    assert_eq!(insert_row(COMMENTED, 2, false), cake);
    let crlf = |s: &str| s.replace('\n', "\r\n");
    for below in [true, false] {
        let inserted = insert_row(&crlf(COMMENTED), 0, below);
        assert_eq!(inserted, crlf(&insert_row(COMMENTED, 0, below)));
    }
    let commented = "\\begin{tabular}{l}\na \\\\ \\hline % note\n\\end{tabular}";
    let more = above(commented, r"\end", r"\\ \hline");
    assert_eq!(insert_row(commented, 0, true), more);
    let args = json!({ "row": 2, "below": true });
    let blank = selected(COMMENTED, "InsertTableRow", args);
    assert_eq!(blank, (6, String::new()));
}

#[test]
fn deleting_a_row_keeps_one_rule_between_the_rows_either_side() {
    for (table, row, gone) in [
        (BOOKTABS, 1, &["Base "][..]),
        (BOOKTABS, 2, &["Large"]),
        (BOOKTABS, 0, &["Model", r"\midrule"]),
        (RULED, 2, &["Bob"]),
        (COMMENTED, 1, &["Tea"]),
        (COMMENTED, 2, &["Cake"]),
        (SPANNED, 0, &["Train", r"\cmidrule"]),
    ] {
        assert_eq!(delete_row(table, row), without(table, gone));
    }
    let two =
        "\\begin{tabular}{l}\n\\toprule\nA \\\\\n\\midrule\nb \\\\\n\\bottomrule\n\\end{tabular}";
    assert_eq!(delete_row(two, 1), without(two, &[r"\midrule", "b \\"]));
    let ruled = "\\begin{tabular}{l}\n\\hline\na \\\\\n\\hline\nb \\\\\n\\hline\n\\end{tabular}";
    let left = ruled.replacen("a \\\\\n\\hline\n", "", 1);
    assert_eq!(delete_row(ruled, 0), left);
    let one = "\\begin{tabular}{l}\nA \\\\\n\\end{tabular}";
    let (kept, _) = called(one, "DeleteTableRow", json!({ "row": 0 }));
    assert_eq!(kept, Value::Null);
}

#[test]
fn a_column_is_put_in_the_spec_and_every_row() {
    let ruled = r"\begin{tabular}{|l|l|c|r|}
\hline
& Name & Age & City \\ \hline
& Ada & 36 & London \\ \hline
& Bob & 41 & Paris \\ \hline
\end{tabular}";
    assert_eq!(insert_column(RULED, 0, false), ruled);
    let last = RULED.replace("{|l|c|r|}", "{|l|c|r|r|}");
    let last = last.replace(r" \\", r" & \\");
    assert_eq!(insert_column(RULED, 2, true), last);
    let booktabs = BOOKTABS
        .replace("{@{}lrr@{}}", "{@{}llrr@{}}")
        .replace("Model & ", "Model & & ")
        .replace("Base  & ", "Base  & & ")
        .replace("Large & ", "Large & & ");
    assert_eq!(insert_column(BOOKTABS, 0, true), booktabs);
    let tight = TIGHT.replace("{ll}", "{lll}");
    let tight = tight.replace("b\\\\", "b&\\\\").replace("d\\\\", "d&\\\\");
    assert_eq!(insert_column(TIGHT, 1, true), tight);
    let unended = COMMENTED
        .replace("{lr}", "{lrr}")
        .replace("Cake & 5", "Cake & 5 &")
        .replace(r"Cost \\", r"Cost & \\")
        .replace(r"3 \\", r"3 & \\");
    assert_eq!(insert_column(COMMENTED, 1, true), unended);
}

#[test]
fn a_column_put_in_across_a_multicolumn_widens_it_and_its_rules() {
    let spanned = r"\begin{tabular}{lccccc}
\toprule
 & \multicolumn{3}{c}{Train} & \multicolumn{2}{c}{Test} \\
\cmidrule(lr){2-4} \cmidrule(lr){5-6}
Model & Acc & & F1 & Acc & F1 \\
\midrule
A & 0.9 & & 0.8 & 0.7 & 0.6 \\
\bottomrule
\end{tabular}";
    assert_eq!(insert_column(SPANNED, 1, true), spanned);
}

#[test]
fn a_column_is_taken_out_of_the_spec_every_row_and_the_rules_over_it() {
    let spanned = r"\begin{tabular}{lccc}
\toprule
 & \multicolumn{2}{c}{Train} & \multicolumn{1}{c}{Test} \\
\cmidrule(lr){2-3} \cmidrule(lr){4-4}
Model & Acc & F1 & F1 \\
\midrule
A & 0.9 & 0.8 & 0.6 \\
\bottomrule
\end{tabular}";
    assert_eq!(delete_column(SPANNED, 3), spanned);
    let first = r"\begin{tabular}{cccc}
\toprule
\multicolumn{2}{c}{Train} & \multicolumn{2}{c}{Test} \\
\cmidrule(lr){1-2} \cmidrule(lr){3-4}
Acc & F1 & Acc & F1 \\
\midrule
0.9 & 0.8 & 0.7 & 0.6 \\
\bottomrule
\end{tabular}";
    assert_eq!(delete_column(SPANNED, 0), first);
    let cline =
        "\\begin{tabular}{lll}\na & b & c \\\\\n\\cline{2-2}\nd & e & f \\\\\n\\end{tabular}";
    let two = "\\begin{tabular}{ll}\na & c \\\\\nd & f \\\\\n\\end{tabular}";
    assert_eq!(delete_column(cline, 1), two);
    let booktabs = BOOKTABS
        .replace("{@{}lrr@{}}", "{@{}lr@{}}")
        .replace("Params & ", "")
        .replace("110M   & ", "")
        .replace("340M   & ", "");
    assert_eq!(delete_column(BOOKTABS, 1), booktabs);
    let commented = COMMENTED
        .replace("{lr}", "{l}")
        .replace(" & Cost", "")
        .replace(" & 3", "")
        .replace(" & 5", "");
    assert_eq!(delete_column(COMMENTED, 1), commented);
    let argument = "\\begin{tabular}{ll}\n  a & [1] \\\\\n  b & *2 \\\\\n\\end{tabular}";
    let guarded = "\\begin{tabular}{l}\n  {}[1] \\\\\n  {}*2 \\\\\n\\end{tabular}";
    assert_eq!(delete_column(argument, 0), guarded);
    let one = "\\begin{tabular}{l}\na \\\\\n\\end{tabular}";
    let (kept, _) = called(one, "DeleteTableColumn", json!({ "column": 0 }));
    assert_eq!(kept, Value::Null);
}

#[test]
fn a_columns_alignment_is_set_in_the_spec_alone() {
    let left = RULED.replace("{|l|c|r|}", "{|l|l|r|}");
    assert_eq!(align(RULED, 1, "left"), left);
    let text = "\\begin{tabular}{p{3cm}>{\\bfseries}c}\na & b \\\\\n\\end{tabular}";
    assert_eq!(align(text, 0, "right"), text.replace("p{3cm}", "r"));
    assert_eq!(align(text, 1, "left"), text.replace("}c}", "}l}"));
    let starred = "\\begin{tabular}{|*{3}{c|}}\na & b & c \\\\\n\\end{tabular}";
    let right = starred.replace("*{3}{c|}", "c|c|r|");
    assert_eq!(align(starred, 2, "right"), right);
}

#[test]
fn tab_selects_the_next_cell_and_past_the_last_adds_a_row() {
    let next = |at: &str, step: i64| {
        let text = RULED.replacen(at, &format!("‸{at}"), 1);
        selected(&text, "NextTableCell", json!({ "step": step }))
    };
    assert_eq!(next("Name", 1), (2, "Age".into()));
    assert_eq!(next("City", 1), (3, "Ada".into()));
    assert_eq!(next("Ada", -1), (2, "City".into()));
    assert_eq!(next("\\hline\nName", 1), (2, "Name".into()));
    let first = RULED.replacen("Name", "‸Name", 1);
    let args = json!({ "step": -1 });
    assert_eq!(called(&first, "NextTableCell", args).0, Value::Null);
    let last = RULED.replacen("Paris", "Par‸is", 1);
    let (change, text) = called(&last, "NextTableCell", json!({ "step": 1 }));
    assert_eq!(text, above(RULED, r"\end", r"& & \\ \hline"));
    assert_eq!(change["selections"][0]["length"], 0);
}

#[test]
fn tabularnewline_ends_a_row_and_a_row_put_beside_one_it_ends_ends_as_it_does() {
    let read = [["Name", "City"], ["Ada", "London"], ["Bob", "Paris"]];
    assert_eq!(cells(NEWLINED), read);
    let grid = grid(NEWLINED);
    let ends: Vec<&Value> = rows(&grid).iter().map(|row| &row["end"]).collect();
    let [plain, spaced, starred] =
        ["", "[2pt]", "*"].map(|after| format!(r"\tabularnewline{after}"));
    assert_eq!(ends, [&plain, &spaced, &starred]);
    assert_eq!(grid["rows"][2]["before"], json!([]));
    assert_eq!(grid["after"], json!([r"\hline"]));
    let set = |text: &str| set(NEWLINED, 1, 1, text);
    assert_eq!(set("Leeds"), NEWLINED.replace("London", "Leeds"));
    assert_eq!(set(""), NEWLINED.replace(" London", " "));
    let more = above(NEWLINED, "Bob", r"& \tabularnewline");
    assert_eq!(insert_row(NEWLINED, 1, true), more);
    assert_eq!(delete_row(NEWLINED, 1), without(NEWLINED, &["Ada"]));
    let mixed = r"\begin{tabular}{lp{2cm}}
A & B \tabularnewline
c & d \\
e & f
\end{tabular}";
    let first = above(mixed, "A & B", r"& \tabularnewline");
    assert_eq!(insert_row(mixed, 0, false), first);
    let middle = above(mixed, "e & f", r"& \\");
    assert_eq!(insert_row(mixed, 1, true), middle);
    let last = mixed.replace("e & f\n", "e & f \\\\\n&\n");
    assert_eq!(insert_row(mixed, 2, true), last);
    let unended = "\\begin{tabular}{ll}\na & b \\tabularnewline\nc & d\n\\end{tabular}";
    let more = unended.replace("c & d\n", "c & d \\tabularnewline\n&\n");
    assert_eq!(insert_row(unended, 1, true), more);
    let args = json!({ "row": 1, "cell": 1, "text": r"a \tabularnewline b" });
    let refused = refused(NEWLINED, "SetTableCell", args);
    assert_eq!(refused, "table_cell_ends_row");
}

#[test]
fn a_letter_an_edit_would_leave_straight_after_a_command_is_kept_apart_from_its_name() {
    let set = |table: &str, row, text: &str| set(table, row, 0, text);
    let tight = "\\begin{tabular}{ll}\na&b\\tabularnewline&d\\tabularnewline\n\\end{tabular}";
    let apart = tight.replace("newline&d", "newline c&d");
    assert_eq!(set(tight, 1, "c"), apart);
    assert_eq!(set(tight, 1, "$c$"), tight.replace("&d", "$c$&d"));
    let ruled = "\\begin{tabular}{ll}\n\\hline$a$&b\\\\\n\\end{tabular}";
    assert_eq!(set(ruled, 0, "a"), ruled.replace("$a$", " a"));
    assert_eq!(cells(&set(ruled, 0, "a")), [["a", "b"]]);
    let one = "\\begin{tabular}{l}\n\\hline b\\\\\n\\end{tabular}";
    assert_eq!(delete_column(ruled, 0), one);
    let rows = "\\begin{tabular}{l}\n\\hline$a$\\\\b\\\\\n\\end{tabular}";
    assert_eq!(delete_row(rows, 0), rows.replace("$a$\\\\", " "));
}

#[test]
fn a_table_indented_with_tabs_is_padded_again_with_its_tabs_kept() {
    let tabbed = BOOKTABS.replace("    ", "\t\t");
    assert_eq!(set(&tabbed, 1, 0, "Baseline"), with_baseline(&tabbed));
    assert_eq!(set(&tabbed, 0, 1, "P"), with_p(&tabbed));
    let more = above(&tabbed, "\t\tLarge", "\t\t      &        &       \\\\");
    assert_eq!(insert_row(&tabbed, 1, true), more);
    let deeper =
        "\\begin{tabular}{ll}\n\t  ab & c \\\\\n\t  a  & d \\\\\n\t     & e \\\\\n\\end{tabular}";
    let wide = widened(deeper, "\t     & e", "\t  wide & e");
    assert_eq!(set(deeper, 2, 0, "wide"), wide);
    // Places can't be told apart from a tab's width where rows are indented with different tabs, or a tab comes
    // after the indentation.
    let uneven = "\\begin{tabular}{ll}\n\tab  & c \\\\\n\t\ta & d \\\\\n\\end{tabular}";
    let changed = uneven.replace("\t\ta &", "\t\tabc &");
    assert_eq!(set(uneven, 1, 0, "abc"), changed);
    let within = "\\begin{tabular}{ll}\nab\t& c \\\\\na\t& d \\\\\n\\end{tabular}";
    let changed = within.replace("a\t&", "abc\t&");
    assert_eq!(set(within, 1, 0, "abc"), changed);
}

#[test]
fn a_longtables_caption_and_its_head_and_foot_marks_stay_between_the_rows_it_reads() {
    assert_eq!(refusal(LONG), "");
    let header = vec!["Model", "Params", "Score"];
    let read = [
        header.clone(),
        header,
        vec![r"\multicolumn{3}{r}{Continued on the next page}"],
        vec!["Base", "110M", "81.2"],
        vec!["Large", "340M", "84.6"],
    ];
    assert_eq!(cells(LONG), read);
    let first = r"\caption{Results}\label{tab:results} \\";
    let next = r"\caption[]{Results, continued} \\";
    let grid = grid(LONG);
    let before = [
        &[first, r"\toprule"][..],
        &[r"\midrule", r"\endfirsthead", next, r"\toprule"],
        &[r"\midrule", r"\endhead", r"\midrule"],
        &[r"\endfoot", r"\bottomrule", r"\endlastfoot"],
    ];
    for (row, before) in rows(&grid).iter().zip(before) {
        assert_eq!(row["before"], json!(before));
    }
    let ruled = self::grid(LONG_RULED);
    assert_eq!(ruled["rows"][0]["after"], json!([r"\hline", r"\endhead"]));
    assert_eq!(ruled["rows"][1]["before"], json!([r"\hline", r"\endfoot"]));
    assert_eq!(ruled["after"], json!([r"\caption{People}"]));
}

#[test]
fn edits_in_a_longtable_leave_its_caption_and_marks_where_they_are() {
    assert_eq!(set(LONG, 3, 0, "Baseline"), with_baseline(LONG));
    let more = above(LONG, "  Base", r"        &        &       \\");
    assert_eq!(insert_row(LONG, 3, false), more);
    // A row put beside one in a head or foot is in that head or foot with it.
    let head = LONG_RULED.replace(r"Age \\ \hline", "Age \\\\ \\hline\n& \\\\ \\hline");
    assert_eq!(insert_row(LONG_RULED, 0, true), head);
    let last = above(LONG_RULED, r"\caption", r"& \\ \hline");
    assert_eq!(insert_row(LONG_RULED, 2, true), last);
    let headless = LONG.replacen("  Model & Params & Score \\\\\n  \\midrule\n", "", 1);
    assert_eq!(delete_row(LONG, 0), headless);
    assert_eq!(delete_row(LONG, 2), without(LONG, &["Continued"]));
    assert_eq!(delete_row(LONG, 3), without(LONG, &["Base"]));
    let headless = LONG_RULED.replace(r"Name & Age \\ \hline ", "");
    assert_eq!(delete_row(LONG_RULED, 0), headless);
    assert_eq!(delete_row(LONG_RULED, 2), without(LONG_RULED, &["Bob"]));
    let more = LONG
        .replace("{lrr}", "{lrrr}")
        .replace("Params & ", "Params & & ")
        .replace("110M   & ", "110M   & & ")
        .replace("340M   & ", "340M   & & ")
        .replace(r"\multicolumn{3}", r"\multicolumn{4}");
    assert_eq!(insert_column(LONG, 1, true), more);
    let fewer = LONG
        .replace("{lrr}", "{lr}")
        .replace("Params & Score", "Params")
        .replace("110M   & 81.2 ", "110M  ")
        .replace("340M   & 84.6 ", "340M  ")
        .replace(r"\multicolumn{3}", r"\multicolumn{2}");
    assert_eq!(delete_column(LONG, 2), fewer);
}

/// A small random table in one of the styles people write: spaced or tight, padded or not, ruled or booktabs, its
/// rows ended by `\\` or `\tabularnewline`, its last row ended or not, and one in three a `longtable` with a caption
/// and a head.
fn random_table(seed: u64) -> String {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut below = |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    let (columns, rows) = (1 + below(4), 1 + below(4));
    let separator = ["", "|", "@{}"][below(3)];
    let aligns: Vec<&str> = (0..columns)
        .map(|_| ["l", "c", "r", "p{2cm}"][below(4)])
        .collect();
    let spec = format!("{separator}{}{separator}", aligns.join(separator));
    let words = [
        "a",
        "bb",
        "",
        "\\textbf{x}",
        "\\&",
        "{y & z}",
        "$1$",
        "word word",
    ];
    let mut row = |_| {
        let words = (0..columns).map(|_| words[below(words.len())].to_owned());
        words.collect::<Vec<String>>()
    };
    let mut cells: Vec<_> = (0..rows).map(&mut row).collect();
    if below(2) == 0 {
        for column in 0..columns {
            let width = cells.iter().map(|row| row[column].len()).max().unwrap();
            for row in &mut cells {
                row[column] = format!("{:width$}", row[column]);
            }
        }
    }
    let (indent, amp) = (["", "  ", "\t"][below(3)], [" & ", "&"][below(2)]);
    let (top, rule, bottom) = [
        ("\\hline", "\\hline", "\\hline"),
        ("\\toprule", "\\midrule", "\\bottomrule"),
        ("", "", ""),
    ][below(3)];
    let newline = [" \\\\", "\\tabularnewline", " \\tabularnewline"][below(3)];
    let (long, marked) = (below(3) == 0, below(2) == 0);
    let environment = if long { "longtable" } else { "tabular" };
    let mut text = format!("x\n\\begin{{{environment}}}{{{spec}}}\n");
    if long {
        text += &format!("{indent}\\caption{{Random}}{newline}\n");
    }
    if !top.is_empty() {
        text += &format!("{indent}{top}\n");
    }
    for (i, row) in cells.iter().enumerate() {
        let last = i + 1 == rows;
        // An unended last row left with one empty cell is no row, to TeX as to the grid.
        let full = columns > 1 && row.iter().all(|cell| !cell.trim().is_empty());
        let unended = last && bottom.is_empty() && full && below(2) == 0;
        let end = if unended { "" } else { newline };
        let head = long && i == 0 && !unended;
        let mark = if head && marked { " \\endhead" } else { "" };
        text += &format!("{indent}{}{end}{mark}\n", row.join(amp));
        if head && !marked {
            text += &format!("{indent}\\endhead\n");
        }
        let rule = if last {
            bottom
        } else if i == 0 {
            rule
        } else {
            ""
        };
        if !rule.is_empty() {
            text += &format!("{indent}{rule}\n");
        }
    }
    text + &format!("\\end{{{environment}}}\ny")
}

#[test]
fn every_edit_on_random_tables_leaves_a_table_of_the_shape_asked() {
    let shape = |text: &str| {
        let grid = grid(text);
        assert!(grid["refused"].is_null(), "{text}\n{grid}");
        (cells(text), grid["columns"].as_array().unwrap().len())
    };
    for seed in 1..=300 {
        let table = random_table(seed);
        let (rows, columns) = shape(&table);
        let check = |call: &str, args: Value, want: (Vec<Vec<String>>, usize)| {
            let (change, text) = called(&table, call, args.clone());
            let edits = edits(call, &change);
            let ordered = edits.windows(2).all(|pair| {
                let end = pair[0]["start"].as_u64().unwrap() + pair[0]["length"].as_u64().unwrap();
                pair[1]["start"].as_u64().unwrap() >= end
            });
            assert!(ordered, "{call} {args} on\n{table}\n{change}");
            for kept in ["\\caption{Random}", "\\endhead"] {
                let count = |text: &str| text.matches(kept).count();
                assert_eq!(count(&text), count(&table), "{call} {args} on\n{table}");
            }
            assert_eq!(
                shape(&text),
                want,
                "{call} {args} on\n{table}\ngave\n{text}"
            );
        };
        for row in 0..rows.len() {
            for (cell, text) in [(0, "z"), (columns - 1, "a & b"), (0, "")] {
                let mut want = rows.clone();
                want[row][cell] = text.replace(" & ", " \\& ");
                let args = json!({ "row": row, "cell": cell, "text": text });
                check("SetTableCell", args, (want, columns));
            }
            for below in [false, true] {
                let mut want = rows.clone();
                want.insert(row + below as usize, vec![String::new(); columns]);
                let args = json!({ "row": row, "below": below });
                check("InsertTableRow", args, (want, columns));
            }
            if rows.len() > 1 {
                let mut want = rows.clone();
                want.remove(row);
                check("DeleteTableRow", json!({ "row": row }), (want, columns));
            }
        }
        for column in 0..columns {
            for right in [false, true] {
                let mut want = rows.clone();
                for cells in &mut want {
                    cells.insert(column + right as usize, String::new());
                }
                let args = json!({ "column": column, "right": right });
                check("InsertTableColumn", args, (want, columns + 1));
            }
            if columns > 1 {
                let mut want = rows.clone();
                for cells in &mut want {
                    cells.remove(column);
                }
                let args = json!({ "column": column });
                check("DeleteTableColumn", args, (want, columns - 1));
            }
            let args = json!({ "column": column, "align": "center" });
            check("AlignTableColumn", args, (rows.clone(), columns));
        }
    }
}
