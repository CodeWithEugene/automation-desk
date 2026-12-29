'use strict';

const RANK = { critical: 0, major: 1, minor: 2 };
const FILL_VALUES = [-9999, -99999, -999999, -32768, -32767, 32767, 65535, 1e20]; // values that software commonly writes for "no data"
const UNITS = { m: 'm', metre: 'm', meter: 'm', metres: 'm', meters: 'm', ft: 'ft', foot: 'ft', feet: 'ft' };
const round = (n, d = 1) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;
const near = (a, b) => a === b || (typeof a === 'number' && typeof b === 'number' && Math.abs(a - b) <= 1e-6 * Math.max(Math.abs(a), Math.abs(b)));
const unitOf = (u) => UNITS[u.toLowerCase()] ?? u.toLowerCase();
const looksEmpty = (v) => Math.abs(v) > 1e37 || FILL_VALUES.some((f) => near(f, v));
const huge = (v) => typeof v === 'number' && Math.abs(v) > 1e15;
const show = (v) => (huge(v) ? (v < 0 ? 'the lowest float value' : 'the highest float value') : typeof v === 'number' ? String(round(v, 4)) : v);
const offGrid = (v, origin, pixel) => Math.abs((v - origin) / pixel - Math.floor((v - origin) / pixel + 0.5));

// Bounds [west, south, east, north] in the CRS of the file.
function boundsOf({ geo, width, height }) {
  const [x2, y2] = [geo[0] + geo[1] * width, geo[3] + geo[5] * height];
  return [Math.min(geo[0], x2), Math.min(geo[3], y2), Math.max(geo[0], x2), Math.max(geo[3], y2)];
}

