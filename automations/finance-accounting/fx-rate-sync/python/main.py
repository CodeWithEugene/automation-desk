"""Exchange rates into QuickBooks for every calendar day. See ../README.md."""
import sys
from datetime import date, timedelta
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "_shared/kit/python"))
from adesk import main, num, rnd

QBO_AUTH = "bearer:QUICKBOOKS_ACCESS_TOKEN"
CLOSING_COLUMNS = ["asOf", "currency", "rate", "publishedOn", "provider"]


def add(day, n): return (date.fromisoformat(day) + timedelta(days=n)).isoformat()
def pct(n): return f"{rnd(n, 1):.1f}%"
def company(k): return "https://quickbooks.api.intuit.com/v3/company/" + k.setting("QUICKBOOKS_COMPANY_ID", "YOUR_COMPANY_ID")
def sheet(k): return k.setting("SHEET_ID", "YOUR_SHEET_ID")


# Collect

def plan(k, today):
    """One window per currency: from the day after the last synced rate, but never inside closed books."""
    policy = k.sheet_rows("Read currency policy", sheet(k), "Currencies")
    prefs = k.fetch("Read QuickBooks preferences", "GET", company(k) + "/preferences", auth=QBO_AUTH)["Preferences"]
    synced = {r["currency"]: r for r in k.sql_rows("Read last synced rates", "SELECT DISTINCT ON (currency) currency, as_of::text AS as_of, rate::float8 AS rate FROM fx_rates ORDER BY currency, as_of DESC") if r.get("currency")}
    answers = {r["currency"]: r for r in k.sql_rows("Read earlier answers", "SELECT DISTINCT ON (currency) currency, published_on::text AS published_on, decision FROM fx_reviews ORDER BY currency, published_on DESC") if r.get("currency")}
    home, closed = prefs["CurrencyPrefs"]["HomeCurrency"]["value"], prefs["AccountingInfoPrefs"].get("BookCloseDate")
    currencies = []
    for c in policy:
        if not c["code"] or c["code"] == home: continue
        last, answer = synced.get(c["code"]), answers.get(c["code"])
        start = max(add(last["as_of"], 1) if last else today, add(closed, 1) if closed else "", add(today, -k.setting("BACKFILL_DAYS", 31)))
        if start > today: continue
        currencies.append({"code": c["code"], "provider": c["provider"], "maxMovePct": float(c["maxMovePct"]), "pegRate": float(c["pegRate"]) if c["pegRate"] else None, "from": start,
                           "lastRate": last["rate"] if last else None, "answer": {"publishedOn": answer["published_on"], "decision": answer["decision"]} if answer else None})
    reason = "Multicurrency is off in QuickBooks" if prefs["CurrencyPrefs"].get("MultiCurrencyEnabled") is not True else "" if currencies else "Every currency is up to date"
    return home, currencies, reason


def published_rates(rows, currency):
    """Only the bank named in the policy, under the date that bank gave. A date can appear again on later rows."""
    by_date = {p["date"]: p["rate"] for r in rows if r["quote"] == currency["code"] for p in r["providers"] if p["key"] == currency["provider"]}
    return [{"date": d, "rate": by_date[d]} for d in sorted(by_date)]


def build_input(k):
    now = k.now()
    today, lookback = now[:10], k.setting("LOOKBACK_DAYS", 10)
    home, currencies, reason = plan(k, today)
    if reason:
        k.sql_write("Log idle run", "INSERT INTO fx_runs (ran_at, written, note) VALUES ($1::timestamptz, 0, $2) RETURNING id", [now, reason])
        k.stop(reason)
    rows = k.fetch("Fetch central bank rates", "GET", "https://api.frankfurter.dev/v2/rates", query={
        "base": home, "quotes": ",".join(c["code"] for c in currencies), "providers": ",".join(dict.fromkeys(c["provider"] for c in currencies)), "expand": "providers",
        "from": add(today, -lookback - k.setting("BACKFILL_DAYS", 31)), "to": today})
    second = k.fetch("Fetch second source", "GET", f"https://open.er-api.com/v6/latest/{home}", soft=True)
    for c in currencies:
        c["published"] = published_rates(rows, c)
        c["secondRate"] = second["rates"].get(c["code"]) if second.get("result") == "success" else None
    return {"now": now, "today": today, "homeCurrency": home, "currencies": currencies, "settings": {
        "lookbackDays": lookback, "maxAgeDays": k.setting("MAX_AGE_DAYS", 4), "maxSourceGapPct": k.setting("MAX_SOURCE_GAP_PCT", 1), "maxPegDriftPct": k.setting("MAX_PEG_DRIFT_PCT", 0.5)}}


