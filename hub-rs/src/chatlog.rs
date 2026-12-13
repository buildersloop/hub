// 会話の記録（chat log）：Claude Code の会話の記録（.jsonl。既定で 30 日で消える）から、
// 人と Claude の発言・使ったツールの名前（中身は残さない）・AI 同士の連絡（session_send）を写して、
// 消えない形で 1 日 1 ファイル（log\<YYYY-MM-DD>.jsonl）に積み上げる。
//
// 安全：
//  - MCP のツールからは読めないようにする（全事業の会話・貼り付けた秘密の値が入りうるため）。mcp.rs は、このファイルに触れない。
//  - log フォルダ（とその中）は、作業フォルダ・登録フォルダにできない（親は可。MCP の dir_tree も、log フォルダは見せない）。
//  - 残すのは、文字の会話・ツールの名前・連絡だけ。ツールの引数・結果・thinking・要約の本文・Hub の合言葉・接続の秘密の値は残さない。
use anyhow::{bail, Result};
use parking_lot::Mutex;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::activity::{flag, human_text, is_compact_summary, parse_iso, text_of};
use crate::store::fix_lone_surrogates;
use crate::util::{clean_label, format_local_iso, local_day, now_ms, random_hex};

/// 1 回の見回りで、1 つの記録ファイルから読む上限（画面を止めないため。残りは次の回に）
const MAX_CHUNK: u64 = 8 * 1024 * 1024;
/// 画面へ返す最大行数
pub const MAX_READ_LIMIT: usize = 2000;
const SUMMARY_TEXT: &str = "ここで会話が要約されました";
const OFFSETS_FILE: &str = ".offsets.json";

/// 置き場がどこに決まったか（操作ログと画面に出すため）
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DirSource {
    /// アプリのフォルダ（exe のあるフォルダ）の log
    Exe,
    /// アプリのフォルダに書けないため、Hub のデータのフォルダの log
    Fallback,
    /// 試験用（環境変数 BL_HUB_USERDATA）の log
    UserData,
}

impl DirSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            DirSource::Exe => "exe",
            DirSource::Fallback => "fallback",
            DirSource::UserData => "userdata",
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            DirSource::Exe => "アプリのフォルダ",
            DirSource::Fallback => "データのフォルダ（アプリのフォルダに書けないため）",
            DirSource::UserData => "データのフォルダ（BL_HUB_USERDATA）",
        }
    }
}

/// フォルダに書けるか（作って、小さな試しファイルを書いて消す）
fn dir_writable(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(format!(".write-probe-{}", random_hex(4)));
    match std::fs::write(&probe, b"") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// 会話の記録の置き場を決める：
/// 1. 試験（BL_HUB_USERDATA がある、または単体試験のとき）→ <data_dir>\log
/// 2. exe のあるフォルダの log に書ける → <exe のフォルダ>\log
/// 3. 書けない（Program Files など）→ <data_dir>\log
pub fn resolve_log_dir(data_dir: &Path) -> (PathBuf, DirSource) {
    let use_userdata = cfg!(test) || std::env::var_os("BL_HUB_USERDATA").is_some();
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    resolve_log_dir_with(exe_dir.as_deref(), data_dir, use_userdata)
}

pub fn resolve_log_dir_with(exe_dir: Option<&Path>, data_dir: &Path, use_userdata: bool) -> (PathBuf, DirSource) {
    if use_userdata {
        return (data_dir.join("log"), DirSource::UserData);
    }
    if let Some(ed) = exe_dir {
        let cand = ed.join("log");
        if dir_writable(&cand) {
            return (cand, DirSource::Exe);
        }
    }
    (data_dir.join("log"), DirSource::Fallback)
}

/// 日付の文字列（YYYY-MM-DD）の検査（パスに使うため、厳しく確かめる）
pub fn is_valid_day(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(|c| c.is_ascii_digit());
    if !digits(0..4) || !digits(5..7) || !digits(8..10) {
        return false;
    }
    let mo: u32 = s[5..7].parse().unwrap_or(0);
    let d: u32 = s[8..10].parse().unwrap_or(0);
    (1..=12).contains(&mo) && (1..=31).contains(&d)
}

/// 記録の 1 行に付ける、セッションの情報
#[derive(Clone, Debug)]
pub struct SessionMeta {
    pub business: String,
    pub business_name: String,
    pub session: String,
    pub name: String,
    pub role: String,
    /// /clear などで会話の ID が変わったときだけ入れる
    pub conv: Option<String>,
}

/// AI 同士の連絡（session_send）の記録用
#[derive(Clone, Debug)]
pub struct SendMeta {
    pub business: String,
    pub business_name: String,
    pub from: String,
    pub from_id: String,
    pub to: String,
    pub to_id: String,
    pub to_role: String,
    pub status: &'static str,
    pub text: String,
}

/// Claude Code の会話の記録（.jsonl）の 1 行から、残す行（日付, JSON）を取り出す。
/// activity.rs の read_conversation と同じ規則（human_text・is_compact_summary・isSidechain／isMeta を除く）。
pub fn extract_entries(line: &str, meta: &SessionMeta, fallback_ms: i64) -> Vec<(String, Value)> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let o: Value = match serde_json::from_str(trimmed) {
        Ok(v) => v,
        Err(_) => match serde_json::from_str(&fix_lone_surrogates(trimmed)) {
            Ok(v) => v,
            Err(_) => return Vec::new(),
        },
    };
    // サブエージェント・内部の行は残さない
    if flag(&o, "isSidechain") || flag(&o, "isMeta") {
        return Vec::new();
    }
    let ts_str = o.get("timestamp").and_then(|t| t.as_str()).map(str::trim).filter(|s| !s.is_empty());
    let (at, day) = match ts_str {
        // 時刻は、連絡（send）の行と同じく、その PC の時刻の形にそろえる（読めない形は、そのまま）
        Some(s) => match parse_iso(s) {
            Some(ms) => (format_local_iso(ms), local_day(ms)),
            None => (s.to_string(), local_day(fallback_ms)),
        },
        None => (format_local_iso(fallback_ms), local_day(fallback_ms)),
    };
    let make_base = |kind: &str| -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("at".into(), json!(at));
        m.insert("kind".into(), json!(kind));
        m.insert("business".into(), json!(meta.business));
        m.insert("businessName".into(), json!(clean_label(&meta.business_name, 40)));
        m.insert("session".into(), json!(meta.session));
        if let Some(c) = meta.conv.as_deref().filter(|c| !c.is_empty() && *c != meta.session) {
            m.insert("conv".into(), json!(c));
        }
        m.insert("name".into(), json!(clean_label(&meta.name, 80)));
        m.insert("role".into(), json!(clean_label(&meta.role, 40)));
        m
    };

    let mut out = Vec::new();
    match o.get("type").and_then(|t| t.as_str()) {
        Some("user") => {
            if is_compact_summary(&o) {
                let mut m = make_base("summary");
                m.insert("text".into(), json!(SUMMARY_TEXT));
                out.push((day, Value::Object(m)));
            } else {
                let t = human_text(&o);
                let t = if t.is_empty() { pasted_text(&o) } else { t };
                if !t.is_empty() {
                    let mut m = make_base("user");
                    if t.starts_with("【送信元：") {
                        m.insert("fromAgent".into(), json!(true));
                    }
                    m.insert("text".into(), json!(t));
                    out.push((day, Value::Object(m)));
                }
            }
        }
        Some("assistant") => {
            let content = o.get("message").and_then(|m| m.get("content")).unwrap_or(&Value::Null);
            let t = text_of(content);
            let t = t.trim();
            if !t.is_empty() {
                let mut m = make_base("claude");
                m.insert("text".into(), json!(t));
                out.push((day.clone(), Value::Object(m)));
            }
            // ツールの名前だけを残す（引数・結果は残さない）
            let tools: Vec<String> = content
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter(|c| c.get("type").and_then(|x| x.as_str()) == Some("tool_use"))
                        .filter_map(|c| c.get("name").and_then(|x| x.as_str()).filter(|n| !n.is_empty()).map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            if !tools.is_empty() {
                let mut m = make_base("tools");
                m.insert("tools".into(), json!(tools));
                out.push((day, Value::Object(m)));
            }
        }
        _ => {}
    }
    out
}

