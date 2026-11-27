// Claude Code 自身が知らせる、会話の状態。画面の文字による確認の検出を、補う（置き換えない・弱めない）。
// 会話が「人の答えを待っている」（status が 'waiting'）なら、エージェントからの Enter・文字・キーを送らない。
//
// JS 版との違い：JS 版は、知りたいたびに `claude agents --json`（claude 本体。1 回で数百 MB・約 1 秒）を起動していた。
// その出力は、Claude Code が会話ごとに書く小さなファイル（~/.claude/sessions/<pid>.json：sessionId・status）と同じ中身なので、
// Rust 版は、そのファイルを直接読む（速い・軽い・1 秒古い情報にならない）。ファイルが無い・読めない（古い Claude Code など）ときだけ、
// これまでどおり `claude agents --json` を起動する。どちらも取れないときは「分からない」とし、画面の検出だけで判断する（いままでと同じ）。
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::pty::{child_env, clean_env, find_command, win_shell};
use crate::util::home_dir;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub status: String,
    pub waiting_for: String,
    updated_at: i64,
}

/// `claude agents --json` の出力（または、状態のファイルの中身の並び）を、会話の ID → 状態 にする。読めなければ None。
pub fn parse_agents(out: &str) -> Option<HashMap<String, Entry>> {
    let v: Value = serde_json::from_str(out.trim()).ok()?;
    let list = v.as_array()?;
    let mut m = HashMap::new();
    for a in list {
        add_entry(&mut m, a);
    }
    Some(m)
}

fn add_entry(m: &mut HashMap<String, Entry>, a: &Value) {
    let Some(id) = a.get("sessionId").and_then(|x| x.as_str()) else { return };
    let e = Entry {
        status: a.get("status").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        waiting_for: a.get("waitingFor").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        updated_at: a.get("updatedAt").and_then(|x| x.as_i64()).unwrap_or(0),
    };
    // 同じ会話のファイルが 2 つある（前のプロセスの残り）ときは、新しい方。どちらかが「待っている」なら、待っている（安全な側）
    match m.get(id) {
        Some(old) if old.status == "waiting" => {}
        Some(old) if old.updated_at > e.updated_at && e.status != "waiting" => {}
        _ => {
            m.insert(id.to_string(), e);
        }
    }
}

pub struct ClaudeStatus {
    dir: PathBuf,
    ttl: Duration,
    max_age: Duration,
    timeout: Duration,
    state: Mutex<State>,
    /// 試験用：一覧の取り方を差し替える
    run: Option<Box<dyn Fn() -> Option<String> + Send + Sync>>,
}
struct State {
    map: Option<HashMap<String, Entry>>,
    at: Option<Instant>,
    warned: bool,
}

impl ClaudeStatus {
    pub fn new() -> Self {
        Self::with_dir(home_dir().join(".claude").join("sessions"))
    }
    pub fn with_dir(dir: PathBuf) -> Self {
        Self {
            dir,
            ttl: Duration::from_millis(250),
            max_age: Duration::from_secs(15),
            timeout: Duration::from_secs(4),
            state: Mutex::new(State { map: None, at: None, warned: false }),
            run: None,
        }
    }
    #[cfg(test)]
    pub fn with_runner(f: impl Fn() -> Option<String> + Send + Sync + 'static) -> Self {
        let mut s = Self::with_dir(PathBuf::from("::no-such-dir::"));
        s.run = Some(Box::new(f));
        s
    }

