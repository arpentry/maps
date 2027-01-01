//! `arpentry serve`: the tiles of a map, rendered when they are asked for.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};

use anyhow::{Result, anyhow};
use arpentry_pipeline::{DeriveOptions, Map, Recipes, TileCoord, gzip};
use clap::Args;
use percent_encoding::percent_decode_str;
use tiny_http::{Header, Request, Response, Server};

use crate::derive;
use crate::document::Document;

#[derive(Debug, Args)]
pub(crate) struct Serve {
    /// The map document.
    map: PathBuf,
    /// The data directory the collections are read from.
    data: PathBuf,
    /// The address to listen on.
    #[arg(long, default_value = "localhost:9000")]
    address: String,
    /// Reload the document when it changes -- or, for a module, when any module it imports
    /// does: derive the chains whose parameters changed, open a new renderer and swap it in.
    /// When a step fails, the previous one keeps serving and the reason is printed.
    #[arg(long)]
    watch: bool,
}

/// How often a watched document is looked at.
const POLL: Duration = Duration::from_millis(500);

impl Serve {
    pub(crate) fn run(self, recipes: &Recipes) -> Result<()> {
        let document = Document::read(&self.map)?;
        let sources = document.sources.clone();
        // What the document names on its own host besides the tiles -- its sprites and glyphs --
        // is answered from the files beside it.
        let root = document.dir().to_owned();
        let map = document.open(&self.data, None)?;
        let current = Arc::new(RwLock::new(Arc::new(map)));
        let server = Server::http(&self.address)
            .map_err(|error| anyhow!("cannot listen on {}: {error}", self.address))?;
        eprintln!("serving {} at http://{}", self.map.display(), self.address);

        std::thread::scope(|scope| {
            if self.watch {
                let current = Arc::clone(&current);
                scope.spawn(move || self.watch(recipes, &current, sources));
            }
            let workers = std::thread::available_parallelism().map_or(4, usize::from);
            for _ in 0..workers {
                let (server, current, root) = (&server, Arc::clone(&current), &root);
                scope.spawn(move || {
                    while let Ok(request) = server.recv() {
                        let map = Arc::clone(
                            &current
                                .read()
                                .unwrap_or_else(std::sync::PoisonError::into_inner),
                        );
                        // A client that hung up is not the server's failure.
                        let _ = respond(request, &map, root);
                    }
                });
            }
        });
        Ok(())
    }

    /// Reloads the document whenever the modification time of a file it was read from
    /// changes. Runs until the process ends.
    fn watch(&self, recipes: &Recipes, current: &RwLock<Arc<Map>>, mut sources: Vec<PathBuf>) {
        let mut seen = modified(&sources);
        loop {
            std::thread::sleep(POLL);
            let now = modified(&sources);
            if now == seen {
                continue;
            }
            seen = now;
            match self.reload(recipes) {
                Ok((map, read)) => {
                    *current
                        .write()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::new(map);
                    eprintln!("reloaded {}", self.map.display());
                    // A module may import one it did not before, which is watched from now on.
                    if read != sources {
                        sources = read;
                        seen = modified(&sources);
                    }
                }
                Err(error) => eprintln!("kept the previous map: {}", crate::explain(&error)),
            }
        }
    }

    /// Reads the document again, derives what it made stale and opens it, answering the files
    /// it was read from alongside.
    fn reload(&self, recipes: &Recipes) -> Result<(Map, Vec<PathBuf>)> {
        let document = Document::read(&self.map)?;
        let summary = derive::build(
            &document.spec,
            recipes,
            &self.data,
            &DeriveOptions::default(),
        )?;
        if !summary.built.is_empty() || !summary.succeeded() {
            eprintln!("{summary}");
        }
        if !summary.succeeded() {
            return Err(anyhow!("not every stale collection could be built"));
        }
        let sources = document.sources.clone();
        Ok((document.open(&self.data, None)?, sources))
    }
}

/// When each file was last modified, in order; a file that cannot be read has no time.
fn modified(files: &[PathBuf]) -> Vec<Option<SystemTime>> {
    files
        .iter()
        .map(|path| path.metadata().and_then(|m| m.modified()).ok())
        .collect()
}

