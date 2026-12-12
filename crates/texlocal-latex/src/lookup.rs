//! References found by words: where to ask Crossref, PubMed and the person's Zotero library, and their answers read as
//! candidates. Also how an item of Zotero's is asked for as BibTeX.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{Value, json};

use crate::percent_encoded;
use crate::rich::html::decoded;

/// How many each service is asked for.
const ROWS: usize = 8;
/// The most candidates a search gives.
const FOUND: usize = 12;
/// The most authors kept of each: enough to tell papers apart, where a collaboration lists a thousand.
const AUTHORS: usize = 10;
const EUTILS: &str = "https://eutils.ncbi.nlm.nih.gov/entrez/eutils";
/// Better BibTeX's JSON-RPC, below Zotero's address.
pub const BETTER_BIBTEX: &str = "/better-bibtex/json-rpc";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    // Its DOI, or `zotero:` and its item key, which `AddReference` takes.
    pub id: String,
    pub title: String,
    pub authors: Vec<String>,
    pub year: Option<u16>,
    // The journal, book or proceedings it is in.
    pub venue: Option<String>,
    pub source: Catalog,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Catalog {
    Crossref,
    Pubmed,
    Zotero,
}

static TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"</?[a-zA-Z][\w.:-]*(?:\s[^<>]*)?/?>").unwrap());
static YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d{4}\b").unwrap());

pub fn crossref_search(query: &str) -> String {
    format!(
        "https://api.crossref.org/works?query.bibliographic={}&rows={ROWS}&select=DOI,title,author,issued,container-title",
        encoded(query)
    )
}

pub fn pubmed_search(query: &str) -> String {
    format!(
        "{EUTILS}/esearch.fcgi?db=pubmed&retmode=json&retmax={ROWS}&term={}",
        encoded(query)
    )
}

pub fn pubmed_summaries(ids: &[String]) -> String {
    format!(
        "{EUTILS}/esummary.fcgi?db=pubmed&retmode=json&id={}",
        ids.join(",")
    )
}

/// The items of the Zotero library with the words in their title, creators or year, below Zotero's address.
pub fn zotero_search(query: &str) -> String {
    format!(
        "/api/users/0/items?q={}&qmode=titleCreatorYear&itemType=-attachment&itemType=-note&limit={FOUND}&format=json",
        encoded(query)
    )
}

/// The key of a Zotero item's id, `zotero:` and eight letters or digits.
pub fn zotero_key(id: &str) -> Option<&str> {
    let key = id.trim().strip_prefix("zotero:")?;
    let plain = key.len() == 8 && key.bytes().all(|b| b.is_ascii_alphanumeric());
    plain.then_some(key)
}

/// An item as Zotero's own BibTeX export writes it, below Zotero's address.
pub fn zotero_bibtex(key: &str) -> String {
    format!("/api/users/0/items/{key}?format=bibtex")
}

/// Better BibTeX's question for the citation key of an item of the person's own library.
pub fn better_bibtex_key(key: &str) -> String {
    rpc("item.citationkey", json!([[key]]))
}

/// Better BibTeX's question for an entry in its BibTeX, by its citation key.
pub fn better_bibtex_entry(citation_key: &str) -> String {
    rpc("item.export", json!([[citation_key], "bibtex"]))
}

/// The result of a JSON-RPC answer, or nothing if it is an error.
pub fn better_bibtex_result(answer: &str) -> Option<Value> {
    let mut answer: Value = serde_json::from_str(answer).ok()?;
    Some(answer.get_mut("result")?.take())
}

/// What Crossref found, or nothing if its answer isn't a list of works.
pub fn crossref_found(answer: &str) -> Option<Vec<Candidate>> {
    let answer: Value = serde_json::from_str(answer).ok()?;
    let works = answer["message"]["items"].as_array()?;
    let found = works.iter().filter_map(|work| {
        let year = work["issued"]["date-parts"][0][0].as_u64();
        Some(Candidate {
            id: work["DOI"].as_str()?.to_owned(),
            title: text(&work["title"][0])?,
            authors: authors(&work["author"], &["given", "family"]),
            year: year.and_then(|year| year.try_into().ok()),
            venue: text(&work["container-title"][0]),
            source: Catalog::Crossref,
        })
    });
    Some(found.collect())
}

