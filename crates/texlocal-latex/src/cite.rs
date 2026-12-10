//! Citations fetched by DOI or arXiv identifier: where to ask, and the entry laid out for a project's `.bib`.

use std::sync::LazyLock;

use regex::Regex;
use schemars::JsonSchema;
use serde::Serialize;

use crate::bib::{entries, field, fields, raw_fields, surnames, year};
use crate::lookup::Candidate;
use crate::percent_encoded;

#[derive(Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct CitationSource {
    pub id: String,
    pub url: String,
    pub accept: String,
}

// What identifies a paper, read from its PDF.
#[derive(Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct PdfReference {
    // A DOI or arXiv identifier, as `AddReference` takes it.
    pub id: Option<String>,
    // The title its metadata gives, to find it by.
    pub title: Option<String>,
}

static DOI: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)\b(10\.\d{4,9}/[^\s"<>]+)"#).unwrap());
static ESCAPED_TWICE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"%25([0-9a-fA-F]{2})").unwrap());
static ARXIV: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:arxiv:\s*|https?://(?:www\.)?arxiv\.org/(?:abs|pdf)/)?(\d{4}\.\d{4,5}|[a-z-]+(?:\.[a-z]{2})?/\d{7})(?:v\d+)?(?:\.pdf)?/?$").unwrap()
});
/// An identifier a paper gives for itself: arXiv's stamp, or a DOI marked as one.
static OWN_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\barxiv:\s*(?:\d{4}\.\d{4,5}|[a-z-]+(?:\.[a-z]{2})?/\d{7})|(?:doi\.org/|\bdoi:?\s*|digital object identifier:?\s*)10\.\d{4,9}/[^\s"<>]+"#).unwrap()
});
/// A title a program left in a PDF's metadata: a file's name or a placeholder.
static NO_TITLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:untitled|microsoft word - .*|.*\.(?:tex|dvi|ps|pdf|docx?|odt|rtf|pages|indd))$",
    )
    .unwrap()
});

/// Where to fetch BibTeX for a DOI or an arXiv identifier, given bare or as a link.
pub fn citation_source(text: &str) -> Option<CitationSource> {
    let text = text.trim();
    if let Some(found) = ARXIV.captures(text) {
        let id = found[1].to_owned();
        let url = format!("https://arxiv.org/bibtex/{id}");
        return Some(CitationSource {
            id,
            url,
            accept: "text/plain".into(),
        });
    }
    let found = DOI.find(text)?;
    let mut doi = found.as_str();
    let in_url = text[..found.start()]
        .rsplit(|c: char| c.is_whitespace() || "\"<>".contains(c))
        .next()
        .is_some_and(|token| token.contains("://"));
    if in_url {
        doi = doi.split(['?', '#']).next().unwrap();
    }
    // Punctuation after a DOI in prose, but not a bracket the DOI opened, as in `10.1002/(SICI)1097-4636(199907)`.
    loop {
        let unopened = |close: char, open: char| {
            doi.ends_with(close) && doi.matches(close).count() > doi.matches(open).count()
        };
        if doi.ends_with(['.', ',', ';']) || unopened(')', '(') || unopened(']', '[') {
            doi = &doi[..doi.len() - 1];
        } else {
            break;
        }
    }
    let mut encoded = percent_encoded(doi.as_bytes());
    if in_url {
        encoded = ESCAPED_TWICE.replace_all(&encoded, "%$1").into_owned();
    }
    Some(CitationSource {
        id: doi.to_owned(),
        url: format!("https://doi.org/{encoded}"),
        accept: "application/x-bibtex; charset=utf-8".into(),
    })
}

