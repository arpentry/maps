//! What Wikipedia says of a place: its article, whole, as the sections it is written in.
//!
//! The items archive names an item's articles by language and title, and the gazetteer
//! names the one a feature is tagged with, but neither holds the text: it is CC BY-SA
//! prose, edited daily, and `docs/wikidata.md` §10 left it out of the build. So it is asked
//! of Wikipedia when a reader asks, through the edge as a picture is, and kept there for a
//! week. This module is what that asking means -- which edition, which URL, what the answer
//! holds -- and none of the asking, which is the Worker's.

use std::fmt::Write as _;

use arpentry_wikidata::{Localized, Relation};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};

/// The licence every Wikipedia article's text is under, which a page showing it must name.
const LICENCE: (&str, &str) = (
    "CC BY-SA 4.0",
    "https://creativecommons.org/licenses/by-sa/4.0/",
);

/// How an article bears on the entries of the map it was read for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tie {
    /// It is about them.
    Subject,
    /// They are named after what it is about: the street named after a poet.
    Namesake,
    /// What it is about is there, and is no entry of the map: the festival held in a town,
    /// the novel set in it.
    Related(Relation),
}

/// Whether `language` names a Wikipedia edition: its subdomain, `de`, `fr`, `zh-min-nan`.
///
/// The language is put in a host name, and the gazetteer's comes from an OpenStreetMap tag
/// anyone can write, so anything else is refused here rather than sent somewhere it should
/// not go.
#[must_use]
pub fn is_edition(language: &str) -> bool {
    (2..=12).contains(&language.len())
        && language.starts_with(|c: char| c.is_ascii_lowercase())
        && language.chars().all(|c| c.is_ascii_lowercase() || c == '-')
}

/// The article of an item a reader is shown, among those `articles` lists: the first of
/// `languages` the item has one in, then the one in `local` -- the edition the feature
/// itself is tagged with, usually its own country's -- and then whichever comes first.
///
/// `None` only when the item has no article in an edition [`is_edition`] accepts.
#[must_use]
pub fn chosen<'a>(
    articles: &'a [Localized],
    languages: &[String],
    local: Option<&str>,
) -> Option<&'a Localized> {
    let usable = || {
        articles
            .iter()
            .filter(|article| is_edition(&article.language))
    };
    let in_language = |language: &str| usable().find(|article| article.language == language);
    languages
        .iter()
        .find_map(|language| in_language(language))
        .or_else(|| local.and_then(in_language))
        .or_else(|| usable().next())
}

/// Where an article's text is asked for: the `query` action with its plain text, its
/// sections marked as wikitext headings so that [`Page::from_api`] can cut them apart, and
/// where it lives. Redirects are followed by the API rather than by HTTP, so a renamed
/// article is one request and not two.
///
/// `None` for a language that is not an edition.
#[must_use]
pub fn extract_url(language: &str, title: &str) -> Option<String> {
    if !is_edition(language) {
        return None;
    }
    let mut url = format!(
        "https://{language}.wikipedia.org/w/api.php?action=query&format=json&formatversion=2\
         &redirects=1&prop=extracts%7Cinfo&inprop=url&explaintext=1&exsectionformat=wiki"
    );
    let _ = write!(
        url,
        "&titles={}",
        utf8_percent_encode(title, NON_ALPHANUMERIC)
    );
    Some(url)
}

/// An article as a reader reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub language: String,
    /// As Wikipedia writes it now, which a redirect may have changed from the title asked.
    pub title: String,
    /// The article on the web, which is also where its authors are credited.
    pub url: String,
    /// The revision the text was read from, so that it can be cited as it was.
    pub revision: Option<u64>,
    pub sections: Vec<Section>,
}

/// A part of an article under one heading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// `None` for the lead, which comes before any heading.
    pub heading: Option<String>,
    /// How deep the heading is: 1 for the lead, 2 for a section, 3 for a subsection, as
    /// wikitext counts its `=`.
    pub level: u8,
    /// Paragraphs separated by a blank line.
    pub text: String,
}

