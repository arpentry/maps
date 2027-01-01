//! The routes service: the fastest route between two points through any stops between, the
//! tours of a fleet between many, and the circuit that covers every road of a region, off the
//! routing archives on R2 that `arpentry route build` writes, one per profile.
//!
//! Each archive is an object of its own with a generation of its own, opened by an isolate
//! the first time a route is asked of it and kept for the routes after, with the blocks it
//! read (see [`arpentry_routing::Router`]). A route is a function of its URL, so it is kept
//! at the edge for as long as its archive is.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::thread::LocalKey;

use arpentry_postman::{CircuitError, Limits};
use arpentry_routing::{Point, Profile, Router};
use arpentry_vrp::roads::{PlanError, plan};
use serde_json::json;
use worker::{Context, Env, Error, Request, Response, Result, Url};

use crate::r2::R2;
use crate::route::{self, Route};
use crate::serve::{
    BUCKET, Held, Kept, elsewhere, failure, headers, holding_at, keep, nothing, posted, refused,
};

/// The key of the routing archive in the bucket: the archive of the profile served.
const ROUTING_KEY: &str = "ROUTING_KEY";

/// A routing archive an isolate has opened.
pub(crate) struct Routing {
    router: Router<R2>,
    generation: String,
}

thread_local! {
    /// The archives opened, one per profile asked for, kept for the isolate's life.
    static ROUTING: Held<Routing> = const { RefCell::new(BTreeMap::new()) };
}

impl Kept for Routing {
    const CELL: &'static LocalKey<Held<Self>> = &ROUTING;

    async fn open(_: &Env, source: R2) -> Result<Self> {
        let generation = source.generation();
        let router = Router::open(source).await.map_err(failure)?;
        Ok(Self { router, generation })
    }

    fn generation(&self) -> &str {
        &self.generation
    }
}

/// The key of this deployment's routing archive.
fn key(env: &Env) -> Result<String> {
    env.var(ROUTING_KEY)
        .map(|key| key.to_string())
        .map_err(|_| Error::RustError("this deployment serves no routes".to_owned()))
}

/// The archive at the key, checked to be the profile's a route was asked for: another
/// profile's archive uploaded under the key would answer every route for the wrong traveller.
fn checked(routing: Rc<Routing>, profile: Profile) -> Result<Rc<Routing>> {
    let holds = routing.router.profile();
    if holds == profile {
        Ok(routing)
    } else {
        Err(Error::RustError(format!(
            "the {profile} archive holds the routes of a {holds}"
        )))
    }
}

/// What the routes service answers a route of its own with: the way in, or a route, kept at
/// the edge as `kept_as`.
pub(crate) async fn answer(
    env: &Env,
    ctx: &Context,
    kept_as: String,
    route: &Route,
    url: &Url,
    origin: &str,
) -> Result<Response> {
    match route {
        Route::RoutesJson => routesjson(env, origin).await,
        Route::Route {
            generation,
            profile,
        } => fastest(env, ctx, kept_as, url, generation, *profile).await,
        Route::Circuit {
            generation,
            profile,
        } => circuit(env, ctx, kept_as, url, generation, *profile).await,
        _ => unreachable!("only the routes service's routes are routed here"),
    }
}

/// The most distinct locations a problem of tours may name. The matrix reads the snap tile
/// of every one, then the blocks each climbs through, a batch of places at a time so that
/// the pieces it keeps stay a bounded part of an isolate's 128 MB. Measured on the
/// planet's car archive with 200 places spread over France: 510 reads in 90 waves, 84 MiB
/// read, and a process peaking at 57 MiB with the archive open. Within Paris the same
/// count is 5 waves and 10 MiB.
const MOST_PLACES: usize = 200;

/// The most iterations a search runs, whatever the problem asks: the solver's default. A
/// hundred jobs take a few hundred milliseconds of CPU at this many on a laptop, and a
/// Worker's clock does not move while it computes, so the budget is iterations, not time.
const MOST_ITERATIONS: u32 = 2000;

/// What `POST /{generation}/{profile}/tours` answers: the tours the posted problem asks
/// for, planned over the roads of `profile`'s archive of `generation`, as
/// [`arpentry_vrp::Request::answer`] writes them, with what the matrix read. Answered before
/// the edge cache is asked, and never put in it: the same body answers the same, but no
/// cache keys on a body.
pub(crate) async fn tours(env: &Env, mut req: Request, route: &Route) -> Result<Response> {
    let Route::Tours {
        generation,
        profile,
    } = route
    else {
        unreachable!("only a problem of tours is planned here");
    };
    let (generation, profile) = (generation.as_str(), *profile);
    let asked = "a problem of tours is posted";
    let request = match posted(&mut req, asked, arpentry_vrp::Request::parse).await? {
        Ok(request) => request,
        Err(refusal) => return Ok(refusal),
    };
    if request.locations().len() > MOST_PLACES {
        return refused(
            &format!("a problem names {MOST_PLACES} distinct locations at most"),
            413,
        );
    }
    let routing = holding_at::<Routing>(env, key(env)?, generation).await?;
    if generation != routing.generation {
        return elsewhere(&format!(
            "not this archive: the {profile} archive's generation is {}",
            routing.generation
        ));
    }
    let routing = checked(routing, profile)?;
    let planned = match plan(&routing.router, &request, MOST_ITERATIONS).await {
        Ok(planned) => planned,
        Err(PlanError::Request(error)) => return refused(&error.to_string(), 400),
        Err(error) => return Err(failure(error)),
    };
    let mut answer = planned.answer;
    answer["profile"] = json!(profile.name());
    answer["matrix"] = json!({
        "places": request.locations().len(),
        "unsnapped": planned.unsnapped,
        "rounds": planned.reads.rounds,
        "waves": planned.reads.waves,
        "reads": planned.reads.reads,
        "bytes": planned.reads.bytes,
    });
    let headers = headers("application/json", None)?;
    headers.set("Cache-Control", "no-store")?;
    Ok(Response::from_bytes(answer.to_string().into_bytes())?.with_headers(headers))
}

