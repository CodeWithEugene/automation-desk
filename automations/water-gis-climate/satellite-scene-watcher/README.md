# New Sentinel-2 scenes that are clear over your own area

Checks every new Sentinel-2 pass for cloud over the area itself, starts processing for clear ones, asks an analyst about doubtful ones, and warns when an area has gone too long without a usable image.

![Flow of New Sentinel-2 scenes that are clear over your own area: inputs, steps, outputs and the bottlenecks removed](flow.svg)

**Category:** [Water, GIS and climate](../README.md) · **Trigger:** schedule · **Effort to adopt:** a few days · **Tags:** gis, remote-sensing, sentinel-2, stac, cloud-mask

| Version | File | Try it on recorded data |
| --- | --- | --- |
| n8n | [`n8n/workflow.json`](n8n/workflow.json) | Import it and press **Execute workflow** |
| Python | [`python/main.py`](python/main.py) | `python3 automations/water-gis-climate/satellite-scene-watcher/python/main.py` |
| Rust | [`rust/main.rs`](rust/main.rs) | `cargo run --manifest-path automations/_shared/Cargo.toml --bin satellite-scene-watcher` |

All three make the same decisions on the same [test cases](cases.json). None of them contacts a real service until you tell it to.

## The problem

Satellite catalogues give one cloud figure for a whole Sentinel-2 tile of about 110 by 110 km. A small reservoir, farm or mine can be fully covered in a tile marked 5% cloudy, or clear in one marked 60%. Teams that filter on the catalogue figure miss good images and download useless ones. The same pass can also appear several times: as neighbouring tiles, and again months later when it is reprocessed. Someone ends up opening the browser every few days to look.

**Who it helps:** GIS and remote sensing analysts, Water and agriculture monitoring teams, Environmental consultants.

## Bottlenecks it removes

| Before | After |
| --- | --- |
| An analyst opens an image browser every few days for each area | Every new pass is measured over the area within hours, and only doubtful ones need eyes |
| The catalogue cloud figure describes the tile and not the area | Cloud, shadow and missing data are counted inside the area from the scene classification layer |
| Neighbouring tiles and reprocessed versions are processed twice | Tiles are grouped by pass, and a new version replaces the old one under its own key |
| Nobody notices that an area has had no clear image for a month | A gap notice names the last date and offers the newest radar pass, which sees through cloud |

## How it works

**Trigger.** Every six hours. Level-2A products usually appear within a day of the pass, and tiles of one pass can arrive at different times.

1. **Every six hours** (trigger). Reads the watched areas and every pass judged before.
2. **Check the areas** (decision). Sets aside rows with a missing number, a reversed box or a repeated id, and reports them.
3. **Search for passes** (fetch). Asks the STAC catalogue for all tiles of the last 12 days, without a cloud filter.
4. **Keep what is new** (logic). Groups tiles by pass, keeps the newest version of each tile and drops passes that were already judged with the same tiles.
5. **Count pixels in the area** (fetch). Gets the number of pixels in each scene class inside the box, for each tile.
6. **Judge each pass** (decision). Clear, doubtful, cloudy or partial, using one tile when it covers the area and a mosaic when it does not.
7. **Release clear passes** (action). Sends the processing job with a key that stays the same on a repeat and tells the area owner.
8. **Ask about doubtful passes** (human). One question lists the passes, the measured figures and the item links. Only a yes releases them.
9. **Handle long gaps** (action). Finds the newest Sentinel-1 radar pass and sends it with the gap notice.
10. **Log the verdicts** (store). Writes each pass with its tiles, figures and reason.

### Decision rules

- Cloud share is cloud shadow, medium cloud, high cloud and cirrus (classes 3, 8, 9 and 10) as a share of the pixels observed in the area.
- Coverage is the observed pixels as a share of all pixels in the area. Pixels outside the tile and pixels without data (class 0) or defective (class 1) both count as missing.
- If one tile covers enough of the area it is used alone. Otherwise all tiles of the pass form a mosaic. Tiles overlap, so the summed coverage is an upper limit.
- Too little coverage gives partial. Cloud more than 15 points above the area's limit gives cloudy. Cloud between the limit and that margin gives doubtful.
- More than 30% unclassified pixels (class 7) is also doubtful, because the class is described as low-probability cloud or unclassified.
- A doubtful pass is skipped without a question when a clear one exists within 5 days.
- A released pass that is reprocessed is released again as a replacement. If the new version no longer passes, an analyst decides.
- A gap notice goes out when the last usable image is older than the area's limit, at most once in 7 days, and not while a question about that area is open.

