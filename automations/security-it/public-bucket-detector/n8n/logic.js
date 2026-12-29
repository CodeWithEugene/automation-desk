'use strict';

const PUBLIC = ['allUsers', 'allAuthenticatedUsers'];
const WRITE_ROLES = ['roles/storage.admin', 'roles/storage.objectAdmin', 'roles/storage.objectCreator', 'roles/storage.objectUser', 'roles/storage.legacyBucketWriter', 'roles/storage.legacyBucketOwner', 'roles/storage.legacyObjectOwner'];
const EXTENSIONS = ['.sql', '.bak', '.dump', '.env', '.pem', '.key', '.p12', '.pfx', '.tfstate'];
const WORDS = ['backup', 'credential', 'secret', 'passport', 'payroll'];
const RANK = { medium: 1, high: 2, critical: 3 };

function sensitive(name) {
  let n = name.toLowerCase();
  if (n.endsWith('.gz')) n = n.slice(0, -3);
  else if (n.endsWith('.zip')) n = n.slice(0, -4);
  return EXTENSIONS.some((e) => n.endsWith(e)) || WORDS.some((w) => n.includes(w));
}

// Who outside the organisation can do what. IAM always counts; ACLs only without uniform access.
function grants(bucket) {
  const out = [];
  for (const b of bucket.iam) for (const m of b.members) if (PUBLIC.includes(m)) out.push({ who: m, via: b.role, write: WRITE_ROLES.includes(b.role) });
  if (!bucket.uniform) {
    for (const a of bucket.acl) if (PUBLIC.includes(a.entity)) out.push({ who: a.entity, via: `bucket ACL ${a.role}`, write: a.role !== 'READER' });
    for (const a of bucket.defaultAcl) if (PUBLIC.includes(a.entity)) out.push({ who: a.entity, via: `default object ACL ${a.role}`, write: false });
  }
  return out;
}

module.exports = function run({ now, buckets, failedProjects, exceptions, open }) {
  const today = now.slice(0, 10);
  const actions = [], state = [], closed = [], unread = [];
  let allowed = 0, latent = 0, quiet = 0;
  for (const b of buckets) {
    if (b.iam === null) { unread.push(b.name); continue; }
    const found = grants(b);
    const before = open.find((o) => o.bucket === b.name);
    const exception = exceptions.find((e) => e.bucket === b.name);
    // Public access prevention overrides every public grant.
    const exposed = found.length > 0 && b.pap !== 'enforced';
    if (found.length && !exposed) latent += 1;
    const files = (b.objects ?? []).filter(sensitive);
    let severity = null;
    if (exposed) {
      if (found.some((g) => g.write) || files.length) severity = 'critical';
      else if (exception && exception.expires >= today) allowed += 1;
      else severity = exception ? 'medium' : 'high';
    }
    if (!severity) {
      if (before) { closed.push(b.name); actions.push({ action: 'resolved', bucket: b.name, title: `${b.name} is no longer an open finding`, detail: '', question: '' }); }
      continue;
    }
    const worse = !before || RANK[severity] > RANK[before.severity];
    const due = worse || Date.parse(now) - Date.parse(before.lastAlerted) >= 86400000;
    state.push({ bucket: b.name, severity, lastAlerted: due ? now : before.lastAlerted });
    if (!due) { quiet += 1; continue; }
    const title = `${severity.toUpperCase()}: gs://${b.name} is public (${b.project}, owner ${b.owner || 'unlabelled'})`;
    const detail = [title, `Grants: ${found.map((g) => `${g.who} via ${g.via}`).join('; ')}`,
      files.length ? `Sensitive names: ${files.slice(0, 5).join(', ')}` : 'No sensitive names in the first 200 objects',
      b.objects === null ? 'Object names could not be read' : '',
      b.anonymous ? 'Confirmed: listing works without a credential' : 'Anonymous listing was refused; single objects may still be readable',
      b.website ? 'The bucket is set up as a website' : '', severity === 'medium' ? `The exception expired on ${exception.expires}: ${exception.reason}` : ''].filter(Boolean).join('\n');
    const action = severity === 'critical' ? 'lock' : worse ? 'ticket' : 'remind';
    actions.push({ action, bucket: b.name, title, detail, question: action === 'lock' ? `${detail}\n\nEnforce public access prevention on this bucket now?` : '' });
  }
  // A bucket that vanished is closed only when every project could be listed.
  if (!failedProjects.length) {
    for (const o of open) {
      if (!buckets.some((b) => b.name === o.bucket)) { closed.push(o.bucket); actions.push({ action: 'resolved', bucket: o.bucket, title: `${o.bucket} no longer exists; finding closed`, detail: '', question: '' }); }
    }
  }
  const count = (a) => actions.filter((x) => x.action === a).length;
  const lines = actions.length || unread.length || failedProjects.length
    ? [`Bucket check of ${buckets.length}: ${count('lock')} critical, ${count('ticket')} new, ${count('remind')} reminders, ${count('resolved')} closed, ${allowed} allowed by exception, ${latent} blocked by prevention, ${quiet} already reported.`] : [];
  if (unread.length) lines.push(`:warning: IAM policy unreadable, not judged: ${unread.join(', ')}`);
  if (failedProjects.length) lines.push(`:warning: Projects not listed: ${failedProjects.join(', ')}`);
  return { actions, state, closed, summary: lines.join('\n') };
};
