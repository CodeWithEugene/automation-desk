'use strict';

const round = (n, d = 2) => Math.round((n + Number.EPSILON) * 10 ** d) / 10 ** d;
const sum = (list, f) => list.reduce((s, x) => s + f(x), 0);
const daysBetween = (from, to) => Math.floor((Date.parse(to.slice(0, 10)) - Date.parse(from.slice(0, 10))) / 86400000);
// "KT/097", "kt 097" and "KT-097" are the same supplier document.
const plainNumber = (s) => s.toUpperCase().replace(/[^A-Z0-9]/g, '');
const CLOSED = ['Draft', 'On Hold', 'Closed', 'Cancelled'];

function orderProblem(line, order, invoice) {
  if (!line.poLine) return 'no purchase order on this line';
  if (!order) return `order line not found on ${line.order}`;
  if (order.supplier !== invoice.supplier) return `${order.order} belongs to ${order.supplier}`;
  if (CLOSED.includes(order.status)) return `${order.order} is ${order.status.toLowerCase()}`;
  if (order.currency !== invoice.currency) return `invoiced in ${invoice.currency}, ordered in ${order.currency}`;
  return null;
}

module.exports = function run({ now, settings: s, invoices, orderLines, receipts, billed, posted, earlier }) {
  const claimed = {}; // quantity taken by invoices matched earlier in this run
  const seen = posted.map((p) => ({ name: p.name, key: `${p.supplier}|${plainNumber(p.billNo)}` }));
  const queue = [...invoices].sort((a, b) => (a.billDate + a.name < b.billDate + b.name ? -1 : 1));

  const results = queue.map((inv) => {
    const found = { block: [], dispute: [], wait: [] };
    const taken = [];
    let [tolerated, expectedCharges, buyer] = [0, 0, null];

    if (!plainNumber(inv.billNo)) found.block.push('supplier invoice number is missing');
    else {
      const key = `${inv.supplier}|${plainNumber(inv.billNo)}`;
      const twin = seen.find((x) => x.key === key);
      if (twin) found.block.push(`same supplier and invoice number as ${twin.name}`);
      seen.push({ name: inv.name, key });
    }
    if (!inv.lines.length) found.block.push('the invoice has no lines');

    for (const line of inv.lines) {
      const order = orderLines.find((o) => o.line === line.poLine);
      if (order && !buyer && order.buyer.includes('@')) buyer = order.buyer;
      const problem = orderProblem(line, order, inv);
      if (problem) { found.block.push(`${line.item}: ${problem}`); continue; }
      const used = (t) => t.line === line.poLine;
      const base = (amount) => round(amount * inv.conversionRate);
      if (order.orderNet > 0) expectedCharges += (line.qty * line.price * order.orderCharges) / order.orderNet;

      const over = line.price - order.price;
      const overPct = order.price > 0 ? round((over / order.price) * 100) : over > 0 ? 100 : 0;
      const overValue = base(over * line.qty);
      if (overPct > s.priceTolerancePct || overValue > s.toleranceAmount) found.dispute.push(`${line.item}: price ${round(line.price)} against ${round(order.price)} ordered, ${overPct}% or ${overValue} ${s.companyCurrency} too much`);
      else if (overValue > 0) tolerated += overValue;

      // Accepted goods only. The order's own received_qty also counts rejected goods.
      const mine = receipts.filter((r) => r.poLine === line.poLine);
      const [accepted, rejected] = [sum(mine, (r) => r.accepted), sum(mine, (r) => r.rejected)];
      const gone = sum(billed.filter((b) => b.poLine === line.poLine), (b) => b.qty) + (claimed[line.poLine] ?? 0) + sum(taken.filter(used), (t) => t.qty);
      const service = s.serviceItemGroups.includes(order.itemGroup);
      const left = Math.max(0, order.qty - gone);
      const ready = service ? left : Math.max(0, accepted - gone);
      const short = round(line.qty - ready, 3);
      if (short > 0) {
        const shortValue = base(short * line.price);
        if ((short / line.qty) * 100 <= s.qtyTolerancePct && shortValue <= s.toleranceAmount) tolerated += shortValue;
        else if (line.qty > left) found.dispute.push(`${line.item}: ${line.qty} invoiced, only ${round(left, 3)} ordered and not yet billed`);
        else if (rejected > 0 && accepted + rejected - gone >= line.qty) found.dispute.push(`${line.item}: ${short} of ${line.qty} were rejected at receipt`);
        else found.wait.push(`${line.item}: ${short} of ${line.qty} not booked in yet`);
      }
      taken.push({ line: line.poLine, qty: line.qty });
    }

    if (!found.block.length) {
      const extra = round((inv.charges - expectedCharges) * inv.conversionRate);
      if (extra > s.toleranceAmount) found.dispute.push(`tax and charges are ${extra} ${s.companyCurrency} above the order's share`);
      else if (extra > 0) tolerated += extra;
      tolerated = round(tolerated);
      if (tolerated > s.maxToleratedAmount) found.dispute.push(`small differences add up to ${tolerated} ${s.companyCurrency}, limit ${s.maxToleratedAmount}`);
    }

    const status = found.block.length ? 'block' : found.dispute.length ? 'dispute' : found.wait.length ? 'wait' : 'match';
    if (status === 'match') for (const t of taken) claimed[t.line] = (claimed[t.line] ?? 0) + t.qty;
    const reasons = [...found.block, ...found.dispute, ...found.wait];
    const days = daysBetween(inv.billDate, now);
    const stage = status !== 'wait' ? 0 : days >= s.escalateAfterDays ? 2 : days >= s.chaseAfterDays ? 1 : 0;

    const last = earlier.find((e) => e.invoice === inv.name);
    let route = { block: 'block', dispute: 'dispute', wait: stage ? 'chase' : 'quiet', match: 'post' }[status];
    if (status === 'match') {
      if (last?.status === 'declined') route = 'unchanged';
      else if (inv.total * inv.conversionRate >= s.approvalAmount) route = 'approve';
    } else if (last?.status === status && (status === 'wait' ? last.stage >= stage : last.reasons === reasons.join('; '))) route = 'unchanged';

    const head = `${inv.supplierName} invoice ${inv.billNo || 'without a number'} (${inv.name}), ${round(inv.total)} ${inv.currency}`;
    const owner = buyer ?? s.financeEmail;
    const ask = {
      chase: stage === 2 ? `It has waited ${days} days. Please confirm the delivery or cancel the rest of the order.` : 'If the goods arrived, please book the receipt. The invoice is matched again every hour.',
      dispute: 'The invoice is on hold. Please agree a credit note with the supplier, or correct the order or receipt.',
      block: 'The invoice is on hold and cannot be matched. Please check it before anything is posted.',
    }[route];
    return {
      invoice: inv.name, status, stage, route, reasons, tolerated: status === 'match' ? tolerated : 0, days,
      to: route === 'chase' && stage === 1 ? s.receivingEmail : owner,
      subject: route === 'chase' ? `Goods not booked in: ${inv.billNo}, ${inv.supplierName}` : `Invoice on hold: ${inv.billNo}, ${inv.supplierName}`,
      head, text: ask ? [`${head}.`, ...reasons.map((r) => `- ${r}`), ask].join('\n') : head,
    };
  });

  const count = (route) => results.filter((r) => r.route === route).length;
  const approvals = results.filter((r) => r.route === 'approve');
  return {
    results, approvals,
    changes: results.filter((r) => !['approve', 'unchanged'].includes(r.route)),
    approvalText: approvals.length ? [`${approvals.length} matched invoice(s) at or above ${s.approvalAmount} ${s.companyCurrency}. Order, receipt and price agree. Post them?`, ...approvals.map((r) => `- ${r.head}`)].join('\n') : '',
    summary: `Invoice matching: ${count('post')} posted, ${count('approve')} sent for approval, ${count('dispute')} disputed, ${count('block')} blocked, ${count('chase')} chased, ${count('quiet')} waiting for goods, ${count('unchanged')} unchanged.`,
  };
};