    /// 状態のファイルを読む（無い・1 つも読めない・status の項目が無いなら None）
    fn read_files(&self) -> Option<HashMap<String, Entry>> {
        let rd = std::fs::read_dir(&self.dir).ok()?;
        let mut m = HashMap::new();
        let (mut files, mut with_status) = (0, 0);
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("json") {
                continue;
            }
            files += 1;
            let Ok(s) = std::fs::read_to_string(&p) else { continue };
            let Ok(v) = serde_json::from_str::<Value>(&s) else { continue };
            if v.get("status").is_some() {
                with_status += 1;
            }
            add_entry(&mut m, &v);
        }
        // ファイルが 1 つも無い：動いている会話が無い（待っている会話も無い）。
        // ファイルはあるのに status が 1 つも無い：古い形なので、これまでの方法に任せる。
        if files == 0 || with_status > 0 {
            Some(m)
        } else {
            None
        }
    }

    /// これまでの方法：`claude agents --json` を起動する（PATH の claude。引数は固定）
    fn exec_agents(&self) -> Option<String> {
        if let Some(f) = &self.run {
            return f();
        }
        let env = child_env(clean_env());
        let (prog, args): (PathBuf, Vec<String>) = match find_command("claude", &env) {
            Some((exe, true)) => (exe, vec!["agents".into(), "--json".into()]),
            _ => (win_shell(), vec!["/d".into(), "/c".into(), "claude agents --json".into()]),
        };
        let mut cmd = Command::new(prog);
        cmd.args(args).env_clear().envs(env).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = cmd.spawn().ok()?;
        let mut out = child.stdout.take()?;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut s = String::new();
            let ok = out.by_ref().take(2_000_000).read_to_string(&mut s).is_ok();
            let _ = tx.send(if ok { Some(s) } else { None });
        });
        let r = rx.recv_timeout(self.timeout).ok().flatten();
        let _ = child.kill();
        let status = child.wait().ok();
        if status.map(|s| s.success()).unwrap_or(false) || r.is_some() {
            r
        } else {
            None
        }
    }

    /// 一覧を取り直す。force：いまの情報を必ず取り直す（Enter の直前の見直し用）
    pub fn refresh(&self, force: bool) {
        {
            let st = self.state.lock();
            if !force {
                if let Some(at) = st.at {
                    if at.elapsed() < self.ttl {
                        return;
                    }
                }
            }
        }
        let m = self.read_files().or_else(|| self.exec_agents().and_then(|o| parse_agents(&o)));
        let mut st = self.state.lock();
        if m.is_none() && !st.warned {
            st.warned = true;
            eprintln!("[hub] Claude Code の会話の状態が取れません（古い版など）。確認の画面は、画面の文字だけで見ます");
        }
        st.map = m;
        st.at = Some(Instant::now());
    }

    /// true：Claude Code が「この会話は、人の答えを待っている」と知らせている（新しい情報のときだけ）
    pub fn waiting(&self, session_id: &str) -> bool {
        let st = self.state.lock();
        let (Some(map), Some(at)) = (&st.map, st.at) else { return false };
        if at.elapsed() > self.max_age {
            return false;
        }
        map.get(session_id).map(|e| e.status == "waiting").unwrap_or(false)
    }

    /// その会話の状態（idle・busy・waiting など。分からなければ空）
    pub fn status_of(&self, session_id: &str) -> String {
        let st = self.state.lock();
        st.map.as_ref().and_then(|m| m.get(session_id)).map(|e| e.status.clone()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_agents_output() {
        let m = parse_agents(r#"[{"sessionId":"a","status":"waiting","waitingFor":"permission"},{"sessionId":"b","status":"idle"},{"x":1}]"#).unwrap();
        assert_eq!(m["a"].status, "waiting");
        assert_eq!(m["a"].waiting_for, "permission");
        assert_eq!(m.len(), 2);
        assert!(parse_agents("not json").is_none());
        assert!(parse_agents("{}").is_none());
    }

    #[test]
    fn reads_status_files_directly() {
        let d = std::env::temp_dir().join(format!("blh-cs-{}", crate::util::random_hex(4)));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("1.json"), r#"{"pid":1,"sessionId":"s1","status":"waiting","updatedAt":5}"#).unwrap();
        std::fs::write(d.join("2.json"), r#"{"pid":2,"sessionId":"s2","status":"busy","updatedAt":5}"#).unwrap();
        // 前のプロセスの残り（古い・idle）があっても、待っている方を使う
        std::fs::write(d.join("3.json"), r#"{"pid":3,"sessionId":"s1","status":"idle","updatedAt":9}"#).unwrap();
        std::fs::write(d.join("1.key"), "x").unwrap();
        let cs = ClaudeStatus::with_dir(d);
        cs.refresh(true);
        assert!(cs.waiting("s1"));
        assert!(!cs.waiting("s2"));
        assert!(!cs.waiting("nope"));
        assert_eq!(cs.status_of("s2"), "busy");
    }

    #[test]
    fn falls_back_to_agents_command() {
        let cs = ClaudeStatus::with_runner(|| Some(r#"[{"sessionId":"z","status":"waiting"}]"#.into()));
        cs.refresh(true);
        assert!(cs.waiting("z"));
        let none = ClaudeStatus::with_runner(|| None);
        none.refresh(true);
        assert!(!none.waiting("z"));
    }
}