# Decide

def inspect(c, today, cfg):
    """(problem, rows, reasons, publication date). QuickBooks wants home currency per 1 foreign unit, so the published quote is inverted."""
    fail = lambda text: (text, [], [], None)
    published = sorted((p for p in c["published"] if p["rate"] > 0 and p["date"] <= today), key=lambda p: p["date"])
    if not published: return fail(f"{c['provider']} has no rate in the last {cfg['lookbackDays']} days")
    rows, day = [], c["from"]
    while day <= today:
        p = next((x for x in reversed(published) if x["date"] <= day), None)
        if not p: return fail(f"{c['provider']} has no rate on or before {day}")
        age = (date.fromisoformat(day) - date.fromisoformat(p["date"])).days
        if age > cfg["maxAgeDays"]: return fail(f"the last {c['provider']} rate is from {p['date']}, {age} days before {day} (limit {cfg['maxAgeDays']})")
        rows.append({"asOf": day, "currency": c["code"], "rate": rnd(1 / p["rate"], 8), "publishedOn": p["date"], "provider": c["provider"], "monthEnd": add(day, 1)[8:] == "01"})
        day = add(day, 1)

    reasons, before = [], c["lastRate"]
    for r in rows:
        if before:
            # Near 1 a flipped quote cannot be told from a normal one, so only the movement limit applies there.
            if abs(r["rate"] * before - 1) < 0.05 and abs(r["rate"] / before - 1) > 0.25: return fail(f"the rate for {r['asOf']} looks inverted ({r['rate']:.8f} after {before:.8f})")
            move = abs(r["rate"] / before - 1) * 100
            if rnd(move, 1) > c["maxMovePct"]: reasons.append(f"moved {pct(move)} on {r['asOf']} (limit {pct(c['maxMovePct'])})")
        before = r["rate"]
    latest = published[-1]
    if c["pegRate"]:
        drift = abs(latest["rate"] / c["pegRate"] - 1) * 100
        if rnd(drift, 1) > cfg["maxPegDriftPct"]: reasons.append(f"is {pct(drift)} away from its peg of {num(c['pegRate'])} (limit {pct(cfg['maxPegDriftPct'])})")
    if not c["secondRate"]: reasons.append("has no second source to compare with")
    else:
        gap = abs(latest["rate"] / c["secondRate"] - 1) * 100
        if rnd(gap, 1) > cfg["maxSourceGapPct"]: reasons.append(f"differs {pct(gap)} from the second source (limit {pct(cfg['maxSourceGapPct'])})")
    return None, rows, reasons, latest["date"]


def run(data):
    home, ready, review, blocked, waiting, lines = data["homeCurrency"], [], [], [], [], []
    for c in data["currencies"]:
        problem, rows, reasons, published_on = inspect(c, data["today"], data["settings"])
        if problem:
            blocked.append({"currency": c["code"], "problem": problem})
            continue
        last = rows[-1]
        answer = c["answer"]["decision"] if c["answer"] and c["answer"]["publishedOn"] == published_on else None
        if reasons and answer != "approved":
            if answer: waiting.append(c["code"])  # asked already, or refused: wait for a new publication
            else: review.append({"currency": c["code"], "publishedOn": published_on, "rate": last["rate"], "reasons": "; ".join(reasons)})
            continue
        ready += rows
        lines.append(f"{c['code']}: {last['rate']:.8f} {home}, {len(rows)} day(s) to {last['asOf']}, {c['provider']} rate of {last['publishedOn']}{' (approved by a person)' if reasons else ''}")
    held = "\n".join(f"- {r['currency']} at {r['rate']:.8f} {home}, published {r['publishedOn']}: {r['reasons']}" for r in review)
    bad = "\n".join(f"- {b['currency']}: {b['problem']}" for b in blocked)
    return {
        "ready": ready, "review": review, "blocked": blocked, "waiting": waiting, "closing": [r for r in ready if r["monthEnd"]],
        "readyText": f"Exchange rates sent to QuickBooks ({home} per 1 unit)\n" + "\n".join(lines),
        "reviewText": f"These exchange rates are held:\n{held}\n\nUse them in QuickBooks?",
        "blockedText": f"Exchange rates that could not be used:\n{bad}\nQuickBooks keeps its own rate for these days until this is fixed.",
    }