/// Answers one request.
fn respond(request: Request, map: &Map, root: &Path) -> std::io::Result<()> {
    let path = request
        .url()
        .split('?')
        .next()
        .unwrap_or_default()
        .to_owned();
    let base = format!(
        "http://{}",
        request
            .headers()
            .iter()
            .find(|header| header.field.equiv("Host"))
            .map_or("localhost", |header| header.value.as_str())
    );
    match path.as_str() {
        "/" => request.respond(fresh(with(
            Response::from_string(VIEWER),
            "text/html; charset=utf-8",
        ))),
        "/style.json" => {
            let mut style = map.style().clone();
            style.relocate(&format!("{base}/tiles.json"));
            request.respond(json(&style))
        }
        "/tiles.json" => {
            let mut tilejson = map.tilejson();
            tilejson.tiles = vec![format!("{base}/tiles/{{z}}/{{x}}/{{y}}.mvt")];
            request.respond(json(&tilejson))
        }
        _ => match tile(&path) {
            Some(coord) => match map
                .tiles()
                .tile(coord)
                .and_then(|tile| tile.map(|tile| gzip(&tile)).transpose())
            {
                Ok(Some(tile)) => request.respond(fresh(with(
                    with(
                        Response::from_data(tile),
                        "application/vnd.mapbox-vector-tile",
                    ),
                    "gzip",
                ))),
                // Nothing there: an empty response, which a renderer draws as nothing.
                Ok(None) => request.respond(fresh(Response::empty(204))),
                Err(error) => {
                    eprintln!("cannot render tile {coord}: {error}");
                    request.respond(Response::from_string(error.to_string()).with_status_code(500))
                }
            },
            None => match file(root, &path) {
                Some((file, media)) => {
                    request.respond(fresh(with(Response::from_file(file), media)))
                }
                None => request.respond(Response::from_string("not found").with_status_code(404)),
            },
        },
    }
}

/// The file a URL path names under `root`, opened, with its media type.
///
/// `None` for a file that is not there, and for a path that would reach outside `root`: only
/// plain names are followed, never `..`, escaped or not.
fn file(root: &Path, path: &str) -> Option<(File, &'static str)> {
    let decoded = percent_decode_str(path.strip_prefix('/')?)
        .decode_utf8()
        .ok()?;
    let mut file = root.to_path_buf();
    for part in decoded.split('/') {
        if part.is_empty() || part == "." || part == ".." || part.contains('\\') {
            return None;
        }
        file.push(part);
    }
    let media = match file.extension()?.to_str()? {
        "pbf" => "application/x-protobuf",
        "png" => "image/png",
        "json" => "application/json",
        _ => "application/octet-stream",
    };
    Some((File::open(file).ok()?, media))
}

/// The tile a path names: `/tiles/{z}/{x}/{y}`, with or without `.mvt` or `.pbf`.
fn tile(path: &str) -> Option<TileCoord> {
    let rest = path.strip_prefix("/tiles/")?;
    let rest = rest
        .strip_suffix(".mvt")
        .or_else(|| rest.strip_suffix(".pbf"))
        .unwrap_or(rest);
    let mut parts = rest.split('/');
    let (z, x, y) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    TileCoord::new(z.parse().ok()?, x.parse().ok()?, y.parse().ok()?)
}

/// A response with a header: `Content-Type` for a media type, `Content-Encoding` for
/// `gzip`.
fn with<R: std::io::Read>(response: Response<R>, value: &str) -> Response<R> {
    let field = if value == "gzip" {
        "Content-Encoding"
    } else {
        "Content-Type"
    };
    match Header::from_bytes(field.as_bytes(), value.as_bytes()) {
        Ok(header) => response.with_header(header),
        Err(()) => response,
    }
}

/// A response the browser must not keep.
///
/// What this serves is rendered from collections that are derived again while the map is
/// being made, and the answer to the same request changes with them. Nothing here carries a
/// validator a browser could revalidate against, so without this a tile drawn from data that
/// has since been rebuilt stays on the screen, and the change looks as though it never
/// happened.
fn fresh<R: std::io::Read>(response: Response<R>) -> Response<R> {
    match Header::from_bytes("Cache-Control".as_bytes(), "no-store".as_bytes()) {
        Ok(header) => response.with_header(header),
        Err(()) => response,
    }
}

fn json(value: &impl serde::Serialize) -> Response<std::io::Cursor<Vec<u8>>> {
    let body = serde_json::to_vec(value).unwrap_or_default();
    fresh(with(Response::from_data(body), "application/json"))
}