impl Page {
    /// The article in what the API answered, or `None` when it says there is none: a
    /// title deleted or never written, or an answer that is not one.
    #[must_use]
    pub fn from_api(language: &str, answer: &Value) -> Option<Self> {
        let page = answer.pointer("/query/pages/0")?;
        if page.get("missing").is_some() || page.get("invalid").is_some() {
            return None;
        }
        let extract = page.get("extract")?.as_str()?;
        Some(Self {
            language: language.to_owned(),
            title: page.get("title")?.as_str()?.to_owned(),
            url: page.get("fullurl")?.as_str()?.to_owned(),
            revision: page.get("lastrevid").and_then(Value::as_u64),
            sections: sections(extract),
        })
    }

    /// The article as a page reads it, with the licence it is shown under.
    #[must_use]
    pub fn json(&self) -> Value {
        json!({
            "language": self.language,
            "title": self.title,
            "url": self.url,
            "revision": self.revision,
            "licence": { "name": LICENCE.0, "url": LICENCE.1 },
            "sections": self.sections.iter().map(|section| json!({
                "heading": section.heading,
                "level": section.level,
                "text": section.text,
            })).collect::<Vec<_>>(),
        })
    }
}

/// An extract cut at its headings.
///
/// A heading that only opens subsections -- `== History ==` directly followed by
/// `=== Middle Ages ===` -- is kept although it holds no text of its own, because it says
/// what the subsections are part of. One with nothing under it at all is left out: in
/// plain text, the reference lists and the links to elsewhere are headings and nothing
/// else.
fn sections(extract: &str) -> Vec<Section> {
    let mut sections = vec![Section {
        heading: None,
        level: 1,
        text: String::new(),
    }];
    for line in extract.lines() {
        if let Some((level, heading)) = heading(line) {
            sections.push(Section {
                heading: Some(heading.to_owned()),
                level,
                text: String::new(),
            });
            continue;
        }
        let text = &mut sections.last_mut().expect("the lead at least").text;
        text.push_str(line);
        text.push('\n');
    }
    for section in &mut sections {
        section.text = paragraphs(&section.text);
    }
    let opens = |at: usize| {
        sections
            .get(at + 1)
            .is_some_and(|next| next.level > sections[at].level)
    };
    let kept: Vec<bool> = (0..sections.len())
        .map(|at| !sections[at].text.is_empty() || opens(at))
        .collect();
    sections
        .into_iter()
        .zip(kept)
        .filter_map(|(section, kept)| kept.then_some(section))
        .collect()
}

/// A wikitext heading's depth and text, `== History ==` being `(2, "History")`.
fn heading(line: &str) -> Option<(u8, &str)> {
    let line = line.trim();
    let level = line.chars().take_while(|&c| c == '=').count();
    let closing = line.chars().rev().take_while(|&c| c == '=').count();
    if !(2..=6).contains(&level) || closing != level || line.len() <= 2 * level {
        return None;
    }
    let text = line[level..line.len() - level].trim();
    if text.is_empty() {
        return None;
    }
    Some((u8::try_from(level).ok()?, text))
}

