# The basemap

The map `arpentry-basemap` draws, written as JavaScript modules and evaluated into its JSON
document whenever a command reads `map.js` (see `arpentry-script`).

- `map.js`: the document. How the map presents itself, its source, its relief, and its
  layers in paint order.
- `layers/<topic>/<name>.js`: one layer each, with the id `<topic>_<name>`.
- `theme.js` and `themes/`: the palettes. `ARPENTRY_THEME=night` draws the map in
  `themes/night.js`, and the map is drawn in `themes/day.js` when it is unset. `day` and
  `night` are the map for reading; `light` and `dark` are backdrops for a thematic map, which
  leave colour to the data drawn over them; `openstreetmap` is the colours OpenStreetMap is
  read in, which the other themes are derived from, and which the Java project calls `default`.
- `flavor.js`: what the map is drawn from. `ARPENTRY_FLAVOR=overture` draws it from what
  Overture Maps publishes, and it is drawn from OpenStreetMap when it is unset. A flavor names
  the collections the layers that read every point, line or area read them from, says whether
  the land cover and the canopy are drawn, and carries the attribution; the layers themselves
  are the same for both, since both are read as OpenStreetMap's tags.
- `utils/`: the helpers the layers are written with, the colour arithmetic the themes are
  derived with, and `backdrop.js`, which files the theme's keys into the few roles that
  `light.js` and `dark.js`, the backdrops for thematic maps, give colours to.
- `config.js`: the host the tiles are served from, and where the relief archives are.
- `languages.js`: the languages the tiles carry names in, beside the name a thing goes by
  where it is, which is what the style letters with. The page letters the map in its
  reader's.
- `assets/`: the sprites and the glyphs, named on the host the tiles are on. `serve`
  answers them from here, and the site copies them into what it publishes. They come from
  the Java project's site, whose host is gone, so this is the copy to keep. The sprites are
  OpenStreetMap Carto's icons (CC0) and the glyphs are Noto Sans (OFL, `assets/fonts/OFL.txt`);
  `THIRD_PARTY_LICENSES.md` at the root has the details. The glyphs are
  only the ranges that write European languages, because the archive is Switzerland: a
  label in a script missing here draws as blank boxes rather than failing, so add its range
  here rather than debug the map if labels go empty after the archive changes.

The modules come from the basemap of the Java project, Apache Baremaps, at commit
`ecbc362`, and keep its licence headers. What differs is what only a database could honour: each layer's
`sourceQueries` names the collections the import and this crate's recipes write rather
than the views of a PostgreSQL schema, and the map declares no database.

The palettes for colour vision deficiencies are written out in `themes/`. `palettes.js` says
how each is made from `themes/openstreetmap.js`, and
`cargo test -p arpentry-basemap --test themes` compares them: when `openstreetmap.js` changes, it
names the first colour that is no longer what `palettes.js` makes, and the colour to write.
