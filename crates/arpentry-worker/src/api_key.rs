//! A customer's API key: what one looks like, what it grants, and whether a request may use
//! it.
//!
//! A key is a random string the API hands out, as `MapTiler`'s are,
//! and means nothing on its own: what it grants is a [`Grant`] the API writes to KV under the
//! key's [`digest`](ApiKey::digest) and edits there, so a customer changes a key's origins
//! without changing the key. A key is carried as `?key=`, never as a header, so that a map
//! asks for its tiles with plain GETs a browser sends without a preflight.
//!
//! Two kinds, as Mapbox's tokens and Stripe's keys come in:
//!
//! - **publishable**, `pk_…`, for a page or an app, where anyone can read it. Its grant may
//!   name the origins it is used from; a browser cannot lie about its `Origin`, so another
//!   site's page cannot use it. A script outside a browser can claim any origin it likes:
//!   this stops other sites, not scrapers, and the limits on a key are what stop those.
//! - **secret**, `sk_…`, for a customer's server. Never meant for a browser, so a request
//!   that comes from one is refused, which catches a secret key pasted into a page before
//!   it is copied off it for long.
//!
//! A request with no key is the page's own, at `PAGE_ORIGIN`, and is let in from the
//! page's origin alone ([`refusal_without_key`]): the page's visitors are no customer's, and
//! a key would say nothing of them a check of the origin does not.
//!
//! This module is pure; reading the grant from KV and answering a refusal is
//! `crate::admission`'s.

use std::borrow::Cow;
use std::fmt::{self, Write};

use serde::Deserialize;
use sha2::{Digest, Sha256};

/// The query parameter a key is carried in, as `MapTiler`'s is.
const PARAMETER: &str = "key";

/// How many random characters follow a key's prefix: 32 of base62's, about 190 bits, which
/// no one guesses.
const RANDOM_LENGTH: usize = 32;

/// Which kind a key is, as its prefix says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum Kind {
    /// `pk_`: for a page or an app, where anyone can read it.
    #[serde(rename = "pk")]
    Publishable,
    /// `sk_`: for a customer's server, and never a browser.
    #[serde(rename = "sk")]
    Secret,
}

/// A key as a request carries it, known to be well-formed: a prefix and 32 characters of
/// base62. Being well-formed says nothing of whether the API ever made it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiKey {
    text: String,
    kind: Kind,
}

impl ApiKey {
    /// `text` as a key, or `None` when it is not shaped like one -- refused without asking
    /// KV, so that junk costs nothing.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let (kind, random) = if let Some(random) = text.strip_prefix("pk_") {
            (Kind::Publishable, random)
        } else {
            (Kind::Secret, text.strip_prefix("sk_")?)
        };
        let well_formed =
            random.len() == RANDOM_LENGTH && random.bytes().all(|b| b.is_ascii_alphanumeric());
        well_formed.then(|| Self {
            text: text.to_owned(),
            kind,
        })
    }

    /// The kind its prefix says it is.
    #[must_use]
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// The key as it was presented, to carry on into the URLs an answer names.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The name its grant is kept under in KV: the SHA-256 of the key, in lowercase hex. A
    /// hash and not the key, so that whoever reads KV, or a dump of it, holds no key that
    /// works. Whoever writes a grant computes the same name (`docs/api-keys.md`).
    #[must_use]
    pub fn digest(&self) -> String {
        Sha256::digest(self.text.as_bytes()).iter().fold(
            String::with_capacity(64),
            |mut hex, byte| {
                let _ = write!(hex, "{byte:02x}");
                hex
            },
        )
    }
}

/// What a key grants, as the API writes it to KV: whose it is and where it may be used
/// from. The record of truth is the API's database; this is the copy the services read.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Grant {
    /// The key's id in the API's database: what a log names a key by, never the key itself.
    pub id: String,
    /// The account the key belongs to.
    pub account: String,
    /// The kind of key it was made as, which must be the kind its prefix says.
    pub kind: Kind,
    /// The origins a publishable key may be used from, each `scheme://host[:port]`, a host
    /// perhaps `*.` and a domain for any of its subdomains. Empty is anywhere: a key for a
    /// mobile app, which sends no origin. Ignored for a secret key.
    #[serde(default)]
    pub origins: Vec<String>,
}

