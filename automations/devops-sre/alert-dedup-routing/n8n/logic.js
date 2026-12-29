'use strict';

const RANK = { info: 0, warning: 1, error: 2, critical: 3 };
const ICON = { page: ':rotating_light:', notify: ':warning:', unstable: ':wavy_dash:', resolve: ':white_check_mark:' };
const minutes = (from, to) => (Date.parse(to) - Date.parse(from)) / 60000;
const escape = (s) => s.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;'); // Slack's three control characters
const order = (a, b) => (a < b ? -1 : a > b ? 1 : 0);

function inWindow(w, lead, now) {
  const fits = (want, got) => want === null || want === got;
  return fits(w.service, lead.service) && fits(w.environment, lead.environment) && fits(w.alertname, lead.name) && minutes(w.startsAt, now) >= 0 && minutes(now, w.endsAt) > 0;
}

// What to do about one alert key, given what is open now and what people were already told.
function choose({ lead, prior, open, wasOpen, severity, changes, flapping, mayPage, window }, now, cfg) {
  const isOpen = open.length > 0;
  const told = prior?.lastNotifiedAt ?? null;
  const tell = mayPage ? 'page' : 'notify';
  const churn = `${changes.length} changes in ${cfg.flapWindowMinutes} min`;
  if (!wasOpen && !isOpen) return ['ignore', 'Resolved, but never opened here'];
  if (isOpen && window) return ['hold', `Maintenance: ${window.reason}`];
  if (flapping) {
    if (isOpen && mayPage && !prior?.pageKey) return ['page', `Unstable: ${churn}`];
    if (!prior?.flapping && severity !== 'info') return ['unstable', `Unstable: ${churn}. Muted until it settles`];
    return ['hold', `Still unstable: ${churn}`];
  }
  if (!isOpen) return told ? ['resolve', `Resolved after ${Math.floor(minutes(prior.openedAt, now))} min`] : ['hold', 'Closed before anyone was told'];
  if (severity === 'info') return ['hold', 'Info level is only recorded'];
  if (!wasOpen) return [tell, 'New'];
  if (!told) return [tell, 'Still firing, and nobody was told yet'];
  if (RANK[severity] > RANK[prior.notifiedSeverity]) return [tell, `Raised from ${prior.notifiedSeverity} to ${severity}`];
  if (open.length >= 2 * Math.max(1, prior.notifiedOpen)) return ['notify', `Spread from ${prior.notifiedOpen} to ${open.length} instances`];
  if (minutes(told, now) >= cfg.reminderMinutes[severity]) return ['notify', `Still firing after ${Math.floor(minutes(prior.openedAt, now))} min`];
  return ['hold', `Repeat for ${lead.name}`];
}

function judge(alertKey, alerts, prior, input) {
  const { now, services, windows, settings: cfg } = input;
  const firing = alerts.filter((a) => a.status === 'firing');
  const lead = [...(firing.length ? firing : alerts)].sort((a, b) => RANK[b.severity] - RANK[a.severity] || order(a.fingerprint, b.fingerprint))[0];
  const live = new Set(firing.map((a) => a.fingerprint));
  const gone = new Set(alerts.map((a) => a.fingerprint).filter((f) => !live.has(f)));
  const before = prior?.open ?? [];
  const open = [...new Set([...before, ...live])].filter((f) => !gone.has(f)).sort(order);
  const wasOpen = before.length > 0;
  const severity = firing.length ? lead.severity : prior?.severity ?? lead.severity;
  const stamp = `${now.slice(0, 19)}Z`;
  const changes = (prior?.changes ?? []).filter((c) => minutes(c, now) < cfg.flapWindowMinutes);
  if (wasOpen !== open.length > 0) changes.push(stamp);
  const flapping = changes.length >= (prior?.flapping ? cfg.flapStop : cfg.flapStart);
  const owner = services.find((s) => s.service === lead.service);
  const route = owner ?? { team: 'unowned', channel: cfg.defaultChannel, tier: 1 };
  const mayPage = severity === 'critical' && lead.environment === 'production' && route.tier <= cfg.pageMaxTier;
  const [action, reason] = choose({ lead, prior, open, wasOpen, severity, changes, flapping, mayPage, window: windows.find((w) => inWindow(w, lead, now)) }, now, cfg);

  const keep = (wasOpen || prior?.flapping) && (open.length > 0 || flapping) ? prior : null; // what people know carries over until the alert closes
  const said = ['page', 'notify', 'unstable'].includes(action);
  const state = {
    alertKey, severity, open, changes, flapping,
    notifiedSeverity: said ? severity : keep?.notifiedSeverity ?? null,
    notifiedOpen: said ? open.length : keep?.notifiedOpen ?? 0,
    lastNotifiedAt: said ? stamp : keep?.lastNotifiedAt ?? null,
    pageKey: action === 'page' ? alertKey : keep?.pageKey ?? null,
    openedAt: wasOpen ? prior.openedAt : lead.startsAt, lastSeenAt: stamp, occurrences: (prior?.occurrences ?? 0) + 1,
  };
  return { alertKey, lead, prior, state, action, reason, severity, owned: Boolean(owner), route };
}

