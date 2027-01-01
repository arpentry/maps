//! `arpentry route`: building routing archives, and asking them for routes.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use arpentry_dem::terrain::Terrain;
use arpentry_routing::archive::{Layout, Summary, write};
use arpentry_routing::check::check;
use arpentry_routing::hierarchy::{Contracted, Hierarchy};
use arpentry_routing::{Graph, Point, Profile, Reads, Route, Router, import, overture};
use arpentry_vrp::Request;
use arpentry_vrp::roads::plan;
use clap::{Args, Subcommand};
use serde_json::json;

#[derive(Debug, Args)]
pub(crate) struct Command {
    #[command(subcommand)]
    command: Routing,
}

#[derive(Debug, Subcommand)]
enum Routing {
    /// Builds one routing archive per profile from an OpenStreetMap PBF file, or from
    /// Overture Maps' transportation segments.
    Build(Build),
    /// Prints the route between two points as a GeoJSON feature.
    Query(Query),
    /// Answers routes between random points, cold and warm, and reports what they read.
    Bench(Bench),
    /// Serves a map to ask the archives in a directory for routes, by clicking.
    Serve(Serve),
    /// Plans the tours a JSON problem asks for over an archive's roads, and prints them.
    Tours(Tours),
    /// Prints the circuit that covers every road of a region and comes back, as a GeoJSON
    /// feature.
    Circuit(Circuit),
}

impl Command {
    pub(crate) fn run(self) -> Result<()> {
        match self.command {
            Routing::Build(command) => command.run(),
            Routing::Query(command) => command.run(),
            Routing::Bench(command) => command.run(),
            Routing::Serve(command) => command.run(),
            Routing::Tours(command) => command.run(),
            Routing::Circuit(command) => command.run(),
        }
    }
}

#[derive(Debug, Args)]
struct Build {
    /// The roads: an OpenStreetMap PBF file or, with `--overture`, a GeoParquet file of
    /// Overture's segments or a directory of them.
    source: PathBuf,
    /// The directory the archives are written into, as `<profile>.routing`.
    output: PathBuf,
    /// The most vertices a leaf cell holds.
    #[arg(long, default_value_t = Layout::default().leaf)]
    leaf: u32,
    /// About how many MiB of memory the top may take: the separators read when the archive
    /// opens and kept for every route, the largest cells' first.
    #[arg(long, default_value_t = Layout::default().top >> 20)]
    top: u64,
    /// About how many KiB of memory a piece may take: a block of the separators between the
    /// leaves and the top. Larger pieces mean fewer reads and rounds, and more bytes read.
    #[arg(long, default_value_t = Layout::default().piece >> 10)]
    piece: u64,
    /// About how many KiB of memory a through block may take: what paths through a part of
    /// the graph unpack into. Larger ones mean fewer reads along a route, and more bytes.
    #[arg(long, default_value_t = Layout::default().through >> 10)]
    through: u64,
    /// The zoom of the snap tiles.
    #[arg(long, default_value_t = Layout::default().zoom)]
    zoom: u32,
    /// The profiles to build, among car, bike and foot.
    #[arg(long, value_delimiter = ',', default_value = "car,bike,foot")]
    profiles: Vec<Profile>,
    /// An archive of Terrarium terrain tiles, such as an extract of Mapterhorn's, to lay the
    /// roads on: cyclists and walkers then slow uphill, and routes carry their elevation.
    #[arg(long)]
    elevation: Option<PathBuf>,
    /// Reads the source as the `segment` type of Overture Maps' transportation theme: a
    /// GeoParquet file, or every one of the directory and of the directories in it, such
    /// as a release's `type=segment`. No other type is needed.
    #[arg(long)]
    overture: bool,
    /// After writing each archive, compares this many routes of the hierarchy and of the
    /// archive with Dijkstra's algorithm on the graph.
    #[arg(long, default_value_t = 0)]
    check: usize,
}

