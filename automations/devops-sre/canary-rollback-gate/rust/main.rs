//! Judge each canary step against the baseline and roll back a bad one. See ../README.md.
use adesk::{json, round, Kit, Req, Result, Value};
use std::collections::BTreeSet;

const SETTINGS: [(&str, &str, f64); 9] = [("minRequests", "MIN_REQUESTS", 500.0), ("severeMinRequests", "SEVERE_MIN_REQUESTS", 100.0), ("severeMinErrors", "SEVERE_MIN_ERRORS", 20.0),
    ("severeErrorPct", "SEVERE_ERROR_PCT", 5.0), ("maxErrorGapPct", "MAX_ERROR_GAP_PCT", 0.5), ("maxLatencyRatio", "MAX_LATENCY_RATIO", 1.3),
    ("minLatencyGapMs", "MIN_LATENCY_GAP_MS", 100.0), ("maxHolds", "MAX_HOLDS", 3.0), ("retryAfterSeconds", "RETRY_AFTER_SECONDS", 600.0)];
const INSERT: &str = "INSERT INTO canary_checks (release_id, verdict, breach, reasons) VALUES ($1, $2, $3, $4) RETURNING id";
const PAGERDUTY: &str = "https://events.pagerduty.com/v2/enqueue";

fn s(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn n(v: &Value) -> f64 { v.as_f64().unwrap_or(0.0) }
fn list(v: &Value) -> Vec<Value> { v.as_array().cloned().unwrap_or_default() }
/// Whole numbers stay whole in JSON, as in JavaScript.
fn number(x: f64) -> Value { if x.fract() == 0.0 { json!(x as i64) } else { json!(x) } }

fn kube(k: &Kit, request: &Value) -> String {
    let base = k.setting("KUBERNETES_URL", "https://kube.example.com");
    format!("{base}/apis/argoproj.io/v1alpha1/namespaces/{}/rollouts/{}", s(&request["namespace"]), s(&request["rollout"]))
}

// Collect

/// These values go into URLs and PromQL, so only plain names are accepted.
fn checked(body: &Value) -> Option<Value> {
    let plain = |key: &str, min: usize, max: usize, dash: bool| body[key].as_str().is_some_and(|t| (min..=max).contains(&t.len()) && !t.starts_with('-')
        && t.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || (dash && b == b'-')));
    let ok = ["service", "namespace", "rollout"].iter().all(|f| plain(f, 1, 63, true)) && plain("canaryHash", 5, 16, false) && plain("stableHash", 5, 16, false)
        && body["step"].as_u64().is_some() && body["finalStep"].is_boolean();
    ok.then(|| json!({ "service": body["service"], "namespace": body["namespace"], "rollout": body["rollout"], "canaryHash": body["canaryHash"], "stableHash": body["stableHash"], "step": body["step"], "finalStep": body["finalStep"] }))
}