/// AI 同士の連絡（session_send）の 1 行を作る
pub fn make_send_entry(s: &SendMeta, at_ms: i64) -> (String, Value) {
    let at = format_local_iso(at_ms);
    let day = local_day(at_ms);
    let to_clean = clean_label(&s.to, 80);
    let mut m = Map::new();
    m.insert("at".into(), json!(at));
    m.insert("kind".into(), json!("send"));
    m.insert("business".into(), json!(s.business));
    m.insert("businessName".into(), json!(clean_label(&s.business_name, 40)));
    m.insert("session".into(), json!(s.to_id));
    m.insert("name".into(), json!(to_clean));
    m.insert("role".into(), json!(clean_label(&s.to_role, 40)));
    m.insert("from".into(), json!(clean_label(&s.from, 80)));
    m.insert("fromId".into(), json!(s.from_id));
    m.insert("to".into(), json!(to_clean));
    m.insert("toId".into(), json!(s.to_id));
    m.insert("status".into(), json!(s.status));
    m.insert("text".into(), json!(s.text));
    (day, Value::Object(m))
}

pub struct ChatLog {
    dir: PathBuf,
    source: DirSource,
    /// 日ごとのファイルへの書き足しと .offsets.json の更新を直列にする
    write_lock: Mutex<()>,
    /// 定期の写しと終了時の写しが重ならないようにする
    sync_lock: Mutex<()>,
    /// 記録のファイル（パス）→ どこまで読んだか（バイト数）
    offsets: Mutex<HashMap<String, u64>>,
    /// /clear などで見つけた、Hub のセッション ID とは別の会話の ID
    extra_convs: Mutex<HashMap<String, HashSet<String>>>,
    /// アプリ終了で閉じたあとは、書き込みも写しもしない
    closed: AtomicBool,
}

impl ChatLog {
    pub fn new(data_dir: &Path) -> Self {
        let (dir, source) = resolve_log_dir(data_dir);
        Self::with_dir(dir, source)
    }

    pub fn with_dir(dir: PathBuf, source: DirSource) -> Self {
        let offsets = load_offsets(&dir);
        Self {
            dir,
            source,
            write_lock: Mutex::new(()),
            sync_lock: Mutex::new(()),
            offsets: Mutex::new(offsets),
            extra_convs: Mutex::new(HashMap::new()),
            closed: AtomicBool::new(false),
        }
    }

