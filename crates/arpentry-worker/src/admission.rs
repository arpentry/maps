//! Whether a request is let in: by its API key, read from its query, whose grant is read from
//! KV and which is refused or let through as the deployment's `API_KEYS` says ([`refused`]); and
//! by its reader's token, on a route that asks for one ([`gate`]).
//!
//! What a key looks like and what a grant allows is [`crate::api_key`]'s. This is the part
//! that needs the runtime: the `KEYS` namespace, and what an isolate remembers of it.
//!
//! A grant is read from KV at most once a minute per isolate. An isolate remembers each grant
//! it read, and the absence of one, so that a map's thousand tiles cost one read and not a
//! thousand. Past a minute the remembered grant still answers, and is read again behind the
//! answer: no request but an isolate's first for a key waits on KV. A grant changed or
//! revoked reaches every isolate within about two minutes -- a minute here, and the minute KV
//! keeps a value at the edge it was read from.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use worker::{Context, Date, Env, Error, KvStore, Request, Response, Result, Url, console_warn};

use crate::api_key::{self, ApiKey, Grant, Refusal};
use crate::route;
use crate::serve;
use crate::token::{self, Claims, Feature};

/// The KV namespace the API writes grants to, by the digest of their key.
const KEYS: &str = "KEYS";

/// Whether this deployment checks keys, and what it does with a request that fails: see
/// [`Enforcement`].
const API_KEYS: &str = "API_KEYS";

/// The page's origin, `scheme://host[:port]`: the one a request may come from without a key.
const PAGE_ORIGIN: &str = "PAGE_ORIGIN";

/// The public key the API's tokens are verified with, a secret of the Worker's (see
/// [`route::admitted`] and `docs/api-keys.md`). Absent means this deployment opens nothing a
/// token must.
const TOKEN_KEY: &str = "AUTH_PUBLIC_KEY";

/// How long an isolate trusts a grant it read before reading it again, in milliseconds.
const FRESH_MS: u64 = 60_000;

/// The most keys an isolate remembers. A request with a new random key is a read of KV and
/// one more entry, so a flood of them must not grow an isolate's memory without end; past
/// this many, it forgets them all and starts again, which costs the keys in use a read each.
const MOST_REMEMBERED: usize = 10_000;

/// What a deployment does about keys, as its `API_KEYS` says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Enforcement {
    /// `off`, or no `API_KEYS` at all: keys are not read. The map as it was before keys,
    /// and a deployment with no `KEYS` namespace.
    Off,
    /// `report`: keys are checked and every request is answered all the same, with a
    /// warning in the log for each that would be refused. For the weeks before `enforce`,
    /// to see who would be turned away.
    Report,
    /// `enforce`: a request that fails the check is refused.
    Enforce,
}

impl Enforcement {
    fn of(env: &Env) -> Result<Self> {
        let Ok(value) = env.var(API_KEYS) else {
            return Ok(Self::Off);
        };
        match value.to_string().as_str() {
            "off" => Ok(Self::Off),
            "report" => Ok(Self::Report),
            "enforce" => Ok(Self::Enforce),
            other => Err(Error::RustError(format!(
                "API_KEYS is {other}, which is none of off, report and enforce"
            ))),
        }
    }
}

/// A grant as an isolate remembers it: the grant, or `None` for a key KV keeps none for,
/// and when it was last read.
struct Remembered {
    grant: Option<Rc<Grant>>,
    read_at: u64,
}

thread_local! {
    /// The grants this isolate read, by their key's digest.
    static GRANTS: RefCell<HashMap<String, Remembered>> = RefCell::new(HashMap::new());
}

/// What answers a request its key does not let in, or `None` for one it does -- or for any
/// request at all, where this deployment does not enforce keys.
///
/// Asked before the cache and the archives, so that a refused request costs nothing.
///
/// # Errors
///
/// When `API_KEYS` names no enforcement, or keys are enforced and cannot be checked -- no
/// `KEYS` namespace, or KV failing: a deployment that refuses everyone or no one by mistake
/// should say so.
pub async fn refused(
    req: &Request,
    url: &Url,
    env: &Env,
    ctx: &Context,
) -> Result<Option<Response>> {
    let enforcement = Enforcement::of(env)?;
    if enforcement == Enforcement::Off {
        return Ok(None);
    }
    let refusal = match (refusal(req, url, env, ctx).await, enforcement) {
        (Ok(None), _) => return Ok(None),
        (Ok(Some(refusal)), Enforcement::Enforce) => refusal,
        (Ok(Some(refusal)), _) => {
            console_warn!("would refuse {}: {refusal}", url.path());
            return Ok(None);
        }
        // Keys that cannot be checked refuse everyone where they are enforced, and no one
        // where they are only reported: a report must never be what takes the map down.
        (Err(error), Enforcement::Enforce) => return Err(error),
        (Err(error), _) => {
            console_warn!("could not check an API key: {error}");
            return Ok(None);
        }
    };
    serve::refused(&refusal.to_string(), refusal.status()).map(Some)
}

