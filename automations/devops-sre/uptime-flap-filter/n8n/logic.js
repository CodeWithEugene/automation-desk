'use strict';

const minutes = (from, to) => Math.floor((Date.parse(to) - Date.parse(from)) / 60000);
const span = (m) => (m < 60 ? `${m} min` : `${Math.floor(m / 60)} h ${m % 60} min`);

// Uptime Kuma can repeat a "down" message. Only a change of state counts.
const changesOf = (history) => history.filter((h, i) => i === 0 || h.status !== history[i - 1].status);

module.exports = function run({ now, event, monitor, state, history, neighbours, outside, settings }) {
  const changes = changesOf(history);
  const current = changes.at(-1);
  const recent = changes.filter((c) => minutes(c.at, now) < settings.windowMinutes);
  const name = `*${monitor.name}*`;
  // One report is enough when the monitoring host loses its own network.
  const others = neighbours.some((n) => n.status === 'local');
  const quiet = (reason) => ({ route: 'quiet', reason, channel: '', text: '', next: null, page: null, ticket: null, checkBack: false });
  const act = (reason, status, since, more) => ({ ...quiet(reason), route: 'act', next: { status, since, paged: false }, channel: monitor.channel, ...more });
  const key = `uptime-${monitor.id}`;

  // Checked first: during fast flapping every event is overtaken by the next one, and no run would ever speak.
  if (state.status !== 'flapping' && recent.length >= settings.flapStart) {
    const text = `:wavy_dash: ${name} is flapping: ${recent.length} changes in ${settings.windowMinutes} minutes. Further up and down messages are held back until it is stable. You will hear about it again if it stays down for ${settings.flapDownMinutes} minutes or up for ${settings.flapUpMinutes} minutes.`;
    return act(`${recent.length} changes in ${settings.windowMinutes} minutes`, 'flapping', recent[0].at, {
      text, next: { status: 'flapping', since: recent[0].at, paged: state.paged },
      ticket: { summary: `${monitor.name} is flapping`, description: `${recent.map((c) => `${c.at.slice(11, 19)} UTC ${c.status}`).join('\n')}\n\nLook for a restart loop, a health check with a short timeout, or one bad server behind a load balancer.` },
    });
  }
  if (current.status !== event.status || changes.some((c) => c.at > event.at)) return quiet('a newer change overtook this event');

  if (event.status === 'up') {
    if (state.status === 'ok') {
      const outages = changes.filter((c) => c.status === 'down').length;
      const quietReason = `short outage number ${outages} in 24 hours`;
      if (outages !== settings.blipNotice) return quiet(quietReason);
      return { ...quiet(quietReason), route: 'notice', channel: monitor.channel, text: `:mag: ${name} had ${outages} short outages in 24 hours. None lasted long enough for an alert, but together they deserve a look.` };
    }
    const lasted = span(minutes(state.since, current.at));
    const said = { down: `:white_check_mark: ${name} is up again after ${lasted}.`, flapping: `:white_check_mark: ${name} is stable again. It was flapping for ${lasted}.`, local: others ? '' : `:white_check_mark: The monitoring host can reach ${name} again after ${lasted}. No other monitor is affected now.`, dependent: '' }[state.status];
    return act(`stable after ${state.status}`, 'ok', current.at, { text: said, channel: state.status === 'local' ? settings.monitorChannel : monitor.channel, page: state.paged ? { event_action: 'resolve', dedup_key: key } : null });
  }

  if (state.status === 'down') return quiet('this outage is already reported');
  const parent = neighbours.find((n) => n.monitorId === monitor.dependsOn && n.status === 'down');
  if (parent) return act(`${parent.name} is down`, 'dependent', current.at, { text: `:link: ${name} is down together with ${parent.name}, which it depends on. Only ${parent.name} is alerted.` });
  if (outside && outside.ok > outside.failed) {
    return act('reachable from outside', 'local', current.at, { channel: settings.monitorChannel, text: others ? '' : `:satellite: The monitoring host cannot reach ${name}, but ${outside.ok} of ${outside.ok + outside.failed} probes elsewhere can. Check the network of the monitoring host. Nobody was alerted.` });
  }
  const proof = outside ? `${outside.failed} of ${outside.ok + outside.failed} probes in other places fail too` : 'not confirmed from outside';
  const pageNow = monitor.tier === 1;
  return act(proof, 'down', current.at, {
    next: { status: 'down', since: current.at, paged: pageNow || state.paged }, checkBack: !pageNow && !state.paged,
    text: `:red_circle: ${name} has been down for ${span(minutes(current.at, now))} (${proof}). ${event.detail || 'No error text.'}`,
    page: pageNow ? { event_action: 'trigger', dedup_key: key, payload: { summary: `${monitor.name} is down`, source: monitor.name, severity: 'critical', timestamp: current.at, custom_details: { error: event.detail, proof } } } : null,
  });
};