/// Text with its lines trimmed and its runs of blank lines made one, which is how the
/// extract separates paragraphs and how a page splits them again.
fn paragraphs(text: &str) -> String {
    let mut out = String::new();
    let mut blank = false;
    for line in text.lines().map(str::trim) {
        if line.is_empty() {
            blank = !out.is_empty();
            continue;
        }
        if blank {
            out.push_str("\n\n");
        } else if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(line);
        blank = false;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn localized(language: &str, text: &str) -> Localized {
        Localized {
            language: language.to_owned(),
            text: text.to_owned(),
        }
    }

    #[test]
    fn an_edition_is_a_subdomain_and_nothing_else() {
        for edition in ["de", "fr", "rm", "zh-min-nan", "simple", "be-tarask"] {
            assert!(is_edition(edition), "{edition}");
        }
        for not in [
            "",
            "d",
            "DE",
            "-fr",
            "fr.evil.com",
            "fr/",
            "fr@x",
            "averyverylongname",
        ] {
            assert!(!is_edition(not), "{not:?}");
        }
        assert_eq!(extract_url("evil.com#", "x"), None);
    }

    #[test]
    fn the_url_asks_for_the_whole_text_of_one_title() {
        let url = extract_url("fr", "Château de Chillon").expect("an edition");
        assert!(url.starts_with("https://fr.wikipedia.org/w/api.php?action=query"));
        assert!(url.contains("explaintext=1"));
        assert!(url.contains("exsectionformat=wiki"));
        assert!(url.ends_with("&titles=Ch%C3%A2teau%20de%20Chillon"));
        // A title cannot add a parameter of its own.
        assert!(
            extract_url("en", "A&action=edit")
                .expect("an edition")
                .ends_with("&titles=A%26action%3Dedit")
        );
    }

    #[test]
    fn the_language_asked_wins_then_the_local_one_then_the_first() {
        let articles = [
            localized("de", "Schloss Chillon"),
            localized("fr", "Château de Chillon"),
            localized("en", "Chillon Castle"),
            localized("x.y", "Elsewhere"),
        ];
        let title = |languages: &[&str], local| {
            let languages: Vec<String> = languages.iter().map(|l| (*l).to_owned()).collect();
            chosen(&articles, &languages, local).map(|article| article.text.as_str())
        };
        assert_eq!(title(&["it", "en"], Some("fr")), Some("Chillon Castle"));
        assert_eq!(title(&["it"], Some("fr")), Some("Château de Chillon"));
        assert_eq!(title(&[], None), Some("Schloss Chillon"));
        assert_eq!(title(&["x.y"], None), Some("Schloss Chillon"));
        assert_eq!(chosen(&[], &[], Some("fr")), None);
    }

    #[test]
    fn an_article_is_cut_at_its_headings() {
        let extract = "Le château de Chillon est un château suisse.\nIl se situe à Veytaux.\n\n\
                       Second paragraphe.\n\n\n== Histoire ==\n\n\n=== Moyen Âge ===\n\
                       Les Savoie.\n\n\n== Galerie ==\n\n\n== Notes et références ==\n";
        assert_eq!(
            sections(extract),
            [
                Section {
                    heading: None,
                    level: 1,
                    text: "Le château de Chillon est un château suisse.\nIl se situe à Veytaux.\n\nSecond paragraphe."
                        .to_owned(),
                },
                Section {
                    heading: Some("Histoire".to_owned()),
                    level: 2,
                    text: String::new(),
                },
                Section {
                    heading: Some("Moyen Âge".to_owned()),
                    level: 3,
                    text: "Les Savoie.".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn a_line_of_equals_signs_is_not_a_heading() {
        assert_eq!(heading("== History =="), Some((2, "History")));
        assert_eq!(heading("  ===Ages===  "), Some((3, "Ages")));
        for not in ["====", "== ==", "= Title =", "== Unclosed", "a == b =="] {
            assert_eq!(heading(not), None, "{not:?}");
        }
    }

    #[test]
    fn what_the_api_answers_is_read_and_a_missing_page_is_none() {
        let answer: Value = serde_json::from_str(
            r#"{"batchcomplete":true,"query":{"pages":[{"pageid":1,"ns":0,
            "title":"Château de Chillon","extract":"Un château.\n\n== Histoire ==\nAncien.",
            "fullurl":"https://fr.wikipedia.org/wiki/Ch%C3%A2teau_de_Chillon","lastrevid":42}]}}"#,
        )
        .expect("JSON");
        let page = Page::from_api("fr", &answer).expect("a page");
        assert_eq!(page.title, "Château de Chillon");
        assert_eq!(page.revision, Some(42));
        assert_eq!(page.sections.len(), 2);
        let served = page.json();
        assert_eq!(served["licence"]["name"], "CC BY-SA 4.0");
        assert_eq!(served["sections"][1]["heading"], "Histoire");
        assert_eq!(served["sections"][0]["heading"], Value::Null);

        let missing: Value = serde_json::from_str(
            r#"{"query":{"pages":[{"ns":0,"title":"Nothing","missing":true}]}}"#,
        )
        .expect("JSON");
        assert_eq!(Page::from_api("fr", &missing), None);
        assert_eq!(Page::from_api("fr", &json!({"error": {}})), None);
    }
}