fn build_input(k: &mut Kit) -> Result<Value> {
    let body = k.event("Canary check requested")?;
    let Some(request) = checked(&body) else { k.stop("Rejected: the request is missing a field or has an unsafe value") };
    let now = k.now();
    let url = kube(k, &request);
    let r = k.fetch("Read rollout", "GET", &url, Req { auth: Some("bearer:KUBERNETES_TOKEN"), soft: true, ..Default::default() })?;
    let release = format!("{}/{}/{}/{}", s(&request["namespace"]), s(&request["rollout"]), s(&request["canaryHash"]), request["step"]);
    let rows = k.sql_rows("Read earlier checks", "SELECT verdict, breach FROM canary_checks WHERE release_id = $1 ORDER BY id", &[json!(release)])?;
    let prom = k.setting("PROMETHEUS_URL", "https://prometheus.example.com") + "/api/v1/query";
    let svc = format!("service=\"{}\"", s(&request["service"]));
    let queries = [("Query request counts", format!("sum by (rollouts_pod_template_hash, route) (increase(http_requests_total{{{svc}}}[10m]))")),
        ("Query error counts", format!("sum by (rollouts_pod_template_hash, route) (increase(http_requests_total{{{svc},code=~\"5..\"}}[10m]))")),
        ("Query p99 latency", format!("histogram_quantile(0.99, sum by (rollouts_pod_template_hash, le) (increase(http_request_duration_seconds_bucket{{{svc}}}[10m])))"))];
    let mut replies = vec![];
    for (step, q) in &queries {
        replies.push(k.fetch(step, "GET", &prom, Req { query: &[("query", q)], auth: Some("bearer:PROMETHEUS_TOKEN"), soft: true, ..Default::default() })?);
    }
    let am = k.setting("ALERTMANAGER_URL", "https://alertmanager.example.com") + "/api/v2/alerts";
    let firing = k.fetch("Fetch firing alerts", "GET", &am, Req { query: &[("filter", &svc), ("active", "true"), ("silenced", "false")], auth: Some("bearer:ALERTMANAGER_TOKEN"), soft: true, ..Default::default() })?;

    let bad = replies.iter().position(|x| x["status"] != "success");
    let error = match bad { Some(i) => Some(format!("{} failed", queries[i].0)), None => firing.get("error").map(|_| "Fetch firing alerts failed".to_string()) };
    let result: Vec<Vec<Value>> = replies.iter().map(|x| if bad.is_none() { list(&x["data"]["result"]) } else { vec![] }).collect();
    let (canary, stable) = (s(&request["canaryHash"]), s(&request["stableHash"]));
    let hashed = |x: &Value| x["metric"]["rollouts_pod_template_hash"].as_str().unwrap_or_default().to_string();
    let value = |x: &Value| x["value"][1].as_str().and_then(|t| t.parse::<f64>().ok()).unwrap_or(f64::NAN);
    let get = |i: usize, digest: &str, route: &str| number(round(result[i].iter().find(|x| hashed(x) == digest && x["metric"]["route"] == route).map_or(0.0, value), 0));
    let ms = |digest: &str| { let v = result[2].iter().find(|x| hashed(x) == digest).map_or(f64::NAN, value); if v.is_finite() { number(round(v * 1000.0, 0)) } else { Value::Null } };
    let names: BTreeSet<String> = result[0].iter().filter(|x| hashed(x) == canary || hashed(x) == stable).map(|x| s(&x["metric"]["route"]).to_string()).collect();
    let routes: Vec<Value> = names.iter().map(|name| json!({ "route": name, "canary": { "requests": get(0, canary, name), "errors": get(1, canary, name) },
        "baseline": { "requests": get(0, stable, name), "errors": get(1, stable, name) } })).collect();
    let status = &r["status"];
    let rollout = status["currentPodHash"].as_str().filter(|h| !h.is_empty()).map(|h| json!({ "currentHash": h, "stableHash": s(&status["stableRS"]), "aborted": status["abort"] == true }));
    let alerts: BTreeSet<String> = list(&firing).iter().filter_map(|a| a["labels"]["alertname"].as_str().map(String::from)).collect();
    let history: Vec<Value> = list(&rows).iter().filter(|h| !s(&h["verdict"]).is_empty()).map(|h| json!({ "verdict": h["verdict"], "breach": h["breach"] == true })).collect();
    let mut settings = json!({});
    for (key, env, default) in SETTINGS { settings[key] = k.setting_json(env, number(default))?; }
    Ok(json!({ "now": now, "request": request, "rollout": rollout, "metricsError": error, "routes": routes, "latency": { "canaryMs": ms(canary), "baselineMs": ms(stable) },
        "alerts": alerts, "history": history, "settings": settings }))
}

// Decide

#[derive(Clone, Copy)]
struct Side { requests: f64, errors: f64 }

fn side(v: &Value) -> Side { Side { requests: n(&v["requests"]), errors: n(&v["errors"]) } }
fn rate(x: Side) -> f64 { if x.requests > 0.0 { x.errors / x.requests } else { 0.0 } }
fn pct(x: Side) -> f64 { round(rate(x) * 100.0, 2) }

/// Two-proportion z score: standard errors by which the canary's error rate is above the baseline's.
fn z_score(c: Side, b: Side) -> f64 {
    if !(c.requests > 0.0 && b.requests > 0.0) { return 0.0; }
    let p = (c.errors + b.errors) / (c.requests + b.requests);
    let se = (p * (1.0 - p) * (1.0 / c.requests + 1.0 / b.requests)).sqrt();
    if se > 0.0 { round((rate(c) - rate(b)) / se, 2) } else { 0.0 }
}

