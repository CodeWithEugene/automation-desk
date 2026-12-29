//! Shared runtime for the Rust automations. Mirrors kit/python/adesk.py.
//!
//! Default mode replays fixtures.json and prints what would be sent. Nothing leaves the machine without --live.
use base64::Engine;
use std::io::{Read, Write};
use std::{env, fs, process, thread, time::Duration};

pub use chrono;
pub use serde::{Deserialize, Serialize};
pub use serde_json::{json, Map, Value};

pub type Error = Box<dyn std::error::Error>;
pub type Result<T> = std::result::Result<T, Error>;

pub struct Kit {
    pub live: bool,
    dump: bool,
    event: Option<String>,
    approved: Vec<String>,
    rejected: Vec<String>,
    cases: Value,
    fixtures: Value,
    fetched: Vec<String>,
    sent: Vec<Value>,
    calls: Vec<Value>,
}

/// Optional parts of an HTTP request. `auth` is "bearer:ENV", "header:Name:ENV" or "basic:USER_ENV:PASSWORD_ENV".
#[derive(Default)]
pub struct Req<'a> {
    pub headers: &'a [(&'a str, &'a str)],
    pub query: &'a [(&'a str, &'a str)],
    pub body: Option<Value>,
    pub auth: Option<&'a str>,
    /// Position of the record when a step makes one call per record; its fixture is then a list with one answer each.
    pub item: Option<usize>,
    /// A failed read gives {"error": reason} instead of ending the run, like onError: continue in n8n.
    pub soft: bool,
}

fn secret(name: &str) -> Result<String> {
    env::var(name).ok().filter(|v| !v.is_empty()).ok_or_else(|| format!("Set the environment variable {name}").into())
}

/// Percent-encode one URL path segment or query value.
pub fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Round half up at `digits` decimals, the same way as JavaScript's Math.round.
pub fn round(n: f64, digits: i32) -> f64 {
    let f = 10f64.powi(digits);
    ((n + f64::EPSILON) * f + 0.5).floor() / f
}

fn read_input(path: &str) -> Result<Value> {
    let mut text = String::new();
    if path == "-" { std::io::stdin().read_to_string(&mut text)?; } else { text = fs::read_to_string(path)?; }
    Ok(serde_json::from_str(&text)?)
}

fn with_query(url: &str, query: &[(&str, &str)]) -> String {
    let mut full = url.to_string();
    for (i, (k, v)) in query.iter().enumerate() {
        full += if i == 0 && !url.contains('?') { "?" } else { "&" };
        full += &format!("{}={}", encode(k), encode(v));
    }
    full
}