/// Why a request is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// It carries no key, and does not come from the page.
    Missing,
    /// What it carries is not shaped like a key.
    Malformed,
    /// No grant is kept for its key: one the API never made, or one since revoked.
    Unknown,
    /// Its key's grant names origins, and the request comes from none of them, or says
    /// nothing of where it comes from.
    Origin,
    /// A secret key, sent from a browser.
    Secret,
}

impl Refusal {
    /// The HTTP status a refusal is answered with: 401 for a request without a key that
    /// works, 403 for a working key used where it may not be.
    #[must_use]
    pub fn status(self) -> u16 {
        match self {
            Refusal::Missing | Refusal::Malformed | Refusal::Unknown => 401,
            Refusal::Origin | Refusal::Secret => 403,
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Refusal::Missing => "an API key is needed, as ?key=",
            Refusal::Malformed => "this is not an API key",
            Refusal::Unknown => "this API key does not exist or has been revoked",
            Refusal::Origin => "this API key may not be used from this origin",
            Refusal::Secret => "a secret API key may not be used from a browser",
        })
    }
}

/// The key a query carries as `?key=`, raw, or `None` when it carries none.
pub fn presented<'a>(
    mut pairs: impl Iterator<Item = (Cow<'a, str>, Cow<'a, str>)>,
) -> Option<Cow<'a, str>> {
    pairs.find_map(|(name, value)| (name == PARAMETER).then_some(value))
}

/// Whether a request carrying a well-formed key, whose grant is `grant` (`None` where KV
/// keeps none), may be answered: `None` when it may, the refusal when not.
///
/// `origin` and `referer` are the request's headers of those names. A browser sends
/// `Origin` with every request a page's script makes to another origin, which is how a map
/// asks for its tiles; `Referer` is the fallback for what is fetched otherwise, an `<img>`'s
/// picture, and only the origin of it is read.
#[must_use]
pub fn refusal(
    key: &ApiKey,
    grant: Option<&Grant>,
    origin: Option<&str>,
    referer: Option<&str>,
) -> Option<Refusal> {
    let Some(grant) = grant else {
        return Some(Refusal::Unknown);
    };
    // A grant made for another kind than the key's prefix says is not this key's: refused as
    // though it were not kept at all.
    if grant.kind != key.kind() {
        return Some(Refusal::Unknown);
    }
    match grant.kind {
        Kind::Secret => sent_origin(origin).is_some().then_some(Refusal::Secret),
        Kind::Publishable if grant.origins.is_empty() => None,
        Kind::Publishable => {
            let allowed = from(origin, referer)
                .is_some_and(|from| grant.origins.iter().any(|pattern| matches(pattern, &from)));
            (!allowed).then_some(Refusal::Origin)
        }
    }
}

/// Whether a request carrying no key may be answered: `None` when it comes from `page`, the
/// page's origin, and [`Refusal::Missing`] when it does not, or when there is no page to
/// come from. `origin` and `referer` are read as [`refusal`] reads them.
#[must_use]
pub fn refusal_without_key(
    page: Option<&str>,
    origin: Option<&str>,
    referer: Option<&str>,
) -> Option<Refusal> {
    let allowed = page.is_some_and(|page| from(origin, referer).is_some_and(|from| from == page));
    (!allowed).then_some(Refusal::Missing)
}

/// The origin the request was sent from, in lowercase: its `Origin`, or failing that the
/// origin of its `Referer`.
fn from(origin: Option<&str>, referer: Option<&str>) -> Option<String> {
    sent_origin(origin)
        .or_else(|| referer.and_then(origin_of))
        .map(str::to_ascii_lowercase)
}

/// `origin` unless it is `null`, which is what a sandboxed frame or a file sends: it says
/// nothing of where.
fn sent_origin(origin: Option<&str>) -> Option<&str> {
    origin.filter(|origin| *origin != "null")
}