/// What a PDF gives to look the paper up by: an identifier marked as one on its first page, else on its second, else
/// an arXiv identifier as its file's name, and the title its metadata gives. `text` is the pages' text, each ended by a
/// form feed.
pub fn pdf_reference(text: &str, title: Option<&str>, file_name: &str) -> PdfReference {
    let marked = text
        .split('\u{c}')
        .take(2)
        .find_map(|page| OWN_ID.find(page));
    let id = match marked {
        Some(marked) => citation_source(marked.as_str()),
        None => citation_source(file_name),
    };
    let title = title
        .map(str::trim)
        .filter(|title| !title.is_empty() && !NO_TITLE.is_match(title));
    PdfReference {
        id: id.map(|source| source.id),
        title: title.map(str::to_owned),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Tidied {
    pub key: String,
    pub entry: String,
    pub doi: Option<String>,
    pub eprint: Option<String>,
}

const FIRST: [&str; 15] = [
    "author",
    "title",
    "journal",
    "booktitle",
    "publisher",
    "volume",
    "number",
    "pages",
    "year",
    "month",
    "doi",
    "url",
    "eprint",
    "archiveprefix",
    "primaryclass",
];

/// The first entry of fetched BibTeX, one field a line, keyed by its first author's surname, its year and its title's
/// first word, as Google Scholar keys them (`einstein1905does`), with a letter added while `taken` says the key is used.
pub fn tidy(source: &str, taken: impl Fn(&str) -> bool) -> Option<Tidied> {
    let (entry, body) = entries(source).next()?;
    let kind = entry[1].to_ascii_lowercase();
    let mut raw = raw_fields(body);
    raw.sort_by_key(|(name, _)| {
        FIRST
            .iter()
            .position(|first| name.eq_ignore_ascii_case(first))
            .unwrap_or(FIRST.len())
    });
    let parsed = fields(body);
    let field = |name: &str| field(&parsed, name).map(|value| value.trim().to_owned());
    let surname = surnames(&parsed).first().map(|surname| ascii_word(surname));
    let year = field("year").or_else(|| field("date")).and_then(|year| {
        year.get(..4)
            .filter(|year| year.bytes().all(|b| b.is_ascii_digit()))
            .map(str::to_owned)
    });
    let word = field("title").and_then(|title| {
        let words = title
            .split(|c: char| c.is_whitespace() || c == '-')
            .map(ascii_word);
        words
            .filter(|word| !word.is_empty())
            .find(|word| !STOP_WORDS.contains(&word.as_str()))
    });
    let made = [surname, year, word]
        .into_iter()
        .flatten()
        .collect::<String>();
    let base = [made, ascii_key(&entry[2])]
        .into_iter()
        .find(|base| !base.is_empty())
        .unwrap_or_else(|| "ref".into());
    let key = std::iter::once(base.clone())
        .chain((b'a'..=b'z').map(|letter| format!("{base}{}", char::from(letter))))
        .chain((2..).map(|n| format!("{base}{n}")))
        .find(|key| !taken(key))
        .expect("a free key");
    let lines: Vec<String> = raw
        .iter()
        .map(|(name, at)| format!("  {name} = {}", &body[at.clone()]))
        .collect();
    let entry = format!("@{kind}{{{key},\n{}\n}}\n", lines.join(",\n"));
    Some(Tidied {
        key,
        entry,
        doi: field("doi"),
        eprint: field("eprint"),
    })
}

/// The key of an entry in `source` with the same DOI, ignoring case, in its `doi` field or its link, or the same arXiv
/// identifier, ignoring version.
pub fn find_entry(source: &str, doi: Option<&str>, eprint: Option<&str>) -> Option<String> {
    let bare = |id: &str| {
        let id = id.trim().to_ascii_lowercase();
        match id.rsplit_once('v') {
            Some((bare, version))
                if !version.is_empty() && version.bytes().all(|b| b.is_ascii_digit()) =>
            {
                bare.to_owned()
            }
            _ => id,
        }
    };
    entries(source).find_map(|(entry, body)| {
        let fields = fields(body);
        let field = |name: &str| field(&fields, name).map(|value| value.trim().to_owned());
        let linked = field("url").and_then(|url| Some(DOI.find(&url)?.as_str().to_owned()));
        let same_doi = doi
            .zip(field("doi").or(linked))
            .is_some_and(|(a, b)| a.eq_ignore_ascii_case(&b));
        let same_eprint = eprint
            .zip(field("eprint"))
            .is_some_and(|(a, b)| bare(a) == bare(&b));
        (same_doi || same_eprint).then(|| entry[2].to_owned())
    })
}

/// The key of an entry in `source` for a reference found by words: one with its DOI, else one with the same title
/// and year.
pub fn entry_for(source: &str, found: &Candidate) -> Option<String> {
    let title = ascii_word(&found.title);
    let same = |body: &str| {
        let fields = fields(body);
        let year = year(&fields).and_then(|year| year.parse().ok());
        let same_title = field(&fields, "title").is_some_and(|other| ascii_word(other) == title);
        same_title && !title.is_empty() && year == found.year
    };
    let titled =
        || entries(source).find_map(|(entry, body)| same(body).then(|| entry[2].to_owned()));
    find_entry(source, Some(&found.id), None).or_else(titled)
}

const STOP_WORDS: [&str; 15] = [
    "a", "an", "the", "on", "of", "in", "for", "and", "to", "with", "from", "at", "by", "is", "are",
];

/// Lower-case ASCII letters, with accents dropped, whether written as TeX (`{\"o}`) or as Unicode (`ö`).
fn ascii_word(text: &str) -> String {
    let mut word = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            let mut name = String::new();
            while let Some(&next) = chars.peek().filter(|c| c.is_ascii_alphabetic()) {
                name.push(next);
                chars.next();
            }
            if name.is_empty() {
                chars.next();
            }
            word.push_str(match name.as_str() {
                "o" | "O" => "o",
                "ss" => "ss",
                "l" | "L" => "l",
                "aa" | "AA" => "a",
                "ae" | "AE" => "ae",
                "oe" | "OE" => "oe",
                _ => "",
            });
        } else {
            word.push_str(&fold(c));
        }
    }
    word
}

