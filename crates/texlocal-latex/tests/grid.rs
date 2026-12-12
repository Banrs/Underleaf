mod common;

use common::{apply, caret, run};
use serde_json::{Value, json};
use texlocal_latex::syntax::{Source, SourceDocument};
use texlocal_latex::utf16;

fn lines(lines: &[&str]) -> String {
    lines.join("\n")
}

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
    let (text, at) = placed(text);
    let args = json!({ "selection": caret(at) });
    run(&mut SourceDocument::new(&text), "TableAt", args)
}

fn cells(text: &str) -> Vec<Vec<String>> {
    let grid = grid(text);
    let row = |row: &Value| {
        let cells = row["cells"].as_array().unwrap();
        cells
            .iter()
            .map(|c| c["text"].as_str().unwrap().to_owned())
            .collect()
    };
    grid["rows"].as_array().unwrap().iter().map(row).collect()
}

fn called(text: &str, call: &str, mut args: Value) -> (Value, String) {
    let (text, at) = placed(text);
    let mut doc = SourceDocument::new(&text);
    args["selection"] = caret(at);
    let change = run(&mut doc, call, args);
    for edit in change["edits"].as_array().into_iter().flatten().rev() {
        apply(&mut doc, edit);
    }
    (change, doc.text())
}

/// The text once a call's change is made.
fn edited(text: &str, call: &str, args: Value) -> String {
    called(text, call, args).1
}

/// The selected text once a call's change is made.
fn selected(text: &str, call: &str, args: Value) -> (u32, String) {
    let (change, text) = called(text, call, args);
    let selection = &change["selections"][0];
    let start = selection["start"].as_u64().unwrap() as usize;
    let length = selection["length"].as_u64().unwrap() as usize;
    let units: Vec<u16> = text.encode_utf16().collect();
    let line = units[..start]
        .iter()
        .filter(|&&u| u == b'\n' as u16)
        .count() as u32;
    (
        line,
        String::from_utf16_lossy(&units[start..start + length]),
    )
}