/// The origin of a URL, `scheme://host[:port]`: everything before the path. `None` for what
/// has no `://`.
fn origin_of(url: &str) -> Option<&str> {
    let (scheme, rest) = url.split_once("://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    Some(&url[..scheme.len() + 3 + end])
}

/// Whether `origin`, in lowercase, is one `pattern` allows: the same origin, or for a
/// pattern whose host starts `*.`, an origin of the same scheme and port on any subdomain
/// of the rest. Not the domain itself: `https://*.example.com` is not `https://example.com`,
/// which a grant names on its own when it means it.
fn matches(pattern: &str, origin: &str) -> bool {
    match pattern.split_once("://*.") {
        None => pattern == origin,
        Some((scheme, domain)) => origin
            .strip_prefix(scheme)
            .and_then(|rest| rest.strip_prefix("://"))
            .and_then(|host| host.strip_suffix(domain))
            .and_then(|sub| sub.strip_suffix('.'))
            .is_some_and(|sub| !sub.is_empty()),
    }
}

/// `url` without its `key` parameter: what the edge keeps an answer under, so that every
/// customer's request for a tile is answered from one copy of it, and the keys of the
/// customers who asked are kept nowhere.
#[must_use]
pub fn without_key(url: &str) -> Cow<'_, str> {
    let Some((base, query)) = url.split_once('?') else {
        return Cow::Borrowed(url);
    };
    let is_key = |pair: &&str| pair.split('=').next() == Some(PARAMETER);
    if !query.split('&').any(|pair| is_key(&pair)) {
        return Cow::Borrowed(url);
    }
    let kept: Vec<&str> = query.split('&').filter(|pair| !is_key(pair)).collect();
    if kept.is_empty() {
        Cow::Owned(base.to_owned())
    } else {
        Cow::Owned(format!("{base}?{}", kept.join("&")))
    }
}