# Act

def write_rates(k, data, out):
    for i, r in enumerate(out["ready"]):
        # QuickBooks refuses an update without the current SyncToken.
        current = k.fetch("Read QuickBooks rate", "GET", company(k) + "/exchangerate", query={"sourcecurrencycode": r["currency"], "asofdate": r["asOf"]}, auth=QBO_AUTH, item=i)["ExchangeRate"]
        if current["AsOfDate"] == r["asOf"] and abs(current["Rate"] - r["rate"]) < 1e-8: continue
        k.send("Update QuickBooks rate", "POST", company(k) + "/exchangerate", {
            "SyncToken": current["SyncToken"], "AsOfDate": r["asOf"], "SourceCurrencyCode": r["currency"], "TargetCurrencyCode": data["homeCurrency"], "Rate": r["rate"]}, auth=QBO_AUTH)
    # Written last. After a crash the same days are done again.
    k.sql_write("Remember synced rates", """INSERT INTO fx_rates (currency, as_of, rate, published_on, provider)
        SELECT currency, "asOf", rate, "publishedOn", provider FROM jsonb_to_recordset($1::jsonb) AS r(currency text, "asOf" date, rate numeric, "publishedOn" date, provider text)
        ON CONFLICT (currency, as_of) DO UPDATE SET rate = EXCLUDED.rate, published_on = EXCLUDED.published_on, provider = EXCLUDED.provider
        RETURNING currency""", [out["ready"]])
    k.slack("Tell finance", k.setting("FINANCE_CHANNEL", "#finance"), out["readyText"])
    k.sql_write("Log this run", "INSERT INTO fx_runs (ran_at, written, note) VALUES ($1::timestamptz, $2, $3) RETURNING id", [data["now"], len(out["ready"]), "Rates written"])
    k.sheet_append("Append closing rates", sheet(k), "Closing rates", CLOSING_COLUMNS, out["closing"])


def raise_problems(k, data, out):
    """One warning per currency and day, however often the job runs."""
    fresh = [r["currency"] for r in k.sql_write("Claim new problems", """INSERT INTO fx_problems (currency, day, problem)
        SELECT currency, $2::date, problem FROM jsonb_to_recordset($1::jsonb) AS r(currency text, problem text)
        ON CONFLICT (currency, day) DO NOTHING RETURNING currency""", [out["blocked"], data["today"]]) if r.get("currency")]
    if not fresh: return
    k.slack("Warn finance", k.setting("FINANCE_CHANNEL", "#finance"), f":warning: {out['blockedText']}")
    k.send("Open rate issue", "POST", k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue", auth="basic:JIRA_EMAIL:JIRA_API_TOKEN", body={"fields": {
        "project": {"id": k.setting("JIRA_PROJECT_ID", "10000")}, "issuetype": {"id": k.setting("JIRA_ISSUE_TYPE_ID", "10001")},
        "summary": f"Exchange rate missing or wrong: {', '.join(fresh)}", "description": out["blockedText"]}})


def ask(k, out):
    # A live run stops at the question, so it is recorded together with the answer. n8n records it first and then waits.
    yes = k.approval("Ask the controller", k.setting("FINANCE_CHANNEL", "#finance"), out["reviewText"])
    k.sql_write("Record the question", """INSERT INTO fx_reviews (currency, published_on, rate, reasons, decision)
        SELECT currency, "publishedOn", rate, reasons, 'asked' FROM jsonb_to_recordset($1::jsonb) AS r(currency text, "publishedOn" date, rate numeric, reasons text)
        ON CONFLICT (currency, published_on) DO NOTHING RETURNING currency""", [out["review"]])
    k.sql_write("Save the answer", """UPDATE fx_reviews f SET decision = $2, decided_at = now()
        FROM jsonb_to_recordset($1::jsonb) AS r(currency text, "publishedOn" date)
        WHERE f.currency = r.currency AND f.published_on = r."publishedOn" RETURNING f.currency""", [out["review"], "approved" if yes else "rejected"])


def act(k, data, out):
    if out["ready"]: write_rates(k, data, out)
    if out["blocked"]: raise_problems(k, data, out)
    if out["review"]: ask(k, out)  # last, because the live run stops here until somebody answers


if __name__ == "__main__":
    main(build_input, run, act)