/// A page that shows the map, for looking at it while it is being made.
///
/// It draws the tile grid the vector tiles are cut on, each tile labelled with its zoom,
/// column and row, and reads out the tile under the pointer. What a level stores is cut at
/// those edges and drawn from one collection per zoom, so a shape that looks wrong is read
/// against them: whether it stops at an edge, whether it changes across one, and which tile
/// and which zoom to ask about.
const VIEWER: &str = r#"<!doctype html>
<html>
<head>
<meta charset="utf-8">
<title>Arpentry</title>
<meta name="viewport" content="width=device-width, initial-scale=1">
<link rel="stylesheet" href="https://unpkg.com/maplibre-gl@5/dist/maplibre-gl.css">
<script src="https://unpkg.com/maplibre-gl@5/dist/maplibre-gl.js"></script>
<style>
html, body, #map { margin: 0; height: 100%; }
#debug {
  position: absolute; left: 0; bottom: 0; z-index: 1; margin: 8px; padding: 5px 9px;
  border-radius: 3px; background: rgba(255, 255, 255, 0.88);
  box-shadow: 0 0 4px rgba(0, 0, 0, 0.25);
  font: 12px/1.6 ui-monospace, SFMono-Regular, Menlo, monospace; white-space: pre;
}
#debug label { cursor: pointer; }
</style>
</head>
<body>
<div id="map"></div>
<div id="debug"><label><input type="checkbox" id="grid" checked> tiles</label>  <span id="where"></span></div>
<script>
const map = new maplibregl.Map({ container: 'map', style: '/style.json', hash: true });
map.addControl(new maplibregl.NavigationControl());
map.showTileBoundaries = true;

const grid = document.getElementById('grid');
grid.addEventListener('change', () => { map.showTileBoundaries = grid.checked; });

// The tile a position falls in, by the same arithmetic the tiles are cut with: the zoom a
// renderer asks for is the zoom floored, whatever fraction the view is at.
const tileOf = (lng, lat, zoom) => {
  const n = 2 ** zoom;
  const radians = lat * Math.PI / 180;
  const x = Math.floor((lng + 180) / 360 * n);
  const y = Math.floor((1 - Math.log(Math.tan(radians) + 1 / Math.cos(radians)) / Math.PI) / 2 * n);
  return zoom + '/' + x + '/' + y;
};

const where = document.getElementById('where');
const show = (at) => {
  const zoom = map.getZoom();
  const point = at || map.getCenter();
  where.textContent = 'z ' + zoom.toFixed(2)
    + '   ' + point.lat.toFixed(5) + ', ' + point.lng.toFixed(5)
    + '   tile ' + tileOf(point.lng, point.lat, Math.floor(zoom));
};
map.on('mousemove', (event) => show(event.lngLat));
map.on('move', () => show());
map.on('load', () => show());
</script>
</body>
</html>
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_tile_a_path_names() {
        let coord = TileCoord::new(14, 8529, 5781).unwrap();
        assert_eq!(tile("/tiles/14/8529/5781"), Some(coord));
        assert_eq!(tile("/tiles/14/8529/5781.mvt"), Some(coord));
        assert_eq!(tile("/tiles/14/8529/5781.pbf"), Some(coord));
        assert_eq!(tile("/tiles/14/8529"), None);
        assert_eq!(tile("/tiles/1/5/0"), None, "column 5 is not at zoom 1");
        assert_eq!(tile("/style.json"), None);
    }

    #[test]
    fn answers_what_the_document_names_on_its_own_host_from_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("map/fonts/Noto Sans Regular")).unwrap();
        std::fs::write(
            dir.path().join("map/fonts/Noto Sans Regular/0-255.pbf"),
            b"glyphs",
        )
        .unwrap();
        std::fs::write(dir.path().join("secret"), b"").unwrap();
        let root = dir.path().join("map");

        let (mut found, media) = file(&root, "/fonts/Noto%20Sans%20Regular/0-255.pbf").unwrap();
        let mut body = String::new();
        std::io::Read::read_to_string(&mut found, &mut body).unwrap();
        assert_eq!((body.as_str(), media), ("glyphs", "application/x-protobuf"));
        assert!(file(&root, "/fonts/missing.pbf").is_none());
        assert!(file(&root, "/../secret").is_none());
        assert!(file(&root, "/%2E%2E/secret").is_none());
    }
}