impl Build {
    fn run(self) -> Result<()> {
        std::fs::create_dir_all(&self.output)
            .with_context(|| format!("cannot create {}", self.output.display()))?;
        let terrain = self
            .elevation
            .as_ref()
            .map(|path| {
                Terrain::open(path).with_context(|| format!("cannot open {}", path.display()))
            })
            .transpose()?;
        let started = Instant::now();
        let graph = self.graph(terrain.as_ref())?;
        eprintln!(
            "import     {:>6.1} s  {} vertices, {} edges; networks a route may start on: {}",
            started.elapsed().as_secs_f64(),
            graph.vertices(),
            graph.edges().len(),
            Profile::ALL
                .map(|profile| format!("{profile} {}", graph.networks(profile)))
                .join(", ")
        );
        let started = Instant::now();
        let contracted = Contracted::new(graph);
        let cells = &contracted.order().cells;
        eprintln!(
            "contract   {:>6.1} s  {} cells, {} levels; {} arcs, elimination tree {}",
            started.elapsed().as_secs_f64(),
            cells.len(),
            cells.iter().map(|cell| cell.depth).max().unwrap_or(0) + 1,
            contracted.hierarchy().arcs(),
            depths(contracted.hierarchy())
        );
        let layout = Layout {
            leaf: self.leaf,
            top: self.top << 20,
            piece: self.piece << 10,
            through: self.through << 10,
            zoom: self.zoom,
        };
        for profile in self.profiles {
            let started = Instant::now();
            let customized = contracted.customize(profile);
            let customizing = started.elapsed();
            let path = self.output.join(format!("{profile}.routing"));
            let started = Instant::now();
            let summary = write(&customized, layout, &path)
                .with_context(|| format!("cannot write {}", path.display()))?;
            eprintln!(
                "{profile:<5}      {:>6.1} s  customized; written in {:.1} s to {}",
                customizing.as_secs_f64(),
                started.elapsed().as_secs_f64(),
                path.display()
            );
            written(&summary);
            if self.check > 0 {
                let router = runtime()?.block_on(Router::open(File::open(&path)?))?;
                let checked = runtime()?.block_on(check(&customized, &router, self.check, 1))?;
                for disagreement in &checked.disagreements {
                    eprintln!("           disagrees: {disagreement}");
                }
                eprintln!(
                    "           checked {} routes against Dijkstra: {} disagree",
                    checked.compared,
                    checked.disagreements.len()
                );
                if !checked.disagreements.is_empty() {
                    bail!("the {profile} archive disagrees with Dijkstra");
                }
            }
        }
        Ok(())
    }

    /// The graph of the source's roads, laid on the terrain if there is one.
    fn graph(&self, terrain: Option<&Terrain>) -> Result<Graph> {
        let read = || format!("cannot read {}", self.source.display());
        if !self.overture {
            return import::import(&self.source, terrain).with_context(read);
        }
        let files = if self.source.is_dir() {
            parquet_files(&self.source)?
        } else {
            vec![self.source.clone()]
        };
        if files.is_empty() {
            bail!("{} holds no GeoParquet file", self.source.display());
        }
        overture::import(&files, terrain).with_context(read)
    }
}

/// Every GeoParquet file of a directory and of the directories in it, in the order of
/// their paths, so that a build reads them as the last one did.
fn parquet_files(directory: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut directories = vec![directory.to_path_buf()];
    while let Some(directory) = directories.pop() {
        let entries = std::fs::read_dir(&directory)
            .with_context(|| format!("cannot list {}", directory.display()))?;
        for entry in entries {
            let path = entry?.path();
            if path.is_dir() {
                directories.push(path);
            } else if path
                .extension()
                .is_some_and(|extension| extension == "parquet")
            {
                files.push(path);
            }
        }
    }
    files.sort();
    Ok(files)
}

#[derive(Debug, Args)]
struct Query {
    /// A routing archive.
    archive: PathBuf,
    /// Where from, as `longitude,latitude`.
    #[arg(value_parser = parse_point, allow_hyphen_values = true)]
    from: Point,
    /// Where to, as `longitude,latitude`.
    #[arg(value_parser = parse_point, allow_hyphen_values = true)]
    to: Point,
    /// A stop on the way, as `longitude,latitude`; repeated, the stops in the order given.
    #[arg(long, value_parser = parse_point, allow_hyphen_values = true)]
    via: Vec<Point>,
}

