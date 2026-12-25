mod common;

use std::fs;
use std::os::unix::fs::symlink;

use common::{Asks, Library, names, program, read_json, templates, write, write_zip};
use serde_json::{Value, json};
use texlocal_core::ErrorKind;

/// Opens a folder that holds `files` where it is, and answers what opening it did.
fn open_folder(library: &Library, name: &str, files: &[(&str, &str)]) -> Value {
    write(&library.path(name), files);
    library.call("OpenPath", json!({ "path": library.path(name) }))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_project_is_listed_with_its_template() {
    let library = Library::new();
    let report = json!({ "name": "Paper", "template": "report" });
    let made = library.call("CreateProject", report);
    assert_eq!(made["name"], "Paper");
    assert_eq!(made["mainFile"], "main.tex");
    assert_eq!(made["opened"], false);
    let root = library.project_root("Paper");
    assert!(root.join("main.tex").is_file() && root.join("references.bib").is_file());
    assert_eq!(names(&library.projects(), "id"), ["Paper"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_has_every_file_of_its_template_in_the_folder_the_template_names() {
    let library = Library::new();
    for (template, files) in templates() {
        let id = library.create(&template, &template);
        let root = library.project_root(&id);
        for (file, text) in files {
            let made = fs::read_to_string(root.join(file)).ok();
            assert_eq!(made.as_deref(), Some(*text), "{template}: {file}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_built_project_lists_its_pdf() {
    let library = Library::new();
    library.create("Paper", "blank");
    assert_eq!(library.projects()[0]["pdf"], Value::Null);
    let root = library.project_root("Paper");
    write(&root, &[("build/main.pdf", "%PDF")]);
    let pdf = json!(root.join("build/main.pdf"));
    assert_eq!(library.projects()[0]["pdf"], pdf);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_taken_name_is_numbered_and_the_free_name_is_the_next_untitled() {
    let library = Library::new();
    for name in ["Untitled", "Untitled 2"] {
        assert_eq!(library.call("FreeProjectName", json!({})), name);
        assert_eq!(library.create("Untitled", "blank"), name);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_names_are_refused() {
    let library = Library::new();
    for name in [".hidden", "   "] {
        let named = json!({ "name": name, "template": "blank" });
        library.refuses("CreateProject", named, ErrorKind::Invalid);
    }
    assert_eq!(library.projects(), json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_is_renamed_unless_the_name_is_taken() {
    let library = Library::new();
    library.create("A", "blank");
    library.create("B", "blank");
    let taken = json!({ "id": "B", "name": "A" });
    library.refuses("RenameProject", taken, ErrorKind::Conflict);
    write(&library.path("state"), &[(".ui/C.json", "{}")]);
    let renamed = library.call("RenameProject", json!({ "id": "B", "name": "C" }));
    assert_eq!(renamed["id"], "C");
    assert!(library.path("data/C/main.tex").is_file());
    assert!(!library.path("data/B").exists() && !library.path("state/.ui/C.json").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_duplicate_copies_the_sources_and_a_linked_folder_once_even_when_a_link_loops_but_not_the_build()
 {
    let library = Library::new();
    library.create("Paper", "article");
    let root = library.project_root("Paper");
    write(&root, &[("build/main.pdf", "pdf"), ("ch/one.tex", "x")]);
    write(&library.path("shared"), &[("figs/plot.png", "png")]);
    symlink(library.path("shared/figs"), root.join("figs")).unwrap();
    symlink(".", root.join("here")).unwrap();
    let copy = json!({ "id": "Paper", "name": "Paper copy" });
    let copy = library.call("DuplicateProject", copy);
    let root = library.project_root(copy["id"].as_str().unwrap());
    let plot = fs::read_to_string(root.join("figs/plot.png")).unwrap();
    assert_eq!(plot, "png");
    assert!(root.join("main.tex").is_file() && root.join("ch/one.tex").is_file());
    assert!(!root.join("here").exists() && !root.join("build").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_opens_where_it_is() {
    let library = Library::new();
    let files = [("._paper.tex", "x"), ("thesis.tex", "x")];
    let opened = open_folder(&library, "Thesis", &files);
    assert_eq!(opened["file"], Value::Null);
    assert_eq!(opened["project"]["opened"], true);
    assert_eq!(opened["project"]["mainFile"], "thesis.tex");
    let folder = library.path("Thesis");
    assert_eq!(
        fs::canonicalize(opened["project"]["path"].as_str().unwrap()).unwrap(),
        fs::canonicalize(&folder).unwrap()
    );
    assert!(!folder.join(".texlocal.json").exists());
    assert!(fs::read_dir(library.path("data")).unwrap().next().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_with_a_top_level_fragment_uses_the_nested_documents_build_settings() {
    let library = Library::new();
    let book = "\\documentclass{book}\n\\usepackage{fontspec,luacode}";
    let thesis = [
        ("preamble.tex", "\\newcommand{\\R}{R}"),
        ("-drafts/paper.tex", "\\documentclass{article}"),
        ("figures/plots/plot.tex", "\\documentclass{standalone}"),
        ("src/a.tex", "x"),
        ("src/thesis.tex", book),
    ];
    let opened = open_folder(&library, "Nested", &thesis);
    assert_eq!(opened["project"]["mainFile"], "src/thesis.tex");
    let id = opened["project"]["id"].as_str().unwrap();
    let settings = library.service.project(id).unwrap().settings;
    assert_eq!(read_json(&settings)["engine"], "lualatex");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_whose_settings_file_is_a_link_gets_the_guessed_main_file() {
    let library = Library::new();
    let files = [
        ("paper.tex", "\\documentclass{article}"),
        ("real.json", "{}"),
    ];
    write(&library.path("Paper"), &files);
    symlink("real.json", library.path("Paper/.texlocal.json")).unwrap();
    let opened = open_folder(&library, "Paper", &[]);
    assert_eq!(opened["project"]["mainFile"], "paper.tex");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tex_file_opens_its_folder_at_that_file() {
    let library = Library::new();
    let folder = open_folder(&library, "Notes", &[("a.tex", "x"), ("b.tex", "y")]);
    let opened = library.call("OpenPath", json!({ "path": library.path("Notes/b.tex") }));
    assert_eq!(opened["file"], "b.tex");
    assert_eq!(folder["project"]["id"], opened["project"]["id"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn opening_what_is_not_there_or_not_tex_is_refused() {
    let library = Library::new();
    let gone = json!({ "path": library.path("gone") });
    library.refuses("OpenPath", gone, ErrorKind::NotFound);
    let photo = library.path("photo.jpg");
    fs::write(&photo, "jpg").unwrap();
    library.refuses("OpenPath", json!({ "path": photo }), ErrorKind::Invalid);
}

#[tokio::test(flavor = "multi_thread")]
async fn forgetting_a_folder_leaves_it_on_disk() {
    let library = Library::new();
    let opened = open_folder(&library, "Thesis", &[("main.tex", "x")]);
    library.call("ForgetFolder", json!({ "id": opened["project"]["id"] }));
    assert_eq!(library.projects(), json!([]));
    assert!(library.path("Thesis/main.tex").is_file());
    let own = json!({ "id": library.create("Library", "blank") });
    library.refuses("ForgetFolder", own, ErrorKind::Invalid);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_no_longer_where_it_was_is_missing() {
    let library = Library::new();
    open_folder(&library, "Thesis", &[("main.tex", "x")]);
    assert_eq!(library.projects()[0]["missing"], false);
    fs::rename(library.path("Thesis"), library.path("Moved")).unwrap();
    let list = library.projects();
    assert_eq!(list[0]["missing"], true);
    assert_eq!(list[0]["mtime"], 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_commands_and_bad_arguments_are_refused() {
    let library = Library::new();
    let missing = json!({ "id": "Nope", "name": "Copy" });
    for (command, args, kind) in [
        ("no_such_command", json!({}), ErrorKind::NotFound),
        ("DuplicateProject", json!({}), ErrorKind::Invalid),
        ("DuplicateProject", json!([]), ErrorKind::Invalid),
        ("DuplicateProject", missing, ErrorKind::NotFound),
    ] {
        library.refuses(command, args, kind);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tex_folder_without_latexmk_is_refused() {
    let library = Library::new();
    let empty = library.path("empty");
    fs::create_dir(&empty).unwrap();
    for command in ["SetTexDir", "SetTexpressoDir"] {
        library.refuses(command, json!({ "dir": empty }), ErrorKind::Invalid);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn texpressos_install_folder_is_taken_as_its_bin_folder() {
    let library = Library::new();
    let folder = library.path("TeXpresso");
    program(&folder.join("bin/texpresso"), "#!/bin/sh\n");
    let status = library.call("SetTexpressoDir", json!({ "dir": folder }));
    assert_eq!(status["texpressoDir"], json!(folder.join("bin")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_zip_opens_without_its_top_folder_litter_repository_or_escapes() {
    let library = Library::new();
    let path = library.path("Paper.zip");
    let entries = [
        "Paper/main.tex",
        "Paper/figs/a.png",
        "__MACOSX/Paper/._main.tex",
        "Paper/.git/config",
        "Paper/.Git/hooks/post-checkout",
        "Paper/../../escape.tex",
        "../escape.tex",
    ];
    write_zip(&path, &entries.map(|entry| (entry, "x")));
    let opened = library.call("OpenPath", json!({ "path": path }));
    let root = library.project_root(opened["project"]["id"].as_str().unwrap());
    assert!(root.join("main.tex").is_file() && root.join("figs/a.png").is_file());
    for left_out in [
        root.join("Paper"),
        root.join("__MACOSX"),
        root.join(".git"),
        root.join(".Git"),
        root.join("escape.tex"),
        library.path("data/escape.tex"),
        library.path("escape.tex"),
    ] {
        assert!(!left_out.exists(), "{left_out:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_zip_whose_sizes_overflow_is_refused() {
    use std::io::{Cursor, Write};
    let library = Library::new();
    let path = library.path("Paper.zip");
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().large_file(true);
    for entry in ["main.tex", "more.tex"] {
        zip.start_file(entry, options).unwrap();
        zip.write_all(b"x").unwrap();
    }
    let mut bytes = zip.finish().unwrap().into_inner();
    let header = bytes.windows(4).position(|s| s == b"PK\x01\x02").unwrap();
    let size = header + 46 + "main.tex".len() + 4;
    bytes[size..size + 8].copy_from_slice(&u64::MAX.to_le_bytes());
    fs::write(&path, bytes).unwrap();
    let refused = library.refusal("OpenPath", json!({ "path": path }));
    assert_eq!(refused.id(), "zip_too_large");
}
