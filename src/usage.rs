use serde_json::json;
use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

use serde_json::Value;

/// How often the numbers are read without a key press.
const EVERY: Duration = Duration::from_secs(180);
/// Key presses closer together than this do not ask again (CODEX_USAGE_MIN_GAP_SECS
/// changes it, for the tests).
fn min_gap() -> Duration {
    Duration::from_secs(
        std::env::var("CODEX_USAGE_MIN_GAP_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(20),
    )
}

/// One limit: how much of it is used and when it starts over.
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    /// 0..100 (can pass 100 when over the limit)
    pub percent: f64,
    /// Unix seconds, if the server said
    pub resets_at: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Usage {
    pub session: Option<Window>,
    pub weekly: Option<Window>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    NoLogin,
    MissingCli,
    /// The server turned the token down
    Rejected,
    /// No answer, or an answer we could not read
    Offline(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// The last numbers read, and when (unix seconds)
    pub usage: Option<Usage>,
    pub read_at: Option<i64>,
    /// Why the last read failed (the old numbers stay)
    pub problem: Option<Problem>,
    /// false until the first read finished
    pub done: bool,
    /// "plus", "pro"… from the login
    pub plan: Option<String>,
}

pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
/// Time left as the keys show it: "38m", "4h 21m", "5d 14h".
pub fn short_duration(secs: i64) -> String {
    let m = (secs.max(0) + 59) / 60; // round up: "0m" only when it is over
    if m >= 1440 {
        format!("{}d {}h", m / 1440, m % 1440 / 60)
    } else if m >= 60 {
        format!("{}h {}m", m / 60, m % 60)
    } else {
        format!("{m}m")
    }
}

type Reading = Result<(Usage, Option<String>), Problem>;

fn parse(result: &Value) -> Reading {
    let limits = result["rateLimitsByLimitId"]
        .get("codex")
        .unwrap_or(&result["rateLimits"]);
    let mut u = Usage::default();
    for name in ["primary", "secondary"] {
        let w = &limits[name];
        let Some(percent) = w["usedPercent"].as_f64().filter(|p| *p >= 0.) else {
            continue;
        };
        let window = Some(Window {
            percent,
            resets_at: w["resetsAt"].as_i64(),
        });
        match w["windowDurationMins"].as_i64() {
            Some(300) => u.session = window,
            Some(10080) => u.weekly = window,
            _ => {}
        }
    }
    if u == Usage::default() {
        return Err(Problem::Offline(
            "No 5-hour or weekly limit reported".into(),
        ));
    }
    Ok((u, limits["planType"].as_str().map(String::from)))
}

async fn request() -> Reading {
    let mut child = tokio::process::Command::new(
        std::env::var_os("CODEX_BIN").unwrap_or_else(|| "codex".into()),
    )
    .arg("app-server")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .kill_on_drop(true)
    .spawn()
    .map_err(|_| Problem::MissingCli)?;
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let failed = || Problem::Offline("Codex CLI communication failed".into());
    for (id,request) in [
 json!({"id":0,"method":"initialize","params":{"clientInfo":{"name":"opendeck_codex","version":"1.0.0"}}}),
 json!({"id":1,"method":"account/rateLimits/read"})
 ].into_iter().enumerate(){
 if id==1 {input.write_all(b"{\"method\":\"initialized\"}\n").await.map_err(|_|failed())?;}
 input.write_all(format!("{request}\n").as_bytes()).await.map_err(|_|failed())?;
 loop {
 let line=lines.next_line().await.map_err(|_|failed())?.ok_or_else(failed)?;
 let msg:Value=serde_json::from_str(&line).map_err(|_|failed())?;
 if msg["id"]!=id {continue}
 if let Some(error)=msg.get("error"){
 let reason=error["message"].as_str().unwrap_or("").to_lowercase();
 return Err(if reason.contains("authentication required") || reason.contains("not logged in"){Problem::NoLogin}
 else if reason.contains("401")||reason.contains("unauthorized"){Problem::Rejected}
 else {Problem::Offline("Codex request failed".into())})
 }
 if id==1 {
 drop(input);
 let _=tokio::time::timeout(Duration::from_millis(500),child.wait()).await;
 return parse(&msg["result"])
 }
 break
 }
 }
    Err(failed())
}

pub async fn read_once() -> Reading {
    tokio::time::timeout(Duration::from_secs(20), request())
        .await
        .unwrap_or_else(|_| Err(Problem::Offline("Codex timed out".into())))
}

pub enum Job {
    Refresh(tokio::sync::oneshot::Sender<()>),
}

pub fn start(on_change: impl Fn(Snapshot) + Send + 'static) -> mpsc::UnboundedSender<Job> {
    let (tx, mut rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut snap = Snapshot::default();
        let mut last = None::<Instant>;
        loop {
            let job = match tokio::time::timeout(
                last.map_or(Duration::ZERO, |t| EVERY.saturating_sub(t.elapsed())),
                rx.recv(),
            )
            .await
            {
                Ok(None) => return,
                Ok(Some(Job::Refresh(done))) => Some(done),
                Err(_) => None,
            };
            if last.is_none_or(|t| t.elapsed() >= min_gap() || t.elapsed() >= EVERY) {
                last = Some(Instant::now());
                match read_once().await {
                    Ok((usage, plan)) => {
                        snap = Snapshot {
                            usage: Some(usage),
                            plan,
                            read_at: Some(now_secs()),
                            done: true,
                            problem: None,
                        }
                    }
                    Err(problem) => {
                        if !matches!(problem, Problem::Offline(_)) {
                            snap = Snapshot::default()
                        }
                        snap.done = true;
                        snap.problem = Some(problem);
                    }
                }
                on_change(snap.clone());
            }
            if let Some(done) = job {
                let _ = done.send(());
            }
        }
    });
    tx
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn weekly_only() {
        let (u,_)=parse(&json!({"rateLimits":{"primary":{"usedPercent":32,"windowDurationMins":10080,"resetsAt":123}}})).unwrap();
        assert_eq!(u.session, None);
        assert_eq!(u.weekly.unwrap().resets_at, Some(123));
    }
    #[test]
    fn select_codex_bucket() {
        let (u,_)=parse(&json!({"rateLimitsByLimitId":{"codex":{"secondary":{"usedPercent":7,"windowDurationMins":300}}},"rateLimits":{"primary":{"usedPercent":50,"windowDurationMins":300}}})).unwrap();
        assert_eq!(u.session.unwrap().percent, 7.);
        assert!(parse(&json!({})).is_err());
    }
}