/// `url` with `key` carried on as its `key` parameter, or as it was without one: how the
/// URLs a map follows by itself -- the way in to the tiles, the tiles of a description, the
/// sprites and glyphs of a style -- carry the key the map was given. Only a well-formed key
/// is carried, and one is URL-safe as it stands.
#[must_use]
pub fn with_key(url: &str, key: Option<&ApiKey>) -> String {
    match key {
        None => url.to_owned(),
        Some(key) => {
            let separator = if url.contains('?') { '&' } else { '?' };
            format!("{url}{separator}{PARAMETER}={}", key.as_str())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PK: &str = "pk_0123456789abcdefghijABCDEFGHIJ01";
    const SK: &str = "sk_0123456789abcdefghijABCDEFGHIJ01";

    fn grant(kind: Kind, origins: &[&str]) -> Grant {
        Grant {
            id: "k1".to_owned(),
            account: "a1".to_owned(),
            kind,
            origins: origins.iter().map(|&origin| origin.to_owned()).collect(),
        }
    }

    #[test]
    fn parses_a_key_by_its_shape() {
        assert_eq!(ApiKey::parse(PK).unwrap().kind(), Kind::Publishable);
        assert_eq!(ApiKey::parse(SK).unwrap().kind(), Kind::Secret);
        for junk in [
            "",
            "pk_",
            "tk_0123456789abcdefghijABCDEFGHIJ01",
            "pk_0123456789abcdefghijABCDEFGHIJ0",
            "pk_0123456789abcdefghijABCDEFGHIJ012",
            "pk_0123456789abcdefghijABCDEFGHI-01",
            "pk_0123456789abcdefghijABCDEFGHIé1",
        ] {
            assert_eq!(ApiKey::parse(junk), None, "{junk}");
        }
    }

    #[test]
    fn names_a_grant_by_the_hash_of_its_key() {
        // `printf %s pk_0123456789abcdefghijABCDEFGHIJ01 | shasum -a 256`, which is what the
        // API's `crypto.subtle.digest` writes too.
        assert_eq!(
            ApiKey::parse(PK).unwrap().digest(),
            "31bf83ca06ebbb1f47f36e3332249e81968a909ff98298489b1eefece4fd171c"
        );
    }

    #[test]
    fn reads_the_key_a_query_carries() {
        let pairs = |query: &'static str| {
            query
                .split('&')
                .filter(|pair| !pair.is_empty())
                .map(|pair| {
                    let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
                    (Cow::Borrowed(name), Cow::Borrowed(value))
                })
        };
        assert_eq!(presented(pairs("q=a&key=pk_x")).as_deref(), Some("pk_x"));
        assert_eq!(presented(pairs("q=a")), None);
        assert_eq!(presented(pairs("")), None);
    }

    #[test]
    fn admits_a_publishable_key_from_its_origins() {
        let key = ApiKey::parse(PK).unwrap();
        let grant = grant(
            Kind::Publishable,
            &[
                "https://example.com",
                "https://*.example.org",
                "http://localhost:5173",
            ],
        );
        let at = |origin: Option<&str>, referer: Option<&str>| {
            refusal(&key, Some(&grant), origin, referer)
        };
        assert_eq!(at(Some("https://example.com"), None), None);
        assert_eq!(at(Some("https://EXAMPLE.com"), None), None);
        assert_eq!(at(Some("https://maps.example.org"), None), None);
        assert_eq!(at(Some("https://a.b.example.org"), None), None);
        assert_eq!(at(Some("http://localhost:5173"), None), None);
        assert_eq!(at(None, Some("https://example.com/a/page?x=1")), None);
        assert_eq!(at(None, Some("https://maps.example.org")), None);
        for (origin, referer) in [
            (Some("https://example.org"), None),
            (Some("https://evil.com"), None),
            (Some("https://example.com.evil.com"), None),
            (Some("https://evilexample.org"), None),
            (Some("http://example.com"), None),
            (Some("https://example.com:8443"), None),
            (Some("http://localhost:3000"), None),
            (Some("null"), None),
            (None, Some("https://evil.com/?https://example.com")),
            (None, None),
        ] {
            assert_eq!(
                at(origin, referer),
                Some(Refusal::Origin),
                "{origin:?} {referer:?}"
            );
        }
    }

    #[test]
    fn admits_an_unrestricted_publishable_key_from_anywhere() {
        let key = ApiKey::parse(PK).unwrap();
        let grant = grant(Kind::Publishable, &[]);
        assert_eq!(refusal(&key, Some(&grant), None, None), None);
        assert_eq!(
            refusal(&key, Some(&grant), Some("https://a.com"), None),
            None
        );
    }

    #[test]
    fn refuses_a_secret_key_from_a_browser() {
        let key = ApiKey::parse(SK).unwrap();
        let grant = grant(Kind::Secret, &["https://example.com"]);
        assert_eq!(refusal(&key, Some(&grant), None, None), None);
        assert_eq!(refusal(&key, Some(&grant), Some("null"), None), None);
        assert_eq!(
            refusal(&key, Some(&grant), Some("https://example.com"), None),
            Some(Refusal::Secret)
        );
    }

    #[test]
    fn admits_a_request_without_a_key_from_the_page_alone() {
        let page = Some("https://www.arpentry.com");
        assert_eq!(
            refusal_without_key(page, Some("https://www.arpentry.com"), None),
            None
        );
        assert_eq!(
            refusal_without_key(page, None, Some("https://www.arpentry.com/explore")),
            None
        );
        for (origin, referer) in [
            (Some("https://evil.com"), None),
            (Some("https://arpentry.com"), None),
            (Some("null"), None),
            (None, Some("https://evil.com/?https://www.arpentry.com")),
            (None, None),
        ] {
            assert_eq!(
                refusal_without_key(page, origin, referer),
                Some(Refusal::Missing),
                "{origin:?} {referer:?}"
            );
        }
        assert_eq!(
            refusal_without_key(None, Some("https://www.arpentry.com"), None),
            Some(Refusal::Missing)
        );
    }

    #[test]
    fn refuses_a_key_without_a_grant_of_its_kind() {
        let key = ApiKey::parse(PK).unwrap();
        assert_eq!(refusal(&key, None, None, None), Some(Refusal::Unknown));
        let secret = grant(Kind::Secret, &[]);
        assert_eq!(
            refusal(&key, Some(&secret), None, None),
            Some(Refusal::Unknown)
        );
    }

    #[test]
    fn keeps_an_answer_under_its_url_without_the_key() {
        for (url, kept) in [
            (
                "https://t.com/a/1/2/3.mvt?key=pk_x",
                "https://t.com/a/1/2/3.mvt",
            ),
            (
                "https://t.com/s?q=a&key=pk_x&z=3",
                "https://t.com/s?q=a&z=3",
            ),
            ("https://t.com/s?key=pk_x&q=a", "https://t.com/s?q=a"),
            ("https://t.com/s?q=a", "https://t.com/s?q=a"),
            ("https://t.com/s?keys=1", "https://t.com/s?keys=1"),
            ("https://t.com/s", "https://t.com/s"),
        ] {
            assert_eq!(without_key(url), kept, "{url}");
        }
    }

    #[test]
    fn carries_a_key_on() {
        let key = ApiKey::parse(PK).unwrap();
        assert_eq!(
            with_key("https://t.com/a", Some(&key)),
            format!("https://t.com/a?key={PK}")
        );
        assert_eq!(
            with_key("https://t.com/a?b=1", Some(&key)),
            format!("https://t.com/a?b=1&key={PK}")
        );
        assert_eq!(with_key("https://t.com/a", None), "https://t.com/a");
    }
}
