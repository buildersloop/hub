// 共同作業の可視化：各セッション（Claude Code）の会話の記録（.jsonl）から、「いま何をしているか」を読み取り、同じ場所を触っているセッションを見つける。
// JS 版（activity.js）との違い：JS 版は、5 秒ごとに記録の末尾 700KB を読み直していた（セッションが多いと重い）。
// Rust 版は、ファイルごとに「どこまで読んだか」を覚え、増えた分だけを読む（最初の 1 回だけ、末尾 700KB）。
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::util::{days_from_civil, now_ms, slice_utf16};

const TAIL: u64 = 700 * 1024;
const SINCE_MS: i64 = 6 * 3600 * 1000;

pub fn norm(p: &str) -> String {
    p.replace('\\', "/").trim_end_matches('/').to_lowercase()
}
pub fn dir_of(p: &str) -> String {
    let n = norm(p);
    match n.rfind('/') {
        Some(i) if i > 0 => n[..i].to_string(),
        _ => n,
    }
}

pub fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .filter(|c| c.get("type").and_then(|t| t.as_str()) == Some("text"))
            .filter_map(|c| c.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}
pub fn flag(o: &Value, k: &str) -> bool {
    o.get(k).map(|v| v.as_bool().unwrap_or(!v.is_null())).unwrap_or(false)
}
pub fn is_compact_summary(o: &Value) -> bool {
    flag(o, "isCompactSummary")
}
/// 人の発言ではない行（サブエージェント・内部の行・要約）
pub fn is_not_human(o: &Value) -> bool {
    flag(o, "isSidechain") || flag(o, "isMeta") || flag(o, "isCompactSummary") || flag(o, "isVisibleInTranscriptOnly")
}
/// 人が打った発言か（<タグ> で始まる行は除く）
pub fn human_text(o: &Value) -> String {
    if o.get("type").and_then(|t| t.as_str()) != Some("user") || is_not_human(o) {
        return String::new();
    }
    let t = text_of(o.get("message").and_then(|m| m.get("content")).unwrap_or(&Value::Null));
    let t = t.trim();
    if !t.is_empty() && !t.starts_with('<') {
        t.to_string()
    } else {
        String::new()
    }
}
fn parse_ts(o: &Value) -> i64 {
    o.get("timestamp").and_then(|t| t.as_str()).and_then(parse_iso).unwrap_or(0)
}
/// 「2026-11-27T01:02:03.456Z」の形の時刻 → ミリ秒（読めなければ None）
pub fn parse_iso(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || (b[10] != b'T' && b[10] != b' ') {
        return None;
    }
    let num = |a: usize, n: usize| -> Option<i64> { s.get(a..a + n)?.parse::<i64>().ok() };
    let (y, mo, d, h, mi, se) = (num(0, 4)?, num(5, 2)?, num(8, 2)?, num(11, 2)?, num(14, 2)?, num(17, 2)?);
    let mut ms = 0i64;
    let mut i = 19;
    if b.get(19) == Some(&b'.') {
        let mut digits = 0;
        i = 20;
        while i < b.len() && b[i].is_ascii_digit() {
            if digits < 3 {
                ms = ms * 10 + (b[i] - b'0') as i64;
            }
            digits += 1;
            i += 1;
        }
        for _ in digits..3 {
            ms *= 10;
        }
    }
    let mut off = 0i64;
    match b.get(i) {
        Some(b'Z') | None => {}
        Some(b'+') | Some(b'-') => {
            let sign = if b[i] == b'-' { -1 } else { 1 };
            let oh = num(i + 1, 2)?;
            let om = s.get(i + 4..i + 6).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
            off = sign * (oh * 60 + om) * 60_000;
        }
        _ => return None,
    }
    let days = days_from_civil(y, mo as u32, d as u32);
    Some(days * 86_400_000 + h * 3_600_000 + mi * 60_000 + se * 1000 + ms - off)
}

#[derive(Clone, Default)]
struct Touch {
    path: String,
    at: i64,
}

/// 1 つの記録ファイルから読み取った、最近の活動（増えた分を足していく）
#[derive(Clone, Default)]
struct State {
    offset: u64,
    edited: HashMap<String, Touch>,
    read: HashMap<String, Touch>,
    commands: Vec<(String, i64)>,
    last_user_prompt: String,
    last_assistant_text: String,
    last_at: i64,
    tools: u64,
}

