use schemars::JsonSchema;
use serde::Deserialize;

type File = (&'static str, &'static str);

const ARTICLE_BIB: File = ("references.bib", include_str!("templates/article.bib"));
const REFERENCES: File = ("references.bib", include_str!("templates/references.bib"));
/// A small line chart, written as text so a template can carry a figure: a PDF of paths only, with no font to embed.
const FIGURE: File = ("figures/example.pdf", include_str!("templates/figure.pdf"));

macro_rules! main {
    ($file:literal) => {
        ("main.tex", include_str!(concat!("templates/", $file)))
    };
    ($theme:literal, $slides:literal) => {
        (
            "main.tex",
            concat!(
                include_str!(concat!("templates/", $theme)),
                include_str!(concat!("templates/", $slides))
            ),
        )
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ProjectTemplate {
    #[schemars(title = "Blank")]
    Blank,
    #[schemars(title = "Article")]
    Article,
    #[schemars(title = "Report")]
    Report,
    #[schemars(title = "Presentation")]
    Beamer,
    #[schemars(title = "Presentation (Plain)")]
    BeamerPlain,
    #[schemars(title = "Presentation (Berlin)")]
    BeamerBerlin,
    #[schemars(title = "Presentation (Berkeley)")]
    BeamerBerkeley,
    #[schemars(title = "Poster")]
    Poster,
    #[schemars(title = "Thesis")]
    Thesis,
    #[schemars(title = "CV")]
    Cv,
    #[schemars(title = "Letter")]
    Letter,
    #[schemars(title = "IEEE Article")]
    Ieee,
    #[schemars(title = "ACM Article")]
    Acm,
    #[schemars(title = "Springer LNCS Article")]
    Springer,
    #[schemars(title = "Elsevier Article")]
    Elsevier,
    #[schemars(title = "APA Article")]
    Apa,
    #[schemars(title = "First Project Tour")]
    Tour,
}

impl ProjectTemplate {
    /// The files a new project starts with, each by its path in the project. The main file comes first.
    pub fn files(self) -> &'static [File] {
        match self {
            Self::Blank => &[main!("blank.tex")],
            Self::Article => &[main!("article.tex"), ARTICLE_BIB],
            Self::Report => &[main!("report.tex"), ARTICLE_BIB],
            Self::Beamer => &[main!("beamer.tex")],
            Self::BeamerPlain => &[main!("beamer-plain.tex", "slides.tex"), FIGURE],
            Self::BeamerBerlin => &[main!("beamer-berlin.tex", "slides.tex"), FIGURE],
            Self::BeamerBerkeley => &[main!("beamer-berkeley.tex", "slides.tex"), FIGURE],
            Self::Poster => &[main!("poster.tex"), REFERENCES, FIGURE],
            Self::Thesis => &[
                main!("thesis.tex"),
                (
                    "chapters/introduction.tex",
                    include_str!("templates/thesis-introduction.tex"),
                ),
                (
                    "chapters/methods.tex",
                    include_str!("templates/thesis-methods.tex"),
                ),
                (
                    "chapters/conclusion.tex",
                    include_str!("templates/thesis-conclusion.tex"),
                ),
                REFERENCES,
                FIGURE,
            ],
            Self::Cv => &[main!("cv.tex")],
            Self::Letter => &[main!("letter.tex")],
            Self::Ieee => &[main!("ieee.tex"), REFERENCES, FIGURE],
            Self::Acm => &[main!("acm.tex"), REFERENCES, FIGURE],
            Self::Springer => &[main!("springer.tex"), REFERENCES, FIGURE],
            Self::Elsevier => &[main!("elsevier.tex"), REFERENCES, FIGURE],
            Self::Apa => &[main!("apa.tex"), REFERENCES, FIGURE],
            Self::Tour => &[main!("tour.tex"), REFERENCES, FIGURE],
        }
    }
}
