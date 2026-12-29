# Water, GIS and climate

Rasters, sensors, satellites and field surveys turned into figures and alerts people can act on.

| Automation | What it does | Trigger |
| --- | --- | --- |
| [Address list cleanup and geocoding](address-geocode-cleanup/) | Finds coordinates for every address in a sheet each night, checks each match against the number, street, town and postcode, and queues the doubtful ones for a person instead of storing a wrong point. | schedule |
| [Crop stress alerts from each field's own NDVI history](crop-ndvi-stress-alert/) | Compares every field's satellite greenness with the same field and crop at the same age in earlier seasons, sends a scout when two clear images in a row are low, and follows up until somebody has looked. | schedule |
| [Drought monitor with the standardised precipitation index](drought-spi-monitor/) | Each month, works out the 3, 6 and 12-month SPI for every area from two rainfall records, checks it against monitoring wells, and moves drought stages with a person's approval. | schedule |
| [Field survey quality checks](field-survey-qa/) | Checks every new KoboToolbox interview each evening for duplicates, wrong places, impossible answers and copied forms, puts the bad ones on hold, asks the enumerators, and proposes the clean ones for approval. | schedule |
| [Weather go or no-go for field crews](field-weather-go-no-go/) | Checks every planned outdoor job against its own weather limits in two forecasts, tells crews to go, wait or hold, and asks a dispatcher before it moves a job to a better slot. | schedule |
| [Flood gauge early warning](flood-gauge-early-warning/) | Every 15 minutes, reads river gauges and official forecasts, turns stage, rate of rise and expected crest into one flood level per site, and tells the right people when that level changes. | schedule |
| [Mean groundwater recharge from climate and soil layers](groundwater-recharge-mean/) | Produces the area-weighted mean annual recharge for a set of zones each month, checks it against a second rainfall source and the last published figure, and asks a hydrologist before a doubtful number goes out. | schedule |
| [Daily irrigation plan from a soil water balance](irrigation-scheduler/) | Works out each morning how dry every block is, checks yesterday's water against the meter, shares limited pump hours and permit volume between the blocks that need it, and starts the valves. | schedule |
| [Quality check of delivered rasters](raster-delivery-qa/) | Compares the gdalinfo report of every delivered raster with the order, then accepts the delivery, asks the GIS lead, or returns it with a numbered list of faults and fixes. | webhook |
| [New Sentinel-2 scenes that are clear over your own area](satellite-scene-watcher/) | Checks every new Sentinel-2 pass for cloud over the area itself, starts processing for clear ones, asks an analyst about doubtful ones, and warns when an area has gone too long without a usable image. | schedule |
| [Wildfire alerts for sites from NASA satellites](wildfire-hotspot-alert/) | Every 30 minutes, reads fire detections from four satellite feeds, works out how far each fire is from your sites and whether the wind drives it there, and pages, emails or posts only when the threat changes. | schedule |
