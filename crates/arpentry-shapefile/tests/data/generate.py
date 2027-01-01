"""Writes the shapefile `huts`, from ESRI's description of the format and dBASE III's.

It shares nothing with this crate, which only reads. Needs only Python's standard library.

    python3 generate.py

https://www.esri.com/content/dam/esrisites/sitecore-archive/Files/Pdfs/library/whitepapers/pdfs/shapefile.pdf
"""

import struct
from pathlib import Path

POINT = 1
WINDOWS_ANSI = 0x57
HEADER_BYTES, RECORD_BYTES = 100, 28

# The places and their rows are made up.
huts = [
    ((7.5, 46.25), (1, "first", 2450, 0.5, "19630704")),
    ((-120.125, -33.5), (2, "second", -12, 1234.015625, "20261231")),
]
# Name, type, width, decimals.
columns = [
    ("id", "N", 10, 0),
    ("name", "C", 20, 0),
    ("altitude", "N", 10, 0),
    ("ratio", "N", 20, 6),
    ("built", "D", 8, 0),
]


def header(bytes_in_file):
    """The header the .shp and the .shx share. Lengths are in words of 16 bits."""
    xs, ys = zip(*(point for point, _ in huts))
    return struct.pack(">7i", 9994, 0, 0, 0, 0, 0, bytes_in_file // 2) + struct.pack(
        "<2i8d", 1000, POINT, min(xs), min(ys), max(xs), max(ys), 0, 0, 0, 0
    )


def cell(value, kind, width, decimals):
    if kind == "N":
        return f"{value:.{decimals}f}".rjust(width)
    return value.ljust(width)


shp = header(HEADER_BYTES + len(huts) * RECORD_BYTES)
shx = header(HEADER_BYTES + len(huts) * 8)
for number, (point, _) in enumerate(huts, start=1):
    content = struct.pack("<i2d", POINT, *point)
    shx += struct.pack(">2i", len(shp) // 2, len(content) // 2)
    shp += struct.pack(">2i", number, len(content) // 2) + content

dbf = struct.pack(
    "<4BIHH17xBxx",
    3, 126, 12, 31,  # dBASE III, and the day it was written: the year less 1900.
    len(huts),
    32 + 32 * len(columns) + 1,
    1 + sum(width for _, _, width, _ in columns),
    WINDOWS_ANSI,
)
for name, kind, width, decimals in columns:
    dbf += struct.pack("<11sc4xBB14x", name.encode(), kind.encode(), width, decimals)
dbf += b"\r"
for _, row in huts:
    cells = (cell(value, *column[1:]) for value, column in zip(row, columns))
    dbf += (" " + "".join(cells)).encode()
dbf += b"\x1a"

prj = (
    'GEOGCS["GCS_WGS_1984",DATUM["D_WGS_1984",SPHEROID["WGS_1984",6378137.0,298.257223563]],'
    'PRIMEM["Greenwich",0.0],UNIT["Degree",0.0174532925199433]]'
).encode()

for extension, content in [
    ("shp", shp),
    ("shx", shx),
    ("dbf", dbf),
    ("prj", prj),
    ("cpg", b"UTF-8"),
]:
    Path(__file__).with_name(f"huts.{extension}").write_bytes(content)
