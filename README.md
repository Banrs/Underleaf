<p align="center"><img src="assets/TeXLocal.png" width="128" alt="TeXLocal's icon"></p>

# Underleaf

TeXLocal is a LaTeX editor for the Mac that works offline, and Underleaf is its source code.

## Features

- Start from a template (blank, article, report or Beamer), or open a folder, a `.tex` file, a
  `.zip` or a Word document, which is converted. File ▸ New Project… has more templates in its Template menu: a thesis, a CV, a letter, a
  poster, three more Beamer themes, papers in the IEEE, ACM, Springer LNCS, Elsevier and APA
  classes, and a first-project tour that teaches LaTeX by being edited. A folder opens where it
  is, and TeXLocal keeps its own settings and build files elsewhere, so a git repository is left
  as it was.
- See the source and the PDF side by side, or either one alone. A project reopens at the same file,
  line and zoom.
- Open several projects at once, each in its own window, from Window ▸ Projects. Opening a project
  that's already open brings its window forward.
- Completion for commands, environments, installed packages, `\cite` keys and `\ref` labels.
  Brackets, dollar signs and environments close as you type, and the maths under the cursor shows
  in a small preview.
- Compiling with latexmk and pdfLaTeX, XeLaTeX or LuaLaTeX, including BibTeX or biber, glossaries
  and indexes. Common errors come with an explanation, and some with a one-click fix, such as
  installing a missing package.
- Checks as you type, before you compile: references and citations that point nowhere, labels
  defined twice, missing files, and environments, braces or maths left open.
- SyncTeX in both directions: double-click a word in the PDF to find it in the source, or in the
  source to find it in the PDF.
- Search and replace across the project, find every use of a label, citation or command, rename a
  label or citation everywhere, open any file or section by typing part of its name, and see an
  outline with word counts.
- Add a reference by its DOI or arXiv ID, or search for it by title or author. Import references
  from another reference manager or from a paper's PDF, and tidy the bibliography.
- Commit, pull and push with Git, and clone a repository as a new project.
- Export to Word, to a ZIP, to a ZIP ready for arXiv, or to a copy for a journal, which can list
  what would give the authors away.
- Set a word or page limit for a project and see how far over it is.
- Version history, kept on your Mac. TeXLocal saves a version as you work and before a change that
  spans files, and keeps every version from the last day, one an hour for a week and one a day for
  90 days. Versions you name are kept for good. A PDF can mark what changed since any version.