impl State {
    fn eat_line(&mut self, line: &str) {
        if line.trim().is_empty() {
            return;
        }
        let Ok(o) = serde_json::from_str::<Value>(line) else { return };
        let at = parse_ts(&o);
        if at > 0 {
            self.last_at = self.last_at.max(at);
        }
        let msg = o.get("message").cloned().unwrap_or(Value::Null);
        match o.get("type").and_then(|t| t.as_str()) {
            Some("user") => {
                let t = human_text(&o);
                if !t.is_empty() {
                    self.last_user_prompt = slice_utf16(&t, 400);
                }
            }
            Some("assistant") => {
                let content = msg.get("content").cloned().unwrap_or(Value::Null);
                let t = text_of(&content);
                let t = t.trim();
                if !t.is_empty() {
                    self.last_assistant_text = slice_utf16(t, 600);
                }
                if let Value::Array(items) = &content {
                    for it in items {
                        if it.get("type").and_then(|x| x.as_str()) != Some("tool_use") {
                            continue;
                        }
                        self.tools += 1;
                        let name = it.get("name").and_then(|x| x.as_str()).unwrap_or("");
                        let inp = it.get("input").cloned().unwrap_or(Value::Null);
                        let f = inp.get("file_path").or_else(|| inp.get("notebook_path")).and_then(|x| x.as_str());
                        if ["Edit", "Write", "MultiEdit", "NotebookEdit"].contains(&name) && f.is_some() {
                            let f = f.unwrap();
                            self.edited.insert(norm(f), Touch { path: f.into(), at });
                        } else if name == "Read" && f.is_some() {
                            let f = f.unwrap();
                            self.read.insert(norm(f), Touch { path: f.into(), at });
                        } else if name == "Bash" || name == "PowerShell" {
                            // コマンドを動かす道具。Windows の Claude Code は、Bash のほかに PowerShell の道具も使う（どちらも input.command）
                            if let Some(c) = inp.get("command").and_then(|x| x.as_str()) {
                                self.commands.push((slice_utf16(c, 160), at));
                                if self.commands.len() > 6 {
                                    self.commands.remove(0);
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    fn to_json(&self) -> Value {
        let now = now_ms();
        let recent = |m: &HashMap<String, Touch>, n: usize| -> Vec<Value> {
            let mut v: Vec<&Touch> = m.values().filter(|x| x.at == 0 || now - x.at < SINCE_MS).collect();
            v.sort_by(|a, b| b.at.cmp(&a.at));
            v.into_iter().take(n).map(|x| json!({ "path": x.path, "at": x.at })).collect()
        };
        json!({
            "exists": true,
            "edited": recent(&self.edited, 30),
            "read": recent(&self.read, 10),
            // コマンドも、編集・読んだファイルと同じく、最近のものだけ（昨日の会話を再開したとき、昨日のコマンドを「実行：」に出さない）
            "commands": self.commands.iter().rev().filter(|(_, at)| *at == 0 || now - *at < SINCE_MS).map(|(c, at)| json!({ "command": c, "at": at })).collect::<Vec<_>>(),
            "lastUserPrompt": self.last_user_prompt,
            "lastAssistantText": self.last_assistant_text,
            "lastAt": self.last_at,
            "tools": self.tools,
        })
    }
}

/// 増えた分だけ読む係（ファイルごとに、読んだ位置と活動を覚える）
#[derive(Default)]
pub struct ActivityReader {
    files: Mutex<HashMap<PathBuf, State>>,
}

pub fn empty_activity() -> Value {
    json!({ "exists": false, "edited": [], "read": [], "commands": [], "lastUserPrompt": "", "lastAssistantText": "", "lastAt": 0, "tools": 0 })
}

impl ActivityReader {
    pub fn read(&self, file: &Path) -> Value {
        let Ok(meta) = std::fs::metadata(file) else { return empty_activity() };
        let size = meta.len();
        let mut files = self.files.lock();
        let st = files.entry(file.to_path_buf()).or_default();
        if size < st.offset {
            *st = State::default(); // 書き直された：読み直す
        }
        if size > st.offset {
            let start = if st.offset == 0 { size.saturating_sub(TAIL) } else { st.offset };
            if let Ok(mut f) = std::fs::File::open(file) {
                if f.seek(SeekFrom::Start(start)).is_ok() {
                    let mut buf = Vec::with_capacity((size - start) as usize);
                    let _ = f.by_ref().take(size - start).read_to_end(&mut buf);
                    // 最後の改行までを読む（書きかけの行は、次に回す）
                    let end = buf.iter().rposition(|&c| c == b'\n').map(|i| i + 1).unwrap_or(0);
                    let mut body = &buf[..end];
                    if st.offset == 0 && start > 0 {
                        // 途中から始まる最初の行は捨てる
                        body = match body.iter().position(|&c| c == b'\n') {
                            Some(i) => &body[i + 1..],
                            None => &[],
                        };
                    }
                    for line in String::from_utf8_lossy(body).split('\n') {
                        st.eat_line(line);
                    }
                    st.offset = start + end as u64;
                }
            }
        }
        st.to_json()
    }
}

fn time_of(o: &Value) -> String {
    match o.get("timestamp").and_then(|t| t.as_str()).and_then(parse_iso) {
        Some(ms) => {
            // その PC の時刻で hh:mm（JS の toTimeString と同じ）
            let local = ms + crate::util::local_offset_ms();
            let m = local.div_euclid(60_000);
            format!("{:02}:{:02}", m.div_euclid(60).rem_euclid(24), m.rem_euclid(60))
        }
        None => "--:--".into(),
    }
}

const MORE: &str = "（これより前の会話は省きました）";

/// 直近の会話（人と Claude の発言）を、読みやすく取り出す（画面の再描画に影響されない）
pub fn read_conversation(file: &Path, max_chars: usize) -> String {
    let Ok(meta) = std::fs::metadata(file) else { return String::new() };
    let size = meta.len();
    let start = size.saturating_sub(500 * 1024);
    let mut buf = Vec::new();
    if let Ok(mut f) = std::fs::File::open(file) {
        let _ = f.seek(SeekFrom::Start(start));
        let _ = f.read_to_end(&mut buf);
    }
    let mut s = String::from_utf8_lossy(&buf).to_string();
    if start > 0 {
        s = s.split_once('\n').map(|x| x.1.to_string()).unwrap_or_default();
    }
    let note = "（ここで、会話が要約されました。要約の文は、人の発言ではないため省きます）";
    let mut lines: Vec<String> = Vec::new();
    let mut last_note: Option<usize> = None;
    for line in s.split('\n') {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(o) = serde_json::from_str::<Value>(line) else { continue };
        let hhmm = time_of(&o);
        let ty = o.get("type").and_then(|t| t.as_str());
        if ty == Some("user") && !flag(&o, "isSidechain") && is_compact_summary(&o) {
            if last_note.is_none() || last_note != Some(lines.len().wrapping_sub(1)) {
                lines.push(format!("[{hhmm}] {note}"));
                last_note = Some(lines.len() - 1);
            }
        } else if ty == Some("user") {
            let t = human_text(&o);
            if !t.is_empty() {
                lines.push(format!("[{hhmm}] 人：{t}"));
            }
        } else if ty == Some("assistant") {
            let content = o.get("message").and_then(|m| m.get("content")).cloned().unwrap_or(Value::Null);
            let t = text_of(&content);
            let t = t.trim();
            let tools: Vec<String> = content
                .as_array()
                .map(|a| a.iter().filter(|c| c.get("type").and_then(|x| x.as_str()) == Some("tool_use")).filter_map(|c| c.get("name").and_then(|x| x.as_str()).map(String::from)).collect())
                .unwrap_or_default();
            if !t.is_empty() {
                lines.push(format!("[{hhmm}] Claude：{t}"));
            }
            if !tools.is_empty() {
                lines.push(format!("[{hhmm}]   （ツール：{}）", tools.join("、")));
            }
        }
    }
    fit_lines(&lines, max_chars)
}

fn ulen(s: &str) -> usize {
    s.encode_utf16().count()
}

/// 発言（lines の 1 件）の単位で、末尾から収まるだけ残す（先頭の発言の見出しを切らない）
pub fn fit_lines(lines: &[String], max_chars: usize) -> String {
    let all = lines.join("\n");
    if ulen(&all) <= max_chars {
        return all;
    }
    let mut kept: Vec<&str> = Vec::new();
    let mut len = ulen(MORE);
    for l in lines.iter().rev() {
        if len + 1 + ulen(l) > max_chars {
            break;
        }
        kept.insert(0, l);
        len += 1 + ulen(l);
    }
    if !kept.is_empty() {
        return std::iter::once(MORE).chain(kept).collect::<Vec<_>>().join("\n");
    }
    let last = lines.last().map(|s| s.as_str()).unwrap_or("");
    let head = if lines.len() > 1 { format!("{MORE}\n") } else { String::new() };
    let hl = ulen(&head);
    if hl + 1 < max_chars {
        format!("{head}{}…", slice_utf16(last, max_chars - hl - 1))
    } else {
        format!("{}…", slice_utf16(last, max_chars.saturating_sub(1)))
    }
}

/// 2 つの領域（ファイル／フォルダ）が重なるか（一方が他方の中にある）
pub fn overlaps(a: &str, b: &str) -> bool {
    let (x, y) = (norm(a), norm(b));
    x == y || x.starts_with(&format!("{y}/")) || y.starts_with(&format!("{x}/"))
}

/// 競合の検出：同じファイル／同じフォルダを、別のセッションが最近（1 時間）編集している。宣言（claim）の重なりも。
/// items: [{ id, name, edited:[{path,at}], claims:[{areas:[...]}] }]
pub fn find_conflicts(items: &[Value]) -> Vec<Value> {
    let now = now_ms();
    let window = 3_600_000;
    let recent = |v: &Value| -> Vec<String> {
        v.get("edited")
            .and_then(|e| e.as_array())
            .map(|a| {
                a.iter()
                    .filter(|e| {
                        let at = e.get("at").and_then(|x| x.as_i64()).unwrap_or(0);
                        at == 0 || now - at < window
                    })
                    .filter_map(|e| e.get("path").and_then(|p| p.as_str()).map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    };
    let areas = |v: &Value| -> Vec<String> {
        v.get("claims")
            .and_then(|c| c.as_array())
            .map(|cs| cs.iter().flat_map(|c| c.get("areas").and_then(|a| a.as_array()).cloned().unwrap_or_default()).filter_map(|x| x.as_str().map(String::from)).collect())
            .unwrap_or_default()
    };
    let who = |v: &Value| json!({ "id": v["id"], "name": v["name"] });
    let mut out = Vec::new();
    for i in 0..items.len() {
        for j in i + 1..items.len() {
            let (a, b) = (&items[i], &items[j]);
            let (ea, eb) = (recent(a), recent(b));
            let same_files: Vec<String> = ea.iter().filter(|x| eb.iter().any(|y| norm(x) == norm(y))).cloned().collect();
            if !same_files.is_empty() {
                out.push(json!({ "kind": "file", "a": who(a), "b": who(b), "paths": same_files }));
            }
            let dirs_a: std::collections::HashSet<String> = ea.iter().map(|x| dir_of(x)).collect();
            let mut same_dirs: Vec<String> = Vec::new();
            for d in eb.iter().map(|y| dir_of(y)) {
                if dirs_a.contains(&d) && !same_dirs.contains(&d) {
                    same_dirs.push(d);
                }
            }
            let file_dirs: std::collections::HashSet<String> = same_files.iter().map(|x| dir_of(x)).collect();
            let only: Vec<String> = same_dirs.into_iter().filter(|d| !file_dirs.contains(d)).collect();
            if !only.is_empty() {
                out.push(json!({ "kind": "area", "a": who(a), "b": who(b), "paths": only }));
            }
            let (ca, cb) = (areas(a), areas(b));
            let hit: Vec<String> = ca.iter().filter(|x| cb.iter().any(|y| overlaps(x, y))).cloned().collect();
            if !hit.is_empty() {
                out.push(json!({ "kind": "claim", "a": who(a), "b": who(b), "paths": hit }));
            }
        }
    }
    out
}

/// 計画（plan mode）の承認待ち（会話の記録の ExitPlanMode）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingPlan {
    pub id: String,
    pub plan: String,
    pub truncated: bool,
    pub at: i64,
}

/// 計画（plan mode）の承認待ち：会話の記録の終わりのほうに、答え（tool_result）の無い計画（ExitPlanMode）があれば、それを返す。
pub fn read_pending_plan(file: &Path) -> Option<PendingPlan> {
    let meta = std::fs::metadata(file).ok()?;
    let size = meta.len();
    let start = size.saturating_sub(512 * 1024);
    let mut buf = Vec::new();
    let mut f = std::fs::File::open(file).ok()?;
    let _ = f.seek(SeekFrom::Start(start));
    let _ = f.read_to_end(&mut buf);
    let mut s = String::from_utf8_lossy(&buf).to_string();
    if start > 0 {
        s = s.split_once('\n').map(|x| x.1.to_string()).unwrap_or_default();
    }
    let mut last: Option<PendingPlan> = None;
    let mut answered = std::collections::HashSet::<String>::new();
    for line in s.split('\n') {
        if !line.contains("ExitPlanMode") && !line.contains("tool_result") {
            continue;
        }
        let Ok(o) = serde_json::from_str::<Value>(line) else { continue };
        let Some(items) = o.get("message").and_then(|m| m.get("content")).and_then(|c| c.as_array()) else { continue };
        for x in items {
            let ty = x.get("type").and_then(|v| v.as_str()).unwrap_or("");
            if ty == "tool_use" && x.get("name").and_then(|v| v.as_str()) == Some("ExitPlanMode") {
                if let Some(plan) = x.get("input").and_then(|i| i.get("plan")).and_then(|p| p.as_str()) {
                    if !plan.trim().is_empty() {
                        let id = x.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let ulen = plan.encode_utf16().count();
                        last = Some(PendingPlan {
                            id,
                            plan: slice_utf16(plan, 60_000),
                            truncated: ulen > 60_000,
                            at: parse_ts(&o),
                        });
                    }
                }
            } else if ty == "tool_result" {
                if let Some(tid) = x.get("tool_use_id").and_then(|v| v.as_str()).filter(|t| !t.is_empty()) {
                    answered.insert(tid.to_string());
                }
            }
        }
    }
    last.filter(|p| !answered.contains(&p.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_times() {
        assert_eq!(parse_iso("1970-01-01T00:00:01.5Z"), Some(1500));
        assert_eq!(parse_iso("2026-11-27T01:00:00.000+09:00"), parse_iso("2026-11-26T16:00:00Z"));
        assert_eq!(parse_iso("Invalid"), None);
    }

    #[test]
    fn reads_only_the_new_part() {
        let d = std::env::temp_dir().join(format!("blh-act-{}", crate::util::random_hex(4)));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("s.jsonl");
        let user = r#"{"type":"user","timestamp":"2026-11-27T00:00:00Z","message":{"content":"作業して"}}"#;
        let summary = r#"{"type":"user","isCompactSummary":true,"message":{"content":"ひみつの要約"}}"#;
        let edit = r#"{"type":"assistant","timestamp":"2099-01-01T00:00:00Z","message":{"content":[{"type":"text","text":"直します"},{"type":"tool_use","name":"Edit","input":{"file_path":"C:\\w\\a.js"}}]}}"#;
        std::fs::write(&f, format!("{user}\n{summary}\n")).unwrap();
        let r = ActivityReader::default();
        let a = r.read(&f);
        assert_eq!(a["lastUserPrompt"], "作業して");
        use std::io::Write;
        let mut h = std::fs::OpenOptions::new().append(true).open(&f).unwrap();
        write!(h, "{edit}\n{{\"type\":\"user\"").unwrap(); // 書きかけの行は、まだ読まない
        let a = r.read(&f);
        assert_eq!(a["lastAssistantText"], "直します");
        assert_eq!(a["edited"][0]["path"], "C:\\w\\a.js");
        assert_eq!(a["tools"], 1);
        let conv = read_conversation(&f, 6000);
        assert!(conv.contains("人：作業して"));
        assert!(conv.contains("会話が要約されました"));
        assert!(!conv.contains("ひみつの要約"), "{conv}");
        assert!(conv.contains("（ツール：Edit）"));
    }

    #[test]
    fn commands_are_recent_and_include_powershell() {
        let d = std::env::temp_dir().join(format!("blh-act-{}", crate::util::random_hex(4)));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("s.jsonl");
        let old = r#"{"type":"assistant","timestamp":"2000-01-01T00:00:00Z","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":"old-cmd"}}]}}"#;
        let ps = r#"{"type":"assistant","timestamp":"2099-01-01T00:00:00Z","message":{"content":[{"type":"tool_use","name":"PowerShell","input":{"command":"Get-ChildItem"}}]}}"#;
        std::fs::write(&f, format!("{old}\n{ps}\n")).unwrap();
        let a = ActivityReader::default().read(&f);
        let cmds: Vec<&str> = a["commands"].as_array().unwrap().iter().filter_map(|c| c["command"].as_str()).collect();
        assert_eq!(cmds, vec!["Get-ChildItem"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn conflicts_and_fit() {
        let items = vec![
            json!({ "id": "a", "name": "A", "edited": [{ "path": "C:/w/x.js", "at": 0 }], "claims": [{ "areas": ["C:/w/docs"] }] }),
            json!({ "id": "b", "name": "B", "edited": [{ "path": "c:\\w\\x.js", "at": 0 }], "claims": [{ "areas": ["C:/w/docs/a.md"] }] }),
        ];
        let c = find_conflicts(&items);
        assert!(c.iter().any(|x| x["kind"] == "file"));
        assert!(c.iter().any(|x| x["kind"] == "claim"));
        let lines: Vec<String> = vec![format!("[--:--] 人：{}", "一".repeat(30)), "[--:--] Claude：二二二二二二".into()];
        let s = fit_lines(&lines, 45);
        assert!(s.starts_with(MORE));
        assert!(s.ends_with("Claude：二二二二二二"), "{s}");
        // 最後の 1 件だけで長すぎる：その発言の先頭から出す（見出しを残す）
        let s = fit_lines(&lines, 30);
        assert_eq!(s, format!("{MORE}
[--:--] Clau…"));
        assert!(s.ends_with('…'));
    }
}