fn run(data: Value) -> Result<Value> {
    let (req, cfg, rollout) = (&data["request"], &data["settings"], &data["rollout"]);
    let (routes, history) = (list(&data["routes"]), list(&data["history"]));
    let total = |name: &str| routes.iter().fold(Side { requests: 0.0, errors: 0.0 }, |t, r| { let x = side(&r[name]); Side { requests: t.requests + x.requests, errors: t.errors + x.errors } });
    let (canary, baseline) = (total("canary"), total("baseline"));
    let z = z_score(canary, baseline);
    let stats = json!({ "canaryRequests": number(canary.requests), "canaryErrorPct": number(pct(canary)), "baselineRequests": number(baseline.requests), "baselineErrorPct": number(pct(baseline)), "z": number(z) });
    let answer = |verdict: &str, reasons: Vec<String>, breach: bool, waiting: bool| -> Result<Value> {
        Ok(json!({ "verdict": verdict, "reasons": reasons, "breach": breach, "waiting": waiting,
            "releaseId": format!("{}/{}/{}/{}", s(&req["namespace"]), s(&req["rollout"]), s(&req["canaryHash"]), req["step"]), "stats": stats,
            "retryAfterSeconds": if verdict == "hold" || verdict == "ask" { cfg["retryAfterSeconds"].clone() } else { json!(0) },
            "message": format!("Canary {} step {}: {}. {} Canary {}% errors of {} requests, baseline {}% of {}.", s(&req["service"]), req["step"], verdict.to_uppercase(), reasons.join(" "),
                pct(canary), canary.requests, pct(baseline), baseline.requests) }))
    };
    let one = |text: &str| vec![text.to_string()];

    if !rollout.is_null() && (rollout["aborted"] == true || rollout["currentHash"] != req["canaryHash"] || rollout["stableHash"] == req["canaryHash"]) {
        return answer("stale", one("The rollout was aborted, finished or replaced since this check was requested."), false, false);
    }
    // A canary that is clearly broken goes back at once, without waiting for more traffic or a second look.
    if canary.requests >= n(&cfg["severeMinRequests"]) && canary.errors >= n(&cfg["severeMinErrors"]) && rate(canary) * 100.0 >= n(&cfg["severeErrorPct"]) && rate(canary) >= 3.0 * rate(baseline) {
        return answer("rollback", one("Severe error rate."), true, false);
    }

    let mut breaches = vec![];
    let enough = canary.requests >= n(&cfg["minRequests"]) && baseline.requests >= n(&cfg["minRequests"]);
    if enough && (rate(canary) - rate(baseline)) * 100.0 >= n(&cfg["maxErrorGapPct"]) && z >= 2.58 { breaches.push(format!("Errors are higher than baseline (z {z}).")); }
    for r in &routes {
        // One broken route can hide inside a healthy total. Many routes are tested, so the bar is higher.
        let (c, b) = (side(&r["canary"]), side(&r["baseline"]));
        let z = z_score(c, b);
        if c.requests >= 100.0 && b.requests >= 100.0 && c.errors >= 10.0 && (rate(c) - rate(b)) * 100.0 >= 2.0 && z >= 3.29 {
            breaches.push(format!("Route {} fails {}% against {}% (z {z}).", s(&r["route"]), pct(c), pct(b)));
        }
    }
    if let (true, Some(c), Some(b)) = (enough, data["latency"]["canaryMs"].as_f64(), data["latency"]["baselineMs"].as_f64()) {
        if c >= n(&cfg["maxLatencyRatio"]) * b && c - b >= n(&cfg["minLatencyGapMs"]) { breaches.push(format!("p99 latency is {c} ms against {b} ms.")); }
    }

    let judged: Vec<&Value> = history.iter().filter(|h| !["approved", "declined", "waiting"].contains(&s(&h["verdict"]))).collect();
    if !breaches.is_empty() {
        // Noise rarely repeats. A second breach in a row is acted on.
        if judged.last().is_some_and(|h| h["breach"] == true) {
            breaches.push("Second breach in a row.".into());
            return answer("rollback", breaches, true, false);
        }
        return answer("hold", breaches, true, false);
    }

    let said = |v: &str| history.iter().any(|h| h["verdict"] == v);
    if said("approved") { return answer("promote", one("A person approved this step and no check is failing."), false, false); }
    if said("ask") && !said("declined") { return answer("hold", one("Waiting for a person to decide."), false, true); }

    let mut blockers = vec![];
    if let Some(e) = data["metricsError"].as_str() { blockers.push(format!("Metrics could not be read: {e}.")); }
    if rollout.is_null() { blockers.push("The rollout could not be read.".into()); }
    if data["metricsError"].is_null() && !enough { blockers.push(format!("Not enough traffic yet: {} requests are needed on each side.", cfg["minRequests"])); }
    if rate(baseline) * 100.0 >= n(&cfg["severeErrorPct"]) { blockers.push("The baseline is failing too, so this is not a fair comparison.".into()); }
    let alerts: Vec<String> = list(&data["alerts"]).iter().map(|a| s(a).to_string()).collect();
    if !alerts.is_empty() { blockers.push(format!("Alerts are firing: {}.", alerts.join(", "))); }
    if !blockers.is_empty() {
        let holds = judged.iter().rev().take_while(|h| h["verdict"] == "hold").count();
        if holds as f64 >= n(&cfg["maxHolds"]) {
            blockers.push(format!("Held {holds} times already."));
            return answer("ask", blockers, false, false);
        }
        return answer("hold", blockers, false, false);
    }
    if req["finalStep"] == true { return answer("ask", one("All checks pass. This is the last step before full traffic."), false, false); }
    answer("promote", one("All checks pass."), false, false)
}

