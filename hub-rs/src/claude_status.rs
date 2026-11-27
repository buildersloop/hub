// Claude Code 自身が知らせる、会話の状態。画面の文字による確認の検出を、補う（置き換えない・弱めない）。
// 会話が「人の答えを待っている」（status が 'waiting'）なら、エージェントからの Enter・文字・キーを送らない。
//
// JS 版との違い：JS 版は、知りたいたびに `claude agents --json`（claude 本体。1 回で数百 MB・約 1 秒）を起動していた。
// その出力は、Claude Code が会話ごとに書く小さなファイル（<設定のフォルダ>/sessions/<pid>.json：sessionId・status）と同じ中身なので、
// Rust 版は、そのファイルを直接読む。次のときは、これまでどおり `claude agents --json` も使う（黙って弱めない）：
//  - ファイルの置き場が無い・status の項目が無い（古い Claude Code など）
//  - Hub が動かしている claude の会話が、ファイルの中に見つからない（置き場・形が変わったときなど）
// ファイルは、書いたプロセスが今も動いているもの（pid と起動の時刻 procStart が合うもの）だけを使う
// （強制で止めたときに残ったファイルの「待っている」で、再開したあとも入力が止まり続けないように）。
// どちらも取れないときは「分からない」とし、画面の検出だけで判断する（いままでと同じ）。
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::pty::{child_env, clean_env, find_claude, win_shell};
use crate::util::home_dir;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub status: String,
    pub waiting_for: String,
    updated_at: i64,
    pid: Option<u32>,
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
        pid: a.get("pid").and_then(|x| x.as_u64()).and_then(|p| u32::try_from(p).ok()),
    };
    // 同じ会話が 2 つある（例：同じ会話を、別の claude でも開いている）ときは、どちらかが「待っている」なら、待っている（安全な側）
    match m.get(id) {
        Some(old) if old.status == "waiting" => {}
        Some(old) if old.updated_at > e.updated_at && e.status != "waiting" => {}
        _ => {
            m.insert(id.to_string(), e);
        }
    }
}

/// そのプロセスが今も動いていて、起動の時刻（FILETIME の値）が合うか。proc_start が無ければ、動いているかだけ見る。
#[cfg(windows)]
fn process_matches(pid: u32, proc_start: Option<u64>) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    const STILL_ACTIVE: u32 = 259;
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return false;
        }
        let mut code = 0u32;
        let alive = GetExitCodeProcess(h, &mut code) != 0 && code == STILL_ACTIVE;
        let mut ok = alive;
        if alive {
            if let Some(want) = proc_start {
                let z = || FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
                let (mut c, mut e, mut k, mut u) = (z(), z(), z(), z());
                if GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) != 0 {
                    let got = ((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64;
                    ok = got == want;
                }
            }
        }
        CloseHandle(h);
        ok
    }
}
#[cfg(not(windows))]
fn process_matches(_pid: u32, _proc_start: Option<u64>) -> bool {
    true
}

/// Claude Code の設定のフォルダ（CLAUDE_CONFIG_DIR があれば、そこ。Claude Code と同じ決まり）
pub fn config_dir() -> PathBuf {
    match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => home_dir().join(".claude"),
    }
}

type Runner = Box<dyn Fn() -> Option<String> + Send + Sync>;

pub struct ClaudeStatus {
    dir: PathBuf,
    ttl: Duration,
    max_age: Duration,
    timeout: Duration,
    /// `claude agents --json` を続けて起動しない間（重いため）
    agents_every: Duration,
    state: Mutex<State>,
    /// 取り直しは 1 つずつ（古い結果で、新しい結果を上書きしない）
    busy: Mutex<()>,
    run: Option<Runner>,
    check_process: bool,
}
struct State {
    map: Option<HashMap<String, Entry>>,
    at: Option<Instant>,
    agents: Option<(Instant, Option<HashMap<String, Entry>>)>,
    /// ファイルにも `claude agents` にも見つからなかった会話（しばらく聞き直さない。claude を何度も起動しないため）
    agents_miss: Option<(Instant, Vec<String>)>,
    warned: bool,
}
/// ファイルにも `claude agents` にも無かった会話を、聞き直さない間
const MISS_QUIET: Duration = Duration::from_secs(30);