## Inputs

| Field | Type | Source | Required | Notes |
| --- | --- | --- | --- | --- |
| `areas` | array of {id, name, west, south, east, north, maxCloudPct, minCoveragePct, maxGapDays, watchFrom, channel, lastUsable, lastReminder} | Areas and Passes tabs | yes | Boxes in degrees, at most 1 degree wide. Limits are set for each area |
| `tiles` | array of {areaId, passId, itemId, sensedAt, sceneCloudPct, totalPixels, classes} | Planetary Computer STAC and Data APIs | yes | Only passes that are new or whose tiles changed. Classes are pixel counts inside the area |
| `history` | array of {areaId, passId, tiles, status} | Passes tab | yes | Earlier verdict on a pass whose tiles changed |
| `problems` | array of {id, problem} | Input checks | yes | Rows of the Areas tab that cannot be used |
| `settings` | object | Settings | yes | Review margin (15 points), unclassified limit (30%), days that make a question pointless (5), days between gap notices (7) |

## Outputs

| Field | Type | Goes to | Notes |
| --- | --- | --- | --- |
| `ready` | array of {channel, text, note, job} | Processing job and Slack |  |
| `review` | array of {channel, text, note, job} | Analyst | Released only after a yes |
| `overdue` | array of {channel, text, bbox, since, until, gapDays} | Radar search and Slack |  |
| `rows` | array | Passes tab | One row for every judged pass and every gap notice |
| `reviewText and problemText` | text | Slack |  |

### Example

recorded run: one clear, one doubtful, one overdue, one bad row.

<details><summary>Input</summary>

```json
{
  "now": "2026-10-20T06:00:00.000Z",
  "areas": [
    {
      "id": "naivasha",
      "name": "Lake Naivasha",
      "west": 36.32,
      "south": -0.8,
      "east": 36.42,
      "north": -0.7,
      "maxCloudPct": 10,
      "minCoveragePct": 95,
      "maxGapDays": 15,
      "watchFrom": "2026-09-01",
      "channel": "#naivasha",
      "lastUsable": null,
      "lastReminder": null
    },
    {
      "id": "kajiado",
      "name": "Kajiado rangeland",
      "west": 36.55,
      "south": -1.9,
      "east": 36.85,
      "north": -1.8,
      "maxCloudPct": 10,
      "minCoveragePct": 95,
      "maxGapDays": 15,
      "watchFrom": "2026-09-01",
      "channel": "#imagery",
      "lastUsable": null,
      "lastReminder": null
    },
    {
      "id": "nyando",
      "name": "Nyando basin",
      "west": 34.9,
      "south": -0.3,
      "east": 35.1,
      "north": -0.1,
      "maxCloudPct": 10,
      "minCoveragePct": 80,
      "maxGapDays": 15,
      "watchFrom": "2026-09-01",
      "channel": "#nyando",
      "lastUsable": "2026-09-29T07:37:39Z",
      "lastReminder": null
    }
  ],
  "tiles": [
    {
      "areaId": "naivasha",
      "passId": "S2C_20261019T073931",
      "itemId": "S2C_MSIL2A_20261019T073931_R092_T36MZE_20261019T111808",
      "sensedAt": "2026-10-19T07:39:31Z",
      "sceneCloudPct": 14.524099,
      "totalPixels": 100000,
      "classes": [
        {
          "code": 2,
          "pixels": 1000
        },
        {
          "code": 4,
          "pixels": 20000
        },
        {
          "code": 5,
          "pixels": 20000
        },
... 129 more lines in cases.json
```

</details>

<details open><summary>Output</summary>