    /// 終了時に閉じる（いま書いている最中の分が終わるのを待ってから、以降の書き込みを止める）
    pub fn close(&self) {
        let _sg = self.sync_lock.lock();
        let _wg = self.write_lock.lock();
        self.closed.store(true, Ordering::SeqCst);
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn source(&self) -> DirSource {
        self.source
    }

    /// /clear などで変わった会話の ID を覚える（止めたあとも写せるように）
    pub fn note_conv(&self, session_id: &str, conv_id: &str) {
        if conv_id.is_empty() || conv_id == session_id {
            return;
        }
        self.extra_convs.lock().entry(session_id.to_string()).or_default().insert(conv_id.to_string());
    }

    pub fn extra_convs_of(&self, session_id: &str) -> Vec<String> {
        self.extra_convs.lock().get(session_id).map(|s| s.iter().cloned().collect()).unwrap_or_default()
    }

    /// 1 つの会話の記録（.jsonl）の増えた分を写す（1 回 8MB まで）。写した行数を返す。
    pub fn sync_file(&self, file: &Path, meta: &SessionMeta) -> Result<usize> {
        self.sync_file_counted(file, meta).map(|(n, _)| n)
    }

    /// sync_file と同じ。（写した行数, 読み進めたバイト数）を返す（1 回の見回りで読む量の上限に使う）
    pub fn sync_file_counted(&self, file: &Path, meta: &SessionMeta) -> Result<(usize, u64)> {
        let _sg = self.sync_lock.lock();
        if self.closed.load(Ordering::SeqCst) {
            return Ok((0, 0));
        }
        self.sync_file_inner(file, meta, MAX_CHUNK)
    }

    fn sync_file_inner(&self, file: &Path, meta: &SessionMeta, max_chunk: u64) -> Result<(usize, u64)> {
        let Ok(fmeta) = std::fs::metadata(file) else { return Ok((0, 0)) };
        let size = fmeta.len();
        let key = file.to_string_lossy().to_string();
        let mut offset = self.offsets.lock().get(&key).copied().unwrap_or(0);
        if size == offset {
            return Ok((0, 0));
        }
        if size < offset {
            // ファイルが小さくなった（書き直された）：最初から読み直す（改行が無いまま戻っても古い位置が残らないよう、先に 0 を保存）
            offset = 0;
            let _wg = self.write_lock.lock();
            self.offsets.lock().insert(key.clone(), 0);
            self.save_offsets_locked()?;
        }
        let to_read = (size - offset).min(max_chunk);
        let mut f = std::fs::File::open(file)?;
        f.seek(SeekFrom::Start(offset))?;
        let mut buf = Vec::with_capacity(to_read as usize);
        Read::by_ref(&mut f).take(to_read).read_to_end(&mut buf)?;
        // 最後の改行までを読む（書きかけの最後の行は、次の回に回す）
        let end = buf.iter().rposition(|&b| b == b'\n').map(|i| i + 1).unwrap_or(0);
        if end == 0 {
            // 1 行が max_chunk を超えて改行が無いとき（巨大な base64 の tool_result 等）：次の改行まで読み飛ばして詰まらないようにする
            if (buf.len() as u64) >= max_chunk {
                if let Some(skip) = skip_to_newline(&mut f)? {
                    let new_off = offset + buf.len() as u64 + skip;
                    let _wg = self.write_lock.lock();
                    self.offsets.lock().insert(key, new_off);
                    self.save_offsets_locked()?;
                    return Ok((0, buf.len() as u64 + skip));
                }
            }
            return Ok((0, buf.len() as u64));
        }

        let fallback_ms = now_ms();
        let mut by_day: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut count = 0usize;
        for line in String::from_utf8_lossy(&buf[..end]).split('\n') {
            for (day, val) in extract_entries(line, meta, fallback_ms) {
                if is_valid_day(&day) {
                    if let Ok(s) = serde_json::to_string(&val) {
                        by_day.entry(day).or_default().push(s);
                        count += 1;
                    }
                }
            }
        }

        let new_off = offset + end as u64;
        let _wg = self.write_lock.lock();
        if !by_day.is_empty() {
            std::fs::create_dir_all(&self.dir)?;
            for (day, lines) in &by_day {
                self.append_lines_locked(day, lines)?;
            }
        }
        self.offsets.lock().insert(key, new_off);
        self.save_offsets_locked()?;
        Ok((count, end as u64))
    }

    /// AI 同士の連絡（session_send）の 1 行を書き足す
    pub fn record_send(&self, meta: &SendMeta) -> Result<()> {
        let (day, val) = make_send_entry(meta, now_ms());
        if !is_valid_day(&day) {
            return Ok(());
        }
        let line = serde_json::to_string(&val)?;
        let _wg = self.write_lock.lock();
        if self.closed.load(Ordering::SeqCst) {
            return Ok(());
        }
        std::fs::create_dir_all(&self.dir)?;
        self.append_lines_locked(&day, &[line])
    }

    fn append_lines_locked(&self, day: &str, lines: &[String]) -> Result<()> {
        let path = self.dir.join(format!("{day}.jsonl"));
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&path)?;
        for l in lines {
            writeln!(f, "{l}")?;
        }
        Ok(())
    }