function line({ lead, state, action, reason, severity, owned }, grouped) {
  const rows = [`${ICON[action]} *${escape(lead.name)}* on ${escape(lead.service)} (${escape(lead.environment)}, ${severity}, ${state.open.length} open). ${escape(reason)}.${action === 'page' && grouped ? ' Grouped into one page.' : ''}`];
  if (action !== 'resolve') {
    if (lead.summary) rows.push(`> ${escape(lead.summary)}`);
    if (lead.runbookUrl) rows.push(`> Runbook: ${escape(lead.runbookUrl)}`);
    if (!owned) rows.push(`> No owner on record. Add ${escape(lead.service)} to service_routes.`);
    if (action === 'unstable' && state.pageKey) rows.push('> The page stays open. Close it by hand once this is fixed.');
  }
  return rows.join('\n');
}

module.exports = function run(input) {
  const { now, delivery, settings: cfg } = input;
  const recent = new Map(input.states.filter((s) => minutes(s.lastSeenAt, now) <= cfg.staleHours * 60).map((s) => [s.alertKey, s]));
  const keys = [...new Set(input.alerts.map((a) => a.key))].sort(order);
  const judged = keys.map((key) => judge(key, input.alerts.filter((a) => a.key === key), recent.get(key) ?? null, input));

  // Many new pages at once are one problem, so they share one incident. Later arrivals join it while it is open.
  const paging = judged.filter((j) => j.action === 'page');
  const stormOpen = [...recent.values()].some((s) => s.pageKey === delivery.stormKey && s.open.length > 0);
  const grouped = paging.length > 0 && (stormOpen || paging.length >= cfg.stormSize);
  if (grouped) for (const j of paging) j.state.pageKey = delivery.stormKey;
  const describe = (j) => ({
    dedupKey: j.state.pageKey, summary: [...`${j.lead.name} on ${j.lead.service}: ${j.lead.summary || j.reason}`].slice(0, 1000).join(''), source: j.lead.service, component: j.lead.service, group: j.lead.environment, class: j.lead.name, timestamp: j.lead.startsAt,
    links: [['Runbook', j.lead.runbookUrl], ['Alert source', j.lead.sourceUrl]].filter(([, href]) => href).map(([text, href]) => ({ href, text })),
    details: { team: j.route.team, reason: j.reason, alerts: [j.alertKey] },
  });
  let pages = paging.map(describe);
  if (grouped) {
    const names = [...new Set(paging.map((j) => `${j.lead.name} on ${j.lead.service}`))];
    pages = [{ ...pages[0], summary: [...`${paging.length} critical alert(s) in one storm: ${names.join(', ')}`].slice(0, 1000).join(''), class: 'alert storm', details: { team: [...new Set(paging.map((j) => j.route.team))].join(', '), reason: 'Grouped storm', alerts: paging.map((j) => j.alertKey) } }];
  }

  // A shared incident closes only when nothing in it is open any more.
  const after = new Map([...recent, ...judged.map((j) => [j.alertKey, j.state])]);
  const closing = [...new Set(judged.filter((j) => j.action === 'resolve' && j.prior.pageKey).map((j) => j.prior.pageKey))];
  const resolves = closing.filter((key) => ![...after.values()].some((s) => s.pageKey === key && s.open.length > 0)).map((dedupKey) => ({ dedupKey }));

  const channels = new Map();
  const post = (channel, text) => channels.set(channel, [...(channels.get(channel) ?? []), text]);
  const told = judged.filter((j) => ICON[j.action]);
  for (const j of told) post(j.route.channel, line(j, grouped));
  if (delivery.truncated > 0) post(cfg.defaultChannel, `:scissors: Alertmanager cut ${delivery.truncated} alert(s) from this delivery. Raise max_alerts or split the group.`);
  const posts = [...channels].map(([channel, lines]) => ({ channel, text: lines.join('\n') }));

  return {
    status: pages.length || resolves.length || posts.length ? 'send' : 'quiet',
    counts: { alerts: input.alerts.length, keys: keys.length, told: told.length, held: keys.length - told.length },
    decisions: judged.map((j) => ({ alertKey: j.alertKey, action: j.action, reason: j.reason, service: j.lead.service, team: j.route.team })),
    pages, resolves, posts, states: judged.filter((j) => j.action !== 'ignore').map((j) => j.state),
  };
};