```json
{
  "ready": [
    {
      "channel": "#naivasha",
      "note": "",
      "text": "Lake Naivasha: Sentinel-2 pass of 2026-10-19 07:39 UTC has 1% cloud over the area (14.5% over the whole scene) and covers 100% of it.",
      "job": {
        "key": "naivasha/S2C_MSIL2A_20261019T073931_R092_T36MZE_20261019T111808",
        "area": "naivasha",
        "bbox": [
          36.32,
          -0.8,
          36.42,
          -0.7
        ],
        "sensedAt": "2026-10-19T07:39:31Z",
        "cloudPct": 1,
        "coveragePct": 100,
        "replaces": false,
        "items": [
          "https://planetarycomputer.microsoft.com/api/stac/v1/collections/sentinel-2-l2a/items/S2C_MSIL2A_20261019T073931_R092_T36MZE_20261019T111808"
        ]
      }
    }
  ],
  "review": [
    {
      "channel": "#imagery",
      "note": "cloud or shadow over 18% of the area, the limit is 10%",
      "text": "Kajiado rangeland: Sentinel-2 pass of 2026-10-14 07:38 UTC has 18% cloud over the area (4.2% over the whole scene) and covers 100% of it.",
      "job": {
        "key": "kajiado/S2B_MSIL2A_20261014T073849_R092_T37MBU_20261015T021512",
        "area": "kajiado",
        "bbox": [
          36.55,
          -1.9,
          36.85,
          -1.8
        ],
        "sensedAt": "2026-10-14T07:38:49Z",
        "cloudPct": 18,
        "coveragePct": 100,
        "replaces": false,
        "items": [
          "https://planetarycomputer.microsoft.com/api/stac/v1/collections/sentinel-2-l2a/items/S2B_MSIL2A_20261014T073849_R092_T37MBU_20261015T021512"
        ]
      }
    }
  ],
  "overdue": [
... 59 more lines in cases.json
```

</details>

## Set it up

1. Create a Google Sheet with two tabs. Areas: id, name, west, south, east, north, maxCloudPct, minCoveragePct, maxGapDays, watchFrom, channel. Passes: loggedAt, area, pass, sensedAt, tiles, status, cloudPct, coveragePct, note. Format watchFrom, loggedAt and sensedAt as plain text.
2. Start with maxCloudPct 10, minCoveragePct 95 and maxGapDays 15, then adjust each area after a month of log rows.
3. Put the sheet ID, the Slack channel and the address of your processing job in Settings. The job receives {key, area, bbox, sensedAt, items, replaces} and should ignore a key it has already seen.
4. Connect Google Sheets and Slack and add a header credential for the processing job. The satellite services need no key.

### n8n

The workflow has 33 nodes. Every node that reaches an outside service carries pinned sample data, so the whole flow runs in the editor before you connect anything. Add credentials, unpin the nodes, then activate it.

![Every node and branch of the n8n workflow](n8n/graph.svg)

<details><summary>All nodes</summary>

| Node | Type | Talks to a service |
| --- | --- | --- |
| Every six hours | scheduleTrigger | no |
| Settings | set | no |
| Read watch areas | googleSheets | yes |
| Read pass log | googleSheets | yes |
| Plan searches | code | no |
| Any valid area? | if | no |
| Report empty area table | slack | yes |
| One item per area | splitOut | no |
| Search scenes | httpRequest | yes |
| Pick new tiles | code | no |
| Tiles to measure? | if | no |
| One item per tile | splitOut | no |
| Count pixel classes | httpRequest | yes |
| Build input | code | no |
| Judge passes | code (logic.js) | no |
| One item per clear pass | splitOut | no |
| Start processing | httpRequest | yes |
| Tell area owner | slack | yes |
| Doubtful passes? | if | no |
| Ask analyst | slack | yes |
| Use them? | if | no |
| List approved passes | code | no |
| Start approved passes | httpRequest | yes |
| Announce approved pass | slack | yes |
| One item per overdue area | splitOut | no |
| Find radar passes | httpRequest | yes |
| Write gap notice | code | no |
| Warn about gap | slack | yes |
| Input problems? | if | no |
| Report input problems | slack | yes |
| Wait for all outcomes | merge | no |
| Rows to log | code | no |
| Append pass log | googleSheets | yes |