impl ClaudeStatus {
    pub fn new() -> Self {
        Self::with_dir(config_dir().join("sessions"))
    }
    pub fn with_dir(dir: PathBuf) -> Self {
        Self {
            dir,
            ttl: Duration::from_millis(250),
            max_age: Duration::from_secs(15),
            timeout: Duration::from_secs(4),
            agents_every: Duration::from_secs(2),
            state: Mutex::new(State { map: None, at: None, agents: None, agents_miss: None, warned: false }),
            busy: Mutex::new(()),
            run: None,
            check_process: true,
        }
    }
    #[cfg(test)]
    pub fn with_runner(dir: Option<PathBuf>, f: impl Fn() -> Option<String> + Send + Sync + 'static) -> Self {
        let mut s = Self::with_dir(dir.unwrap_or_else(|| PathBuf::from("::no-such-dir::")));
        s.run = Some(Box::new(f));
        s.check_process = false;
        s.agents_every = Duration::from_millis(0);
        s
    }

    /// 状態のファイルを読む（置き場が無い・status の項目が 1 つも無いなら None）。止まったプロセスのファイルは使わない。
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
            if self.check_process {
                let pid = v.get("pid").and_then(|x| x.as_u64()).and_then(|p| u32::try_from(p).ok());
                let start = v.get("procStart").and_then(|x| x.as_str().and_then(|s| s.parse::<u64>().ok()).or_else(|| x.as_u64()));
                match pid {
                    Some(pid) if process_matches(pid, start) => {}
                    _ => continue, // 書いたプロセスが、もう動いていない（残ったファイル）
                }
            }
            add_entry(&mut m, &v);
        }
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
        let (prog, args): (PathBuf, Vec<String>) = match find_claude(&env) {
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
        let _ = child.wait();
        r
    }

    /// `claude agents --json` の結果（続けては起動しない。force のときも、間が短ければ前の結果を使う）
    fn agents(&self) -> Option<HashMap<String, Entry>> {
        {
            let st = self.state.lock();
            if let Some((at, m)) = &st.agents {
                if at.elapsed() < self.agents_every {
                    return m.clone();
                }
            }
        }
        let m = self.exec_agents().and_then(|o| parse_agents(&o));
        self.state.lock().agents = Some((Instant::now(), m.clone()));
        m
    }

    /// 一覧を取り直す。force：いまの情報を必ず取り直す（Enter の直前の見直し用）。
    /// expected：Hub が動かしている claude の会話（ID と pid）。ファイルに見つからないものがあれば、`claude agents --json` も使う。
    pub fn refresh(&self, force: bool, expected: &[(String, Option<u32>)]) {
        let _g = self.busy.lock();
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
        let files = self.read_files();
        let missing_ids = |m: &HashMap<String, Entry>| -> Vec<String> {
            expected.iter().filter(|(id, pid)| !m.contains_key(id) && !pid.map(|p| m.values().any(|e| e.pid == Some(p))).unwrap_or(false)).map(|(id, _)| id.clone()).collect()
        };
        let m = match files {
            Some(mut m) if !expected.is_empty() && !missing_ids(&m).is_empty() => {
                let miss = missing_ids(&m);
                // 前に聞いても見つからなかった会話だけなら、しばらく聞き直さない（画面の文字では、いつも見ている）
                let quiet = {
                    let st = self.state.lock();
                    st.agents_miss.as_ref().map(|(at, ids)| at.elapsed() < MISS_QUIET && miss.iter().all(|x| ids.contains(x))).unwrap_or(false)
                };
                if !quiet {
                    // ファイルに見つからない会話がある：これまでの方法でも聞き、合わせる（どちらかが「待っている」なら、待っている）
                    if let Some(a) = self.agents() {
                        for (id, e) in a {
                            let v = serde_json::json!({ "sessionId": id, "status": e.status, "waitingFor": e.waiting_for, "updatedAt": e.updated_at, "pid": e.pid });
                            add_entry(&mut m, &v);
                        }
                    }
                    let still = missing_ids(&m);
                    self.state.lock().agents_miss = if still.is_empty() { None } else { Some((Instant::now(), still)) };
                }
                Some(m)
            }
            Some(m) => Some(m),
            None => self.agents(),
        };
        let mut st = self.state.lock();
        if m.is_none() && !st.warned {
            st.warned = true;
            eprintln!("[hub] Claude Code の会話の状態が取れません（古い版など）。確認の画面は、画面の文字だけで見ます");
        }
        st.map = m;
        st.at = Some(Instant::now());
    }

    /// true：Claude Code が「この会話は、人の答えを待っている」と知らせている（新しい情報のときだけ）。
    /// 会話の ID で探し、無ければ pid で探す（/clear などで、会話の ID が変わったとき）。
    pub fn waiting(&self, session_id: &str, pid: Option<u32>) -> bool {
        let st = self.state.lock();
        let (Some(map), Some(at)) = (&st.map, st.at) else { return false };
        if at.elapsed() > self.max_age {
            return false;
        }
        if let Some(e) = map.get(session_id) {
            return e.status == "waiting";
        }
        match pid {
            Some(p) => map.values().any(|e| e.pid == Some(p) && e.status == "waiting"),
            None => false,
        }
    }

    /// true：Claude Code が「この会話は何もしていない（idle）」と知らせている（新しい情報のときだけ。分からなければ false）
    pub fn idle(&self, session_id: &str, pid: Option<u32>) -> bool {
        let st = self.state.lock();
        let (Some(map), Some(at)) = (&st.map, st.at) else { return false };
        if at.elapsed() > self.max_age {
            return false;
        }
        let e = map.get(session_id).or_else(|| pid.and_then(|p| map.values().find(|e| e.pid == Some(p))));
        e.map(|e| e.status == "idle").unwrap_or(false)
    }

    /// その会話の状態（idle・busy・waiting など。分からなければ空）
    #[allow(dead_code)]
    pub fn status_of(&self, session_id: &str) -> String {
        let st = self.state.lock();
        st.map.as_ref().and_then(|m| m.get(session_id)).map(|e| e.status.clone()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("blh-cs-{}", crate::util::random_hex(4)));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn parses_agents_output() {
        let m = parse_agents(r#"[{"sessionId":"a","status":"waiting","waitingFor":"permission","pid":7},{"sessionId":"b","status":"idle"},{"x":1}]"#).unwrap();
        assert_eq!(m["a"].status, "waiting");
        assert_eq!(m["a"].waiting_for, "permission");
        assert_eq!(m["a"].pid, Some(7));
        assert_eq!(m.len(), 2);
        assert!(parse_agents("not json").is_none());
        assert!(parse_agents("{}").is_none());
    }

    #[test]
    fn reads_status_files_directly() {
        let d = tmp();
        std::fs::write(d.join("1.json"), r#"{"pid":1,"sessionId":"s1","status":"waiting","updatedAt":5}"#).unwrap();
        std::fs::write(d.join("2.json"), r#"{"pid":2,"sessionId":"s2","status":"busy","updatedAt":5}"#).unwrap();
        std::fs::write(d.join("3.json"), r#"{"pid":3,"sessionId":"s1","status":"idle","updatedAt":9}"#).unwrap();
        std::fs::write(d.join("1.key"), "x").unwrap();
        let cs = ClaudeStatus::with_runner(Some(d), || None);
        cs.refresh(true, &[]);
        assert!(cs.waiting("s1", None));
        assert!(!cs.waiting("s2", None));
        assert!(!cs.waiting("nope", None));
        assert_eq!(cs.status_of("s2"), "busy");
        // 会話の ID が変わっても（/clear など）、pid で見つける
        assert!(cs.waiting("changed-id", Some(1)));
    }

    #[test]
    fn files_of_stopped_processes_are_ignored() {
        let d = tmp();
        // 動いていない pid（ほぼ使われない大きな番号）の「待っている」は使わない
        std::fs::write(d.join("1.json"), r#"{"pid":4000000000,"sessionId":"old","status":"waiting","procStart":"1"}"#).unwrap();
        // いま動いているこのプロセスの pid でも、起動の時刻が違えば使わない
        std::fs::write(d.join("2.json"), format!(r#"{{"pid":{},"sessionId":"me","status":"waiting","procStart":"12345"}}"#, std::process::id())).unwrap();
        let cs = ClaudeStatus::with_dir(d);
        cs.refresh(true, &[]);
        assert!(!cs.waiting("old", None));
        assert!(!cs.waiting("me", None));
    }

    #[test]
    fn falls_back_when_a_running_session_is_missing_from_files() {
        let d = tmp();
        std::fs::write(d.join("1.json"), r#"{"pid":1,"sessionId":"other","status":"idle"}"#).unwrap();
        let cs = ClaudeStatus::with_runner(Some(d), || Some(r#"[{"sessionId":"mine","status":"waiting"}]"#.into()));
        cs.refresh(true, &[("mine".into(), None)]);
        assert!(cs.waiting("mine", None), "ファイルに無い会話は、これまでの方法で聞く");
        assert!(!cs.waiting("other", None));
    }

    #[test]
    fn falls_back_to_agents_command() {
        let cs = ClaudeStatus::with_runner(None, || Some(r#"[{"sessionId":"z","status":"waiting"}]"#.into()));
        cs.refresh(true, &[]);
        assert!(cs.waiting("z", None));
        let none = ClaudeStatus::with_runner(None, || None);
        none.refresh(true, &[]);
        assert!(!none.waiting("z", None));
    }
}
