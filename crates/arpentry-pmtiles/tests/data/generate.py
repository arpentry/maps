"""Writes tiles.pmtiles from the PMTiles specification, version 3.

It shares nothing with this crate's writer, so the reader is checked against the layout the
specification describes and not merely the one the crate writes. Needs only Python's standard
library.

    python3 generate.py

https://github.com/protomaps/PMTiles/blob/main/spec/v3/spec.md
"""

import gzip
import json
import struct
from pathlib import Path

HEADER_BYTES = 127
GZIP, MVT, CLUSTERED = 2, 1, 1


def varint(value):
    encoded = bytearray()
    while value > 0x7F:
        encoded.append(value & 0x7F | 0x80)
        value >>= 7
    encoded.append(value)
    return bytes(encoded)


def message(field, content):
    """A length-delimited field of a protocol buffer."""
    return varint(field << 3 | 2) + varint(len(content)) + content


def number(field, value):
    return varint(field << 3) + varint(value)


def square(side):
    """A vector tile with one layer, `square`, of one polygon with a corner on the origin."""
    zigzag = lambda value: value << 1 if value >= 0 else -value << 1 | 1
    line_to, close = 3 << 3 | 2, 1 << 3 | 7
    steps = [side, 0, 0, side, -side, 0]
    geometry = [1 << 3 | 1, 0, 0, line_to, *map(zigzag, steps), close]
    feature = number(3, 3) + message(4, b"".join(map(varint, geometry)))
    layer = number(15, 2) + message(1, b"square") + message(2, feature) + number(5, 4096)
    return message(3, layer)


def directory(entries):
    """Entries of (tile id, run length, offset, length), by column: each id as the step from
    the last, and an offset as 0 where it follows on from the entry before."""
    ids = [entry[0] for entry in entries]
    columns = [len(entries)]
    columns += [id - before for before, id in zip([0, *ids], ids)]
    columns += [run for _, run, _, _ in entries]
    columns += [length for _, _, _, length in entries]
    end = None
    for _, _, offset, length in entries:
        columns.append(0 if offset == end else offset + 1)
        end = offset + length
    return b"".join(map(varint, columns))


def pack(content):
    return gzip.compress(content, mtime=0)


world, quarter = pack(square(4096)), pack(square(1024))
# The world at zoom 0. At zoom 1, along the Hilbert curve: the western tiles, which are
# tiles 1 and 2 and the same; not tile 3, in the south-east; and tile 4, in the north-east,
# whose content is the world's again.
entries = [
    (0, 1, 0, len(world)),
    (1, 2, len(world), len(quarter)),
    (4, 1, 0, len(world)),
]
root = pack(directory(entries))
metadata = pack(
    json.dumps(
        {
            "name": "tiles",
            "generator": "generate.py",
            "vector_layers": [{"id": "square", "fields": {}}],
        }
    ).encode()
)
tiles = world + quarter

metadata_at = HEADER_BYTES + len(root)
tiles_at = metadata_at + len(metadata)
degrees = lambda value: round(value * 10_000_000)
header = b"PMTiles" + struct.pack(
    "<B11Q6B4iB2i",
    3,
    HEADER_BYTES, len(root),
    metadata_at, len(metadata),
    tiles_at, 0,  # No leaf directories.
    tiles_at, len(tiles),
    4, len(entries), 2,  # Tiles addressed, entries, contents.
    CLUSTERED, GZIP, GZIP, MVT,
    0, 1,  # Zoom levels.
    *map(degrees, [-180, -85, 180, 85]),
    1, *map(degrees, [7.5, 46.25]),  # Center.
)
assert len(header) == HEADER_BYTES
Path(__file__).with_name("tiles.pmtiles").write_bytes(header + root + metadata + tiles)