/// The PubMed ids a search found, to ask for their summaries.
pub fn pubmed_ids(answer: &str) -> Option<Vec<String>> {
    let answer: Value = serde_json::from_str(answer).ok()?;
    let ids = answer["esearchresult"]["idlist"].as_array()?.iter();
    let ids = ids.filter_map(Value::as_str);
    let ids = ids.filter(|id| id.parse::<u64>().is_ok());
    Some(ids.take(ROWS).map(str::to_owned).collect())
}

/// The articles PubMed summarised, those without a DOI left out.
pub fn pubmed_found(answer: &str) -> Option<Vec<Candidate>> {
    let answer: Value = serde_json::from_str(answer).ok()?;
    let result = &answer["result"];
    let found = result["uids"].as_array()?.iter().filter_map(|uid| {
        let article = &result[uid.as_str()?];
        let ids = article["articleids"].as_array()?;
        let doi = ids.iter().find(|id| id["idtype"] == "doi")?["value"].as_str()?;
        let title = text(&article["title"])?;
        let year = article["pubdate"].as_str().and_then(|date| date.get(..4));
        Some(Candidate {
            id: doi.to_owned(),
            title: title.strip_suffix('.').unwrap_or(&title).to_owned(),
            authors: authors(&article["authors"], &[]),
            year: year.and_then(|year| year.parse().ok()),
            venue: text(&article["source"]),
            source: Catalog::Pubmed,
        })
    });
    Some(found.collect())
}

/// The items of a Zotero library, those without a title, such as notes, left out.
pub fn zotero_found(answer: &str) -> Option<Vec<Candidate>> {
    let answer: Value = serde_json::from_str(answer).ok()?;
    let found = answer.as_array()?.iter().filter_map(|item| {
        let data = &item["data"];
        let id = format!("zotero:{}", item["key"].as_str()?);
        zotero_key(&id)?;
        let year = data["date"].as_str().and_then(|date| YEAR.find(date));
        let venues = [
            "publicationTitle",
            "proceedingsTitle",
            "bookTitle",
            "publisher",
        ];
        Some(Candidate {
            id,
            title: text(&data["title"])?,
            authors: authors(&data["creators"], &["firstName", "lastName"]),
            year: year.and_then(|year| year.as_str().parse().ok()),
            venue: venues.iter().find_map(|venue| text(&data[*venue])),
            source: Catalog::Zotero,
        })
    });
    Some(found.take(FOUND).collect())
}

/// The services' candidates in the order given, each DOI once, at most twelve.
pub fn merged(found: impl IntoIterator<Item = Vec<Candidate>>) -> Vec<Candidate> {
    let mut seen = HashSet::new();
    let found = found.into_iter().flatten();
    let found = found.filter(|candidate| seen.insert(candidate.id.to_lowercase()));
    found.take(FOUND).collect()
}

fn rpc(method: &str, params: Value) -> String {
    json!({ "jsonrpc": "2.0", "method": method, "params": params, "id": 1 }).to_string()
}

/// A person's name from its parts, else a single name as for an organisation.
fn authors(people: &Value, parts: &[&str]) -> Vec<String> {
    let name = |person: &Value| {
        let names: Vec<_> = parts
            .iter()
            .filter_map(|part| text(&person[*part]))
            .collect();
        if names.is_empty() {
            text(&person["name"])
        } else {
            Some(names.join(" "))
        }
    };
    people
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(name)
        .take(AUTHORS)
        .collect()
}

fn encoded(query: &str) -> String {
    percent_encoded(query.trim().as_bytes())
}

/// A string of an answer as plain text, unless it is empty.
fn text(value: &Value) -> Option<String> {
    value.as_str().map(plain).filter(|text| !text.is_empty())
}