- Live Preview (experimental) updates the PDF as you type, using
  [TeXpresso](https://github.com/let-def/texpresso). Turn it on from the Compile menu or the
  project's inspector.

## Requirements

TeXLocal needs macOS 27 and a TeX distribution with latexmk. If it finds none, it offers to install
[TinyTeX](https://yihui.org/tinytex/), about 260 MB, in your home folder without asking for a
password. It then installs the packages a document needs when you click Install beside the error.
For the full distribution, install [MacTeX](https://tug.org/mactex/) or run
`brew install --cask mactex-no-gui`.

TeXLocal looks for TeX on your `PATH` and in the usual places: `/Library/TeX/texbin`, Homebrew,
`/usr/local/texlive/<year>` and TinyTeX's folder. If yours is somewhere else, choose its folder in
Settings ▸ Compiling.

Opening a Word document, exporting to Word and importing some reference libraries need
[Pandoc](https://pandoc.org). If TeXLocal finds none, it offers to download it, about 36 MB, for its own use.
Git features use the `git` that comes with Xcode's command line tools.

## Installing

There are no downloads yet, so you build TeXLocal yourself. Install Xcode 27,
[Rust](https://rustup.rs) and, with Homebrew,
[TeXpresso's build dependencies](https://github.com/let-def/texpresso/blob/main/INSTALL.md) (SDL isn't
needed), then run:

```sh
git clone https://github.com/Banrs/Underleaf.git
cd Underleaf
tools/texpresso/build.sh
zsh tools/install-mac.sh
```

The first builds TeXpresso with Underleaf's patch, for Live Preview. The second builds TeXLocal with that
TeXpresso inside, copies it to `/Applications` and opens it. To update, pull and run both again. You can also
open `apps/macos/TeXLocal.xcodeproj` in Xcode and press Run. To use another TeXpresso for Live Preview, choose
its folder in Settings ▸ Compiling.

### Upgrading from a pre-release build

Builds before 2496 (October 31, 2026) kept a project's remembered place and shell-escape grant in its
`.texlocal.json`, the opened folders and app settings in the library folder, and snapshot reasons as sentences.
The code that moved those forward left with build 3011, so a Mac coming straight from an older build starts
those afresh, and snapshots taken by Rename, Replace All, Add Package or Restore drop out of History until their
records are rewritten. `zsh tools/check-pre-release.sh` lists what a Mac still holds in the old shapes, and
`--fix`, with TeXLocal quit, rewrites those records.

### Releasing

`tools/release.sh` makes a zip for other Macs in `dist/`. It needs the TeXpresso build above, since a release
always has Live Preview. Set `TEXLOCAL_SIGN_IDENTITY` to your Developer ID Application certificate and
`TEXLOCAL_NOTARY_PROFILE` to a keychain profile saved with `xcrun notarytool store-credentials`, then run:

```sh
tools/release.sh v<MARKETING_VERSION>
```

The tag must match `MARKETING_VERSION` in `apps/macos/Version.xcconfig`. The script archives a Release build,
notarizes and staples it, and checks it with Gatekeeper. Without `TEXLOCAL_SIGN_IDENTITY` it signs ad hoc and
skips notarization, which is only useful for trying the script.

## Projects and security

New projects go in a `TeXLocal` folder in your home folder. A project's settings, such as its main
file and engine, are kept in a `.texlocal.json` file beside its sources. A folder you open keeps its
settings outside the folder, unless it already has a `.texlocal.json`. Where you were in a project
is kept in `~/Library/Application Support`, so syncing the `TeXLocal` folder doesn't carry it.

Shell escape lets a document run programs on your Mac, so it is off until you turn it on for a
project. That choice is stored on your Mac, not in the project, so a project you download or clone
starts with it off. A project's own `latexmkrc` is read only when shell escape is on for it; your
personal `~/.latexmkrc` is always read.

## How the code is laid out

- `crates/texlocal-latex` knows LaTeX and needs no disk or process: syntax, completion, edits, and reading logs and
  SyncTeX. It builds for any target, a browser included.
- `crates/texlocal-core` is projects, sessions, compiling and history, driven by JSON requests and answering with
  replies and events. What it asks of the operating system is in `src/sys.rs`, with what each system answers its own
  way in a module beside it (`sys/macos.rs`, `sys/linux.rs`).
- `crates/texlocal-ffi` is the C ABI an app links, and `crates/texlocal-wire` writes an app's wire types from the
  core's schemas, in Swift today.
- `apps/macos` is the Mac app, the only app there is.

Three rules keep another system or a web client a matter of adding to this, not untangling it. A rule about LaTeX or
about a project goes in a crate, and an app draws and forwards. A system call only one system has goes in `sys`. And across
the boundary, offsets are UTF-16 code units and paths inside a project are relative, with `/`.

CI builds and tests the crates on Linux as well as on a Mac, and builds texlocal-latex for a browser, so a change
that breaks either shows at once. A port to another system starts with a module in `sys`.

[docs/architecture.md](docs/architecture.md) says how the backend works: its threads, what a keystroke and a
build go through, what is cached, and what each of those costs.

## Licence

MIT; see [LICENSE](LICENSE). The TeXpresso patch in `tools/texpresso` is under TeXpresso's own MIT
licence, and the maths previews are drawn with [RaTeX](https://crates.io/crates/ratex-layout) and
KaTeX's fonts, which are under the SIL Open Font License.

The app also carries TeXpresso and the Homebrew libraries it links. MuPDF and jbig2dec are under the AGPL-3.0,
so the TeXpresso inside the app is too; its source is TeXpresso's with the patch in `tools/texpresso`. GLib and
libintl are under the LGPL-2.1, FreeType under its own licence, and the rest under permissive licences.

Report bugs in [Issues](https://github.com/Banrs/Underleaf/issues).