impl Query {
    fn run(self) -> Result<()> {
        let runtime = runtime()?;
        let router = runtime.block_on(open(&self.archive))?;
        let started = Instant::now();
        let route = runtime.block_on(router.route(self.from, &self.via, self.to))?;
        let elapsed = started.elapsed();
        let Some(route) = route else {
            bail!("no {} route joins these points", router.profile());
        };
        println!("{}", route.feature());
        eprintln!(
            "{:.1} km in {}, {:.0} m up and {:.0} m down, answered in {:.1} ms: {}",
            route.distance / 1000.0,
            duration(route.time),
            route.ascent,
            route.descent,
            elapsed.as_secs_f64() * 1000.0,
            describe(route.reads)
        );
        Ok(())
    }
}

#[derive(Debug, Args)]
struct Tours {
    /// A routing archive: the profile the tours are driven, ridden or walked as.
    archive: PathBuf,
    /// The problem, as the JSON `arpentry_vrp::json` reads; `-` for the standard input.
    problem: PathBuf,
    /// The most iterations of the search, whatever the problem asks.
    #[arg(long, default_value_t = 2000)]
    iterations: u32,
}

impl Tours {
    fn run(self) -> Result<()> {
        let text = if self.problem.as_os_str() == "-" {
            std::io::read_to_string(std::io::stdin())?
        } else {
            std::fs::read_to_string(&self.problem)
                .with_context(|| format!("cannot read {}", self.problem.display()))?
        };
        let request = Request::parse(&text)?;
        let runtime = runtime()?;
        let router = runtime.block_on(open(&self.archive))?;
        let started = Instant::now();
        let planned = runtime.block_on(plan(&router, &request, self.iterations))?;
        let elapsed = started.elapsed();
        println!("{}", planned.answer);
        eprintln!(
            "{} jobs, {} places ({} far from a road), {} iterations, in {:.1} ms; the matrix read {}",
            request.jobs(),
            request.locations().len(),
            planned.unsnapped,
            planned.iterations,
            elapsed.as_secs_f64() * 1000.0,
            describe(planned.reads)
        );
        Ok(())
    }
}

#[derive(Debug, Args)]
struct Circuit {
    /// A routing archive: the profile the circuit is driven, ridden or walked as.
    archive: PathBuf,
    /// The region, a GeoJSON polygon or multipolygon, or a feature of one; `-` for the
    /// standard input.
    region: PathBuf,
    /// `directed`: every way a road may be travelled; `undirected`: every road once, either
    /// way.
    #[arg(long, default_value = "directed")]
    variant: String,
    /// The classes of road to cover and walk on, separated by commas; by default every one
    /// the profile takes.
    #[arg(long)]
    classes: Option<String>,
    /// Where the circuit starts and ends, as longitude,latitude.
    #[arg(long)]
    start: Option<String>,
}

impl Circuit {
    fn run(self) -> Result<()> {
        let region = if self.region.as_os_str() == "-" {
            std::io::read_to_string(std::io::stdin())?
        } else {
            std::fs::read_to_string(&self.region)
                .with_context(|| format!("cannot read {}", self.region.display()))?
        };
        let runtime = runtime()?;
        let router = runtime.block_on(open(&self.archive))?;
        // Asked as the Worker is asked, so the two read a request alike.
        let mut pairs = vec![("geometry", region), ("variant", self.variant)];
        pairs.extend(self.classes.map(|classes| ("classes", classes)));
        pairs.extend(self.start.map(|start| ("start", start)));
        let request = arpentry_postman::Request::parse(pairs, router.profile())?;
        let started = Instant::now();
        let answered = runtime.block_on(arpentry_postman::circuit(
            &router,
            &request,
            arpentry_postman::Limits::NONE,
        ))?;
        let elapsed = started.elapsed();
        println!("{}", answered.answer);
        let properties = &answered.answer["properties"];
        let milliseconds = |key: &str| properties[key]["time"].as_u64().unwrap_or(0);
        eprintln!(
            "{:.1} km covered in {}, {:.1} km between in {}, {} roads left out, in {:.1} ms; read {}",
            properties["service"]["distance"].as_f64().unwrap_or(0.0) / 1000.0,
            duration(milliseconds("service")),
            properties["deadhead"]["distance"].as_f64().unwrap_or(0.0) / 1000.0,
            duration(milliseconds("deadhead")),
            properties["left_out"]["count"],
            elapsed.as_secs_f64() * 1000.0,
            describe(answered.reads)
        );
        Ok(())
    }
}