fn http(method: &str, url: &str, req: &Req, read: bool) -> Result<Value> {
    let local = ["http://localhost", "http://127.0.0.1"].iter().any(|p| url.strip_prefix(p).is_some_and(|r| r.is_empty() || r.starts_with([':', '/'])));
    if !url.starts_with("https://") && !local { return Err(format!("Refusing a non-HTTPS URL: {url}").into()); }
    let full = with_query(url, req.query);
    let read = read || method == "GET";
    let mut headers = vec![("accept".to_string(), "application/json".to_string()), ("user-agent".into(), "automation-desk".into())];
    headers.extend(req.headers.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    if let Some(auth) = req.auth {
        headers.push(match auth.split(':').collect::<Vec<_>>()[..] {
            ["bearer", e] => ("authorization".into(), format!("Bearer {}", secret(e)?)),
            ["header", name, e] => (name.into(), secret(e)?),
            ["basic", u, p] => ("authorization".into(), format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", secret(u)?, secret(p)?)))),
            _ => return Err(format!("Unknown auth {auth}").into()),
        });
    }
    let form = req.headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("content-type") && *v == "application/x-www-form-urlencoded");
    if req.body.is_some() && !req.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) { headers.push(("content-type".into(), "application/json".into())); }
    // Requests that carry a credential never follow a redirect, so the credential cannot leak to another host.
    let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).max_redirects(if req.auth.is_some() { 0 } else { 10 })
        .timeout_global(Some(Duration::from_secs(30))).build().into();
    for attempt in 0..3 {
        let mut r = ureq::http::Request::builder().method(method).uri(&full);
        for (k, v) in &headers { r = r.header(k, v); }
        let body = match &req.body {
            Some(Value::Object(m)) if form => m.iter().map(|(k, v)| format!("{}={}", encode(k), encode(&v.as_str().map(String::from).unwrap_or_else(|| v.to_string())))).collect::<Vec<_>>().join("&"),
            Some(v) => v.to_string(),
            None => String::new(),
        };
        let result = if req.body.is_some() { agent.run(r.body(body)?) } else { agent.run(r.body(())?) };
        match result {
            Ok(mut res) => {
                let (code, text) = (res.status().as_u16(), res.body_mut().read_to_string()?);
                if (200..300).contains(&code) {
                    return Ok(if text.is_empty() { json!({}) } else { serde_json::from_str(&text).unwrap_or_else(|_| json!({ "data": text })) });
                }
                // Only a rate limit proves a write was not applied, so other write failures are not repeated.
                if attempt == 2 || !(code == 429 || (read && code >= 500)) {
                    return Err(format!("{method} {url} returned {code}: {}", text.chars().take(300).collect::<String>()).into());
                }
            }
            Err(e) if attempt == 2 || !read => return Err(e.into()),
            Err(_) => {}
        }
        thread::sleep(Duration::from_secs(1 << attempt));
    }
    unreachable!()
}

fn psql(sql: &str, params: &[Value]) -> Result<Value> {
    let (mut script, mut sql) = (String::new(), sql.trim().trim_end_matches(';').to_string());
    let mut cmd = process::Command::new("psql");
    cmd.args([&secret("DATABASE_URL")?, "-XqAt", "-v", "ON_ERROR_STOP=1"]).env("PGCONNECT_TIMEOUT", "10");
    for (i, v) in params.iter().enumerate().rev() {
        let n = i + 1;
        script += &format!("\\getenv p{n} ADESK_P{n}\n");
        cmd.env(format!("ADESK_P{n}"), v.as_str().map(String::from).unwrap_or_else(|| v.to_string()));
        sql = sql.replace(&format!("${n}"), &format!(":'p{n}'"));
    }
    script += &format!("WITH t AS ({sql}) SELECT coalesce(json_agg(t), '[]'::json) FROM t;\n");
    let mut child = cmd.stdin(process::Stdio::piped()).stdout(process::Stdio::piped()).stderr(process::Stdio::piped()).spawn()?;
    child.stdin.take().ok_or("psql has no stdin")?.write_all(script.as_bytes())?;
    let out = child.wait_with_output()?;
    if !out.status.success() { return Err(String::from_utf8_lossy(&out.stderr).trim().into()); }
    Ok(serde_json::from_slice(&out.stdout)?)
}

#[cfg(feature = "claude")]
fn ask_claude(system: &str, prompt: &str, schema: Value) -> Result<Value> {
    use anthropic::types::beta::messages::{BetaFallbacksParam, BetaMessageParam, MessageCreateParams};
    let model = env::var("CLAUDE_MODEL").unwrap_or_else(|_| "claude-opus-5-6".into());
    let config: anthropic::types::beta::messages::BetaOutputConfig = serde_json::from_value(json!({ "effort": "medium", "format": { "type": "json_schema", "schema": schema } }))?;
    let params = MessageCreateParams::new(model.as_str(), [BetaMessageParam::user(prompt)], 16000)
        .system(system).output_config(config)
        .add_beta("server-side-fallback-2026-07-01").fallbacks(BetaFallbacksParam::Default);
    let client = anthropic::Client::from_env()?;
    let message = tokio::runtime::Runtime::new()?.block_on(async { client.beta().messages().create(params).await })?;
    let message = serde_json::to_value(&message)?;
    if message["stop_reason"] != "end_turn" { return Err(format!("Claude stopped with {}", message["stop_reason"]).into()); }
    let mut text = String::new();
    for block in message["content"].as_array().into_iter().flatten() {
        match block["type"].as_str() {
            Some("fallback") => text.clear(), // another model took over, so drop the first one's partial answer
            Some("text") => text += block["text"].as_str().unwrap_or_default(),
            _ => {}
        }
    }
    Ok(serde_json::from_str(&text)?)
}