    /// どこまで読んだかを原子的に書く（一時ファイル → 置き換え。store.rs と同じやり方）
    fn save_offsets_locked(&self) -> Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let text = {
            let m = self.offsets.lock();
            serde_json::to_string_pretty(&*m)?
        };
        let path = self.dir.join(OFFSETS_FILE);
        let tmp = PathBuf::from(format!("{}.{}.tmp", path.display(), random_hex(4)));
        std::fs::write(&tmp, text.as_bytes())?;
        if let Err(e) = std::fs::rename(&tmp, &path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.into());
        }
        Ok(())
    }

    /// 記録のある日付の一覧（新しい順）
    pub fn list_days(&self) -> Vec<String> {
        let Ok(rd) = std::fs::read_dir(&self.dir) else { return Vec::new() };
        let mut days: Vec<String> = rd
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                let stem = name.strip_suffix(".jsonl")?;
                if is_valid_day(stem) {
                    Some(stem.to_string())
                } else {
                    None
                }
            })
            .collect();
        days.sort();
        days.reverse();
        days
    }

    /// 指定した日の記録を読む（事業・セッション・言葉で絞り込み。最大 2000 行、新しい方から）
    pub fn read_day(&self, day: &str, business: Option<&str>, session: Option<&str>, q: Option<&str>, limit: usize) -> Result<Vec<Value>> {
        if !is_valid_day(day) {
            bail!("日付の形が正しくありません（YYYY-MM-DD）");
        }
        let path = self.dir.join(format!("{day}.jsonl"));
        let Ok(f) = std::fs::File::open(&path) else { return Ok(Vec::new()) };
        let cap = limit.clamp(1, MAX_READ_LIMIT);
        let biz = business.filter(|s| !s.is_empty());
        let sess = session.filter(|s| !s.is_empty());
        let needle = q.map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty());

        let mut ring: VecDeque<Value> = VecDeque::with_capacity(cap.min(256));
        let reader = BufReader::new(f);
        for line in reader.lines() {
            let Ok(l) = line else { continue };
            let trimmed = l.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(trimmed) else { continue };
            if let Some(b) = biz {
                if v.get("business").and_then(|x| x.as_str()) != Some(b) {
                    continue;
                }
            }
            if let Some(s) = sess {
                let hit = v.get("session").and_then(|x| x.as_str()) == Some(s)
                    || v.get("toId").and_then(|x| x.as_str()) == Some(s)
                    || v.get("fromId").and_then(|x| x.as_str()) == Some(s);
                if !hit {
                    continue;
                }
            }
            if let Some(ref nd) = needle {
                if !matches_query(&v, nd) {
                    continue;
                }
            }
            // 同じセッションの、続いたツールの行は 1 行にまとめる（ツールの行ばかりで、2000 行が埋まらないように）
            if v.get("kind").and_then(|x| x.as_str()) == Some("tools") {
                if let Some(last) = ring.back_mut() {
                    let same = last.get("kind").and_then(|x| x.as_str()) == Some("tools") && last.get("session") == v.get("session");
                    if same {
                        if let (Some(a), Some(b)) = (last.get_mut("tools").and_then(|x| x.as_array_mut()), v.get("tools").and_then(|x| x.as_array())) {
                            a.extend(b.iter().cloned());
                        }
                        continue;
                    }
                }
            }
            if ring.len() == cap {
                ring.pop_front();
            }
            ring.push_back(v);
        }
        // 新しい方から返す
        Ok(ring.into_iter().rev().collect())
    }
}

/// 人が貼り付けた文（<pasted_content …> で包まれている。仲間の報告を貼ることが多い）。
/// human_text は「<」で始まる発言（Claude Code の内部の知らせ）を除くため、貼り付けだけを、ここで拾う（包みのタグは外す）
fn pasted_text(o: &Value) -> String {
    if o.get("type").and_then(|t| t.as_str()) != Some("user") || crate::activity::is_not_human(o) {
        return String::new();
    }
    let t = text_of(o.get("message").and_then(|m| m.get("content")).unwrap_or(&Value::Null));
    let t = t.trim();
    if !t.starts_with("<pasted_content") {
        return String::new();
    }
    static TAG: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = TAG.get_or_init(|| regex::Regex::new(r"</?pasted_content[^>]*>").unwrap());
    re.replace_all(t, "").trim().to_string()
}

fn load_offsets(dir: &Path) -> HashMap<String, u64> {
    let path = dir.join(OFFSETS_FILE);
    std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// 次の改行までのバイト数（改行を含む）。改行がまだ来ていなければ None
fn skip_to_newline(f: &mut std::fs::File) -> Result<Option<u64>> {
    let mut skipped = 0u64;
    let mut chunk = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut chunk)?;
        if n == 0 {
            return Ok(None);
        }
        if let Some(i) = chunk[..n].iter().position(|&b| b == b'\n') {
            return Ok(Some(skipped + i as u64 + 1));
        }
        skipped += n as u64;
    }
}