#[derive(Debug, Args)]
struct Bench {
    /// A routing archive.
    archive: PathBuf,
    /// How many routes.
    #[arg(long, default_value_t = 1000)]
    routes: usize,
    /// The longest a route's ends lie apart, in kilometres; any distance if not given.
    #[arg(long)]
    within: Option<f64>,
    /// The seed of the random points.
    #[arg(long, default_value_t = 1)]
    seed: u64,
    /// What one wave of reads is taken to cost, in milliseconds, for the estimate of what
    /// a route would take from a bucket: waves times this, plus the measured time.
    #[arg(long, value_delimiter = ',', default_value = "20,50,100")]
    latency: Vec<f64>,
}

impl Bench {
    fn run(self) -> Result<()> {
        let runtime = runtime()?;
        let router = runtime.block_on(open(&self.archive))?;
        let areas = runtime.block_on(router.areas())?;
        if areas.is_empty() {
            bail!("the archive has no snap tiles");
        }
        let mut state = self.seed;
        let mut random = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            #[expect(clippy::cast_precision_loss, reason = "53 bits of randomness")]
            let unit = (state >> 11) as f64 / (1u64 << 53) as f64;
            unit
        };
        let point = |random: &mut dyn FnMut() -> f64| {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                clippy::cast_precision_loss
            )]
            let [west, south, east, north] = areas[(random() * areas.len() as f64) as usize];
            Point::from_degrees(
                west + random() * (east - west),
                south + random() * (north - south),
            )
        };
        let mut pairs = Vec::with_capacity(self.routes);
        while pairs.len() < self.routes {
            let (from, to) = (point(&mut random), point(&mut random));
            if self
                .within
                .is_none_or(|within| from.distance(to) <= within * 1000.0)
            {
                pairs.push((from, to));
            }
        }

        let opened = router.opened();
        eprintln!(
            "{} archive, opened in {}; {} routes{}",
            router.profile(),
            describe(opened),
            self.routes,
            self.within
                .map_or_else(String::new, |within| format!(" within {within} km"))
        );
        for cold in [true, false] {
            let mut samples = Vec::with_capacity(pairs.len());
            let mut none = 0;
            for &(from, to) in &pairs {
                if cold {
                    router.forget();
                }
                let started = Instant::now();
                let route = runtime.block_on(router.route(from, &[], to))?;
                let elapsed = started.elapsed();
                match route {
                    Some(route) => samples.push(Sample::new(&route, elapsed)),
                    None => none += 1,
                }
            }
            report(
                if cold { "cold" } else { "warm" },
                &samples,
                none,
                &self.latency,
            );
        }
        Ok(())
    }
}

#[derive(Debug, Args)]
struct Serve {
    /// The directory `route build` wrote, holding `<profile>.routing` archives.
    directory: PathBuf,
    /// The address to listen on.
    #[arg(long, default_value = "127.0.0.1:8090")]
    address: String,
}

impl Serve {
    fn run(self) -> Result<()> {
        let runtime = runtime()?;
        let mut routers = Vec::new();
        for profile in Profile::ALL {
            let path = self.directory.join(format!("{profile}.routing"));
            if path.exists() {
                routers.push(runtime.block_on(open(&path))?);
            }
        }
        if routers.is_empty() {
            bail!("{} holds no routing archive", self.directory.display());
        }
        let names: Vec<&str> = routers
            .iter()
            .map(|router| router.profile().name())
            .collect();
        let page = include_str!("route/page.html").replace("PROFILES", &json!(names).to_string());
        let server = tiny_http::Server::http(&self.address)
            .map_err(|error| anyhow::anyhow!("cannot listen on {}: {error}", self.address))?;
        eprintln!("serving routes at http://{}", self.address);
        for request in server.incoming_requests() {
            let response = answer(request.url(), &routers, &page, &runtime);
            // A client that hung up is not the server's failure.
            let _ = request.respond(response);
        }
        Ok(())
    }
}