// Act

fn abort(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let req = &input["request"];
    let url = kube(k, req) + "/status";
    let sent = k.send("Abort rollout", "PATCH", &url, Req { headers: &[("content-type", "application/merge-patch+json")], body: Some(json!({ "status": { "abort": true } })), auth: Some("bearer:KUBERNETES_TOKEN"), ..Default::default() });
    if sent.map_or(true, |r| r.get("error").is_some()) {
        let mut body = json!({ "event_action": "trigger", "dedup_key": format!("canary:{}", s(&out["releaseId"])), "payload": {
            "summary": format!("Canary abort failed: {}", s(&req["service"])), "source": req["rollout"], "severity": "critical", "custom_details": { "verdict": out["message"] } } });
        if k.live { body["routing_key"] = json!(std::env::var("PAGERDUTY_ROUTING_KEY")?); }
        k.send("Page: abort failed", "POST", PAGERDUTY, Req { body: Some(body), ..Default::default() })?;
        return Ok(());
    }
    let channel = k.setting("SLACK_CHANNEL", "#releases");
    k.slack("Report rollback", &channel, &format!("{} The rollout is aborted.", s(&out["message"])))?;
    let jira = k.setting("JIRA_URL", "https://example.atlassian.net") + "/rest/api/2/issue";
    let body = json!({ "fields": { "project": { "id": k.setting("JIRA_PROJECT_ID", "10000") }, "issuetype": { "id": k.setting("JIRA_ISSUE_TYPE_ID", "10001") },
        "summary": format!("Canary rolled back: {} {}", s(&req["service"]), s(&req["canaryHash"])), "description": out["message"] } });
    k.send("Open follow-up ticket", "POST", &jira, Req { body: Some(body), auth: Some("basic:JIRA_EMAIL:JIRA_API_TOKEN"), ..Default::default() })?;
    Ok(())
}

fn record(k: &mut Kit, step: &str, out: &Value, verdict: &str, breach: bool) -> Result<()> {
    let reasons = list(&out["reasons"]).iter().map(|r| s(r).to_string()).collect::<Vec<_>>().join(" ");
    k.sql_write(step, INSERT, &[out["releaseId"].clone(), json!(verdict), json!(breach), json!(reasons)])?;
    Ok(())
}

fn act(k: &mut Kit, input: &Value, out: &Value) -> Result<()> {
    let channel = k.setting("SLACK_CHANNEL", "#releases");
    let verdict = s(&out["verdict"]);
    record(k, "Record check", out, if out["waiting"] == true { "waiting" } else { verdict }, out["breach"] == true)?;
    match verdict {
        "hold" if out["breach"] == true => { k.slack("Warn release channel", &channel, s(&out["message"]))?; }
        "ask" => {
            if k.approval("Ask release owner", &channel, &format!("{}\n\nContinue the rollout? Declining aborts it.", s(&out["message"])))? {
                record(k, "Record approval", out, "approved", false)?;
            } else {
                record(k, "Record decline", out, "declined", false)?;
                abort(k, input, out)?;
            }
        }
        "rollback" => abort(k, input, out)?,
        _ => {}
    }
    Ok(())
}

adesk::automation!(build_input, run, act);