// Checks for one file. A file in the wrong place or CRS gets no grid checks, because those would only repeat the same fault.
function checkFile(file, p, crs, cfg) {
  const found = [];
  const add = (code, severity, text, fix = '') => found.push({ product: p.product, file: file.name, code, severity, text, fix });
  // -tap snaps to multiples of the pixel size, so it only fits a grid that runs through zero.
  const snap = Math.max(offGrid(p.originX, 0, p.pixelSize), offGrid(p.originY, 0, p.pixelSize)) < 1e-6 ? '-tap' : '-te XMIN YMIN XMAX YMAX';
  const warp = `gdalwarp -t_srs EPSG:${p.epsg} -tr ${p.pixelSize} ${p.pixelSize} ${snap} -r ${p.resampling} INPUT OUTPUT`;
  const onGrid = `Export again on the project grid, or resample with ${warp}`;

  let placed = true;
  if (!file.geo) { placed = false; add('georeference', 'critical', 'has no georeference'); }
  else if (file.geo[2] !== 0 || file.geo[4] !== 0) { placed = false; add('rotated', 'critical', 'is rotated, so it does not fit a north-up grid', warp); }
  if (!file.hasCrs) { placed = false; add('crs', 'critical', 'has no coordinate reference system', `gdal_edit.py -a_srs EPSG:${p.epsg} FILE, only if the coordinates are already in that system`); }
  else if (file.epsg === null) add('crs-code', 'major', `has a coordinate reference system without an EPSG code, and the order asks for EPSG:${p.epsg}`, 'State the EPSG code, or confirm the datum and projection');
  else if (file.epsg !== p.epsg) { placed = false; add('crs', 'critical', `is in EPSG:${file.epsg}, and the order asks for EPSG:${p.epsg}`, warp); }
  const area = crs.find((c) => c.epsg === file.epsg);
  if (area && file.center) {
    const [[lon, lat], [w, s, e, n], t] = [file.center, area.bbox, cfg.crsMarginDeg];
    const inLon = w <= e ? lon >= w - t && lon <= e + t : lon >= w - t || lon <= e + t;
    if (!inLon || lat < s - t || lat > n + t) { placed = false; add('crs-place', 'critical', `lies at ${round(lat, 2)}, ${round(lon, 2)} (latitude, longitude), outside the area where EPSG:${file.epsg} is used, so its label is probably wrong`, 'Find the true system of the coordinates, then set it with gdal_edit.py -a_srs'); }
  }

  if (placed) {
    const [dx, dy] = [Math.abs(file.geo[1]), Math.abs(file.geo[5])];
    const drift = Math.max(Math.abs(dx - p.pixelSize) * file.width, Math.abs(dy - p.pixelSize) * file.height) / p.pixelSize;
    if (drift > cfg.maxDriftPixels) add('pixel-size', 'major', `has pixels of ${dx} by ${dy}, and the order asks for ${p.pixelSize}`, onGrid);
    else {
      const [east, north] = [offGrid(file.geo[0], p.originX, p.pixelSize), offGrid(file.geo[3], p.originY, p.pixelSize)];
      if (Math.max(east, north) > cfg.maxGridOffsetPixels) add('grid', 'major', `is off the project grid by ${round(east, 2)} pixels east-west and ${round(north, 2)} north-south`, onGrid);
    }
    if (file.geo[5] > 0) add('flipped', 'major', 'is stored from south to north, which many tools misread', 'gdalwarp INPUT OUTPUT writes it north-up');
  }
  if (file.pixelIs === 'Point') add('point', 'minor', 'is marked PixelIsPoint, so check that nothing shifted it by half a pixel', 'gdal_edit.py -mo AREA_OR_POINT=Area FILE, if the values describe areas');

  if (file.bands.length !== p.bands) add('bands', 'major', `has ${file.bands.length} band(s), and the order asks for ${p.bands}`);
  file.bands.forEach((b, i) => {
    const band = `band ${i + 1}`;
    if (b.type !== p.dataType) add('data-type', 'major', `stores ${band} as ${b.type}, and the order asks for ${p.dataType}`, `gdal_translate -ot ${p.dataType} INPUT OUTPUT, from the original data if precision was lost`);
    if (b.nodata === null) add('nodata', 'major', `declares no no-data value in ${band}, and the order asks for ${show(p.nodata)}`, `gdal_edit.py -a_nodata ${huge(p.nodata) ? 'VALUE' : p.nodata} FILE, after checking which value marks the gaps`);
    else if (!near(b.nodata, p.nodata)) add('nodata', 'major', `declares ${show(b.nodata)} as no-data in ${band}, and the order asks for ${show(p.nodata)}`, `gdalwarp -dstnodata ${huge(p.nodata) ? 'VALUE' : p.nodata} INPUT OUTPUT`);
    if (b.unit && p.unit && unitOf(b.unit) !== unitOf(p.unit)) add('unit', 'critical', `gives ${band} in ${b.unit}, and the order asks for ${p.unit}`, 'Convert the values, then set the unit with gdal_edit.py -units');
    if (b.min === null || b.max === null) { add('statistics', 'major', `has no statistics for ${band}, so its values were not checked`, 'Send the output of gdalinfo -json -stats'); return; }
    // Statistics are of the stored numbers. The order gives real values, so scale and offset come in between.
    const [low, high] = [b.min, b.max].map((raw) => ({ raw, real: raw * b.scale + b.offset })).sort((x, y) => x.real - y.real);
    const bad = low.real < p.minValue ? low : high.real > p.maxValue ? high : null;
    if (bad && looksEmpty(bad.raw)) add('nodata-leak', 'critical', `uses ${show(bad.raw)} as a real value in ${band}, which looks like undeclared no-data`, 'Declare that value with gdal_edit.py -a_nodata, then convert it with gdalwarp -dstnodata');
    else if (bad) add('range', 'critical', `has values from ${show(low.real)} to ${show(high.real)} in ${band}, outside ${p.minValue} to ${p.maxValue}`, 'Check units, scale factors and outliers');
    else if (b.min === b.max) add('flat', 'major', `has the single value ${show(low.real)} in all of ${band}`);
    if (b.validPct !== null && b.validPct < p.minValidPct) add('gaps', 'major', `has data in ${show(b.validPct)}% of ${band}, and the order asks for ${p.minValidPct}%`);
  });

  if (p.compression && file.compression !== p.compression) add('compression', 'minor', `uses ${file.compression ?? 'no'} compression, and the order asks for ${p.compression}`, `gdal_translate -co COMPRESS=${p.compression} INPUT OUTPUT`);
  if (Math.max(file.width, file.height) > cfg.overviewPixels && !file.overviews) add('overviews', 'minor', 'has no overviews, so it opens slowly', 'gdaladdo FILE');
  return { found, placed };
}

// Exact area covered by a set of rectangles: cut the plane at every edge and test each cell.
function coveredArea(rects) {
  const cuts = (a, b) => [...new Set(rects.flatMap((r) => [r[a], r[b]]))].sort((x, y) => x - y);
  const [xs, ys] = [cuts(0, 2), cuts(1, 3)];
  let area = 0;
  for (let i = 0; i + 1 < xs.length; i += 1) {
    const column = rects.filter((r) => r[0] <= xs[i] && r[2] >= xs[i + 1]);
    for (let j = 0; j + 1 < ys.length; j += 1) if (column.some((r) => r[1] <= ys[j] && r[3] >= ys[j + 1])) area += (xs[i + 1] - xs[i]) * (ys[j + 1] - ys[j]);
  }
  return area;
}

