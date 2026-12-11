use std::collections::BTreeSet;
use std::sync::Arc;

use texlocal_latex::facts::Facts;
use texlocal_latex::project::{self, Scan};
use texlocal_latex::syntax::Installed;
use texlocal_latex::templates::ProjectTemplate;
use texlocal_latex::{file_kind, is_source, submission};

/// Every template, with the name a request gives it, as the request's schema lists them.
fn templates() -> Vec<(String, ProjectTemplate)> {
    let schema = serde_json::to_value(schemars::schema_for!(ProjectTemplate)).unwrap();
    let named = schema["oneOf"].as_array().unwrap().iter();
    let template = |one: &serde_json::Value| {
        let name = one["const"].as_str().unwrap().to_owned();
        (name, serde_json::from_value(one["const"].clone()).unwrap())
    };
    named.map(template).collect()
}

#[test]
fn the_templates_the_home_window_draws_come_first() {
    let names: Vec<String> = templates().into_iter().map(|(name, _)| name).collect();
    assert_eq!(names[..4], ["blank", "article", "report", "beamer"]);
}

#[test]
fn every_template_passes_the_project_checks_from_its_main_file() {
    for (name, template) in templates() {
        let files = template.files();
        assert_eq!(files[0].0, "main.tex", "{name}");
        let sources = files.iter().filter(|(path, _)| is_source(path));
        let read = |&(path, text): &(&str, &str)| {
            let facts = Facts::read(text, file_kind(path));
            (path.to_owned(), Arc::new(facts))
        };
        let every = files.iter().map(|(path, _)| (*path).to_owned()).collect();
        // With an input TeX has, the checks no longer take a missing file for one of TeX's own.
        let installed = Installed {
            inputs: vec!["size10".to_owned()],
            ..Installed::default()
        };
        let scan = Scan::new(sources.map(read).collect(), every, Arc::new(installed));
        let found = project::check(&scan, "main.tex");
        assert!(found.is_empty(), "{name}: {found:#?}");
    }
}

#[test]
fn every_file_of_a_template_is_one_its_document_reads_or_shows() {
    for (name, template) in templates() {
        let files = template.files();
        let text = |path: &str| files.iter().find(|(file, _)| *file == path).map(|f| f.1);
        let found = |path: &str| text(path).map(|_| path.to_owned());
        let read = |path: &str| text(path).map(str::to_owned);
        let whole = submission::flattened("main.tex", read, found);
        assert!(whole.left.is_empty(), "{name}: {:?}", whole.left);
        let mut used: BTreeSet<String> = whole.files.into_iter().collect();
        used.extend(submission::used_files(&whole.text, found));
        let shipped: BTreeSet<String> = files.iter().map(|(path, _)| (*path).to_owned()).collect();
        assert_eq!(used, shipped, "{name}");
    }
}

#[test]
fn a_template_has_each_path_once_and_text_with_unix_line_endings() {
    for (name, template) in templates() {
        let mut paths = BTreeSet::new();
        for (path, text) in template.files() {
            assert!(paths.insert(path), "{name}: {path} twice");
            assert!(
                !text.contains('\r') && text.ends_with('\n'),
                "{name}: {path}"
            );
        }
    }
}

/// The figure is written by hand, so nothing but this says its table of objects is still right.
#[test]
fn the_example_figure_is_a_pdf_whose_table_gives_each_object_its_place() {
    let mut files = ProjectTemplate::Tour.files().iter();
    let (_, pdf) = files.find(|(path, _)| path.ends_with(".pdf")).unwrap();
    assert!(pdf.is_ascii() && pdf.starts_with("%PDF-1.4\n") && pdf.ends_with("\n%%EOF\n"));

    let (_, tail) = pdf.rsplit_once("\nstartxref\n").unwrap();
    let table: usize = tail.lines().next().unwrap().parse().unwrap();
    let mut lines = pdf[table..].split_inclusive('\n');
    assert_eq!(lines.next(), Some("xref\n"));
    let count: usize = (lines.next().unwrap().strip_prefix("0 ").unwrap().trim())
        .parse()
        .unwrap();
    assert_eq!(lines.next(), Some("0000000000 65535 f \n"));
    for object in 1..count {
        let entry = lines.next().unwrap();
        assert!(
            entry.len() == 20 && entry.ends_with(" 00000 n \n"),
            "{entry:?}"
        );
        let at: usize = entry[..10].parse().unwrap();
        assert!(
            pdf[at..].starts_with(&format!("{object} 0 obj\n")),
            "object {object}"
        );
    }
    assert_eq!(lines.next(), Some("trailer\n"));

    let (before, after) = pdf.split_once("\nstream\n").unwrap();
    let (stream, _) = after.split_once("endstream\n").unwrap();
    let (_, length) = before.rsplit_once("/Length ").unwrap();
    assert_eq!(length.trim_end_matches(" >>"), stream.len().to_string());
}