/// What the token of a reader whose token opens `feature` says, or the refusal that answers
/// any other request. Asked before anything else is, so that a refused request costs nothing.
///
/// # Errors
///
/// When this deployment has no key to verify a token with, which is a deployment that opens
/// nothing a token must, as one without a gazetteer searches nothing.
pub fn gate(
    req: &Request,
    env: &Env,
    feature: Feature,
) -> Result<std::result::Result<Claims, Response>> {
    let key = env
        .secret(TOKEN_KEY)
        .ok()
        .and_then(|key| token::public_key(&key.to_string()))
        .ok_or_else(|| {
            Error::RustError(format!(
                "this deployment has no {TOKEN_KEY} it can read, so it opens nothing a token must"
            ))
        })?;
    let now = Date::now().as_millis() / 1000;
    let authorization = req.headers().get("Authorization")?;
    if let Some(claims) = route::admitted(authorization.as_deref(), &key, now, feature) {
        return Ok(Ok(claims));
    }
    let mut refusal = serve::refused(feature.refusal, 401)?;
    refusal.headers_mut().set("WWW-Authenticate", "Bearer")?;
    Ok(Err(refusal))
}

/// The key the request's query carries, when it is well-formed: what the URLs an answer
/// names carry on (see [`api_key::with_key`]).
pub(crate) fn key(url: &Url) -> Option<ApiKey> {
    api_key::presented(url.query_pairs()).and_then(|key| ApiKey::parse(&key))
}

/// Why the request may not be answered, or `None` when it may.
async fn refusal(req: &Request, url: &Url, env: &Env, ctx: &Context) -> Result<Option<Refusal>> {
    let headers = req.headers();
    let origin = headers.get("Origin")?;
    let referer = headers.get("Referer")?;
    let Some(presented) = api_key::presented(url.query_pairs()) else {
        let page = env.var(PAGE_ORIGIN).ok().map(|page| page.to_string());
        return Ok(api_key::refusal_without_key(
            page.as_deref(),
            origin.as_deref(),
            referer.as_deref(),
        ));
    };
    let Some(key) = ApiKey::parse(&presented) else {
        return Ok(Some(Refusal::Malformed));
    };
    let grant = granted(&key, env, ctx).await?;
    Ok(api_key::refusal(
        &key,
        grant.as_deref(),
        origin.as_deref(),
        referer.as_deref(),
    ))
}

/// The grant KV keeps for `key`, as this isolate remembers it: read now when it remembers
/// nothing of it, and otherwise the grant it remembers, read again behind this request when
/// that is more than a minute old.
async fn granted(key: &ApiKey, env: &Env, ctx: &Context) -> Result<Option<Rc<Grant>>> {
    let digest = key.digest();
    let now = Date::now().as_millis();
    let remembered = GRANTS.with(|grants| {
        let mut grants = grants.borrow_mut();
        let remembered = grants.get_mut(&digest)?;
        if now.saturating_sub(remembered.read_at) > FRESH_MS {
            // Marked as read now, before it is, so that the requests arriving while it is
            // read do not read it too.
            remembered.read_at = now;
            Some((remembered.grant.clone(), true))
        } else {
            Some((remembered.grant.clone(), false))
        }
    });
    let store = env.kv(KEYS)?;
    match remembered {
        Some((grant, stale)) => {
            if stale {
                ctx.wait_until(async move {
                    // A failed read keeps the grant remembered, to be read again in a minute.
                    if let Err(error) = read(&store, digest).await {
                        console_warn!("an API key's grant could not be read again: {error}");
                    }
                });
            }
            Ok(grant)
        }
        None => read(&store, digest).await,
    }
}

/// The grant `store` keeps under `digest`, read now and remembered.
async fn read(store: &KvStore, digest: String) -> Result<Option<Rc<Grant>>> {
    let grant = store
        .get(&digest)
        .json::<Grant>()
        .await
        .map_err(|error| Error::RustError(format!("KV: {error}")))?
        .map(Rc::new);
    let read_at = Date::now().as_millis();
    GRANTS.with(|grants| {
        let mut grants = grants.borrow_mut();
        if grants.len() >= MOST_REMEMBERED {
            grants.clear();
        }
        grants.insert(
            digest,
            Remembered {
                grant: grant.clone(),
                read_at,
            },
        );
    });
    Ok(grant)
}