function checkCoverage(p, bounds, cfg) {
  const size = (r) => (r[2] - r[0]) * (r[3] - r[1]);
  const inside = bounds.map((b) => [Math.max(b[0], p.aoi[0]), Math.max(b[1], p.aoi[1]), Math.min(b[2], p.aoi[2]), Math.min(b[3], p.aoi[3])]).filter((r) => r[2] > r[0] && r[3] > r[1]);
  const covered = coveredArea(inside);
  const share = round((covered / size(p.aoi)) * 100, 2);
  const overlap = round(((inside.reduce((s, r) => s + size(r), 0) - covered) / size(p.aoi)) * 100, 2);
  const found = [];
  if (share < p.minCoveragePct) found.push({ product: p.product, file: '', code: 'coverage', severity: 'critical', text: `covers ${share}% of the project area, and the order asks for ${p.minCoveragePct}%`, fix: 'Send the missing tiles, or agree a smaller area' });
  if (overlap > cfg.maxOverlapPct) found.push({ product: p.product, file: '', code: 'overlap', severity: 'major', text: `has tiles that overlap on ${overlap}% of the project area`, fix: 'Cut the tiles to the tile scheme' });
  return { found, share };
}

// One line per kind of fault, so that 400 tiles with the same mistake do not make 400 lines.
function groupFindings(findings) {
  const groups = [];
  for (const f of findings) {
    const g = groups.find((x) => x.product === f.product && x.code === f.code);
    if (g) g.files.push(f.file); else groups.push({ product: f.product, code: f.code, severity: f.severity, text: f.text, fix: f.fix, files: [f.file] });
  }
  groups.sort((a, b) => RANK[a.severity] - RANK[b.severity]);
  return groups.map((g) => {
    const names = [...new Set(g.files)].filter((n) => n !== '');
    const who = names.length === 0 ? g.product : names.length === 1 ? names[0] : `${names.length} files of ${g.product} (${names.slice(0, 3).join(', ')}${names.length > 3 ? ' and more' : ''}), for example ${names[0]}`;
    return { product: g.product, code: g.code, severity: g.severity, files: names.length, line: `[${g.severity}] ${who} ${g.text}.${g.fix ? ` Fix: ${g.fix}.` : ''}` };
  });
}

module.exports = function run({ delivery, products, crs, history, settings }) {
  const findings = [];
  const bounds = new Map(products.map((p) => [p.product, []]));
  const counts = new Map(products.map((p) => [p.product, 0]));
  const files = delivery.files.map((file) => {
    // The longest matching prefix wins, so that dem_hillshade_ is not taken for dem_.
    const p = products.filter((x) => file.name.split('/').at(-1).startsWith(x.filePrefix)).sort((a, b) => b.filePrefix.length - a.filePrefix.length)[0];
    const own = [];
    if (!p) own.push({ product: 'other', file: file.name, code: 'not-ordered', severity: 'minor', text: 'matches no ordered product', fix: '' });
    else {
      counts.set(p.product, counts.get(p.product) + 1);
      const { found, placed } = checkFile(file, p, crs, settings);
      own.push(...found);
      if (placed) bounds.get(p.product).push(boundsOf(file));
    }
    const product = p ? p.product : 'other';
    const twin = delivery.files.find((o) => o.sha256 === file.sha256);
    if (twin !== file) own.push({ product, file: file.name, code: 'duplicate', severity: 'major', text: `is a byte copy of ${twin.name}`, fix: '' });
    const serious = own.some((f) => f.severity !== 'minor');
    if (serious && history.faultyHashes.includes(file.sha256)) own.push({ product, file: file.name, code: 'unchanged', severity: 'major', text: 'is the same file that was returned before', fix: '' });
    findings.push(...own);
    return { name: file.name, product, sha256: file.sha256, faulty: serious, result: own.some((f) => f.severity === 'critical') ? 'critical' : serious ? 'major' : own.length ? 'minor' : 'ok', codes: own.map((f) => f.code).join(', ') };
  });

  const coverage = products.map((p) => {
    const placed = bounds.get(p.product);
    if (counts.get(p.product) === 0) findings.push({ product: p.product, file: '', code: 'missing', severity: 'critical', text: 'was ordered, but no file for it arrived', fix: `Name its files ${p.filePrefix}*` });
    if (placed.length === 0 || placed.length < counts.get(p.product)) return { product: p.product, coveragePct: null }; // misplaced files would only show up as false gaps
    const { found, share } = checkCoverage(p, placed, settings);
    findings.push(...found);
    return { product: p.product, coveragePct: share };
  });

  const groups = groupFindings(findings);
  const has = (severity) => groups.some((g) => g.severity === severity);
  const status = has('critical') ? 'returned' : has('major') ? 'review' : 'accepted';
  const label = `${delivery.project} delivery ${delivery.id}, revision ${delivery.revision}`;
  const passed = files.filter((f) => !f.faulty).length;
  return {
    status, label, files, coverage, groups, escalate: history.returns >= settings.maxReturns,
    summary: `${label}: ${passed} of ${files.length} files have no serious finding.${coverage.filter((c) => c.coveragePct !== null).map((c) => ` ${c.product} covers ${c.coveragePct}%.`).join('')}`,
    letter: groups.map((g, i) => `${i + 1}. ${g.line}`).join('\n'),
  };
};
