'use strict';

const lower = (s) => String(s ?? '').toLowerCase();

module.exports = function run(data) {
  const { request, hr, okta, roles, apps, google, manager, owned, assets, readErrors, settings } = data;
  const blockers = [];
  if (!hr) blockers.push('HR has no leaver record for this address');
  else {
    if (hr.status !== 'confirmed') blockers.push(`The HR record is ${hr.status || 'not confirmed'}`);
    if (hr.effectiveAt !== request.effectiveAt || hr.type !== request.type) blockers.push('The request does not match the HR record');
  }
  if (readErrors.length) blockers.push(`Could not read: ${readErrors.join(', ')}. An unread account is not an absent one`);

  const privileged = google.isAdmin || roles.length > 0;
  const warnings = [];
  // Transferring to someone who is leaving or suspended would strand the files again.
  const usable = hr && manager && !manager.suspended && lower(hr.managerEmail) !== lower(request.email);
  const successor = usable ? lower(hr.managerEmail) : lower(settings.fallbackOwner);
  const successorId = usable ? manager.id : settings.fallbackOwnerId;
  if (!usable) warnings.push(`No usable manager, so ${successor} receives the files and owned items`);
  if (privileged) warnings.push(`Privileged account (${[...roles, ...(google.isAdmin ? ['Google admin'] : [])].join(', ')}): a security approver decides`);

  let oktaAction = 'none';
  if (okta.status === 'ACTIVE') oktaAction = 'suspend';
  else if (okta.status && !['SUSPENDED', 'DEPROVISIONED'].includes(okta.status)) oktaAction = 'deactivate';
  const actions = {
    okta: oktaAction,
    clearSessions: Boolean(okta.id) && okta.status !== 'DEPROVISIONED',
    suspendGoogle: google.exists && !google.suspended,
    signOutGoogle: google.exists,
    transferDrive: google.exists,
    removeGithub: Boolean(hr?.githubLogin),
  };

  const manual = [
    ...apps.filter((a) => settings.manualApps.map(lower).includes(lower(a))).map((a) => `Remove the local account in ${a}; single sign-on does not delete it`),
    ...owned.map((o) => `Hand ${o.kind} "${o.item}" to ${lower(o.successor) && lower(o.successor) !== lower(request.email) ? lower(o.successor) : successor}${/key|token|secret|password|service account/i.test(o.kind) ? ' and rotate it' : ''}`),
    ...assets.map((a) => `Collect ${a.asset} (${a.tag})`),
  ];

  const urgent = request.type === 'involuntary';
  const runAt = urgent ? data.now : request.effectiveAt;
  const status = blockers.length ? 'blocked' : 'ready';
  const plan = [
    actions.okta === 'none' ? null : `${actions.okta} Okta`,
    actions.clearSessions ? 'clear sessions and tokens' : null,
    actions.suspendGoogle ? 'suspend Google' : null,
    actions.signOutGoogle ? 'sign out Google' : null,
    actions.transferDrive ? `move Drive to ${successor}` : null,
    actions.removeGithub ? `remove ${hr.githubLogin} from GitHub` : null,
  ].filter(Boolean);
  const message = status === 'blocked'
    ? [`Offboarding ${request.email} is BLOCKED.`, ...blockers.map((b) => `- ${b}`)].join('\n')
    : [`Offboard ${request.email} (${request.type}) at ${runAt}.`, `Automatic: ${plan.join('; ') || 'nothing'}`, ...manual.map((m) => `By hand: ${m}`), ...warnings.map((w) => `Note: ${w}`)].join('\n');
  return { status, urgent, privileged, runAt, successor, successorId, actions, manual, warnings, blockers, message };
};