</details>

### Python and Rust

Set `GOOGLE_ACCESS_TOKEN`, `PROCESSING_TOKEN`, `SLACK_BOT_TOKEN` in the environment.
Optional settings: `LOOKBACK_DAYS`, `MAX_UNCLASSIFIED_PCT`, `PROCESSING_URL`, `REMIND_DAYS`, `REVIEW_MARGIN_PCT`, `REVIEW_SKIP_DAYS`, `SHEET_ID`, `SLACK_CHANNEL`.

```bash
python3 automations/water-gis-climate/satellite-scene-watcher/python/main.py --live
```

```bash
cargo run --release --manifest-path automations/_shared/Cargo.toml --bin satellite-scene-watcher -- --live
```

### Make, Zapier and others

Run `python3 automations/_shared/tools/serve.py` and call `POST /run/satellite-scene-watcher` from any tool that can send HTTP. The [integration guide](../../../docs/integrations.md) covers hosting, authentication and scheduling.

| Step | Make | Zapier |
| --- | --- | --- |
| Every six hours | Scheduler and Google Sheets | Schedule by Zapier and Google Sheets |
| Check the areas | Router | Paths |
| Search for passes | HTTP | Webhooks by Zapier |
| Keep what is new | HTTP to serve.py | Webhooks to serve.py |
| Count pixels in the area | HTTP | Webhooks by Zapier |
| Judge each pass | HTTP to serve.py | Webhooks to serve.py |
| Release clear passes | HTTP and Slack | Webhooks and Slack |
| Ask about doubtful passes | Slack | Slack |
| Handle long gaps | HTTP and Slack | Webhooks and Slack |
| Log the verdicts | Google Sheets | Google Sheets |

## When it goes wrong

| Failure | Handling |
| --- | --- |
| The catalogue or the pixel count fails | The request is retried three times. The run then fails without a log row, and the next run judges the same passes |
| Bright sand or roofs are classified as cloud | The pass lands in the doubtful range or in the log as cloudy. Raise the limit for that area after looking at a few logged cases |
| Thin cloud is classified as land | The scene classification is known to miss some thin cloud. The unclassified share catches part of it. Add a stricter mask in your processing if it matters |
| One tile of a pass arrives a day later | The pass is measured again with both tiles. A pass that was released from one good tile is left alone |
| The flow stops for longer than the look-back period | Raise lookbackDays for one run |

**Running it twice.** Verdicts are logged last with the exact tile versions, and a pass with the same tiles is not judged again. A run that fails halfway repeats its jobs, so the job key (area plus tile ids) must be unique in your processing system.

**Security and privacy.** Area boxes are sent to Microsoft's public Planetary Computer. If a location is confidential, run a private STAC and tile server and change both addresses. Item links are unsigned and need a token to download.

**Limits.** Areas are boxes, not outlines. The pixel count samples the box at no more than 1024 pixels a side. The Python and Rust versions hold all releases of a run until a doubtful pass is decided, while n8n releases clear ones at once. The analyst answers for all doubtful passes of a run together.

## Measure it

- Hours from pass to release
- Share of doubtful passes that analysts accept
- Days between usable images for each area
- Passes released whose scene cloud figure was above the limit

## Sources

- [Planet community: cloud cover at local AOI](https://community.planet.com/analysis-apis-81/cloud-cover-at-local-aoi-4676). The problem as users meet it. The vendor explains that the catalogue filter works on the scene, so 10% can mean a fully covered area.
- [Sentinel Hub: Sentinel-2 L2A](https://docs.sentinel-hub.com/api/latest/data/sentinel-2-l2a/). Scene classification codes, and the rule that the tile created last wins when tiles share a sensing time.
- [Planetary Computer: sentinel-2-l2a collection](https://planetarycomputer.microsoft.com/api/stac/v1/collections/sentinel-2-l2a). The catalogue that is searched. Field names and the item statistics response were checked against live answers in December 2026.