#[cfg(not(feature = "claude"))]
fn ask_claude(_: &str, _: &str, _: Value) -> Result<Value> {
    Err("Live Claude calls need: cargo run --manifest-path automations/_shared/Cargo.toml --features claude ...".into())
}

impl Kit {
    fn recorded(&mut self, step: &str) -> Result<Value> {
        self.fetched.push(step.into());
        self.fixtures.get(step).cloned().ok_or_else(|| format!("fixtures.json has no \"{step}\"").into())
    }
    fn recorded_item(&mut self, step: &str, item: Option<usize>) -> Result<Value> {
        let all = self.recorded(step)?;
        Ok(match item { Some(i) => all.get(i).cloned().ok_or_else(|| format!("fixtures.json has no answer {i} for \"{step}\""))?, None => all })
    }
    fn acknowledged(&self, step: &str, default: Value) -> Value { self.fixtures.get(step).cloned().unwrap_or(default) }

    /// ISO time. The recorded sample time when not live.
    pub fn now(&self) -> String {
        if self.live { return chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S.000Z").to_string(); }
        self.cases[0]["input"]["now"].as_str().unwrap_or_default().into()
    }
    /// Text configuration from an environment variable when live.
    pub fn setting(&self, name: &str, default: &str) -> String {
        if self.live { env::var(name).unwrap_or_else(|_| default.into()) } else { default.into() }
    }
    /// Non-text configuration: the environment variable holds JSON.
    pub fn setting_json(&self, name: &str, default: Value) -> Result<Value> {
        match env::var(name) { Ok(v) if self.live => Ok(serde_json::from_str(&v)?), _ => Ok(default) }
    }
    /// The payload that started this run: a webhook body, a form or a message.
    pub fn event(&mut self, step: &str) -> Result<Value> {
        if !self.live { return self.recorded(step); }
        read_input(self.event.as_deref().ok_or("This automation is event driven. Pass --event FILE, or --event - for stdin")?)
    }
    /// Read from an API. Returns parsed JSON, or {"data": text} when the response is not JSON.
    pub fn fetch(&mut self, step: &str, method: &str, url: &str, req: Req) -> Result<Value> {
        self.calls.push(json!({ "step": step, "method": method, "url": with_query(url, req.query), "body": req.body }));
        if !self.live { return self.recorded_item(step, req.item); }
        match http(method, url, &req, true) {
            Err(e) if req.soft => { eprintln!("{step}: {e}"); Ok(json!({ "error": e.to_string().chars().take(300).collect::<String>() })) }
            r => r,
        }
    }
    /// Change something through an API. In sample mode the request is only recorded.
    pub fn send(&mut self, step: &str, method: &str, url: &str, req: Req) -> Result<Value> {
        self.sent.push(json!({ "step": step, "method": method, "url": url, "body": req.body }));
        if self.live { http(method, url, &req, false) } else { Ok(self.acknowledged(step, json!({ "ok": true }))) }
    }
    pub fn slack(&mut self, step: &str, channel: &str, text: &str) -> Result<Value> {
        let r = self.send(step, "POST", "https://slack.com/api/chat.postMessage", Req { body: Some(json!({ "channel": channel, "text": text })), auth: Some("bearer:SLACK_BOT_TOKEN"), ..Default::default() })?;
        if self.live && r["ok"] != true { return Err(format!("Slack: {}", r["error"]).into()); }
        Ok(r)
    }
    pub fn gmail(&mut self, step: &str, to: &str, subject: &str, text: &str) -> Result<Value> {
        self.sent.push(json!({ "step": step, "method": "GMAIL", "url": to, "body": { "subject": subject, "text": text } }));
        if !self.live { return Ok(self.acknowledged(step, json!({ "ok": true }))); }
        if to.contains(['\r', '\n']) || subject.contains(['\r', '\n']) { return Err("Line break in an email header".into()); }
        let b64 = |s: &str| base64::engine::general_purpose::STANDARD.encode(s);
        let mime = format!("To: {to}\r\nSubject: =?UTF-8?B?{}?=\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{}", b64(subject), b64(text));
        let raw = base64::engine::general_purpose::URL_SAFE.encode(mime);
        http("POST", "https://gmail.googleapis.com/gmail/v1/users/me/messages/send", &Req { body: Some(json!({ "raw": raw })), auth: Some("bearer:GOOGLE_ACCESS_TOKEN"), ..Default::default() }, false)
    }
    fn sheet(id: &str, tab: &str) -> String { format!("https://sheets.googleapis.com/v4/spreadsheets/{id}/values/{}", encode(tab)) }

    /// Rows of a tab as objects keyed by the header row. Live values arrive as numbers or strings.
    pub fn sheet_rows(&mut self, step: &str, id: &str, tab: &str) -> Result<Value> {
        if !self.live { return self.recorded(step); }
        let r = http("GET", &Self::sheet(id, tab), &Req { query: &[("valueRenderOption", "UNFORMATTED_VALUE")], auth: Some("bearer:GOOGLE_ACCESS_TOKEN"), ..Default::default() }, true)?;
        let rows = r["values"].as_array().cloned().unwrap_or_default();
        let Some(head) = rows.first() else { return Ok(json!([])) };
        let names: Vec<&str> = head.as_array().into_iter().flatten().map(|h| h.as_str().unwrap_or_default()).collect();
        Ok(rows[1..].iter().map(|r| Value::Object(names.iter().enumerate().map(|(i, n)| (n.to_string(), r.get(i).cloned().unwrap_or(json!("")))).collect())).collect())
    }
    /// Append rows. `columns` fixes the cell order and must match the tab's header row.
    pub fn sheet_append(&mut self, step: &str, id: &str, tab: &str, columns: &[&str], rows: &[Value]) -> Result<Value> {
        if rows.is_empty() { return Ok(json!({})); }
        let values: Vec<Vec<Value>> = rows.iter().map(|r| columns.iter().map(|c| if r[*c].is_null() { json!("") } else { r[*c].clone() }).collect()).collect();
        let r = self.send(step, "POST", &(Self::sheet(id, tab) + ":append?valueInputOption=RAW"), Req { body: Some(json!({ "values": values })), auth: Some("bearer:GOOGLE_ACCESS_TOKEN"), ..Default::default() })?;
        let filled = |r: &Value| columns.iter().filter(|c| !r[**c].is_null() && r[**c] != "").map(|c| (c.to_string(), r[*c].clone())).collect::<Map<_, _>>();
        if let Some(last) = self.sent.last_mut() { last["rows"] = rows.iter().map(filled).collect(); }
        Ok(r)
    }
    /// Read from Postgres through psql. Values go in $1, $2 and are quoted by psql.
    pub fn sql_rows(&mut self, step: &str, sql: &str, params: &[Value]) -> Result<Value> {
        if self.live { psql(sql, params) } else { self.recorded(step) }
    }
    /// Write to Postgres. The statement must end with RETURNING.
    pub fn sql_write(&mut self, step: &str, sql: &str, params: &[Value]) -> Result<Value> {
        self.sent.push(json!({ "step": step, "method": "SQL", "url": sql.split_whitespace().collect::<Vec<_>>().join(" "), "body": params }));
        if self.live { psql(sql, params) } else { Ok(self.acknowledged(step, json!([]))) }
    }
    /// Ask Claude for JSON that matches `schema`. A refusal, a cut-off answer or an API failure gives {"error": reason}.
    pub fn claude(&mut self, step: &str, system: &str, prompt: &str, schema: Value, item: Option<usize>) -> Result<Value> {
        self.calls.push(json!({ "step": step, "system": system, "prompt": prompt, "schema": schema }));
        if !self.live { return self.recorded_item(step, item); }
        Ok(ask_claude(system, prompt, schema).unwrap_or_else(|e| {
            eprintln!("{step}: {e}");
            json!({ "error": e.to_string().chars().take(300).collect::<String>() })
        }))
    }
    /// Ask a person. No answer counts as no. Live, this posts to Slack and stops the run; repeat it with --approve STEP or --reject STEP.
    pub fn approval(&mut self, step: &str, channel: &str, text: &str) -> Result<bool> {
        if !self.live { return Ok(self.recorded(step)?["data"]["approved"] == true); }
        if self.approved.iter().any(|s| s == step) { return Ok(true); }
        if self.rejected.iter().any(|s| s == step) { return Ok(false); }
        self.slack(step, channel, &format!("{text}\nRerun with --approve \"{step}\" or --reject \"{step}\""))?;
        self.stop(&format!("Waiting for a decision on \"{step}\""))
    }
    /// End the run early without an error, for example because the work is already done.
    pub fn stop(&self, reason: &str) -> ! {
        if self.dump { println!("{}", json!({ "fetched": self.fetched, "sent": self.sent, "calls": self.calls })); } else { eprintln!("{reason}"); }
        process::exit(0)
    }
}

type Build = fn(&mut Kit) -> Result<Value>;
type Run = fn(Value) -> Result<Value>;
type Act = fn(&mut Kit, &Value, &Value) -> Result<()>;

pub fn start(cases: &str, fixtures: &str, build: Build, run: Run, act: Act) -> Result<()> {
    let mut k = Kit { live: false, dump: false, calls: vec![], event: None, approved: vec![], rejected: vec![], cases: serde_json::from_str(cases)?, fixtures: serde_json::from_str(fixtures)?, fetched: vec![], sent: vec![] };
    let mut args = env::args().skip(1);
    while let Some(a) = args.next() {
        let mut value = || args.next().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--live" => k.live = true,
            "--dump" => k.dump = true,
            "--fixtures" => k.fixtures = read_input(&value()?)?,
            "--event" => k.event = Some(value()?),
            "--approve" => k.approved.push(value()?),
            "--reject" => k.rejected.push(value()?),
            "--run" => { println!("{:#}", run(read_input(&value()?)?)?); return Ok(()); }
            _ => return Err("Options: --live | --event FILE | --approve STEP | --reject STEP | --run FILE. Replays recorded data unless --live is given.".into()),
        }
    }
    let data = build(&mut k)?;
    let out = run(data.clone())?;
    act(&mut k, &data, &out)?;
    if k.dump {
        let results = k.cases.as_array().into_iter().flatten().map(|c| run(c["input"].clone())).collect::<Result<Vec<_>>>()?;
        println!("{}", json!({ "cases": results, "input": data, "fetched": k.fetched, "sent": k.sent, "calls": k.calls }));
        return Ok(());
    }
    println!("{out:#}");
    eprintln!("\n{} {} request(s):", if k.live { "Sent" } else { "Would send" }, k.sent.len());
    for s in &k.sent { eprintln!("  {}: {} {}", s["step"].as_str().unwrap_or(""), s["method"].as_str().unwrap_or(""), s["url"].as_str().unwrap_or("")); }
    Ok(())
}

/// Defines main() from the three stages of an automation.
#[macro_export]
macro_rules! automation {
    ($build:expr, $run:expr, $act:expr) => {
        fn main() -> $crate::Result<()> { $crate::start(include_str!("../cases.json"), include_str!("../fixtures.json"), $build, $run, $act) }
    };
}