/// The page, or a route as a GeoJSON feature, or why there is none.
fn answer(
    url: &str,
    routers: &[Router<File>],
    page: &str,
    runtime: &tokio::runtime::Runtime,
) -> tiny_http::Response<std::io::Cursor<Vec<u8>>> {
    let header = |value: &str| {
        tiny_http::Header::from_bytes("Content-Type", value).expect("an ASCII header")
    };
    let text = |status: u16, body: String| {
        tiny_http::Response::from_string(body)
            .with_status_code(status)
            .with_header(header("text/plain; charset=utf-8"))
    };
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    match path {
        "/" => {
            tiny_http::Response::from_string(page).with_header(header("text/html; charset=utf-8"))
        }
        "/route" => {
            let parameter = |name: &str| {
                query
                    .split('&')
                    .filter_map(|pair| pair.split_once('='))
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value)
            };
            let router = parameter("profile")
                .and_then(|name| {
                    routers
                        .iter()
                        .find(|router| router.profile().name() == name)
                })
                .unwrap_or(&routers[0]);
            let (Some(Ok(from)), Some(Ok(to))) = (
                parameter("from").map(parse_point),
                parameter("to").map(parse_point),
            ) else {
                return text(400, "from and to are longitude,latitude".into());
            };
            let started = Instant::now();
            match runtime.block_on(router.route(from, &[], to)) {
                Ok(Some(route)) => {
                    let mut feature = route.feature();
                    feature["properties"]["micros"] = json!(started.elapsed().as_micros());
                    eprintln!(
                        "{} {:.1} km: {}",
                        router.profile(),
                        route.distance / 1000.0,
                        describe(route.reads)
                    );
                    tiny_http::Response::from_string(feature.to_string())
                        .with_header(header("application/json"))
                }
                Ok(None) => text(
                    404,
                    format!("no {} route joins these points", router.profile()),
                ),
                Err(error) => text(500, format!("{error:#}")),
            }
        }
        _ => text(404, "not found".into()),
    }
}

/// What one route cost.
#[derive(Debug, Clone, Copy)]
struct Sample {
    reads: Reads,
    elapsed: Duration,
    distance: f64,
}

impl Sample {
    fn new(route: &Route, elapsed: Duration) -> Self {
        Sample {
            reads: route.reads,
            elapsed,
            distance: route.distance,
        }
    }
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "statistics to print, and a quantile's index within the samples"
)]
fn report(label: &str, samples: &[Sample], none: usize, latencies: &[f64]) {
    if samples.is_empty() {
        eprintln!("{label}: no routes found");
        return;
    }
    let n = samples.len();
    let quantiles = |values: &mut Vec<f64>| {
        values.sort_by(f64::total_cmp);
        let at = |q: f64| values[((n - 1) as f64 * q).round() as usize];
        let mean = values.iter().sum::<f64>() / n as f64;
        format!(
            "mean {mean:>8.1}  p50 {:>8.1}  p95 {:>8.1}  max {:>8.1}",
            at(0.5),
            at(0.95),
            at(1.0)
        )
    };
    let column = |f: &dyn Fn(&Sample) -> f64| samples.iter().map(f).collect::<Vec<f64>>();
    eprintln!("{label}: {n} routes, {none} without one");
    eprintln!(
        "  rounds        {}",
        quantiles(&mut column(&|s| f64::from(s.reads.rounds)))
    );
    eprintln!(
        "  waves         {}",
        quantiles(&mut column(&|s| f64::from(s.reads.waves)))
    );
    eprintln!(
        "  reads         {}",
        quantiles(&mut column(&|s| f64::from(s.reads.reads)))
    );
    eprintln!(
        "  KiB read      {}",
        quantiles(&mut column(&|s| s.reads.bytes as f64 / 1024.0))
    );
    eprintln!(
        "  ms here       {}",
        quantiles(&mut column(&|s| s.elapsed.as_secs_f64() * 1000.0))
    );
    eprintln!(
        "  km            {}",
        quantiles(&mut column(&|s| s.distance / 1000.0))
    );
    for &latency in latencies {
        eprintln!(
            "  ms at {latency:>3} ms/wave {}",
            quantiles(&mut column(&|s| {
                f64::from(s.reads.waves) * latency + s.elapsed.as_secs_f64() * 1000.0
            }))
        );
    }
}

