# Water, GIS and climate

Rasters, sensors, satellites and field surveys turned into figures and alerts people can act on.

| Automation | What it does | Trigger |
| --- | --- | --- |
| [Drought monitor with the standardised precipitation index](drought-spi-monitor/) | Each month, works out the 3, 6 and 12-month SPI for every area from two rainfall records, checks it against monitoring wells, and moves drought stages with a person's approval. | schedule |
| [Flood gauge early warning](flood-gauge-early-warning/) | Every 15 minutes, reads river gauges and official forecasts, turns stage, rate of rise and expected crest into one flood level per site, and tells the right people when that level changes. | schedule |
| [Mean groundwater recharge from climate and soil layers](groundwater-recharge-mean/) | Produces the area-weighted mean annual recharge for a set of zones each month, checks it against a second rainfall source and the last published figure, and asks a hydrologist before a doubtful number goes out. | schedule |
| [Quality check of delivered rasters](raster-delivery-qa/) | Compares the gdalinfo report of every delivered raster with the order, then accepts the delivery, asks the GIS lead, or returns it with a numbered list of faults and fixes. | webhook |