fn refusal(text: &str) -> String {
    grid(text)["refused"]["id"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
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
    assert_eq!(grid["range"], json!({ "start": 29, "length": 174 }));
    let column = |align: &str, spec: &str| json!({ "align": align, "width": null, "spec": spec });
    assert_eq!(
        grid["columns"],
        json!([
            column("left", "l"),
            column("right", "r"),
            column("right", "r")
        ])
    );
    assert_eq!(grid["rules"], json!(["@{}", "", "", "@{}"]));
    let rows = grid["rows"].as_array().unwrap();
    assert_eq!(rows[0]["before"], json!([r"\toprule"]));
    assert_eq!(rows[1]["before"], json!([r"\midrule"]));
    assert_eq!(rows[2]["before"], json!([]));
    assert_eq!(rows[0]["end"], r"\\");
    assert_eq!(grid["after"], json!([r"\bottomrule"]));
    assert_eq!(
        rows[1]["cells"][1],
        json!({ "text": "110M", "range": { "start": 124, "length": 4 }, "columns": 1 })
    );
    assert_eq!(grid["refused"], Value::Null);
    assert_eq!(
        cells(BOOKTABS),
        [
            ["Model", "Params", "Score"],
            ["Base", "110M", "81.2"],
            ["Large", "340M", "84.6"]
        ]
    );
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
    let rows = grid["rows"].as_array().unwrap();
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
    let grid = grid(text);
    assert_eq!(
        grid["columns"],
        json!([
            { "align": null, "width": "3cm", "spec": "p{3cm}" },
            { "align": null, "width": "5cm", "spec": r">{\raggedright\arraybackslash}p{5cm}" },
        ])
    );
    assert_eq!(
        cells(text)[1],
        ["Grid", r"Cells that each hold their own \LaTeX{}."]
    );
}

#[test]
fn a_multicolumn_cell_spans_its_columns() {
    let grid = grid(SPANNED);
    let header = &grid["rows"][0];
    let spans: Vec<&Value> = (header["cells"].as_array().unwrap().iter())
        .map(|cell| &cell["columns"])
        .collect();
    assert_eq!(spans, [1, 2, 2]);
    assert_eq!(header["cells"][1]["text"], r"\multicolumn{2}{c}{Train}");
    assert_eq!(
        grid["rows"][1]["before"],
        json!([r"\cmidrule(lr){2-3}", r"\cmidrule(lr){4-5}"])
    );
}

#[test]
fn ampersands_and_row_ends_count_only_at_the_tables_own_level() {
    let text = r"\begin{tabular}{ll}
R\&D & 5\% of $x$ \\
$\begin{aligned} a &= b \\ c &= d \end{aligned}$ & {x & y} \\
\verb|&| & \begin{tabular}{c} in \\ out \end{tabular} \\
\end{tabular}";
    assert_eq!(
        cells(text),
        [
            [r"R\&D", r"5\% of $x$"],
            [
                r"$\begin{aligned} a &= b \\ c &= d \end{aligned}$",
                "{x & y}"
            ],
            [r"\verb|&|", r"\begin{tabular}{c} in \\ out \end{tabular}"],
        ]
    );
    let inner = text.replace("{c} in", "{c} i‸n");
    assert_eq!(cells(&inner), [["in"], ["out"]]);
}

#[test]
fn comments_between_rows_and_a_last_row_without_its_end_are_read() {
    let grid = grid(COMMENTED);
    let rows = grid["rows"].as_array().unwrap();
    assert_eq!(rows[0]["before"], json!(["% the header"]));
    assert_eq!(rows[0]["after"], json!(["% in pounds"]));
    assert_eq!(rows[2]["before"], json!(["% a gap"]));
    assert_eq!(rows[2]["end"], "");
    assert_eq!(
        cells(COMMENTED),
        [["Item", "Cost"], ["Tea", "3"], ["Cake", "5"]]
    );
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
        let mut spec = inner.to_owned();
        for _ in 0..levels {
            spec = format!("*{{2}}{{{spec}}}");
        }
        spec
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
    assert_eq!(
        grid(&table("*{2}{*{2}{l}}"))["columns"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    assert_eq!(
        grid(&table("*{0}{c}l*{1}{r}"))["columns"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn a_star_in_column_material_is_not_a_repetition() {
    let table = r"\begin{tabular}{*{2}{l@{\hspace*{1em}}}r}
a & b & c \\
\end{tabular}";
    let args = json!({ "column": 1, "align": "center" });
    assert_eq!(
        edited(table, "AlignTableColumn", args),
        table.replace(
            r"*{2}{l@{\hspace*{1em}}}",
            r"l@{\hspace*{1em}}c@{\hspace*{1em}}"
        )
    );
}

#[test]
fn a_table_the_grid_cant_fully_read_is_refused_with_the_reason() {
    let table =
        |spec: &str, body: &str| format!("\\begin{{tabular}}{{{spec}}}\n{body}\n\\end{{tabular}}");
    let long = |body: &str| format!("\\begin{{longtable}}{{ll}}\n{body}\n\\end{{longtable}}");
    for (text, reason) in [
        (table("ll", r"a & b & c \\"), "table_row_too_long"),
        (
            table("ll", r"a & \multicolumn{18446744073709551615}{l}{b} \\"),
            "table_row_too_long",
        ),
        (table("l>{a}<{b}l", r"a & b \\"), "table_columns_unread"),
        (table("ll", r"a & b \cr c \\"), "table_rows_made"),
        (
            table("ll", r"\multicolumn{3}{c}{a} \\"),
            "table_row_too_long",
        ),
        (
            table("ll", r"\multirow{2}{*}{a} & b \\ & c \\"),
            "table_multirow",
        ),
        (
            table("ll", r"\multicolumn{2}{c}{\multirow{2}{*}{a}} \\"),
            "table_multirow",
        ),
        (table("lS", r"a & 1.5 \\"), "table_columns_unread"),
        (
            table("ll", r"\multicolumn{two}{c}{a} \\"),
            "table_columns_unread",
        ),
        (table("ll", r"\input{rows}"), "table_rows_made"),
        (table("ll", r"a & {b \\"), "table_unbalanced"),
        // The optional argument must not extend a row into text after the table.
        (
            table("ll", r"a & b \\[2pt") + "\nOutside ]",
            "table_unbalanced",
        ),
        (
            "\\begin{tabular}{ll}\na & b \\\\\n".to_owned(),
            "never_ended",
        ),
        (
            table("ll", "A & B \\\\\n\\endhead\na & b \\\\"),
            "table_rows_made",
        ),
        (
            table("ll", "\\caption{People} \\\\\na & b \\\\"),
            "table_rows_made",
        ),
        (long("A & B \\endhead\na & b \\\\"), "table_rows_made"),
        (long("a & \\caption{People} \\\\"), "table_rows_made"),
        (long("\\caption{People} & b \\\\"), "table_rows_made"),
        (long("{\\endhead}\na & b \\\\"), "table_rows_made"),
        (long("a & b \\kill\nc & d \\\\"), "table_rows_made"),
    ] {
        assert_eq!(refusal(&text), reason, "{text}");
        assert_eq!(grid(&text)["rows"], json!([]), "{text}");
        let (text, at) = placed(&text);
        let args = json!({ "selection": caret(at), "row": 0, "below": true });
        let refused = Source::call(&mut SourceDocument::new(&text), "InsertTableRow", args);
        assert_eq!(refused.unwrap_err().id, reason, "{text}");
    }
    let made = refusal(&table("ll", r"\input{rows}"));
    assert_eq!(made, "table_rows_made");
    let nested = table(
        "l",
        r"\begin{tabular}{l} \multirow{2}{*}{a} \end{tabular} \\",
    );
    assert_eq!(refusal(&nested), "");
}

#[test]
fn setting_a_cell_changes_only_its_text() {
    let set = |row: u32, cell: u32, text: &str| {
        edited(
            RULED,
            "SetTableCell",
            json!({ "row": row, "cell": cell, "text": text }),
        )
    };
    assert_eq!(set(1, 2, "Cambridge"), RULED.replace("London", "Cambridge"));
    assert_eq!(set(1, 0, "Q&A"), RULED.replace("Ada", r"Q\&A"));
    assert_eq!(set(1, 0, r"R\&D"), RULED.replace("Ada", r"R\&D"));
    for text in ["[n]", "*"] {
        let args = json!({ "row": 1, "cell": 0, "text": text });
        let table = edited(TIGHT, "SetTableCell", args);
        assert_eq!(table, TIGHT.replace("c&d", &format!("{{}}{text}&d")));
    }
    let maths = r"$\begin{aligned} a &= b \end{aligned}$";
    assert_eq!(set(1, 0, maths), RULED.replace("Ada", maths));
    assert_eq!(set(1, 1, ""), RULED.replace("Ada & 36 &", "Ada & &"));
    assert_eq!(set(1, 0, ""), RULED.replace("Ada & 36", "& 36"));
    let typing = RULED.replacen("Ada", "Ad‸a", 1);
    let args = json!({ "row": 1, "cell": 0, "text": "Q&A" });
    let after = RULED.find("Ada").unwrap() + r"Q\&A".len();
    assert_eq!(
        called(&typing, "SetTableCell", args).0["selections"][0],
        caret(after as u32)
    );
}

#[test]
fn text_set_in_a_cell_is_escaped_or_refused_where_it_would_reach_past_the_cell() {
    let set = |text: &str| {
        let args = json!({ "row": 1, "cell": 1, "text": text });
        edited(RULED, "SetTableCell", args)
    };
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
    let set = |row: u32, text: &str| {
        let args = json!({ "row": row, "cell": row, "text": text });
        edited(wrapped, "SetTableCell", args)
    };
    assert_eq!(set(0, "Coffee % hot"), wrapped.replace("Tea", "Coffee"));
    assert_eq!(set(1, "2 % or so"), wrapped.replace("& 1", "& 2 % or so"));
    let refused = |text: &str| {
        let (table, at) = placed(RULED);
        let args = json!({ "selection": caret(at), "row": 1, "cell": 1, "text": text });
        let refused = Source::call(&mut SourceDocument::new(&table), "SetTableCell", args);
        refused.unwrap_err().id
    };
    for text in [r"a \cr b", r"\crcr", r"a \\ b", r"36 \\", r"\\[2pt] \hline"] {
        assert_eq!(refused(text), "table_cell_ends_row", "{text}");
    }
    for text in [
        "{",
        "a}",
        "$5",
        r"\(x",
        r"\begin{center}",
        r"\end{tabular}",
        r"{\end{tabular}}",
        r"\verb|a",
        r"\begin{verbatim}",
        "a\\",
    ] {
        assert_eq!(refused(text), "table_cell_unbalanced", "{text}");
    }
}

#[test]
fn text_set_in_an_empty_cell_gets_the_tables_spaces() {
    let text = "\\begin{tabular}{lll}\na & & c \\\\\n& b & \\\\\n\\end{tabular}";
    let set = |row: u32, cell: u32| {
        edited(
            text,
            "SetTableCell",
            json!({ "row": row, "cell": cell, "text": "x" }),
        )
    };
    assert_eq!(set(0, 1), text.replace("a & & c", "a & x & c"));
    assert_eq!(set(1, 0), text.replace("& b & \\", "x & b & \\"));
    assert_eq!(set(1, 2), text.replace("& b & \\", "& b & x \\"));
    let tight = edited(
        TIGHT,
        "SetTableCell",
        json!({ "row": 1, "cell": 0, "text": "" }),
    );
    assert_eq!(tight, TIGHT.replace("   c&d", "   &d"));
    let padded = lines(&[
        r"\begin{tabular}{ll}",
        r"  ab & c \\",
        r"  a  & d \\",
        r"     & e \\",
        r"\end{tabular}",
    ]);
    let set = |text: &str| {
        let args = json!({ "row": 2, "cell": 0, "text": text });
        edited(&padded, "SetTableCell", args)
    };
    assert_eq!(set("x"), padded.replace("     & e", "  x  & e"));
    let wide = padded
        .replace("ab &", "ab   &")
        .replace("a  &", "a    &")
        .replace("     & e", "  wide & e");
    assert_eq!(set("wide"), wide);
}

#[test]
fn a_column_padded_into_alignment_is_padded_again() {
    let set = |row: u32, cell: u32, text: &str| {
        edited(
            BOOKTABS,
            "SetTableCell",
            json!({ "row": row, "cell": cell, "text": text }),
        )
    };
    let wider = BOOKTABS
        .replace("Model & ", "Model    & ")
        .replace("Base  & ", "Baseline & ")
        .replace("Large & ", "Large    & ");
    assert_eq!(set(1, 0, "Baseline"), wider);
    assert_eq!(
        set(2, 2, "84.65"),
        BOOKTABS.replace("84.6  \\\\", "84.65 \\\\")
    );
    let narrower = BOOKTABS
        .replace("Params & ", "P    & ")
        .replace("110M   & ", "110M & ")
        .replace("340M   & ", "340M & ");
    assert_eq!(set(0, 1, "P"), narrower);
    // Re-padding a different row shouldn't move the caret out of its cell.
    let table = BOOKTABS.replace("Model", "Mo‸del");
    let args = json!({ "row": 1, "cell": 0, "text": "Baseline" });
    let (change, _) = called(&table, "SetTableCell", args);
    assert_eq!(change["selections"][0], caret(placed(&table).1));
}

#[test]
fn adding_a_single_cell_after_an_unterminated_row_keeps_a_visible_blank_row() {
    let table = r"\begin{tabular}{l}
  a‸
\end{tabular}";
    let (change, text) = called(table, "NextTableCell", json!({ "step": 1 }));
    assert_eq!(cells(&text), [["a"], [""]]);
    assert_eq!(
        grid(&text)["rows"][1]["cells"][0]["range"],
        change["selections"][0]
    );
    let clear = json!({ "row": 0, "cell": 0, "text": "" });
    assert_eq!(cells(&edited(table, "SetTableCell", clear)), [[""]]);
}

#[test]
fn a_trailing_comment_does_not_swallow_an_added_separator() {
    let table = "\\begin{tabular}{ll}\na & b % note\n\\end{tabular}";
    let more = edited(
        table,
        "InsertTableColumn",
        json!({ "column": 1, "right": true }),
    );
    assert_eq!(cells(&more), [["a", "b % note", ""]]);
    let more = edited(table, "InsertTableRow", json!({ "row": 0, "below": true }));
    assert_eq!(cells(&more), [["a", "b % note"], ["", ""]]);
    let literal = table.replace("% note", r"\%");
    let more = edited(
        &literal,
        "InsertTableColumn",
        json!({ "column": 1, "right": true }),
    );
    assert_eq!(
        more,
        literal.replace("{ll}", "{lll}").replace(r"\%", r"\% &")
    );
}

#[test]
fn a_row_is_put_in_at_the_rows_indentation_and_in_their_style() {
    let insert = |text: &str, row: u32, below: bool| {
        edited(
            text,
            "InsertTableRow",
            json!({ "row": row, "below": below }),
        )
    };
    assert_eq!(
        insert(RULED, 0, true),
        RULED.replace(
            "City \\\\ \\hline\n",
            "City \\\\ \\hline\n& & \\\\ \\hline\n"
        )
    );
    assert_eq!(
        insert(RULED, 1, false),
        RULED.replace("Ada &", "& & \\\\ \\hline\nAda &")
    );
    assert_eq!(
        insert(BOOKTABS, 1, true),
        BOOKTABS.replace("    Large", "          &        &       \\\\\n    Large")
    );
    assert_eq!(
        insert(TIGHT, 0, true),
        TIGHT.replace("a&b\\\\\n", "a&b\\\\\n\t\t&\\\\\n")
    );
    assert_eq!(
        insert(COMMENTED, 2, true),
        COMMENTED.replace("Cake & 5\n", "Cake & 5 \\\\\n  &\n")
    );
    assert_eq!(
        insert(COMMENTED, 2, false),
        COMMENTED.replace("  Cake", "  & \\\\\n  Cake")
    );
    let crlf = |s: &str| s.replace('\n', "\r\n");
    for below in [true, false] {
        assert_eq!(
            insert(&crlf(COMMENTED), 0, below),
            crlf(&insert(COMMENTED, 0, below))
        );
    }
    let commented = "\\begin{tabular}{l}\na \\\\ \\hline % note\n\\end{tabular}";
    assert_eq!(
        insert(commented, 0, true),
        commented.replace("% note", "% note\n\\\\ \\hline")
    );
    let args = json!({ "row": 2, "below": true });
    assert_eq!(
        selected(COMMENTED, "InsertTableRow", args),
        (6, String::new())
    );
}

#[test]
fn deleting_a_row_keeps_one_rule_between_the_rows_either_side() {
    let delete = |text: &str, row: u32| edited(text, "DeleteTableRow", json!({ "row": row }));
    let row = |text: &str, line: &str| text.replace(&format!("{line}\n"), "");
    assert_eq!(
        delete(BOOKTABS, 1),
        row(BOOKTABS, r"    Base  & 110M   & 81.2  \\")
    );
    assert_eq!(
        delete(BOOKTABS, 2),
        row(BOOKTABS, r"    Large & 340M   & 84.6  \\")
    );
    let header = row(BOOKTABS, r"    Model & Params & Score \\");
    assert_eq!(delete(BOOKTABS, 0), row(&header, r"    \midrule"));
    assert_eq!(delete(RULED, 2), row(RULED, r"Bob & 41 & Paris \\ \hline"));
    assert_eq!(delete(COMMENTED, 1), row(COMMENTED, r"  Tea & 3 \\"));
    assert_eq!(delete(COMMENTED, 2), row(COMMENTED, "  Cake & 5"));
    let two =
        "\\begin{tabular}{l}\n\\toprule\nA \\\\\n\\midrule\nb \\\\\n\\bottomrule\n\\end{tabular}";
    assert_eq!(delete(two, 1), two.replace("\\midrule\nb \\\\\n", ""));
    let ruled = "\\begin{tabular}{l}\n\\hline\na \\\\\n\\hline\nb \\\\\n\\hline\n\\end{tabular}";
    assert_eq!(delete(ruled, 0), ruled.replacen("a \\\\\n\\hline\n", "", 1));
    let spanned = row(
        SPANNED,
        r" & \multicolumn{2}{c}{Train} & \multicolumn{2}{c}{Test} \\",
    );
    let spanned = row(&spanned, r"\cmidrule(lr){2-3} \cmidrule(lr){4-5}");
    assert_eq!(delete(SPANNED, 0), spanned);
    let one = "\\begin{tabular}{l}\nA \\\\\n\\end{tabular}";
    assert_eq!(
        called(one, "DeleteTableRow", json!({ "row": 0 })).0,
        Value::Null
    );
}

#[test]
fn a_column_is_put_in_the_spec_and_every_row() {
    let insert = |text: &str, column: u32, right: bool| {
        edited(
            text,
            "InsertTableColumn",
            json!({ "column": column, "right": right }),
        )
    };
    let ruled = lines(&[
        r"\begin{tabular}{|l|l|c|r|}",
        r"\hline",
        r"& Name & Age & City \\ \hline",
        r"& Ada & 36 & London \\ \hline",
        r"& Bob & 41 & Paris \\ \hline",
        r"\end{tabular}",
    ]);
    assert_eq!(insert(RULED, 0, false), ruled);
    let last = RULED
        .replace("{|l|c|r|}", "{|l|c|r|r|}")
        .replace(r" \\", r" & \\");
    assert_eq!(insert(RULED, 2, true), last);
    let booktabs = BOOKTABS
        .replace("{@{}lrr@{}}", "{@{}llrr@{}}")
        .replace("Model & ", "Model & & ")
        .replace("Base  & ", "Base  & & ")
        .replace("Large & ", "Large & & ");
    assert_eq!(insert(BOOKTABS, 0, true), booktabs);
    let tight = TIGHT
        .replace("{ll}", "{lll}")
        .replace("b\\\\", "b&\\\\")
        .replace("d\\\\", "d&\\\\");
    assert_eq!(insert(TIGHT, 1, true), tight);
    let unended = COMMENTED
        .replace("{lr}", "{lrr}")
        .replace("Cake & 5", "Cake & 5 &");
    let unended = unended
        .replace(r"Cost \\", r"Cost & \\")
        .replace(r"3 \\", r"3 & \\");
    assert_eq!(insert(COMMENTED, 1, true), unended);
}

#[test]
fn a_column_put_in_across_a_multicolumn_widens_it_and_its_rules() {
    let inserted = edited(
        SPANNED,
        "InsertTableColumn",
        json!({ "column": 1, "right": true }),
    );
    let spanned = lines(&[
        r"\begin{tabular}{lccccc}",
        r"\toprule",
        r" & \multicolumn{3}{c}{Train} & \multicolumn{2}{c}{Test} \\",
        r"\cmidrule(lr){2-4} \cmidrule(lr){5-6}",
        r"Model & Acc & & F1 & Acc & F1 \\",
        r"\midrule",
        r"A & 0.9 & & 0.8 & 0.7 & 0.6 \\",
        r"\bottomrule",
        r"\end{tabular}",
    ]);
    assert_eq!(inserted, spanned);
}

#[test]
fn a_column_is_taken_out_of_the_spec_every_row_and_the_rules_over_it() {
    let delete =
        |text: &str, column: u32| edited(text, "DeleteTableColumn", json!({ "column": column }));
    let spanned = lines(&[
        r"\begin{tabular}{lccc}",
        r"\toprule",
        r" & \multicolumn{2}{c}{Train} & \multicolumn{1}{c}{Test} \\",
        r"\cmidrule(lr){2-3} \cmidrule(lr){4-4}",
        r"Model & Acc & F1 & F1 \\",
        r"\midrule",
        r"A & 0.9 & 0.8 & 0.6 \\",
        r"\bottomrule",
        r"\end{tabular}",
    ]);
    assert_eq!(delete(SPANNED, 3), spanned);
    let first = lines(&[
        r"\begin{tabular}{cccc}",
        r"\toprule",
        r"\multicolumn{2}{c}{Train} & \multicolumn{2}{c}{Test} \\",
        r"\cmidrule(lr){1-2} \cmidrule(lr){3-4}",
        r"Acc & F1 & Acc & F1 \\",
        r"\midrule",
        r"0.9 & 0.8 & 0.7 & 0.6 \\",
        r"\bottomrule",
        r"\end{tabular}",
    ]);
    assert_eq!(delete(SPANNED, 0), first);
    let cline =
        "\\begin{tabular}{lll}\na & b & c \\\\\n\\cline{2-2}\nd & e & f \\\\\n\\end{tabular}";
    assert_eq!(
        delete(cline, 1),
        "\\begin{tabular}{ll}\na & c \\\\\nd & f \\\\\n\\end{tabular}"
    );
    let booktabs = BOOKTABS
        .replace("{@{}lrr@{}}", "{@{}lr@{}}")
        .replace("Params & ", "")
        .replace("110M   & ", "")
        .replace("340M   & ", "");
    assert_eq!(delete(BOOKTABS, 1), booktabs);
    assert_eq!(
        delete(COMMENTED, 1),
        COMMENTED
            .replace("{lr}", "{l}")
            .replace(" & Cost", "")
            .replace(" & 3", "")
            .replace(" & 5", "")
    );
    let one = "\\begin{tabular}{l}\na \\\\\n\\end{tabular}";
    assert_eq!(
        called(one, "DeleteTableColumn", json!({ "column": 0 })).0,
        Value::Null
    );
}

#[test]
fn a_columns_alignment_is_set_in_the_spec_alone() {
    let align = |text: &str, column: u32, align: &str| {
        edited(
            text,
            "AlignTableColumn",
            json!({ "column": column, "align": align }),
        )
    };
    assert_eq!(
        align(RULED, 1, "left"),
        RULED.replace("{|l|c|r|}", "{|l|l|r|}")
    );
    let text = "\\begin{tabular}{p{3cm}>{\\bfseries}c}\na & b \\\\\n\\end{tabular}";
    assert_eq!(align(text, 0, "right"), text.replace("p{3cm}", "r"));
    assert_eq!(align(text, 1, "left"), text.replace("}c}", "}l}"));
    let starred = "\\begin{tabular}{|*{3}{c|}}\na & b & c \\\\\n\\end{tabular}";
    assert_eq!(
        align(starred, 2, "right"),
        starred.replace("*{3}{c|}", "c|c|r|")
    );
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
    assert_eq!(
        text,
        RULED.replace(
            "Paris \\\\ \\hline\n",
            "Paris \\\\ \\hline\n& & \\\\ \\hline\n"
        )
    );
    assert_eq!(change["selections"][0]["length"], 0);
}

#[test]
fn tabularnewline_ends_a_row_and_a_row_put_beside_one_it_ends_ends_as_it_does() {
    assert_eq!(
        cells(NEWLINED),
        [["Name", "City"], ["Ada", "London"], ["Bob", "Paris"]]
    );
    let grid = grid(NEWLINED);
    let ends: Vec<&str> = grid["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["end"].as_str().unwrap())
        .collect();
    assert_eq!(
        ends,
        [
            r"\tabularnewline",
            r"\tabularnewline[2pt]",
            r"\tabularnewline*"
        ]
    );
    assert_eq!(grid["rows"][2]["before"], json!([]));
    assert_eq!(grid["after"], json!([r"\hline"]));
    let set = |text: &str| {
        let args = json!({ "row": 1, "cell": 1, "text": text });
        edited(NEWLINED, "SetTableCell", args)
    };
    assert_eq!(set("Leeds"), NEWLINED.replace("London", "Leeds"));
    assert_eq!(set(""), NEWLINED.replace(" London", " "));
    let insert = |text: &str, row: u32, below: bool| {
        edited(
            text,
            "InsertTableRow",
            json!({ "row": row, "below": below }),
        )
    };
    assert_eq!(
        insert(NEWLINED, 1, true),
        NEWLINED.replace("[2pt]\n", "[2pt]\n& \\tabularnewline\n")
    );
    assert_eq!(
        edited(NEWLINED, "DeleteTableRow", json!({ "row": 1 })),
        NEWLINED.replace("Ada & London\\tabularnewline[2pt]\n", "")
    );
    let mixed = lines(&[
        r"\begin{tabular}{lp{2cm}}",
        r"A & B \tabularnewline",
        r"c & d \\",
        r"e & f",
        r"\end{tabular}",
    ]);
    assert_eq!(
        insert(&mixed, 0, false),
        mixed.replace("A & B", "& \\tabularnewline\nA & B")
    );
    assert_eq!(
        insert(&mixed, 1, true),
        mixed.replace("c & d \\\\\n", "c & d \\\\\n& \\\\\n")
    );
    assert_eq!(
        insert(&mixed, 2, true),
        mixed.replace("e & f\n", "e & f \\\\\n&\n")
    );
    let unended = "\\begin{tabular}{ll}\na & b \\tabularnewline\nc & d\n\\end{tabular}";
    assert_eq!(
        insert(unended, 1, true),
        unended.replace("c & d\n", "c & d \\tabularnewline\n&\n")
    );
    let (text, at) = placed(NEWLINED);
    let args =
        json!({ "selection": caret(at), "row": 1, "cell": 1, "text": r"a \tabularnewline b" });
    let refused = Source::call(&mut SourceDocument::new(&text), "SetTableCell", args);
    assert_eq!(refused.unwrap_err().id, "table_cell_ends_row");
}

#[test]
fn a_letter_an_edit_would_leave_straight_after_a_command_is_kept_apart_from_its_name() {
    let set = |table: &str, row: u32, text: &str| {
        let args = json!({ "row": row, "cell": 0, "text": text });
        edited(table, "SetTableCell", args)
    };
    let tight = "\\begin{tabular}{ll}\na&b\\tabularnewline&d\\tabularnewline\n\\end{tabular}";
    assert_eq!(
        set(tight, 1, "c"),
        tight.replace("newline&d", "newline c&d")
    );
    assert_eq!(set(tight, 1, "$c$"), tight.replace("&d", "$c$&d"));
    let ruled = "\\begin{tabular}{ll}\n\\hline$a$&b\\\\\n\\end{tabular}";
    assert_eq!(set(ruled, 0, "a"), ruled.replace("$a$", " a"));
    assert_eq!(cells(&set(ruled, 0, "a")), [["a", "b"]]);
    assert_eq!(
        edited(ruled, "DeleteTableColumn", json!({ "column": 0 })),
        "\\begin{tabular}{l}\n\\hline b\\\\\n\\end{tabular}"
    );
    let rows = "\\begin{tabular}{l}\n\\hline$a$\\\\b\\\\\n\\end{tabular}";
    assert_eq!(
        edited(rows, "DeleteTableRow", json!({ "row": 0 })),
        rows.replace("$a$\\\\", " ")
    );
}

#[test]
fn a_table_indented_with_tabs_is_padded_again_with_its_tabs_kept() {
    let tabbed = BOOKTABS.replace("    ", "\t\t");
    let set = |row: u32, cell: u32, text: &str| {
        edited(
            &tabbed,
            "SetTableCell",
            json!({ "row": row, "cell": cell, "text": text }),
        )
    };
    let wider = tabbed
        .replace("Model & ", "Model    & ")
        .replace("Base  & ", "Baseline & ")
        .replace("Large & ", "Large    & ");
    assert_eq!(set(1, 0, "Baseline"), wider);
    let narrower = tabbed
        .replace("Params & ", "P    & ")
        .replace("110M   & ", "110M & ")
        .replace("340M   & ", "340M & ");
    assert_eq!(set(0, 1, "P"), narrower);
    assert_eq!(
        edited(
            &tabbed,
            "InsertTableRow",
            json!({ "row": 1, "below": true })
        ),
        tabbed.replace("\t\tLarge", "\t\t      &        &       \\\\\n\t\tLarge")
    );
    let deeper = lines(&[
        r"\begin{tabular}{ll}",
        "\t  ab & c \\\\",
        "\t  a  & d \\\\",
        "\t     & e \\\\",
        r"\end{tabular}",
    ]);
    let args = json!({ "row": 2, "cell": 0, "text": "wide" });
    let wide = deeper
        .replace("ab &", "ab   &")
        .replace("a  &", "a    &")
        .replace("\t     & e", "\t  wide & e");
    assert_eq!(edited(&deeper, "SetTableCell", args), wide);
    // Places can't be told apart from a tab's width where rows are indented with different tabs, or a tab comes
    // after the indentation.
    let uneven = "\\begin{tabular}{ll}\n\tab  & c \\\\\n\t\ta & d \\\\\n\\end{tabular}";
    let args = json!({ "row": 1, "cell": 0, "text": "abc" });
    assert_eq!(
        edited(uneven, "SetTableCell", args),
        uneven.replace("\t\ta &", "\t\tabc &")
    );
    let within = "\\begin{tabular}{ll}\nab\t& c \\\\\na\t& d \\\\\n\\end{tabular}";
    let args = json!({ "row": 1, "cell": 0, "text": "abc" });
    assert_eq!(
        edited(within, "SetTableCell", args),
        within.replace("a\t&", "abc\t&")
    );
}

#[test]
fn a_longtables_caption_and_its_head_and_foot_marks_stay_between_the_rows_it_reads() {
    assert_eq!(refusal(LONG), "");
    assert_eq!(
        cells(LONG),
        [
            vec!["Model", "Params", "Score"],
            vec!["Model", "Params", "Score"],
            vec![r"\multicolumn{3}{r}{Continued on the next page}"],
            vec!["Base", "110M", "81.2"],
            vec!["Large", "340M", "84.6"],
        ]
    );
    let grid = grid(LONG);
    let before = |row: usize| grid["rows"][row]["before"].clone();
    assert_eq!(
        before(0),
        json!([r"\caption{Results}\label{tab:results} \\", r"\toprule"])
    );
    assert_eq!(
        before(1),
        json!([
            r"\midrule",
            r"\endfirsthead",
            r"\caption[]{Results, continued} \\",
            r"\toprule"
        ])
    );
    assert_eq!(before(2), json!([r"\midrule", r"\endhead", r"\midrule"]));
    assert_eq!(
        before(3),
        json!([r"\endfoot", r"\bottomrule", r"\endlastfoot"])
    );
    let ruled = self::grid(LONG_RULED);
    assert_eq!(ruled["rows"][0]["after"], json!([r"\hline", r"\endhead"]));
    assert_eq!(ruled["rows"][1]["before"], json!([r"\hline", r"\endfoot"]));
    assert_eq!(ruled["after"], json!([r"\caption{People}"]));
}

#[test]
fn edits_in_a_longtable_leave_its_caption_and_marks_where_they_are() {
    let set = edited(
        LONG,
        "SetTableCell",
        json!({ "row": 3, "cell": 0, "text": "Baseline" }),
    );
    let wider = LONG
        .replace("Model & ", "Model    & ")
        .replace("Base  & ", "Baseline & ")
        .replace("Large & ", "Large    & ");
    assert_eq!(set, wider);
    let insert = |text: &str, row: u32, below: bool| {
        edited(
            text,
            "InsertTableRow",
            json!({ "row": row, "below": below }),
        )
    };
    assert_eq!(
        insert(LONG, 3, false),
        LONG.replace("  Base", "        &        &       \\\\\n  Base")
    );
    // A row put beside one in a head or foot is in that head or foot with it.
    assert_eq!(
        insert(LONG_RULED, 0, true),
        LONG_RULED.replace(
            "Age \\\\ \\hline \\endhead",
            "Age \\\\ \\hline\n& \\\\ \\hline \\endhead"
        )
    );
    assert_eq!(
        insert(LONG_RULED, 2, true),
        LONG_RULED.replace("41 \\\\ \\hline\n", "41 \\\\ \\hline\n& \\\\ \\hline\n")
    );
    let delete = |text: &str, row: u32| edited(text, "DeleteTableRow", json!({ "row": row }));
    assert_eq!(
        delete(LONG, 0),
        LONG.replacen("  Model & Params & Score \\\\\n  \\midrule\n", "", 1)
    );
    assert_eq!(
        delete(LONG, 2),
        LONG.replace(
            "  \\multicolumn{3}{r}{Continued on the next page} \\\\\n",
            ""
        )
    );
    assert_eq!(
        delete(LONG, 3),
        LONG.replace("  Base  & 110M   & 81.2  \\\\\n", "")
    );
    assert_eq!(
        delete(LONG_RULED, 0),
        LONG_RULED.replace("Name & Age \\\\ \\hline \\endhead", "\\endhead")
    );
    assert_eq!(
        delete(LONG_RULED, 2),
        LONG_RULED.replace("Bob & 41 \\\\ \\hline\n", "")
    );
    let column = edited(
        LONG,
        "InsertTableColumn",
        json!({ "column": 1, "right": true }),
    );
    assert_eq!(
        column,
        LONG.replace("{lrr}", "{lrrr}")
            .replace("Params & ", "Params & & ")
            .replace("110M   & ", "110M   & & ")
            .replace("340M   & ", "340M   & & ")
            .replace(r"\multicolumn{3}", r"\multicolumn{4}")
    );
    let column = edited(LONG, "DeleteTableColumn", json!({ "column": 2 }));
    assert_eq!(
        column,
        LONG.replace("{lrr}", "{lr}")
            .replace("Params & Score", "Params")
            .replace("110M   & 81.2 ", "110M  ")
            .replace("340M   & 84.6 ", "340M  ")
            .replace(r"\multicolumn{3}", r"\multicolumn{2}")
    );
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
    let mut cells: Vec<Vec<String>> = (0..rows)
        .map(|_| {
            (0..columns)
                .map(|_| words[below(words.len())].to_owned())
                .collect()
        })
        .collect();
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
            let edits = change["edits"].as_array().unwrap();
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