/// The way in: where to ask the profile served ([`route::PROFILE`]) for a route, under the
/// current generation of the deployment's routing archive. A bucket without it is a
/// failure. Never cached, for the reason the other ways in are not: it is what changes when
/// the archive does.
///
/// The archive is found, not opened: an isolate opens it only when a route is asked of it,
/// which is also where an archive of another profile under the key is caught.
async fn routesjson(env: &Env, origin: &str) -> Result<Response> {
    let key = key(env)?;
    let Some(source) = R2::find(env.bucket(BUCKET)?, key.clone()).await? else {
        return Err(Error::RustError(format!("there is no {key} in the bucket")));
    };
    let archives = [(route::PROFILE, source.generation())];
    let archives = archives
        .each_ref()
        .map(|(profile, generation)| (*profile, generation.as_str()));
    let headers = headers("application/json", None)?;
    headers.set("Cache-Control", "no-store")?;
    Ok(
        Response::from_bytes(route::routesjson(origin, &archives).into_bytes())?
            .with_headers(headers),
    )
}

/// The fastest route for `profile` between the two points the URL names, through the stops
/// it names between, as a `GeoJSON` feature ([`arpentry_routing::Route::feature`]), from the
/// archive of `generation`. A 404 where any point is far from a road the profile may take
/// or no road joins two in a row, which is as permanent as the generation. Kept at the edge
/// as `kept_as`.
async fn fastest(
    env: &Env,
    ctx: &Context,
    kept_as: String,
    url: &Url,
    generation: &str,
    profile: Profile,
) -> Result<Response> {
    let routing = holding_at::<Routing>(env, key(env)?, generation).await?;
    if generation != routing.generation {
        return elsewhere(&format!(
            "not this archive: the {profile} archive's generation is {}, so its routes are under /{}/",
            routing.generation, routing.generation
        ));
    }
    let routing = checked(routing, profile)?;
    let Some(journey) = route::journeyed(url.query_pairs()) else {
        let reason = format!(
            "from and to are each lon,lat in degrees, as is each of at most {} via",
            route::MOST_VIA
        );
        return refused(&reason, 400);
    };
    let degrees = |[lon, lat]: [f64; 2]| Point::from_degrees(lon, lat);
    let via: Vec<Point> = journey.via.into_iter().map(degrees).collect();
    let (from, to) = (degrees(journey.from), degrees(journey.to));
    let Some(found) = routing
        .router
        .route(from, &via, to)
        .await
        .map_err(failure)?
    else {
        return nothing(&format!("no {profile} route joins these points"));
    };
    let response = Response::from_bytes(found.feature().to_string().into_bytes())?
        .with_headers(headers("application/geo+json", None)?);
    keep(ctx, kept_as, response)
}

/// The most positions a circuit's region may have, all its rings together: what keeps its
/// URL well within the 16 KB a URL may be.
const MOST_POSITIONS: usize = 500;

/// The most a circuit may ask of an isolate: the snap tiles its region and margin span, read
/// in one round, and the roads it covers, which its memory grows with -- about 2 KiB a road
/// over the opened archive. Measured natively on Lausanne: a square of 7 km, 42 tiles, is
/// 20,000 roads by car and a process of 53 MiB at its peak, the archive open; on foot, the
/// same square is 46,000 roads and 94 MiB, and a square of 3 km is 16,000 roads and 47 MiB.
const CIRCUIT_LIMITS: Limits = Limits {
    tiles: 42,
    required: 20_000,
};

/// The circuit for `profile` that covers every road of the region the URL names, as a
/// `GeoJSON` feature ([`arpentry_postman::feature`]), from the archive of `generation`: a
/// function of its URL, kept at the edge as `kept_as` like a route.
async fn circuit(
    env: &Env,
    ctx: &Context,
    kept_as: String,
    url: &Url,
    generation: &str,
    profile: Profile,
) -> Result<Response> {
    // Checked before the archive is opened: a malformed region costs nothing to refuse.
    let request = match arpentry_postman::Request::parse(url.query_pairs(), profile) {
        Ok(request) => request,
        Err(error) => return refused(&error.to_string(), 400),
    };
    if request.region.positions() > MOST_POSITIONS {
        return refused(
            &format!("a region has at most {MOST_POSITIONS} positions"),
            413,
        );
    }
    let routing = holding_at::<Routing>(env, key(env)?, generation).await?;
    if generation != routing.generation {
        return elsewhere(&format!(
            "not this archive: the {profile} archive's generation is {}, so its circuits are under /{}/",
            routing.generation, routing.generation
        ));
    }
    let routing = checked(routing, profile)?;
    let answered = match arpentry_postman::circuit(&routing.router, &request, CIRCUIT_LIMITS).await
    {
        Ok(answered) => answered,
        Err(CircuitError::TooLarge(reason)) => return refused(&reason, 413),
        Err(error) => return Err(failure(error)),
    };
    let response = Response::from_bytes(answered.answer.to_string().into_bytes())?
        .with_headers(headers("application/geo+json", None)?);
    keep(ctx, kept_as, response)
}
