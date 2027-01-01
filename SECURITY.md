# Security

## Reporting a vulnerability

Report it in private, through GitHub:
[**Report a vulnerability**](https://github.com/arpentry/maps/security/advisories/new), under
the repository's *Security* tab. Do not open an issue or a pull request for it.

Say what is affected, how to reproduce it, and what someone could do with it. If the page above
does not offer the form, open an issue that asks for a private way to report and gives no
detail.

## What is covered

The code on `main`: the pipeline's readers of files from elsewhere (PBF, PMTiles, GeoTIFF,
GeoParquet, shapefiles), and the three Workers. There are no releases, so no older version
is maintained. A vulnerability of `www.arpentry.com` that is not in this code is reported the
same way.

Test against a copy you run yourself. Do not test on the deployed services in a way that reads
another person's data or degrades them for others.

## What is known

- A publishable API key, `pk_`, is public by design, and a script can claim any origin.
  [docs/api-keys.md](docs/api-keys.md) says what a key does and does not stop.
- The resource ids in the Wrangler configurations are identifiers, not secrets.