fn ascii_key(key: &str) -> String {
    key.chars()
        .filter(|c| c.is_ascii_alphanumeric() || "-_:.".contains(*c))
        .collect()
}

fn fold(c: char) -> String {
    if c.is_ascii_alphanumeric() {
        return c.to_ascii_lowercase().to_string();
    }
    let folded = match c.to_lowercase().next().unwrap_or(c) {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => "a",
        'ç' | 'ć' | 'č' => "c",
        'ď' | 'đ' => "d",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => "e",
        'ğ' => "g",
        'ì' | 'í' | 'î' | 'ï' | 'ī' | 'ı' => "i",
        'ł' => "l",
        'ñ' | 'ń' | 'ň' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => "o",
        'ŕ' | 'ř' => "r",
        'ś' | 'š' | 'ş' | 'ș' => "s",
        'ť' | 'ţ' | 'ț' => "t",
        'ù' | 'ú' | 'û' | 'ü' | 'ů' | 'ū' | 'ű' => "u",
        'ý' | 'ÿ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        'ß' => "ss",
        'æ' => "ae",
        'œ' => "oe",
        _ => "",
    };
    folded.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_doi_or_arxiv_identifier_is_found_bare_or_in_a_link() {
        let doi = |text| citation_source(text).map(|found| (found.id, found.url));
        let arxiv = |text: &str| citation_source(text).map(|found| found.url);
        assert_eq!(
            doi("https://doi.org/10.1103/PhysRevLett.116.061102."),
            Some((
                "10.1103/PhysRevLett.116.061102".into(),
                "https://doi.org/10.1103/PhysRevLett.116.061102".into()
            ))
        );
        assert_eq!(doi("doi:10.1000/a<b>c").unwrap().0, "10.1000/a");
        assert_eq!(
            doi("10.1002/(SICI)1097-4636").unwrap().1,
            "https://doi.org/10.1002/%28SICI%291097-4636"
        );
        let url = "https://doi.org/10.1000/a%28b%29";
        assert_eq!(doi(url).unwrap().1, url);
        assert_eq!(
            doi("10.1000/a%28b%29").unwrap().1,
            "https://doi.org/10.1000/a%2528b%2529"
        );
        for (text, path) in [
            (
                "https://doi.org/10.1103/PhysRevLett.116.061102?nols=y",
                "10.1103/PhysRevLett.116.061102",
            ),
            ("https://doi.org/10.1000/a#section", "10.1000/a"),
            (
                "https://doi.org/10.1000/a%3Fb%23c?query#fragment",
                "10.1000/a%3Fb%23c",
            ),
            ("10.1000/a?b#c%20", "10.1000/a%3Fb%23c%2520"),
            ("https://example.org see 10.1000/a%20", "10.1000/a%2520"),
        ] {
            let url = format!("https://doi.org/{path}");
            assert_eq!(doi(text).unwrap().1, url, "{text}");
        }
        for id in [
            "1706.03762",
            "arXiv:1706.03762v5",
            "https://arxiv.org/abs/1706.03762",
            "https://arxiv.org/pdf/1706.03762v2.pdf",
        ] {
            assert_eq!(
                arxiv(id).as_deref(),
                Some("https://arxiv.org/bibtex/1706.03762"),
                "{id}"
            );
        }
        assert_eq!(
            arxiv("hep-th/9901001").as_deref(),
            Some("https://arxiv.org/bibtex/hep-th/9901001")
        );
        assert_eq!(
            arxiv("math.GT/0309136").as_deref(),
            Some("https://arxiv.org/bibtex/math.GT/0309136")
        );
        for nothing in ["", "hello", "1706", "see 1706.03762 here"] {
            assert_eq!(citation_source(nothing), None, "{nothing}");
        }
    }

    const CROSSREF: &str = " @article{Abbott_2016, title={Observation of {Gravitational} Waves}, volume={116}, \
        DOI={10.1103/physrevlett.116.061102}, number={6}, journal={Physical Review Letters}, \
        author={Abbott, B. P. and Abbott, R.}, year={2016}, month=feb, pages={061102} }";

    #[test]
    fn a_fetched_entry_is_keyed_and_laid_out_one_field_a_line() {
        let tidied = tidy(CROSSREF, |_| false).unwrap();
        assert_eq!(tidied.key, "abbott2016observation");
        assert_eq!(
            tidied.doi.as_deref(),
            Some("10.1103/physrevlett.116.061102")
        );
        assert_eq!(
            tidied.entry,
            "@article{abbott2016observation,\n  author = {Abbott, B. P. and Abbott, R.},\n  \
             title = {Observation of {Gravitational} Waves},\n  journal = {Physical Review Letters},\n  \
             volume = {116},\n  number = {6},\n  pages = {061102},\n  year = {2016},\n  month = feb,\n  \
             DOI = {10.1103/physrevlett.116.061102}\n}\n"
        );
        let taken = ["abbott2016observation", "abbott2016observationa"];
        assert_eq!(
            tidy(CROSSREF, |key| taken.contains(&key)).unwrap().key,
            "abbott2016observationb"
        );
    }

    #[test]
    fn a_parenthesized_entry_loses_only_its_closing_parenthesis() {
        let tidied = tidy("@misc(k,title={X})", |_| false).unwrap();
        assert_eq!(tidied.entry, "@misc{x,\n  title = {X}\n}\n");
        assert_eq!(crate::bib::entry(&tidied.entry, "x").as_deref(), Some("X"));
    }

    #[test]
    fn a_key_drops_accents_and_skips_a_titles_small_first_words() {
        let arxiv = "@misc{x2023, title={The {\\\"O}rsted Effect}, author={Ashish {\\\"O}rsted and Noam Shazeer}, \
                     year={2023}, eprint={1706.03762}, archivePrefix={arXiv}}";
        let tidied = tidy(arxiv, |_| false).unwrap();
        assert_eq!(tidied.key, "orsted2023orsted");
        assert_eq!(tidied.eprint.as_deref(), Some("1706.03762"));
        let unicode = "@book{k, author={Gödel, Kurt}, title={On Formally Undecidable Propositions}, year={1931}}";
        assert_eq!(tidy(unicode, |_| false).unwrap().key, "godel1931formally");
        let wrapped = "@book{k, author={Donald Knuth\nand Leslie Lamport}, title={Literate Programming}, year={1984}}";
        assert_eq!(tidy(wrapped, |_| false).unwrap().key, "knuth1984literate");
        let bare = "@misc{Some_Key:1, howpublished={x}}";
        assert_eq!(tidy(bare, |_| false).unwrap().key, "Some_Key:1");
        assert_eq!(tidy("no entry", |_| false), None);
    }

    #[test]
    fn an_entry_already_cited_is_found_by_doi_or_arxiv_identifier() {
        let bib = "@article{mine, doi = {10.1103/PhysRevLett.116.061102}}\n@misc{other, eprint = {1706.03762v2}}\n\
                   @misc{old, eprint = {solv-int/9901001}}";
        assert_eq!(
            find_entry(bib, Some("10.1103/physrevlett.116.061102"), None).as_deref(),
            Some("mine")
        );
        assert_eq!(
            find_entry(bib, None, Some("1706.03762")).as_deref(),
            Some("other")
        );
        assert_eq!(
            find_entry(bib, None, Some("solv-int/9901001v1")).as_deref(),
            Some("old")
        );
        assert_eq!(find_entry(bib, Some("10.1/x"), Some("1111.11111")), None);
        let linked = "@misc{gw, url = {https://doi.org/10.1103/PhysRevLett.116.061102}}";
        assert_eq!(
            find_entry(linked, Some("10.1103/physrevlett.116.061102"), None).as_deref(),
            Some("gw")
        );
    }

    #[test]
    fn a_reference_found_by_words_is_in_the_bibliography_by_doi_or_by_title_and_year() {
        let bib = "@article{gw, url = {https://doi.org/10.1103/PhysRevLett.116.061102}}\n\
                   @inproceedings{vaswani, title = {Attention is {All} you Need}, year = {2017}}";
        let found = |id: &str, title: &str, year| Candidate {
            id: id.into(),
            title: title.into(),
            authors: Vec::new(),
            year,
            venue: None,
            source: crate::lookup::Catalog::Crossref,
        };
        let gw = found("10.1103/PHYSREVLETT.116.061102", "Another title", None);
        assert_eq!(entry_for(bib, &gw).as_deref(), Some("gw"));
        let attention = found("10.1000/1", "Attention Is All You Need", Some(2017));
        assert_eq!(entry_for(bib, &attention).as_deref(), Some("vaswani"));
        let later = found("10.1000/1", "Attention Is All You Need", Some(2018));
        assert_eq!(entry_for(bib, &later), None);
    }

    const PREPRINT: &str = "Provided proper attribution is provided, Google hereby grants permission to\n\
        reproduce the tables and figures in this paper solely for use in journalistic or\nscholarly works.\n\n\
        Attention Is All You Need\n\narXiv:1706.03762v7 [cs.CL] 2 Aug 2023\n\nAshish Vaswani\u{2217}\n\
        Google Brain\navaswani@google.com\n\nAbstract\nThe dominant sequence transduction models are based on \
        complex recurrent or\nconvolutional neural networks.\n\u{c}1 Introduction\nRecurrent neural networks, long \
        short-term memory [13, doi:10.1162/neco.1997.9.8.1735]\n\u{c}";
    const LETTER: &str = "PRL 116, 061102 (2016)\nPHYSICAL REVIEW LETTERS\nweek ending\n12 FEBRUARY 2016\n\n\
        Observation of Gravitational Waves from a Binary Black Hole Merger\nB. P. Abbott et al.*\n\
        (LIGO Scientific Collaboration and Virgo Collaboration)\n(Received 21 January 2016; published 11 February \
        2016)\n\nOn September 14, 2015 at 09:50:45 UTC the two detectors [1] 10.1002/andp.19163540702 observed \
        a transient\ngravitational-wave signal.\n\nDOI: 10.1103/PhysRevLett.116.061102\n\u{c}";

    #[test]
    fn a_pdf_gives_its_own_identifier_from_its_first_pages_or_its_file_name() {
        let id = |text: &str, file: &str| pdf_reference(text, None, file).id;
        assert_eq!(id(PREPRINT, "paper.pdf").as_deref(), Some("1706.03762"));
        assert_eq!(
            id(LETTER, "paper.pdf").as_deref(),
            Some("10.1103/PhysRevLett.116.061102")
        );
        let elsevier = "Cell\nVolume 181, Issue 2, 16 April 2020, Pages 271-280.e8\n\
                        Available online 5 March 2020, https://doi.org/10.1016/j.cell.2020.02.052.\n\u{c}";
        assert_eq!(
            id(elsevier, "1-s2.0-S0092867420302294-main.pdf").as_deref(),
            Some("10.1016/j.cell.2020.02.052")
        );
        let cover =
            "Downloaded from the repository\n\u{c}The DOI Handbook, doi:10.1000/182.\n\u{c}";
        assert_eq!(id(cover, "handbook.pdf").as_deref(), Some("10.1000/182"));
        let third = "\u{c}\u{c}doi:10.1000/182\n\u{c}";
        assert_eq!(id(third, "2106.01234v2.pdf").as_deref(), Some("2106.01234"));
        assert_eq!(id("Doing 10.1000/182 bare\u{c}", "paper.pdf"), None);
    }

    #[test]
    fn a_pdfs_title_is_kept_unless_a_program_left_a_file_name_or_placeholder() {
        let title = |title| pdf_reference("", Some(title), "paper.pdf").title;
        assert_eq!(
            title(" Attention Is All You Need ").as_deref(),
            Some("Attention Is All You Need")
        );
        for left in [
            "",
            "Microsoft Word - draft.docx",
            "main.tex",
            "Untitled",
            "paper.dvi",
        ] {
            assert_eq!(title(left), None, "{left}");
        }
    }
}
