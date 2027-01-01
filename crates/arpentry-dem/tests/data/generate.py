"""Writes the GeoTIFF fixtures under this directory with GDAL.

Every fixture holds a value that is linear in its pixel position, so that a test can state
what any sample should be without a table: bicubic interpolation reproduces a plane exactly,
and so does the reprojection, since a plane in pixel space is a plane in model space.

    python3 generate.py
"""

from pathlib import Path

import numpy as np
from osgeo import gdal, osr

gdal.UseExceptions()
HERE = Path(__file__).parent


def srs(epsg):
    s = osr.SpatialReference()
    s.ImportFromEPSG(epsg)
    return s.ExportToWkt()


def write(name, array, transform, wkt, options=(), nodata=None, point=False, bands=1):
    driver = gdal.GetDriverByName("GTiff")
    dtype = {np.float32: gdal.GDT_Float32, np.float64: gdal.GDT_Float64,
             np.int16: gdal.GDT_Int16}[array.dtype.type]
    ds = driver.Create(str(HERE / name), array.shape[1], array.shape[0], bands, dtype,
                       list(options))
    ds.SetGeoTransform(transform)
    if wkt:
        ds.SetProjection(wkt)
    if point:
        ds.SetMetadataItem("AREA_OR_POINT", "Point")
    for band in range(1, bands + 1):
        b = ds.GetRasterBand(band)
        b.WriteArray(array)
        if nodata is not None:
            b.SetNoDataValue(nodata)
    ds.FlushCache()
    ds = None
    # Read back through GDAL to make sure the file says what the test will assume.
    ds = gdal.Open(str(HERE / name))
    assert ds.RasterXSize == array.shape[1] and ds.RasterYSize == array.shape[0]
    back = ds.GetRasterBand(1).ReadAsArray()
    assert np.array_equal(back, array), name
    print(name, ds.RasterXSize, ds.RasterYSize, ds.GetGeoTransform(),
          ds.GetMetadataItem("AREA_OR_POINT"))


# Longitude 6..8 and latitude 45..46.5 at 0.05 degrees a pixel, value 1000 + 100 lon + 10 lat
# at the pixel centre. Tiled and LZW, with a no-data patch.
cols, rows = 40, 30
lon = 6.0 + (np.arange(cols) + 0.5) * 0.05
lat = 46.5 - (np.arange(rows) + 0.5) * 0.05
plane = (1000 + 100 * lon[None, :] + 10 * lat[:, None]).astype(np.float32)
plane[2:5, 2:5] = -9999
write("linear_4326.tif", plane, (6.0, 0.05, 0, 46.5, 0, -0.05), srs(4326),
      ["TILED=YES", "BLOCKXSIZE=16", "BLOCKYSIZE=16", "COMPRESS=LZW"], nodata=-9999)

# Web Mercator, 2000 m a pixel, value 100 + 2 i + 3 j for column i and row j, as Int16 with
# a horizontal predictor under Deflate, in a BigTIFF, with the placement at pixel centres.
cols, rows = 100, 50
i, j = np.meshgrid(np.arange(cols), np.arange(rows))
plane = (100 + 2 * i + 3 * j).astype(np.int16)
write("linear_3857.tif", plane, (700000.0, 2000.0, 0, 5900000.0, 0, -2000.0), srs(3857),
      ["COMPRESS=DEFLATE", "PREDICTOR=2", "BIGTIFF=YES"], point=True)

# A rotated placement, which GDAL writes as a transformation matrix rather than a tiepoint
# and a scale. Value 5 i + 7 j.
cols, rows = 20, 20
i, j = np.meshgrid(np.arange(cols), np.arange(rows))
plane = (5 * i + 7 * j).astype(np.float64)
write("rotated_4326.tif", plane, (7.0, 0.01, 0.002, 46.0, 0.003, -0.01), srs(4326))

# Placed but in no declared reference system, and placed in one this reader cannot project.
plane = np.zeros((4, 4), dtype=np.float32)
write("no_crs.tif", plane, (0.0, 1.0, 0, 0.0, 0, -1.0), None)
write("epsg_2056.tif", plane, (2600000.0, 10.0, 0, 1200000.0, 0, -10.0), srs(2056))

# Three bands, which a DEM never has.
write("bands.tif", plane, (6.0, 0.05, 0, 46.5, 0, -0.05), srs(4326), bands=3)
