'use strict';

const LOCKABLE = ['ios', 'android', 'macos'];
const GRAPH = 'https://graph.microsoft.com/v1.0/deviceManagement/managedDevices';

// Serial first, then device name, then operating system or model. Exactly one match or nothing.
function match(devices, hint) {
  const h = hint.toLowerCase();
  if (!h) return devices.length === 1 ? devices[0] : null;
  for (const test of [(d) => d.serial.toLowerCase() === h, (d) => d.name.toLowerCase() === h, (d) => d.os.toLowerCase() === h || d.model.toLowerCase().includes(h)]) {
    const hits = devices.filter(test);
    if (hits.length) return hits.length === 1 ? hits[0] : null;
  }
  return null;
}

module.exports = function run({ now, report, devices, mdmAnswered, oktaId, sensitive, settings }) {
  const device = match(devices, report.device);
  const hours = Math.floor((Date.parse(now) - Date.parse(report.lastSeen)) / 3600000);
  const stolen = report.what === 'stolen';
  const why = [];
  let exposure = 'low';
  const raise = (level, reason) => { why.push(reason); if (level === 'high' || exposure === 'low') exposure = level; };

  if (!device) raise('high', mdmAnswered ? 'the device could not be identified' : 'Intune did not answer');
  else {
    if (!device.encrypted) raise('high', 'the disk is not reported as encrypted');
    if (stolen && sensitive) raise('high', 'stolen from someone who handles restricted data');
    if (stolen) raise('medium', 'reported stolen');
    if (sensitive) raise('medium', 'the owner handles restricted data');
    if (device.compliance !== 'compliant') raise('medium', `compliance state is ${device.compliance}`);
    if (hours >= 24) raise('medium', `missing for ${hours} hours`);
  }

  // Personal devices only ever lose company data.
  const removal = !device || exposure === 'low' ? 'none' : device.owner === 'company' ? 'wipe' : 'retire';
  const holdHours = device && (stolen || !device.encrypted) ? 0 : settings.holdHours;
  const lockable = !!device && LOCKABLE.includes(device.os.toLowerCase());
  const serial = device ? device.serial : '';
  const label = device ? `${device.model || device.os} ${device.serial}` : 'unidentified device';
  const title = `${report.what} ${label} (${report.reporter})`;
  const listed = devices.map((d) => `${d.name} ${d.serial}`).join(', ') || 'none';
  const caseText = [`:iphone: ${title}`, `Exposure ${exposure}: ${why.join('; ') || 'encrypted, compliant and recently seen'}`,
    `Last seen ${report.lastSeen} at ${report.place || 'an unknown place'}`,
    device ? `Owner type ${device.owner}, last sync ${device.lastSync || 'unknown'}` : `Enrolled devices for this person: ${listed}`].join('\n');
  const review = device ? !device.encrypted : sensitive;
  const deadline = new Date(Date.parse(now) + 72 * 3600000).toISOString().slice(0, 16).replace('T', ' ');
  const steps = [lockable ? 'lock the device' : '', oktaId ? 'sign the user out of all sessions' : ''].filter(Boolean).join(' and ');
  return {
    exposure, reasons: why, title, caseText, serial, removal, holdHours,
    lockUrl: lockable ? `${GRAPH}/${device.id}/remoteLock` : '',
    removeUrl: removal === 'none' ? '' : `${GRAPH}/${device.id}/${removal}`,
    containQuestion: `${title}. Exposure ${exposure}. Approve containment: ${steps || 'nothing can be done automatically, act by hand'}?`,
    removeQuestion: removal === 'none' ? '' : `${label} is still missing. ${removal === 'wipe' ? 'Wipe the whole device' : 'Retire it (removes company data only)'}? This cannot be undone.`,
    reporterText: `We have your report about the ${report.what} device (${label}). Security will contact you. ${stolen ? 'Please report the theft to the police and send us the reference. ' : ''}You may be signed out of company applications. If you find the device, tell us before you use it.`,
    privacyText: review ? `${title}: assess whether personal data is at risk. If this is a notifiable breach under GDPR, the authority should be told by ${deadline} UTC (72 hours from this report).` : '',
  };
};