/// What `route build` says of an archive it wrote: its size and its parts', what an opened
/// archive holds in memory, and what a search reads.
fn written(summary: &Summary) {
    eprintln!(
        "           {} in all: directory {} ({} in memory), top {} ({} in memory), {}",
        bytes(summary.bytes),
        bytes(summary.directory),
        bytes(summary.directory_memory),
        bytes(summary.top),
        bytes(summary.top_memory),
        [
            ("leaves", summary.leaves),
            ("pieces", summary.pieces),
            ("through blocks", summary.through),
            ("tiles", summary.tiles),
            ("pages", summary.pages)
        ]
        .iter()
        .map(|(name, blocks)| format!(
            "{} {name} of {} (largest {})",
            blocks.count,
            bytes(blocks.bytes),
            bytes(blocks.largest)
        ))
        .collect::<Vec<_>>()
        .join(", "),
    );
    let climbs = summary.climbs;
    #[expect(clippy::cast_precision_loss, reason = "a mean to print")]
    let mean = |total: u64| total as f64 / climbs.leaves.max(1) as f64;
    eprintln!(
        "           a search reads, per end, {:.1} blocks of {} ({} of {} at most)",
        mean(climbs.blocks),
        bytes(climbs.bytes / climbs.leaves.max(1)),
        climbs.most_blocks,
        bytes(climbs.most_bytes),
    );
}

/// The depth of the elimination tree: what a search from a vertex climbs.
fn depths(hierarchy: &Hierarchy) -> String {
    let depths = hierarchy.depths();
    #[expect(clippy::cast_precision_loss, reason = "a mean to print")]
    let mean =
        depths.iter().map(|&depth| f64::from(depth)).sum::<f64>() / depths.len().max(1) as f64;
    format!(
        "{mean:.0} deep on average, {} at most",
        depths.iter().max().unwrap_or(&0)
    )
}

async fn open(path: &Path) -> Result<Router<File>> {
    let file = File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    Router::open(file)
        .await
        .with_context(|| format!("cannot read {}", path.display()))
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_current_thread().build()?)
}

fn parse_point(text: &str) -> Result<Point, String> {
    let (lon, lat) = text
        .split_once(',')
        .ok_or_else(|| format!("{text} is not longitude,latitude"))?;
    let parse = |value: &str| {
        value
            .trim()
            .parse::<f64>()
            .map_err(|_| format!("{value} is not a number"))
    };
    Ok(Point::from_degrees(parse(lon)?, parse(lat)?))
}

fn describe(reads: Reads) -> String {
    format!(
        "{} rounds, {} waves, {} reads, {}, {} from memory",
        reads.rounds,
        reads.waves,
        reads.reads,
        bytes(reads.bytes),
        reads.hits
    )
}

fn duration(milliseconds: u64) -> String {
    let minutes = milliseconds / 60_000;
    if minutes >= 60 {
        format!("{} h {:02} min", minutes / 60, minutes % 60)
    } else {
        format!("{minutes} min {:02} s", milliseconds / 1000 % 60)
    }
}

#[expect(clippy::cast_precision_loss, reason = "a size to print")]
fn bytes(count: u64) -> String {
    let count = count as f64;
    if count >= 1024.0 * 1024.0 {
        format!("{:.1} MiB", count / (1024.0 * 1024.0))
    } else {
        format!("{:.1} KiB", count / 1024.0)
    }
}