fn matches_query(v: &Value, needle_lower: &str) -> bool {
    for k in ["text", "name", "role", "businessName", "from", "to"] {
        if let Some(s) = v.get(k).and_then(|x| x.as_str()) {
            if s.to_lowercase().contains(needle_lower) {
                return true;
            }
        }
    }
    if let Some(arr) = v.get("tools").and_then(|x| x.as_array()) {
        for t in arr {
            if let Some(s) = t.as_str() {
                if s.to_lowercase().contains(needle_lower) {
                    return true;
                }
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("blh-chatlog-{name}-{}", random_hex(4)));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn sample_meta() -> SessionMeta {
        SessionMeta {
            business: "hub".into(),
            business_name: "Hub\n【偽見出し】".into(),
            session: "sess-1".into(),
            name: "開発\t担当".into(),
            role: "開発\r\n役割".into(),
            conv: None,
        }
    }

    #[test]
    fn keeps_pasted_text_but_not_internal_notices() {
        let meta = sample_meta();
        // 貼り付けた仲間の報告は残す（包みのタグは外す）
        let pasted = r#"{"type":"user","timestamp":"2026-11-27T07:51:00.000Z","message":{"content":"<pasted_content id=\"ab12\">\n【送信元：レビュー】合流してよい\n</pasted_content>\nよろしく"}}"#;
        let rows = extract_entries(pasted, &meta, 0);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].1["kind"], "user");
        assert_eq!(rows[0].1["fromAgent"], true);
        assert_eq!(rows[0].1["text"], "【送信元：レビュー】合流してよい\n\nよろしく");
        // Claude Code の内部の知らせ（< で始まる）は残さない
        let notice = r#"{"type":"user","timestamp":"2026-11-27T07:52:00.000Z","message":{"content":"<task-notification><task-id>x</task-id></task-notification>"}}"#;
        assert!(extract_entries(notice, &meta, 0).is_empty());
    }

    #[test]
    fn read_day_merges_consecutive_tool_rows_of_a_session() {
        let d = tmpdir("merge");
        let cl = ChatLog::with_dir(d.clone(), DirSource::UserData);
        let day = local_day(now_ms());
        let row = |kind: &str, sess: &str, tools: &[&str]| json!({ "at": "x", "kind": kind, "session": sess, "tools": tools, "text": "t" }).to_string();
        let lines = vec![row("claude", "a", &[]), row("tools", "a", &["Bash"]), row("tools", "a", &["Read", "Bash"]), row("tools", "b", &["Edit"]), row("tools", "a", &["Grep"])];
        cl.append_lines_locked(&day, &lines).unwrap();
        let got = cl.read_day(&day, None, None, None, 100).unwrap();
        // 新しい順：a の Grep／b の Edit／a の Bash・Read・Bash（まとめた）／a の claude
        assert_eq!(got.len(), 4);
        assert_eq!(got[2]["tools"], json!(["Bash", "Read", "Bash"]));
        assert_eq!(got[1]["tools"], json!(["Edit"]));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn extracts_only_expected_rows_from_transcript_sample() {
        let meta = sample_meta();
        let lines = [
            // 人の発言
            r#"{"type":"user","timestamp":"2026-11-27T07:51:00.123Z","message":{"content":"テストして"}}"#,
            // 仲間からの連絡（user として入る → fromAgent:true）
            r#"{"type":"user","timestamp":"2026-11-27T07:52:00.000Z","message":{"content":"【送信元：レビュー】確認しました"}}"#,
            // tool_result（残さない）
            r#"{"type":"user","timestamp":"2026-11-27T07:53:00.000Z","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"秘密のファイル中身"}]}}"#,
            // isMeta（残さない）
            r#"{"type":"user","isMeta":true,"timestamp":"2026-11-27T07:54:00.000Z","message":{"content":"内部メタ情報"}}"#,
            // isSidechain（サブエージェント：user も assistant も残さない）
            r#"{"type":"user","isSidechain":true,"timestamp":"2026-11-27T07:55:00.000Z","message":{"content":"サブエージェントの指示"}}"#,
            r#"{"type":"assistant","isSidechain":true,"timestamp":"2026-11-27T07:55:01.000Z","message":{"content":[{"type":"text","text":"サブエージェントの返事"}]}}"#,
            // 要約（本文は残さず、定型文だけ）
            r#"{"type":"user","isCompactSummary":true,"timestamp":"2026-11-27T07:56:00.000Z","message":{"content":"ここまでの長い要約の本文"}}"#,
            // Claude の返事（thinking は残さない、text は残す、tool_use は名前だけ・input は残さない）
            r#"{"type":"assistant","timestamp":"2026-11-27T07:57:00.000Z","message":{"content":[{"type":"thinking","thinking":"頭の中の考え"},{"type":"text","text":"直しました"},{"type":"tool_use","id":"t2","name":"Bash","input":{"command":"echo secret_cmd"}},{"type":"tool_use","id":"t3","name":"Read","input":{"file_path":"C:\\secret.txt"}}]}}"#,
        ];

        let mut rows = Vec::new();
        for l in lines {
            rows.extend(extract_entries(l, &meta, 0));
        }

        assert_eq!(rows.len(), 5, "残るのは 5 行だけ：{rows:?}");
        // 1: 人の発言（clean_label も効いている）
        assert_eq!(rows[0].1["kind"], "user");
        assert_eq!(rows[0].1["text"], "テストして");
        assert!(rows[0].1.get("fromAgent").is_none());
        assert_eq!(rows[0].1["businessName"], "Hub 偽見出し");
        assert_eq!(rows[0].1["name"], "開発 担当");
        assert_eq!(rows[0].1["role"], "開発 役割");
        // 時刻は、その PC の時刻の形にそろえる
        assert_eq!(rows[0].1["at"], json!(format_local_iso(parse_iso("2026-11-27T07:51:00.123Z").unwrap())));

        // 2: 仲間からの連絡
        assert_eq!(rows[1].1["kind"], "user");
        assert_eq!(rows[1].1["fromAgent"], true);
        assert_eq!(rows[1].1["text"], "【送信元：レビュー】確認しました");

        // 3: 要約
        assert_eq!(rows[2].1["kind"], "summary");
        assert_eq!(rows[2].1["text"], SUMMARY_TEXT);

        // 4: Claude の文
        assert_eq!(rows[3].1["kind"], "claude");
        assert_eq!(rows[3].1["text"], "直しました");

        // 5: ツール（名前だけ）
        assert_eq!(rows[4].1["kind"], "tools");
        assert_eq!(rows[4].1["tools"], json!(["Bash", "Read"]));

        // 残してはいけないものが一切入っていない
        let all = serde_json::to_string(&rows).unwrap();
        for forbidden in ["秘密のファイル中身", "内部メタ情報", "サブエージェント", "長い要約の本文", "頭の中の考え", "secret_cmd", "secret.txt"] {
            assert!(!all.contains(forbidden), "{forbidden} が残っています：{all}");
        }
    }

    #[test]
    fn incremental_partial_and_truncated_sync() {
        let d = tmpdir("inc");
        let log_dir = d.join("log");
        let tr = d.join("conv.jsonl");
        let cl = ChatLog::with_dir(log_dir.clone(), DirSource::UserData);
        let meta = SessionMeta {
            business: "hub".into(),
            business_name: "Hub".into(),
            session: "s1".into(),
            name: "開発".into(),
            role: "開発".into(),
            conv: Some("conv-new".into()),
        };

        // 1 回目：1 行＋書きかけの 2 行目（改行なし）
        let l1 = r#"{"type":"user","timestamp":"2026-11-27T07:00:00.000Z","message":{"content":"1つ目"}}"#;
        let l2_head = r#"{"type":"assistant","timestamp":"2026-11-27T07:01:00.000Z","message":{"content":[{"type":"text","text":"2つ"#;
        let l2_tail = r#"目"}]}}"#;
        std::fs::write(&tr, format!("{l1}\n{l2_head}")).unwrap();

        let n1 = cl.sync_file(&tr, &meta).unwrap();
        assert_eq!(n1, 1);
        let day = cl.list_days()[0].clone();
        let r1 = cl.read_day(&day, None, None, None, 100).unwrap();
        assert_eq!(r1.len(), 1);
        assert_eq!(r1[0]["text"], "1つ目");
        assert_eq!(r1[0]["conv"], "conv-new");

        // 2 回目：残りの改行と 3 行目を書き足す → 増えた分だけ（1つ目は二重に書かれない）
        let l3 = r#"{"type":"user","timestamp":"2026-11-27T07:02:00.000Z","message":{"content":"3つ目"}}"#;
        {
            let mut h = std::fs::OpenOptions::new().append(true).open(&tr).unwrap();
            write!(h, "{l2_tail}\n{l3}\n").unwrap();
        }
        let n2 = cl.sync_file(&tr, &meta).unwrap();
        assert_eq!(n2, 2);
        let r2 = cl.read_day(&day, None, None, None, 100).unwrap();
        assert_eq!(r2.len(), 3);
        // 新しい方から返る
        assert_eq!(r2[0]["text"], "3つ目");
        assert_eq!(r2[1]["text"], "2つ目");
        assert_eq!(r2[2]["text"], "1つ目");

        // 変化なし → 0 件
        assert_eq!(cl.sync_file(&tr, &meta).unwrap(), 0);

        // .offsets.json が保存され、再読込しても位置を覚えている
        let cl2 = ChatLog::with_dir(log_dir.clone(), DirSource::UserData);
        assert_eq!(cl2.sync_file(&tr, &meta).unwrap(), 0);

        // ファイルが小さくなった（書き直された）→ 最初から読み直す
        let l4 = r#"{"type":"user","timestamp":"2026-11-27T07:03:00.000Z","message":{"content":"書き直し"}}"#;
        std::fs::write(&tr, format!("{l4}\n")).unwrap();
        assert_eq!(cl2.sync_file(&tr, &meta).unwrap(), 1);
        let r3 = cl2.read_day(&day, None, None, None, 100).unwrap();
        assert_eq!(r3.len(), 4);
        assert_eq!(r3[0]["text"], "書き直し");

        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn send_entry_shape_and_filtering() {
        let d = tmpdir("send");
        let cl = ChatLog::with_dir(d.join("log"), DirSource::UserData);
        let sm = SendMeta {
            business: "hub".into(),
            business_name: "Hub【本物】".into(),
            from: "開発\n担当".into(),
            from_id: "s-from".into(),
            to: "レビュー".into(),
            to_id: "s-to".into(),
            to_role: "レビュー".into(),
            status: "queued",
            text: "PR を見てください".into(),
        };
        cl.record_send(&sm).unwrap();
        let days = cl.list_days();
        assert_eq!(days.len(), 1);
        let rows = cl.read_day(&days[0], Some("hub"), Some("s-from"), Some("見て"), 50).unwrap();
        assert_eq!(rows.len(), 1);
        let r = &rows[0];
        assert_eq!(r["kind"], "send");
        assert_eq!(r["businessName"], "Hub本物");
        assert_eq!(r["from"], "開発 担当");
        assert_eq!(r["fromId"], "s-from");
        assert_eq!(r["to"], "レビュー");
        assert_eq!(r["toId"], "s-to");
        assert_eq!(r["status"], "queued");
        assert_eq!(r["text"], "PR を見てください");
        assert!(r["at"].as_str().unwrap().contains('T'));

        // パス越えの日付は断る
        assert!(cl.read_day("../secret", None, None, None, 10).is_err());
        assert!(cl.read_day("2026-13-99", None, None, None, 10).is_err());

        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn mcp_never_touches_chatlog() {
        // MCP のツールからは、会話の記録を読めないようにする（全事業の会話・秘密の値が入りうるため）
        let src = include_str!("mcp.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(!code.contains("chatlog") && !code.contains("chat_log"), "mcp.rs は会話の記録に触れない");
        let tools = include_str!("../mcp-tools.json");
        assert!(!tools.contains("chatlog") && !tools.contains("chat_log"), "mcp-tools.json に会話の記録のツールを足さない");
    }

    #[test]
    fn log_dir_is_rejected_by_assert_safe_folder() {
        let d = tmpdir("safe");
        let data_dir = d.join("data");
        let exe_dir = d.join("app");
        let log_dir = exe_dir.join("log");
        let sub_dir = log_dir.join("sub");
        let work_dir = d.join("work");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&sub_dir).unwrap();
        std::fs::create_dir_all(&work_dir).unwrap();

        let (store, _) = crate::store::Store::open(data_dir.join("hub.json"), Some(work_dir.clone())).unwrap();
        let (hub, _rx) = crate::hub::Hub::new_with_chatlog(store, Box::new(|_, _| {}), ChatLog::with_dir(log_dir.clone(), DirSource::Exe));

        // log フォルダ自身・その中は断る。親（exe を置いたフォルダ）は、作業フォルダの中に exe を置いた人が困るため、断らない
        assert!(hub.assert_safe_folder(&log_dir.to_string_lossy()).is_err(), "log フォルダ自身");
        assert!(hub.assert_safe_folder(&sub_dir.to_string_lossy()).is_err(), "log フォルダの中");
        assert!(hub.assert_safe_folder(&exe_dir.to_string_lossy()).is_ok(), "log フォルダの親");
        // 無関係な作業フォルダは通る
        assert!(hub.assert_safe_folder(&work_dir.to_string_lossy()).is_ok());

        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn resolves_exe_dir_or_falls_back() {
        let d = tmpdir("resolve");
        let exe = d.join("exe");
        let data = d.join("data");
        std::fs::create_dir_all(&exe).unwrap();
        std::fs::create_dir_all(&data).unwrap();

        let (p1, s1) = resolve_log_dir_with(Some(&exe), &data, false);
        assert_eq!(s1, DirSource::Exe);
        assert_eq!(p1, exe.join("log"));

        let (p2, s2) = resolve_log_dir_with(Some(&exe), &data, true);
        assert_eq!(s2, DirSource::UserData);
        assert_eq!(p2, data.join("log"));

        let (p3, s3) = resolve_log_dir_with(None, &data, false);
        assert_eq!(s3, DirSource::Fallback);
        assert_eq!(p3, data.join("log"));

        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn send_from_agent_logs_queued_and_skips_rejected() {
        let d = tmpdir("hubsend");
        let data_dir = d.join("data");
        let work_dir = d.join("work");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&work_dir).unwrap();
        let (store, _) = crate::store::Store::open(data_dir.join("hub.json"), Some(work_dir.clone())).unwrap();
        let (hub, _rx) = crate::hub::Hub::new_with_chatlog(store, Box::new(|_, _| {}), ChatLog::with_dir(data_dir.join("log"), DirSource::UserData));
        let biz = hub.store.data.lock().businesses[0].id.clone();

        let s_from = hub
            .create_session(crate::hub::CreateArgs { business_id: biz.clone(), name: Some("開発".into()), start: Some(false), ..Default::default() }, crate::hub::By::Human)
            .unwrap();
        let s_to = hub
            .create_session(crate::hub::CreateArgs { business_id: biz, name: Some("レビュー".into()), start: Some(false), ..Default::default() }, crate::hub::By::Human)
            .unwrap();
        let from_id = s_from["id"].as_str().unwrap();
        let to_id = s_to["id"].as_str().unwrap();

        // 承認語だけの送信は断られ、記録に残らない
        assert!(hub.send_from_agent(to_id, "y", true, Some("y"), Some(from_id)).is_err());
        assert!(hub.chatlog.list_days().is_empty());

        // 停止中への通常送信は預かりになり、status=queued で記録に残る
        let r = hub.send_from_agent_v(to_id, "【送信元：開発】\nレビューお願いします", true, Some("レビューお願いします"), Some(from_id), true).unwrap();
        assert_eq!(r["queued"], true);

        let info = hub.chatlog_info();
        assert_eq!(info["enabled"], true);
        let day = info["days"][0].as_str().unwrap().to_string();
        let rows = hub.chatlog.read_day(&day, None, None, None, 10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["kind"], "send");
        assert_eq!(rows[0]["status"], "queued");
        assert_eq!(rows[0]["from"], "開発");
        assert_eq!(rows[0]["fromId"], from_id);
        assert_eq!(rows[0]["to"], "レビュー");
        assert_eq!(rows[0]["toId"], to_id);
        assert_eq!(rows[0]["text"], "レビューお願いします");

        // 記録をオフにしたら、以降の送信は残らない
        hub.set_chatlog_enabled(false);
        assert_eq!(hub.chatlog_enabled(), false);
        let _ = hub.send_from_agent(to_id, "2通目", true, Some("2通目"), Some("unknown-sender")).unwrap();
        let rows2 = hub.chatlog.read_day(&day, None, None, None, 10).unwrap();
        assert_eq!(rows2.len(), 1);

        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn close_stops_record_send_and_sync_file() {
        let d = tmpdir("closed");
        let log_dir = d.join("log");
        let tr = d.join("conv.jsonl");
        std::fs::write(&tr, format!("{}\n", r#"{"type":"user","timestamp":"2026-11-27T07:00:00.000Z","message":{"content":"書いた"}}"#)).unwrap();
        let cl = ChatLog::with_dir(log_dir.clone(), DirSource::UserData);
        cl.close();

        let sm = SendMeta {
            business: "hub".into(),
            business_name: "Hub".into(),
            from: "A".into(),
            from_id: "s1".into(),
            to: "B".into(),
            to_id: "s2".into(),
            to_role: "B".into(),
            status: "sent",
            text: "連絡".into(),
        };
        assert!(cl.record_send(&sm).is_ok());
        assert_eq!(cl.sync_file(&tr, &sample_meta()).unwrap(), 0);
        assert!(cl.list_days().is_empty());
        assert!(!log_dir.exists());

        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn truncated_without_newline_resets_saved_offset() {
        let d = tmpdir("trunc-nonl");
        let log_dir = d.join("log");
        let tr = d.join("conv.jsonl");
        let cl = ChatLog::with_dir(log_dir.clone(), DirSource::UserData);
        let meta = sample_meta();

        // 1. 大きなファイルを写して、読んだ位置を進める
        let big = format!(
            "{}\n{}\n",
            r#"{"type":"user","timestamp":"2026-11-27T07:00:00.000Z","message":{"content":"元の長い1行目ああああああああああああああああ"}}"#,
            r#"{"type":"user","timestamp":"2026-11-27T07:01:00.000Z","message":{"content":"元の長い2行目いいいいいいいいいいいいいいいい"}}"#,
        );
        std::fs::write(&tr, &big).unwrap();
        assert_eq!(cl.sync_file(&tr, &meta).unwrap(), 2);

        // 2. 書き直して小さくする（改行なし）→ 読んだ位置が 0 に戻る
        let head = r#"{"type":"user","timestamp":"2026-11-27T07:02:00.000Z","message":{"content":"書き直し1"#;
        std::fs::write(&tr, head).unwrap();
        assert_eq!(cl.sync_file(&tr, &meta).unwrap(), 0);

        // 3. 改行のある行を書き足して元の大きさ以上にしても、最初の行から写される
        let tail_and_more = format!(
            "{}\n{}\n{}\n",
            r#"行目"}}"#,
            r#"{"type":"user","timestamp":"2026-11-27T07:03:00.000Z","message":{"content":"書き直し2行目うううううううううううううううう"}}"#,
            r#"{"type":"user","timestamp":"2026-11-27T07:04:00.000Z","message":{"content":"書き直し3行目ええええええええええええええええ"}}"#,
        );
        {
            let mut h = std::fs::OpenOptions::new().append(true).open(&tr).unwrap();
            write!(h, "{tail_and_more}").unwrap();
        }
        assert!(std::fs::metadata(&tr).unwrap().len() >= big.len() as u64);
        let cl2 = ChatLog::with_dir(log_dir.clone(), DirSource::UserData);
        assert_eq!(cl2.sync_file(&tr, &meta).unwrap(), 3);
        let day = cl2.list_days()[0].clone();
        let rows = cl2.read_day(&day, None, None, None, 100).unwrap();
        let texts: Vec<&str> = rows.iter().filter_map(|r| r["text"].as_str()).collect();
        assert!(texts.contains(&"書き直し1行目"), "最初の行から写されること：{texts:?}");
        assert!(texts.contains(&"書き直し2行目うううううううううううううううう"));
        assert!(texts.contains(&"書き直し3行目ええええええええええええええええ"));

        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn dir_tree_hides_and_rejects_chatlog_dir() {
        let d = tmpdir("dirtree");
        let data_dir = d.join("data");
        let parent_dir = d.join("app");
        let log_dir = parent_dir.join("log");
        let sub_log = log_dir.join("sub");
        let ok_dir = parent_dir.join("visible");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&sub_log).unwrap();
        std::fs::create_dir_all(&ok_dir).unwrap();
        std::fs::write(log_dir.join("2026-11-27.jsonl"), "secret").unwrap();
        std::fs::write(ok_dir.join("hello.txt"), "hi").unwrap();

        let (store, _) = crate::store::Store::open(data_dir.join("hub.json"), Some(d.clone())).unwrap();
        store.data.lock().businesses[0].cwd = parent_dir.to_string_lossy().to_string();
        let (hub, _rx) = crate::hub::Hub::new_with_chatlog(store, Box::new(|_, _| {}), ChatLog::with_dir(log_dir.clone(), DirSource::Exe));
        let biz = hub.store.data.lock().businesses[0].id.clone();

        // 親フォルダをたどるとき、log フォルダは飛ばす
        let tree = hub.dir_tree(&biz, None, 3, 100).unwrap();
        assert!(tree.contains("visible/"), "{tree}");
        assert!(tree.contains("hello.txt"), "{tree}");
        assert!(!tree.contains("log/"), "{tree}");
        assert!(!tree.contains("2026-11-27.jsonl"), "{tree}");

        // log フォルダ自身・その中を指定したら断る
        assert!(hub.dir_tree(&biz, Some(&log_dir.to_string_lossy()), 2, 100).unwrap_err().to_string().contains("会話の記録のフォルダ"));
        assert!(hub.dir_tree(&biz, Some(&sub_log.to_string_lossy()), 2, 100).unwrap_err().to_string().contains("会話の記録のフォルダ"));

        let _ = std::fs::remove_dir_all(&d);
    }
}
