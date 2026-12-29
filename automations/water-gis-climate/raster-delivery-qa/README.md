# Quality check of delivered rasters

Compares the gdalinfo report of every delivered raster with the order, then accepts the delivery, asks the GIS lead, or returns it with a numbered list of faults and fixes.

![Flow of Quality check of delivered rasters: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Water, GIS and climate](../README.md) · **Trigger:** webhook · **Effort to adopt:** a few days · **Tags:** gis, raster, gdal, quality-control, geotiff, groundwater

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/water-gis-climate/raster-delivery-qa/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin raster-delivery-qa` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

A supplier sends a folder of GeoTIFFs and somebody opens a few of them in QGIS. They look right. Weeks later the recharge model fails, because one tile has -9999 as a real elevation, another sits half a pixel off the grid, and a third carries the label of the neighbouring UTM zone. By then the invoice is paid and the faults have to be explained one email at a time.

**Who it helps:** GIS teams that receive data from contractors, Groundwater modellers who stack rasters on one grid, Survey and remote sensing companies that check their own deliveries.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| Someone opens a sample of the files and looks at them | Every file is checked against the order, band by band |
| Overlap and gaps are found when the mosaic is built | The covered share of the project area is calculated from the tile bounds |
| Feedback is a chain of screenshots and emails | The supplier gets one numbered list, with a GDAL command where one can repair the fault |
| Nobody notices that a returned file came back unchanged | Checksums of faulty files are compared with the next revision |

## How it works

**Trigger.** A script on the file server posts the gdalinfo reports of a delivery. The rasters themselves stay where they are.

1. **Receive the reports** (trigger). Takes one gdalinfo report and one checksum per file, and refuses a request it cannot read.
2. **Find the order and history** (fetch). Reads what was ordered and how earlier revisions ended. A revision is checked only once.
3. **Look up each CRS** (fetch). Gets the area in which every EPSG code is meant to be used.
4. **Check every file** (logic). Checks place, CRS, grid, bands, no-data, units and value range against the order.
5. **Check the set** (logic). Calculates coverage and overlap, and finds copies, missing products and files that came back unchanged.
6. **Decide** (decision). Accepts, asks or returns, by the worst finding.
7. **Ask the GIS lead** (human). A person decides whether repairable faults are acceptable this time.
8. **Accept** (action). Tells the supplier, opens the publishing task and adds every file to the register.
9. **Return** (action). Sends the numbered faults, opens a rework task and tells the project manager after the third failure.
10. **Record** (store). Saves the result, the findings and all checksums for the next revision.

### Decision rules

- Critical, so the delivery is returned: no georeference or CRS, another CRS than ordered, rotation, a place outside the area of use of its own CRS, a wrong unit, values outside the ordered range, a missing product, or too little of the project area covered.
- Major, so a person decides: no EPSG code, a wrong pixel size, a shift against the project grid, south-up storage, a wrong band count, data type or no-data value, too many empty pixels, a single value in the whole band, no statistics, copies, overlaps, and faulty files that came back unchanged.
- Minor, so it is only noted: compression, missing overviews on rasters over 2048 pixels, PixelIsPoint, and files that nobody ordered.
- The pixel size may differ as long as the difference adds up to less than 0.1 pixel across the whole raster. The grid shift may be 0.01 pixel.
- A value outside the range that equals a common filler, such as -9999, 32767 or the lowest float, is reported as undeclared no-data and not as an outlier.
- Value ranges are compared after scale and offset, because GDAL statistics describe the stored numbers.
- A file must lie within 1 degree of the area of use of its EPSG code. This finds a label from the wrong UTM zone, which looks normal in every other check.
- Coverage is the exact area of all tile bounds inside the project area, with overlaps counted once. It is left out while any file of the product is misplaced.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `delivery` | object {id, project, revision, supplier, files} | Webhook, and Postgres for the supplier address | yes | For each file: size, geotransform, EPSG code, centre in WGS 84, checksum, and per band the type, no-data value, statistics, unit, scale and offset |
| `products` | array | Postgres | yes | The order: CRS, pixel size, grid origin, no-data value, type, unit, value range, valid share, coverage and project area. File names start with the prefix of their product |
| `crs` | array of {epsg, bbox} | spatialreference.org | no | Area of use as west, south, east, north. Without it that one check is skipped |
| `history` | object {returns, faultyHashes} | Postgres | yes | Earlier revisions of the same delivery |
| `settings` | object | Settings | yes | Tolerances |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `status` | accepted, review or returned | Gmail, Slack and Postgres | Critical findings return the delivery, major ones go to a person, minor ones are only noted |
| `groups` | array | Supplier by email, Jira and Postgres | One line per kind of fault and product, the worst first |
| `files` | array | Raster register in Google Sheets, and Postgres | Result, fault codes and checksum of every file |
| `coverage` | array | Email text | Share of the project area per product, or null when a file is misplaced |
| `escalate` | boolean | Project manager by email | True when the delivery was already returned twice |

### Example

Third revision of a DEM, land cover and recharge delivery: undeclared no-data, a tile half a pixel off, a wrong UTM zone and a wrong data type.

<details><summary>Input</summary>

```json
{
  "now": "2026-05-12T08:30:00.000Z",
  "delivery": {
    "id": "D-014",
    "project": "kitui-recharge",
    "revision": 3,
    "supplier": "deliveries@example.com",
    "files": [
      {
        "name": "dem_nw.tif",
        "sha256": "4e63aaf91424c8dee012432223f893197d2323f47da5c137f608142babc446dd",
        "width": 1000,
        "height": 1000,
        "hasCrs": true,
        "epsg": 32737,
        "geo": [
          360000.0,
          10.0,
          0.0,
          9860000.0,
          0.0,
          -10.0
        ],
        "center": [
          37.7865645,
          -1.3115617
        ],
        "pixelIs": "Area",
        "compression": "DEFLATE",
        "overviews": false,
        "bands": [
          {
            "type": "Float32",
            "nodata": -9999.0,
            "min": 1012.5,
            "max": 1496.25,
            "validPct": 100.0,
            "unit": "m",
            "scale": 1,
            "offset": 0
          }
        ]
      },
      {
        "name": "dem_ne.tif",
        "sha256": "fbcb0b84331deafb29faf307eeb737f45090dfed7dc187302785706ad46557c3",
        "width": 1000,
        "height": 1000,
        "hasCrs": true,
        "epsg": 32737,
        "geo": [
          370000.0,
          10.0,
          0.0,
          9860000.0,
          0.0,
          -10.0
        ],
        "center": [
          37.87643655,
          -1.31160395
        ],
        "pixelIs": "Area",
        "compression": "DEFLATE",
        "overviews": false,
        "bands": [
          {
            "type": "Float32",
            "nodata": null,
            "min": -9999.0,
... 295 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "status": "returned",
  "label": "kitui-recharge delivery D-014, revision 3",
  "files": [
    {
      "name": "dem_nw.tif",
      "product": "dem",
      "sha256": "4e63aaf91424c8dee012432223f893197d2323f47da5c137f608142babc446dd",
      "faulty": false,
      "result": "ok",
      "codes": ""
    },
    {
      "name": "dem_ne.tif",
      "product": "dem",
      "sha256": "fbcb0b84331deafb29faf307eeb737f45090dfed7dc187302785706ad46557c3",
      "faulty": true,
      "result": "critical",
      "codes": "nodata, nodata-leak, unchanged"
    },
    {
      "name": "dem_sw.tif",
      "product": "dem",
      "sha256": "a80a3bac35ba1e0d7d9ee0d8dbdd7816b17d72d479a15ca7add0f557f21eea86",
      "faulty": true,
      "result": "major",
      "codes": "grid"
    },
    {
      "name": "dem_se.tif",
      "product": "dem",
      "sha256": "c11f3c3b5b8d6985e984b3fc2af1bf330477b71632810689eb3cdd4592c11c96",
      "faulty": false,
      "result": "ok",
      "codes": ""
    },
    {
      "name": "recharge_2025.tif",
      "product": "recharge",
      "sha256": "73050a4cba8c5a08160d7e5e257a1ff4a5a87445a125b0bf4895e986caa5e7ce",
      "faulty": true,
      "result": "critical",
      "codes": "crs"
    },
    {
      "name": "landcover_2025.tif",
      "product": "landcover",
      "sha256": "5c7ae515c4fbac96194dfdaa47be2e297320122c4ae20483285b741703d72beb",
      "faulty": true,
      "result": "major",
... 87 more lines in cases.json
```

</details>

## Set it up

1. Create the order table: CREATE TABLE raster_products (project text NOT NULL, product text NOT NULL, file_prefix text NOT NULL, epsg int NOT NULL, pixel_size numeric NOT NULL, origin_x numeric NOT NULL, origin_y numeric NOT NULL, nodata text NOT NULL, data_type text NOT NULL, bands int NOT NULL, unit text, min_value numeric NOT NULL, max_value numeric NOT NULL, min_valid_pct numeric NOT NULL, min_coverage_pct numeric NOT NULL, aoi jsonb NOT NULL, resampling text NOT NULL, compression text, supplier_email text NOT NULL, PRIMARY KEY (project, product)).
2. Create the result table: CREATE TABLE raster_deliveries (project text, delivery_id text, revision int, status text, checked_at timestamptz, files jsonb, findings jsonb, PRIMARY KEY (project, delivery_id, revision)).
3. Add one row per product. aoi is [west, south, east, north] in the ordered CRS, nodata is text such as -9999 or NaN, and resampling is a gdalwarp method: near for classes, bilinear for elevation, average for coarser grids.
4. On the file server, run gdalinfo -json -stats and sha256sum for each file. Use GDAL 3.6 or later, which adds the EPSG code to the report. Work on a copy without old statistics.
5. Post {deliveryId, project, revision, files: [{name, sha256, gdalinfo}]} to the webhook. For very large deliveries keep only size, coordinateSystem, geoTransform, metadata, wgs84Extent, bands and stac.proj:epsg of each report.
6. Create a Google Sheet with a Register tab and the columns project, deliveryId, revision, product, file, sha256, result, notes, checkedAt.
7. Put the channel, sheet, Jira project and manager address in Settings, and connect the header credential, Postgres, Slack, Gmail, Google Sheets and Jira.

### n8n

The workflow has 32 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Delivery arrives | webhook | yes |
| Settings | set | no |
| Check request | code | no |
| Request is usable? | if | no |
| Report bad request | slack | yes |
| Read the order | postgres | yes |
| Read earlier revisions | postgres | yes |
| Wait for order and history | merge | no |
| Compare with history | code | no |
| What is it? | switch | no |
| Say it was checked | slack | yes |
| Ask for an order | slack | yes |
| One item per CRS | splitOut | no |
| Fetch CRS definition | httpRequest | yes |
| Build input | code | no |
| Judge the delivery | code (logic.js) | no |
| Route by result | switch | no |
| Ask GIS lead | slack | yes |
| Accept with faults? | if | no |
| Write acceptance | code | no |
| Tell supplier it is accepted | gmail | yes |
| Post acceptance | slack | yes |
| Open publishing task | jira | yes |
| One item per file | splitOut | no |
| Add to raster register | googleSheets | yes |
| Write return | code | no |
| Send findings to supplier | gmail | yes |
| Open rework task | jira | yes |
| Post return | slack | yes |
| Returned too often? | if | no |
| Email project manager | gmail | yes |
| Save result | postgres | yes |

</details>

### Python and Rust

Set `DATABASE_URL`, `GOOGLE_ACCESS_TOKEN`, `JIRA_API_TOKEN`, `JIRA_EMAIL`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `JIRA_ISSUE_TYPE_ID`, `JIRA_PROJECT_ID`, `JIRA_URL`, `LIMITS`, `MANAGER_EMAIL`, `SHEET_ID`, `SLACK_CHANNEL`.
Pass the triggering event as a JSON file, or `-` for stdin.

```bash
python3 automations/water-gis-climate/raster-delivery-qa/python/main.py --live --event event.json
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin raster-delivery-qa -- --live --event event.json
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/raster-delivery-qa` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Receive the reports | Custom webhook | Webhooks by Zapier |
| Find the order and history | PostgreSQL | PostgreSQL |
| Look up each CRS | HTTP | Webhooks by Zapier |
| Check every file | HTTP to serve.py | Webhooks to serve.py |
| Check the set | HTTP to serve.py | Webhooks to serve.py |
| Decide | Router | Paths |
| Ask the GIS lead | Slack | Slack |
| Accept | Gmail, Slack, Jira and Google Sheets | Gmail, Slack, Jira and Google Sheets |
| Return | Gmail, Slack and Jira | Gmail, Slack and Jira |
| Record | PostgreSQL | PostgreSQL |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| Statistics stored in the file are out of date | gdalinfo -stats reuses stored statistics. Remove .aux.xml files and run gdal_edit.py -unsetstats on a copy before the report, as the setup says |
| spatialreference.org is down or does not know a code | The check of the area of use is skipped, and all other checks run. In n8n a lost connection stops the run, which can be started again |
| The report has no EPSG code | GDAL cannot always match a custom CRS to a code. The file goes to a person and is not called wrong |
| The same revision is sent twice | Nothing is checked again. The channel gets the earlier result |
| The GIS lead does not answer | The run waits, and neither side is told anything. Set a time limit on the Slack node to escalate |
| A suggested command does not fit the file | Commands are text for a person and are never run. Resampling changes values, so the text asks for a new export first |

**Running it twice.** A project, delivery and revision is processed once. The result is saved last, so a run that fails halfway can be repeated, and messages sent before the failure go out again.

**Security and privacy.** The webhook needs a header credential. File names and IDs may hold only letters, digits, dots, slashes, hyphens and underscores, because they appear in messages. Emails go only to the address in the order. The rasters never leave the file server.

**Limits.** The checks see metadata and statistics, not pixels. They do not find striping, steps between tiles, a shifted image with a correct header, or wrong values inside the allowed range; compare with control points for that. Coverage uses tile bounds, so empty pixels inside a tile count only in the valid share. The project area is a rectangle in the ordered CRS. Vertical datum and geoid are not checked. Tolerances are a starting point and should match your contract.

## Measure it

- Share of deliveries accepted at the first revision
- Days from delivery to answer
- Faults per supplier and kind
- Faults found after acceptance

## Sources

- [GDAL: gdalinfo](https://gdal.org/en/stable/programs/gdalinfo.html). The JSON report, the statistics options and the STAC block that holds the EPSG code.
- [GDAL: JSON schema of the gdalinfo report](https://raw.githubusercontent.com/OSGeo/gdal/master/apps/data/gdalinfo_output.schema.json). Field names and types. The no-data value may be a number or text.
- [USGS Lidar Base Specification: deliverables](https://www.usgs.gov/ngp-standards-and-specifications/lidar-base-specification-deliverables). How a large buyer states raster requirements: one CRS, a defined no-data value, PixelIsArea, tiles without overlap, and rejection for edge faults.
- [EPSG:32737 on spatialreference.org](https://spatialreference.org/ref/epsg/32737/projjson.json). Definition of a CRS with its area of use as a bounding box.