/// Text without the markup Crossref leaves in titles, such as `<i>` and `&amp;`, on one line.
fn plain(text: &str) -> String {
    let text = decoded(&TAG.replace_all(text, ""));
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const CROSSREF: &str = include_str!("../tests/fixtures/lookup/crossref.json");
    const ESEARCH: &str = include_str!("../tests/fixtures/lookup/esearch.json");
    const ESUMMARY: &str = include_str!("../tests/fixtures/lookup/esummary.json");
    const ZOTERO: &str = include_str!("../tests/fixtures/lookup/zotero.json");

    #[test]
    fn a_search_sends_only_the_words_encoded() {
        assert_eq!(
            crossref_search(" Abbott & co: 50% / x "),
            "https://api.crossref.org/works?query.bibliographic=Abbott%20%26%20co%3A%2050%25%20/%20x&rows=8&\
             select=DOI,title,author,issued,container-title"
        );
        assert_eq!(
            pubmed_search("Gödel"),
            "https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esearch.fcgi?db=pubmed&retmode=json&retmax=8&\
             term=G%C3%B6del"
        );
        let ids = ["13054692".to_owned(), "14907713".to_owned()];
        assert!(pubmed_summaries(&ids).ends_with("&id=13054692,14907713"));
    }

    #[test]
    fn crossrefs_works_are_read_without_their_markup() {
        let found = crossref_found(CROSSREF).unwrap();
        let ids: Vec<&str> = found.iter().map(|found| found.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "10.1142/9789814699662_0011",
                "10.1109/mcse.2021.3059232",
                "10.1103/physrevd.94.069903",
                "10.33915/etd.10269",
                "10.1093/bib/bbag239",
            ]
        );
        assert_eq!(
            found[0],
            Candidate {
                id: "10.1142/9789814699662_0011".into(),
                title: "Observation of Gravitational Waves from a Binary Black Hole Merger".into(),
                authors: vec!["B. P. Abbott".into()],
                year: Some(2017),
                venue: Some("Centennial of General Relativity".into()),
                source: Catalog::Crossref,
            }
        );
        assert_eq!(found[1].authors.len(), 5);
        assert_eq!(
            found[1].venue.as_deref(),
            Some("Computing in Science & Engineering")
        );
        assert!(
            found[2].title.ends_with("[Phys. Rev. D93, 122004 (2016)]"),
            "{}",
            found[2].title
        );
        assert_eq!(
            found[2].authors[1],
            "LIGO Scientific Collaboration and Virgo Collaboration"
        );
        assert_eq!((found[3].year, &found[3].venue), (None, &None));
        assert!(found[4].authors.is_empty());
        assert_eq!(crossref_found("<!doctype html>"), None);
    }

    #[test]
    fn pubmeds_articles_are_read_with_their_dois_and_those_without_are_left_out() {
        assert_eq!(pubmed_ids(ESEARCH).unwrap().len(), 8);
        let found = pubmed_found(ESUMMARY).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(
            found[1],
            Candidate {
                id: "10.1038/171737a0".into(),
                title:
                    "Molecular structure of nucleic acids; a structure for deoxyribose nucleic acid"
                        .into(),
                authors: vec!["WATSON JD".into(), "CRICK FH".into()],
                year: Some(1953),
                venue: Some("Nature".into()),
                source: Catalog::Pubmed,
            }
        );
        assert_eq!(found[0].id, "10.1016/j.jgeb.2026.100847");
        assert_eq!(pubmed_found("{}"), None);
    }

    #[test]
    fn candidates_are_merged_in_order_without_a_doi_twice() {
        let crossref = crossref_found(CROSSREF).unwrap();
        let mut pubmed = pubmed_found(ESUMMARY).unwrap();
        pubmed[0].id = "10.1142/9789814699662_0011".to_uppercase();
        let all = merged([crossref.clone(), pubmed.clone()]);
        assert_eq!(all.len(), 6);
        assert_eq!(all[..5], crossref[..]);
        assert_eq!(all[5], pubmed[1]);
        let many = (0..20).map(|n| Candidate {
            id: format!("10.1000/{n}"),
            ..crossref[0].clone()
        });
        assert_eq!(merged([many.collect()]).len(), 12);
    }

    #[test]
    fn zoteros_items_are_asked_for_by_words_and_read_from_its_documented_json_without_notes() {
        assert_eq!(
            zotero_search("Gödel & co"),
            "/api/users/0/items?q=G%C3%B6del%20%26%20co&qmode=titleCreatorYear&itemType=-attachment&\
             itemType=-note&limit=12&format=json"
        );
        let found = zotero_found(ZOTERO).unwrap();
        let ids: Vec<&str> = found.iter().map(|found| found.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "zotero:X42A7DEE",
                "zotero:BCDF2345",
                "zotero:KNUTH984",
                "zotero:S9ECT10N"
            ]
        );
        assert_eq!(
            found[0],
            Candidate {
                id: "zotero:X42A7DEE".into(),
                title: "Observation of Gravitational Waves from a Binary Black Hole Merger".into(),
                authors: vec![
                    "B. P. Abbott".into(),
                    "LIGO Scientific Collaboration".into()
                ],
                year: Some(2016),
                venue: Some("Physical Review Letters".into()),
                source: Catalog::Zotero,
            }
        );
        let venues: Vec<_> = found.iter().map(|found| found.venue.as_deref()).collect();
        assert_eq!(
            venues[1..],
            [
                Some("Advances in Neural Information Processing Systems"),
                Some("Addison-Wesley"),
                Some("Literate Programming")
            ]
        );
        assert_eq!((found[2].year, found[3].year), (Some(1984), None));
        assert_eq!(zotero_found("Local API is not enabled"), None);
    }

    #[test]
    fn a_zotero_item_is_asked_for_by_its_key_and_better_bibtex_by_json_rpc() {
        assert_eq!(zotero_key(" zotero:X42A7DEE "), Some("X42A7DEE"));
        for not in [
            "X42A7DEE",
            "zotero:X42A7DE",
            "zotero:../../x",
            "zotero:X42A7DEE?a",
        ] {
            assert_eq!(zotero_key(not), None, "{not}");
        }
        assert_eq!(
            zotero_bibtex("X42A7DEE"),
            "/api/users/0/items/X42A7DEE?format=bibtex"
        );
        let asked = |request: String| serde_json::from_str::<Value>(&request).unwrap();
        assert_eq!(
            asked(better_bibtex_key("X42A7DEE")),
            json!({ "jsonrpc": "2.0", "method": "item.citationkey", "params": [["X42A7DEE"]], "id": 1 })
        );
        assert_eq!(
            asked(better_bibtex_entry("abbott2016")),
            json!({ "jsonrpc": "2.0", "method": "item.export", "params": [["abbott2016"], "bibtex"], "id": 1 })
        );
        let keyed = r#"{"jsonrpc":"2.0","result":{"X42A7DEE":"abbott2016"},"id":1}"#;
        assert_eq!(
            better_bibtex_result(keyed),
            Some(json!({ "X42A7DEE": "abbott2016" }))
        );
        let failed =
            r#"{"jsonrpc":"2.0","error":{"code":-32603,"message":"not found: x"},"id":null}"#;
        assert_eq!(better_bibtex_result(failed), None);
    }

    #[test]
    fn titles_keep_inequalities_and_only_references_with_valid_keys_are_offered() {
        let answers = json!([
            {"key": "ABC12345", "data": {
                "title": "<i>x</i> < 3 and <jats:italic>y</jats:italic> > 4",
                "creators": [{"name":"Group A", "firstName":" ", "lastName":""}]
            }},
            {"key": "missing", "data": {"title": "Malformed item"}}
        ]);
        let found = zotero_found(&answers.to_string()).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title, "x < 3 and y > 4");
        assert_eq!(found[0].authors, ["Group A"]);
    }
}
