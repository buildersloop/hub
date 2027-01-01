// 数字（V10「全社の組織」の ③。設計は docs/v10-org.md §6.3）：使った量・使ったモデル・作った AI の数・同時に動いた最大の数・動いた時間を、
// 1 分ごとの見回りで集め、日ごとの箱（データのフォルダの org/metrics/YYYY-MM.json）に残す。
//  - 使った量：会話の記録（.jsonl）の type: assistant の message.usage を、モデル（message.model）ごとに足す。同じ message.id は 1 回だけ
//    （1 つの返事が複数の行に分かれて書かれるため。あとの行の量が多ければ、差だけ足す）。<synthetic> は数えない。
//    サブエージェントの分（isSidechain の行・<会話>/subagents/ の別のファイル）も、見つかれば足す。呼んだのに見つからなければ「数えていない」と出す。
//  - 読み方は chatlog.rs と同じ：ファイルごとに読んだ位置を覚え、増えた分だけ読む（1 回 8MB まで。ファイルが縮んだら頭から）。
//    数え始めた時刻（since）より前の行は数えない（初めて動いたときは、いまある記録の末尾から読む。過去の会話を、いまの役に付けないため）。
//  - 残すのは数字と、Hub の id（セッション・課・事業）・役の種類・部門・モデルの名前だけ。会話の文・ツールの引数は残さない。
//  - 付け先：読んだ時点の役・課・部門・事業を、日ごとの箱に写す（あとで課を変えても、過去の数字は動かない）。
//  - 動いた時間：Hub が記録した起動（プロセスの起動の時刻）と終了（lastExit の時刻と長さ）から、動いていたあいだだけを足す（休止・停止のあいだは除く）。
//  - お金には換算しない（料金は変わる。量とモデルだけを出す）。MCP は読むだけ（org_metrics）。
//  - 台帳の数字（差し戻しの数・終えた仕事の数・止まった時間）：台帳（hub.json の orders）の履歴の、前の見回りのあとに起きたこと
//    （return・ok・done・引き継ぎの pass）と、止まりの印が付いているあいだの時間を足す。付け先は、指示を受けた人の、見つけた時点の役・課
//    （いない人は、指示の課）。指示の題・メモは読まない。
//  - ファイルが無いときだけ空とみなす。壊れている（JSON にならない）ときは <名前>.broken-<時刻> に移してから書く。
//    読めない（ほかのプログラムが開いている・権限など）ときは、書かない（上書きで数字を消さないため）。
//  - 書く順は、読んだ位置（覚え）→ 日ごとの箱。あいだで落ちたら、少なめに数える側に倒れる（二重には数えない）。
use anyhow::{bail, Result};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::activity::{flag, parse_iso};
use crate::company::dept_def;
use crate::hub::Hub;
use crate::org::{unit_name, OrgRole};
use crate::store::{fix_lone_surrogates, Session, ORG_DEPTS};
use crate::util::{civil_from_days, days_from_civil, local_day, local_offset_ms, now_ms, random_hex};

/// 1 回の見回りで、1 つの記録ファイルから読む上限
const MAX_CHUNK: u64 = 8 * 1024 * 1024;
/// 1 回の見回りで読む上限（全体。残りは次の回）
const SWEEP_BUDGET: u64 = 16 * 1024 * 1024;
/// ファイルごとに覚えておく、最近数えた返事（message.id）の数
const ID_RING: usize = 16;
const DAY_MS: i64 = 86_400_000;
/// 片付けたセッションの記録は、末尾まで読んだら、1 時間に 1 回だけ見る（もう増えないため）
const ARCHIVED_EVERY_MS: i64 = 3_600_000;
/// 台帳の数字の数え方（画面と MCP の note）
pub const LEDGER_NOTE: &str = "差し戻し・終えた仕事・止まった時間は、台帳から（Hub が動いているあいだに見たもの。付け先は、指示を受けた人の、その時点の役・課）";

/// 1 つのモデルの使った量（token）と、返事の数
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Tokens {
    #[serde(default)]
    pub input: u64,
    #[serde(default)]
    pub output: u64,
    #[serde(default)]
    pub cache_write: u64,
    #[serde(default)]
    pub cache_read: u64,
    #[serde(default)]
    pub replies: u64,
}
impl Tokens {
    fn add(&mut self, o: &Tokens) {
        self.input += o.input;
        self.output += o.output;
        self.cache_write += o.cache_write;
        self.cache_read += o.cache_read;
        self.replies += o.replies;
    }
}

/// 1 つの記録ファイルの、読んだ位置と、最近数えた返事
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct FileState {
    #[serde(default)]
    pub off: u64,
    /// このファイルのセッション（セッションが消えたら、覚えを捨てる）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sid: String,
    /// message.id → 数えた量（入力・出力・キャッシュの書き込み・読み込み）
    #[serde(default)]
    pub ids: VecDeque<(String, [u64; 4])>,
}

/// 1 日分の、読んだ量（1 つのファイルから）
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DayUsage {
    pub usage: BTreeMap<String, Tokens>,
    /// サブエージェントを呼んだ数（道具の名前 Task・Agent だけを見る）
    pub sub_calls: u64,
    /// 数えたサブエージェントの返事
    pub sub_replies: u64,
}

/// Hub の id（セッション・課・事業）を読むときの掃除：英数字と - _ . : だけ・64 字まで（ファイルが外で書き換えられていても、文を混ぜない）
pub(crate) fn safe_id(t: &str) -> String {
    t.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':')).take(64).collect()
}

/// モデルの名前（英数字と - _ . : @ / [ ] だけ・60 字まで。会話の文は入れない）
pub fn model_key(m: &str) -> String {
    let t: String = m.trim().chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '@' | '/' | '[' | ']')).take(60).collect();
    if t.is_empty() {
        "unknown".into()
    } else {
        t
    }
}

fn num(v: Option<&Value>) -> u64 {
    v.and_then(|x| x.as_u64().or_else(|| x.as_f64().filter(|f| f.is_finite() && *f >= 0.0).map(|f| f as u64))).unwrap_or(0)
}

/// 記録の 1 行を数える（壊れた行・assistant 以外・<synthetic>・数え始めより前の行は数えない）
fn eat_line(line: &str, st: &mut FileState, sub_file: bool, since: i64, fallback_ms: i64, out: &mut BTreeMap<String, DayUsage>) {
    let t = line.trim();
    // 軽く保つ：assistant の行だけを、JSON として読む
    if t.is_empty() || !t.contains("\"assistant\"") {
        return;
    }
    let o: Value = match serde_json::from_str(t) {
        Ok(v) => v,
        Err(_) => match serde_json::from_str(&fix_lone_surrogates(t)) {
            Ok(v) => v,
            Err(_) => return,
        },
    };
    if o.get("type").and_then(|x| x.as_str()) != Some("assistant") {
        return;
    }
    let Some(msg) = o.get("message").filter(|m| m.is_object()) else { return };
    let model_raw = msg.get("model").and_then(|x| x.as_str()).unwrap_or("");
    if model_raw.trim() == "<synthetic>" {
        return;
    }
    let ts = o.get("timestamp").and_then(|x| x.as_str()).and_then(parse_iso);
    if ts.map(|x| x < since).unwrap_or(false) {
        return;
    }
    let day = local_day(ts.unwrap_or(fallback_ms));
    let sub = sub_file || flag(&o, "isSidechain");
    let entry = out.entry(day).or_default();
    // サブエージェントを呼んだ数（道具の名前だけ。引数は見ない）
    if !sub {
        if let Some(a) = msg.get("content").and_then(|c| c.as_array()) {
            entry.sub_calls += a
                .iter()
                .filter(|c| c.get("type").and_then(|x| x.as_str()) == Some("tool_use"))
                .filter(|c| matches!(c.get("name").and_then(|x| x.as_str()), Some("Task") | Some("Agent")))
                .count() as u64;
        }
    }
    let Some(u) = msg.get("usage").filter(|u| u.is_object()) else { return };
    let now = [num(u.get("input_tokens")), num(u.get("output_tokens")), num(u.get("cache_creation_input_tokens")), num(u.get("cache_read_input_tokens"))];
    let id = msg.get("id").and_then(|x| x.as_str()).map(str::trim).filter(|x| !x.is_empty()).map(|x| x.chars().take(80).collect::<String>());
    // 同じ message.id は 1 回だけ（あとの行の量が多ければ、差だけ足す）
    let (add, new_reply) = match id.as_ref().and_then(|i| st.ids.iter_mut().find(|(k, _)| k == i)) {
        Some((_, seen)) => {
            let mut d = [0u64; 4];
            for i in 0..4 {
                d[i] = now[i].saturating_sub(seen[i]);
                seen[i] = seen[i].max(now[i]);
            }
            (d, false)
        }
        None => {
            if let Some(i) = id {
                st.ids.push_back((i, now));
                while st.ids.len() > ID_RING {
                    st.ids.pop_front();
                }
            }
            (now, true)
        }
    };
    if !new_reply && add.iter().all(|x| *x == 0) {
        return;
    }
    let tk = entry.usage.entry(model_key(model_raw)).or_default();
    tk.add(&Tokens { input: add[0], output: add[1], cache_write: add[2], cache_read: add[3], replies: new_reply as u64 });
    if sub && new_reply {
        entry.sub_replies += 1;
    }
}

/// 1 つの記録ファイルの、増えた分を読む（1 回 max_chunk まで）。（日ごとの量, 読み進めたバイト数）を返す。
/// sub_file：サブエージェントの記録のファイル（行はすべてサブエージェントの分）
pub fn read_usage(file: &Path, st: &mut FileState, sub_file: bool, since: i64, max_chunk: u64) -> Result<(BTreeMap<String, DayUsage>, u64)> {
    let mut out = BTreeMap::new();
    let Ok(meta) = std::fs::metadata(file) else { return Ok((out, 0)) };
    let size = meta.len();
    if size < st.off {
        // ファイルが縮んだ（書き直された）：頭から読み直す
        st.off = 0;
        st.ids.clear();
    }
    if size == st.off {
        return Ok((out, 0));
    }
    let to_read = (size - st.off).min(max_chunk);
    let mut f = std::fs::File::open(file)?;
    f.seek(SeekFrom::Start(st.off))?;
    let mut buf = Vec::with_capacity(to_read as usize);
    Read::by_ref(&mut f).take(to_read).read_to_end(&mut buf)?;
    // 最後の改行までを読む（書きかけの最後の行は、次の回に回す）
    let end = buf.iter().rposition(|&b| b == b'\n').map(|i| i + 1).unwrap_or(0);
    if end == 0 {
        // 1 行が max_chunk を超えて改行が無い（巨大な tool_result など）：次の改行まで読み飛ばす（数えるのは assistant の行だけなので、落とすものは無い）
        if (buf.len() as u64) >= max_chunk {
            if let Some(skip) = skip_to_newline(&mut f)? {
                st.off += buf.len() as u64 + skip;
                return Ok((out, buf.len() as u64 + skip));
            }
        }
        return Ok((out, buf.len() as u64));
    }
    let fallback = now_ms();
    for line in String::from_utf8_lossy(&buf[..end]).split('\n') {
        eat_line(line, st, sub_file, since, fallback, &mut out);
    }
    st.off += end as u64;
    Ok((out, end as u64))
}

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

// ---- 動いた時間

/// 1 つのセッションの、まだ数えていない「動いていたあいだ」。
/// running・started：いま動いているか・その起動の時刻（分からなければ None）。last_exit：最後の終了（時刻, 長さ）。counted：ここまで数えた時刻
pub fn run_spans(running: bool, started: Option<i64>, last_exit: Option<(i64, i64)>, counted: i64, now: i64) -> Vec<(i64, i64)> {
    let mut out = Vec::new();
    // 終わった起動の、数えていない終わりの部分（見回りのあいだに、止まって起動し直したときも）
    if let Some((at, ms)) = last_exit {
        let from = (at - ms.max(0)).max(counted);
        if at > from && at <= now {
            out.push((from, at));
        }
    }
    if running {
        let after_exit = last_exit.map(|(at, _)| at).unwrap_or(i64::MIN);
        let from = started.unwrap_or(counted).max(counted).max(after_exit);
        if now > from {
            out.push((from, now));
        }
    }
    out
}

/// 時間（from〜to）を、その PC の日付ごとに分ける
pub fn split_days(from: i64, to: i64) -> Vec<(String, i64)> {
    let off = local_offset_ms();
    let mut out = Vec::new();
    let mut a = from;
    while a < to {
        let next_midnight = (a + off).div_euclid(DAY_MS) * DAY_MS + DAY_MS - off;
        let b = to.min(next_midnight);
        out.push((local_day(a), b - a));
        a = b;
    }
    out
}

/// 日付（YYYY-MM-DD）から n 日前の日付
pub fn day_minus(day: &str, n: i64) -> String {
    let y: i64 = day.get(0..4).and_then(|x| x.parse().ok()).unwrap_or(1970);
    let m: u32 = day.get(5..7).and_then(|x| x.parse().ok()).unwrap_or(1);
    let d: u32 = day.get(8..10).and_then(|x| x.parse().ok()).unwrap_or(1);
    let (yy, mm, dd) = civil_from_days(days_from_civil(y, m, d) - n);
    format!("{yy:04}-{mm:02}-{dd:02}")
}

// ---- 日ごとの箱

/// 付け先（読んだ時点の役・課・部門・事業の写し）
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Attr {
    #[serde(default)]
    pub session: String,
    /// 役の種類（OrgRole::key。空＝役なし）
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub unit: String,
    #[serde(default)]
    pub dept: String,
    #[serde(default)]
    pub business: String,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}
fn is_zero_i(n: &i64) -> bool {
    *n == 0
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    #[serde(flatten)]
    pub who: Attr,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub usage: BTreeMap<String, Tokens>,
    #[serde(default, skip_serializing_if = "is_zero_i")]
    pub run_ms: i64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub sub_calls: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub sub_replies: u64,
    /// 台帳：差し戻された数・終えた仕事の数・止まりの印が付いていた時間（受けた人の付け先）
    #[serde(default, skip_serializing_if = "is_zero")]
    pub returns: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub done: u64,
    #[serde(default, skip_serializing_if = "is_zero_i")]
    pub stalled_ms: i64,
}

/// 作った AI（1 件）。付け先は、作られたセッションの、見つけた時点の役・課・部門・事業。by は作った人（分かれば）
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct MadeRec {
    #[serde(flatten)]
    pub who: Attr,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct DayBox {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<Row>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub made: Vec<MadeRec>,
    /// 同時に動いた最大の数（all・hq・unit:<id>・dept:<部門>）
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub peak: BTreeMap<String, u32>,
}
impl DayBox {
    fn row(&mut self, who: &Attr) -> &mut Row {
        if let Some(i) = self.rows.iter().position(|r| r.who == *who) {
            return &mut self.rows[i];
        }
        self.rows.push(Row { who: who.clone(), ..Default::default() });
        self.rows.last_mut().unwrap()
    }
    fn merge(&mut self, o: &DayBox) {
        for r in &o.rows {
            let me = self.row(&r.who);
            for (m, t) in &r.usage {
                me.usage.entry(m.clone()).or_default().add(t);
            }
            me.run_ms += r.run_ms;
            me.sub_calls += r.sub_calls;
            me.sub_replies += r.sub_replies;
            me.returns += r.returns;
            me.done += r.done;
            me.stalled_ms += r.stalled_ms;
        }
        self.made.extend(o.made.iter().cloned());
        for (k, v) in &o.peak {
            let e = self.peak.entry(k.clone()).or_insert(0);
            *e = (*e).max(*v);
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Month {
    #[serde(default)]
    pub days: BTreeMap<String, DayBox>,
}

/// 見回りの覚え（org/metrics-offsets.json）
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct MetricsState {
    /// 数え始めた時刻（これより前の行・時間は数えない）
    #[serde(default)]
    pub since: i64,
    /// 記録のファイル → 読んだ位置
    #[serde(default)]
    pub files: BTreeMap<String, FileState>,
    /// セッション → 動いた時間を、ここまで数えた時刻
    #[serde(default)]
    pub runs: BTreeMap<String, i64>,
    /// 作った AI として数えたセッション
    #[serde(default)]
    pub made: Vec<String>,
    /// 片付けたセッション → 末尾まで読んだ時刻（1 時間に 1 回だけ見る）
    #[serde(default)]
    pub arch_at: BTreeMap<String, i64>,
    /// 台帳を、ここまで見た時刻（これより後の履歴・止まりの時間を数える）
    #[serde(default)]
    pub ledger_at: i64,
}

/// JSON のファイルを読んだ結果
pub(crate) enum JsonFile<T> {
    /// 無い（初めて）
    Missing,
    Ok(T),
    /// 中身が JSON にならない（壊れている・外で書き換えた）
    Broken(String),
    /// 読めない（ほかのプログラムが開いている・権限など。一時的なことがある）
    Unreadable(String),
}

/// JSON のファイルを読む（無い・読めた・壊れている・読めない、を分ける）
pub(crate) fn read_json_file<T: DeserializeOwned>(path: &Path) -> JsonFile<T> {
    match std::fs::read(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => JsonFile::Missing,
        Err(e) => JsonFile::Unreadable(e.to_string()),
        Ok(b) => {
            let b = b.strip_prefix(b"\xEF\xBB\xBF".as_slice()).unwrap_or(&b);
            match serde_json::from_slice::<T>(b) {
                Ok(v) => JsonFile::Ok(v),
                Err(e) => JsonFile::Broken(e.to_string()),
            }
        }
    }
}

/// 読むときの知らせ（壊れている・読めないファイル。数字や日報を、空と見せないため）
pub(crate) fn read_problem<T>(r: &JsonFile<T>, what: &str) -> Option<String> {
    match r {
        JsonFile::Broken(e) => Some(format!("{what}のファイルが壊れていて読めません（{e}）。次に書くとき、Hub が控え（.broken-時刻）に移します")),
        JsonFile::Unreadable(e) => Some(format!("{what}のファイルを、いま読めません（{e}）")),
        _ => None,
    }
}

/// 壊れたファイルを <名前>.broken-<時刻> に移す（消さない）。移した名前を返す
pub(crate) fn set_aside(path: &Path) -> Result<String> {
    let to = PathBuf::from(format!("{}.broken-{}", path.display(), now_ms()));
    std::fs::rename(path, &to).map_err(|e| anyhow::anyhow!("壊れたファイルを控えに移せません（{e}）。上書きしないよう、書くのをやめました"))?;
    Ok(to.file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default())
}

/// JSON を原子的に書く（一時ファイル → 置き換え。store.rs と同じやり方）
pub(crate) fn write_json_atomic(path: &Path, v: &impl Serialize) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(v)?;
    let tmp = PathBuf::from(format!("{}.{}.tmp", path.display(), random_hex(4)));
    std::fs::write(&tmp, text.as_bytes())?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// 見回りを 1 本ずつにする（同じデータを 2 つの見回りが書かないように）
static TICK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
/// このプロセスで、前に見回った時刻（データのフォルダごと）。止まりの時間に、Hub が閉じていた・眠っていたあいだを入れないため
static PREV_TICK: parking_lot::Mutex<BTreeMap<PathBuf, i64>> = parking_lot::Mutex::new(BTreeMap::new());
/// 前の見回りから、これより空いたら「Hub が動いていなかった」とみなす
const TICK_GAP_MS: i64 = 3 * 60_000;
/// 空いたあと（と、起動して初めての見回り）は、この長さだけさかのぼって数える（見回りは 1 分ごと）
const TICK_EVERY_MS: i64 = 60_000;

/// 役の写し（付け先）
fn attr_of(r: &OrgRole, s: &Session) -> Attr {
    let (unit, dept): (String, String) = match r {
        OrgRole::Chief { unit, dept } | OrgRole::Member { unit, dept } => (unit.clone(), dept.to_string()),
        OrgRole::Head(k) | OrgRole::DeptOnly(k) => (String::new(), k.to_string()),
        _ => (String::new(), String::new()),
    };
    Attr { session: s.id.clone(), role: r.key().to_string(), unit, dept, business: s.business_id.clone() }
}

/// 作った AI の印：課長が作った課員（② の madeBy＝作った課長のセッション）。印が無ければ数えない（人が作った・AI が部門だけ付けたものは数えない）
fn made_mark(s: &Session) -> Option<String> {
    let by = safe_id(crate::orders::made_by_of(s).trim());
    (!by.is_empty()).then_some(by)
}

fn peak_keys(a: &Attr) -> Vec<String> {
    let mut k = vec!["all".to_string()];
    if a.role == "president" || a.role == "secretary" {
        k.push("hq".into());
    }
    if !a.unit.is_empty() {
        k.push(format!("unit:{}", a.unit));
    }
    if !a.dept.is_empty() {
        k.push(format!("dept:{}", a.dept));
    }
    k
}

impl Hub {
    fn metrics_root(&self) -> PathBuf {
        self.store.dir().join("org")
    }
    fn metrics_month_path(&self, month: &str) -> PathBuf {
        self.metrics_root().join("metrics").join(format!("{month}.json"))
    }
    fn metrics_state_path(&self) -> PathBuf {
        self.metrics_root().join("metrics-offsets.json")
    }
    /// その日に動いた時間（セッションごと・ミリ秒。日報の一覧 org:reportRoster が使う）。付け先が変わった日も、セッションでまとめる。
    /// 月のファイルが無ければ空。壊れている・読めないときは None と、そのわけ（動いていないと見せないため）
    pub(crate) fn run_ms_on(&self, day: &str) -> (Option<BTreeMap<String, i64>>, Option<String>) {
        let month = day.get(..7).unwrap_or(day);
        let r = read_json_file::<Month>(&self.metrics_month_path(month));
        if let Some(p) = read_problem(&r, &format!("数字（{month}）")) {
            return (None, Some(p));
        }
        let mut out = BTreeMap::new();
        if let JsonFile::Ok(m) = r {
            for row in m.days.get(day).map(|b| b.rows.as_slice()).unwrap_or(&[]) {
                *out.entry(row.who.session.clone()).or_insert(0) += row.run_ms;
            }
        }
        (Some(out), None)
    }
    /// 書く前に読む：無ければ None。壊れていれば、控え（.broken-時刻）に移して None（記録に残す）。読めなければ、エラー（書かない）
    pub(crate) fn load_json_or_aside<T: DeserializeOwned>(&self, path: &Path, what: &str) -> Result<Option<T>> {
        match read_json_file::<T>(path) {
            JsonFile::Missing => Ok(None),
            JsonFile::Ok(v) => Ok(Some(v)),
            JsonFile::Broken(e) => {
                let to = set_aside(path)?;
                self.audit("Hub", "org-data", &format!("{what}のファイルが壊れていた（{e}）ので、{to} に移して、新しく書きます"));
                Ok(None)
            }
            JsonFile::Unreadable(e) => bail!("{what}のファイルを読めません（{e}）。上書きしないよう、書くのをやめました。少し待ってから、もう一度"),
        }
    }
    /// 書く前に読む（無い・壊れていたときは空から）
    pub(crate) fn load_json_for_write<T: DeserializeOwned + Default>(&self, path: &Path, what: &str) -> Result<T> {
        Ok(self.load_json_or_aside(path, what)?.unwrap_or_default())
    }

    /// 数字を読むファイル（会話の記録・/clear で変わった会話・サブエージェントの記録）。試験では、試験用のファイルだけ（持ち主の本物の記録を読まない）
    fn metric_files(&self, s: &Session) -> Vec<(PathBuf, bool)> {
        let mut mains: Vec<PathBuf> = Vec::new();
        #[cfg(test)]
        {
            if let Some(p) = self.test_transcripts.lock().get(&s.id).cloned() {
                mains.push(p);
            }
        }
        #[cfg(not(test))]
        {
            if !s.cwd.is_empty() {
                mains.push(crate::util::transcript_path(&s.cwd, &s.id));
                for c in self.chatlog.extra_convs_of(&s.id) {
                    mains.push(crate::util::transcript_path(&s.cwd, &c));
                }
            }
        }
        let mut out = Vec::new();
        for m in mains {
            // サブエージェントの記録：<会話の ID>/subagents/*.jsonl（Claude Code の新しい版）
            let sub_dir = m.with_extension("").join("subagents");
            out.push((m, false));
            if let Ok(rd) = std::fs::read_dir(&sub_dir) {
                let mut subs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().map(|x| x == "jsonl").unwrap_or(false)).collect();
                subs.sort();
                out.extend(subs.into_iter().take(200).map(|p| (p, true)));
            }
        }
        out
    }

    /// 数字の見回り（1 分ごと）。経営会議の時間切れも、ここで見る
    pub fn run_org_metrics(self: &Arc<Self>) {
        let hub = self.clone();
        std::thread::Builder::new()
            .name("org-metrics".into())
            .spawn(move || {
                // 同じうまくいかなさは、続けて記録しない（読めないファイルが続くと、毎分の記録が増えるため）
                let mut last = String::new();
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(60));
                    let now = now_ms();
                    match hub.org_metrics_tick(now) {
                        Err(e) => {
                            let m = e.to_string();
                            if m != last {
                                hub.audit("Hub", "metrics", &format!("数字の見回りで、うまくいかないことがありました：{m}"));
                                last = m;
                            }
                        }
                        Ok(()) => last.clear(),
                    }
                    hub.meeting_expire(now);
                }
            })
            .expect("糸を作れません");
    }

    /// 見回りの 1 回：使った量・動いた時間・同時に動いた数・作った AI を、日ごとの箱に足す
    pub(crate) fn org_metrics_tick(&self, now: i64) -> Result<()> {
        let _one = TICK.lock();
        let state_path = self.metrics_state_path();
        // 覚えが読めない（一時的）ときは、この回は何もしない。壊れているときは、控えに移して、いまから数える
        let loaded: Option<MetricsState> = self.load_json_or_aside(&state_path, "数字の覚え（読んだ位置）")?;
        let before = loaded.as_ref().and_then(|s| serde_json::to_string(s).ok());
        // 初めて（または覚えが壊れていた）：いまから数える。いまある記録は、末尾から読む（過去の会話を、いまの役に付けない・二重に数えない）
        let first = loaded.as_ref().map(|s| s.since <= 0).unwrap_or(true);
        let mut st = loaded.unwrap_or_default();
        if first {
            st = MetricsState { since: now, ..Default::default() };
        }
        let since = st.since;
        // 付け先（いまの役）と、数えるセッション（Claude Code だけ）
        let list: Vec<(Session, Attr)> = {
            let d = self.store.data.lock();
            let hq = Self::hq_id_locked(&d);
            d.sessions.iter().filter(|s| s.kind == "claude").map(|s| (s.clone(), attr_of(&Self::org_role_locked(&d, &hq, s), s))).collect()
        };
        let mut delta: BTreeMap<String, DayBox> = BTreeMap::new();

        // 使った量（全体で 16MB まで。毎回、始めるセッションをずらす）
        static ROTATE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = list.len().max(1);
        let start = ROTATE.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % n;
        let mut used = 0u64;
        for (s, who) in list.iter().cycle().skip(start).take(list.len()) {
            // 片付けたセッション：末尾まで読んだら、1 時間に 1 回だけ見る（サブエージェントのフォルダも、毎分は見ない）
            if !first && s.archived && now - st.arch_at.get(&s.id).copied().unwrap_or(0) < ARCHIVED_EVERY_MS {
                continue;
            }
            let mut to_end = true;
            for (file, sub) in self.metric_files(s) {
                let key = file.to_string_lossy().to_string();
                let fs_ = st.files.entry(key).or_default();
                if fs_.sid != s.id {
                    fs_.sid = s.id.clone();
                }
                if first {
                    fs_.off = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
                    continue;
                }
                if used >= SWEEP_BUDGET {
                    to_end = false;
                    continue;
                }
                // 同じ返事を見分ける覚え（ids）は、片付けたセッションでも残す（8MB の切れ目をまたいだ返事を、二重に数えない。数は ID_RING まで）
                let Ok((days, b)) = read_usage(&file, fs_, sub, since, MAX_CHUNK) else { continue };
                used += b;
                if b >= MAX_CHUNK {
                    to_end = false;
                }
                for (day, du) in days {
                    let row = delta.entry(day).or_default().row(who);
                    for (m, t) in du.usage {
                        row.usage.entry(m).or_default().add(&t);
                    }
                    row.sub_calls += du.sub_calls;
                    row.sub_replies += du.sub_replies;
                }
            }
            if s.archived && to_end && !first {
                st.arch_at.insert(s.id.clone(), now);
            }
        }

        // 動いた時間・同時に動いた数
        let today = local_day(now);
        let mut peak: BTreeMap<String, u32> = BTreeMap::new();
        for (s, who) in &list {
            let running = self.ptys.is_running(&s.id);
            let started = if running { self.ptys.started_at(&s.id) } else { None };
            let exit = s.last_exit.as_ref().and_then(|x| Some((x.get("at")?.as_i64()?, x.get("ms").and_then(|v| v.as_i64()).unwrap_or(0))));
            let counted = st.runs.get(&s.id).copied().unwrap_or(since).max(since);
            let spans = run_spans(running, started, exit, counted, now);
            let mut upto = counted;
            for (a, b) in spans {
                for (day, ms) in split_days(a, b) {
                    delta.entry(day).or_default().row(who).run_ms += ms;
                }
                upto = upto.max(b);
            }
            if upto > counted || running {
                st.runs.insert(s.id.clone(), upto.max(if running { now } else { upto }));
            }
            if running {
                for k in peak_keys(who) {
                    *peak.entry(k).or_insert(0) += 1;
                }
            }
        }
        if !peak.is_empty() {
            let b = delta.entry(today.clone()).or_default();
            for (k, v) in peak {
                let e = b.peak.entry(k).or_insert(0);
                *e = (*e).max(v);
            }
        }

        // 作った AI（数え始めたあとに作られた、印のあるセッション）
        let known: BTreeSet<String> = st.made.iter().cloned().collect();
        for (s, who) in &list {
            if s.created_at < since || known.contains(&s.id) {
                continue;
            }
            let Some(by) = made_mark(s) else { continue };
            delta.entry(local_day(s.created_at)).or_default().made.push(MadeRec { who: who.clone(), by });
            st.made.push(s.id.clone());
        }
        if st.made.len() > 5000 {
            let cut = st.made.len() - 5000;
            st.made.drain(..cut);
        }
        // 台帳：前の見回りのあとに起きた差し戻し・終えた仕事と、止まりの印が付いていた時間（初めては、いまから）
        let ledger_from = if st.ledger_at > 0 { st.ledger_at.max(since) } else { now };
        // 止まりの時間は、Hub が動いていたあいだだけ：起動して初めての見回りと、前の見回りから大きく空いたとき（眠っていた）は、1 分前から
        let prev_tick = PREV_TICK.lock().insert(self.store.dir(), now);
        let awake_from = match prev_tick {
            Some(p) if now - p <= TICK_GAP_MS => i64::MIN,
            _ => now - TICK_EVERY_MS,
        };
        let mut ledger_any = false;
        {
            let d = self.store.data.lock();
            for o in d.orders.iter() {
                let who = list.iter().find(|(s, _)| s.id == o.to).map(|(_, a)| a.clone()).unwrap_or_else(|| Attr {
                    session: o.to.clone(),
                    role: String::new(),
                    unit: o.unit.clone(),
                    dept: d.units.iter().find(|u| u.id == o.unit).map(|u| u.dept.clone()).unwrap_or_default(),
                    business: o.business.clone(),
                });
                for e in o.history.iter().filter(|e| e.at > ledger_from && e.at <= now) {
                    let done = e.what == "ok" || e.what == "done" || (e.what == "pass" && o.kind == "handoff");
                    if e.what == "return" {
                        delta.entry(local_day(e.at)).or_default().row(&who).returns += 1;
                        ledger_any = true;
                    } else if done {
                        delta.entry(local_day(e.at)).or_default().row(&who).done += 1;
                        ledger_any = true;
                    }
                }
                if !o.stall.is_empty() && o.stall_since > 0 && crate::orders::is_open(o) {
                    for (day, ms) in split_days(o.stall_since.max(ledger_from).max(awake_from), now) {
                        delta.entry(day).or_default().row(&who).stalled_ms += ms;
                        ledger_any = true;
                    }
                }
            }
        }
        // 見た時刻は、数えたとき（と初めて）だけ進める（何も無い回は覚えを書かない。止まりの時間は、進めた時刻から数えるので二重にならない）
        if ledger_any || st.ledger_at <= 0 {
            st.ledger_at = now;
        }

        // 消えたセッションの覚えは捨てる（読んだ位置・動いた時間・片付けたセッションの見回りの時刻）
        let ids: BTreeSet<&str> = list.iter().map(|(s, _)| s.id.as_str()).collect();
        st.runs.retain(|k, _| ids.contains(k.as_str()));
        st.arch_at.retain(|k, _| ids.contains(k.as_str()));
        st.files.retain(|_, f| f.sid.is_empty() || ids.contains(f.sid.as_str()));

        // 日ごとの箱（月ごとのファイル）を、先に読む（読めなければ、この回は何も書かない：次の回に、同じ分を読み直す）
        let mut months: BTreeMap<String, Vec<(String, DayBox)>> = BTreeMap::new();
        for (day, b) in delta {
            if crate::chatlog::is_valid_day(&day) {
                months.entry(day[..7].to_string()).or_default().push((day, b));
            }
        }
        let mut loaded_months: Vec<(String, Month, Vec<(String, DayBox)>)> = Vec::new();
        for (month, days) in months {
            let m: Month = self.load_json_for_write(&self.metrics_month_path(&month), &format!("数字（{month}）"))?;
            loaded_months.push((month, m, days));
        }
        // 書く：覚え（読んだ位置）→ 日ごとの箱。あいだで落ちたら、少なめに数える側（二重には数えない）。覚えは、変わったときだけ書く
        if serde_json::to_string(&st).ok() != before {
            write_json_atomic(&state_path, &st)?;
        }
        for (month, mut m, days) in loaded_months {
            for (day, b) in days {
                m.days.entry(day).or_default().merge(&b);
            }
            write_json_atomic(&self.metrics_month_path(&month), &m)?;
        }
        Ok(())
    }

    /// 数字を読む（MCP の org_metrics・画面）。period：today（既定）・7d・30d。unit・dept で絞れる。お金には換算しない
    pub fn org_metrics(&self, a: &Value) -> Result<Value> {
        self.org_metrics_at(a, now_ms())
    }
    /// now：いまの時刻（「今日」を決める。試験では、決まった時刻を渡す）
    fn org_metrics_at(&self, a: &Value, now: i64) -> Result<Value> {
        let period = a.get("period").and_then(|v| v.as_str()).unwrap_or("today");
        let n: i64 = match period {
            "today" | "" => 1,
            "7d" => 7,
            "30d" => 30,
            _ => bail!("period は today・7d・30d のどれか"),
        };
        let want_unit = a.get("unit").and_then(|v| v.as_str()).map(str::trim).filter(|x| !x.is_empty());
        let want_dept = a.get("dept").and_then(|v| v.as_str()).map(str::trim).filter(|x| !x.is_empty());
        if let Some(k) = want_dept {
            if !ORG_DEPTS.contains(&k) {
                bail!("dept は {} のどれか", ORG_DEPTS.join("・"));
            }
        }
        let to = local_day(now);
        let from = day_minus(&to, n - 1);
        let days: Vec<String> = (0..n).map(|i| day_minus(&to, n - 1 - i)).collect();
        let mut months: BTreeMap<String, Month> = BTreeMap::new();
        let mut warnings: Vec<String> = Vec::new();
        for d in &days {
            let m = d[..7].to_string();
            if !months.contains_key(&m) {
                let r = read_json_file::<Month>(&self.metrics_month_path(&m));
                if let Some(w) = read_problem(&r, &format!("数字（{m}）")) {
                    warnings.push(w);
                }
                months.insert(m, if let JsonFile::Ok(v) = r { v } else { Month::default() });
            }
        }
        let boxes: Vec<&DayBox> = days.iter().filter_map(|d| months.get(&d[..7]).and_then(|m| m.days.get(d))).collect();

        // まとめる箱：課・部門・全社（社長・秘書）・役なし・全体
        #[derive(Default)]
        struct Agg {
            usage: BTreeMap<String, Tokens>,
            run_ms: i64,
            made: u64,
            peak: u32,
            sessions: BTreeSet<String>,
            sub_calls: u64,
            sub_replies: u64,
            returns: u64,
            done: u64,
            stalled_ms: i64,
        }
        let mut units: BTreeMap<String, Agg> = BTreeMap::new();
        let mut depts: BTreeMap<String, Agg> = BTreeMap::new();
        let mut hq = Agg::default();
        let mut none = Agg::default();
        let mut all = Agg::default();
        let keep = |w: &Attr| want_unit.map(|u| w.unit == u).unwrap_or(true) && want_dept.map(|k| w.dept == k).unwrap_or(true);
        let add_row = |g: &mut Agg, r: &Row| {
            for (m, t) in &r.usage {
                g.usage.entry(m.clone()).or_default().add(t);
            }
            g.run_ms += r.run_ms;
            g.sub_calls += r.sub_calls;
            g.sub_replies += r.sub_replies;
            g.returns += r.returns;
            g.done += r.done;
            g.stalled_ms += r.stalled_ms;
            g.sessions.insert(r.who.session.clone());
        };
        for b in &boxes {
            for r in b.rows.iter().filter(|r| keep(&r.who)) {
                if !r.who.unit.is_empty() {
                    add_row(units.entry(safe_id(&r.who.unit)).or_default(), r);
                }
                if !r.who.dept.is_empty() {
                    add_row(depts.entry(r.who.dept.clone()).or_default(), r);
                }
                if r.who.role == "president" || r.who.role == "secretary" {
                    add_row(&mut hq, r);
                } else if r.who.dept.is_empty() {
                    add_row(&mut none, r);
                }
                add_row(&mut all, r);
            }
            for m in b.made.iter().filter(|m| keep(&m.who)) {
                if !m.who.unit.is_empty() {
                    units.entry(safe_id(&m.who.unit)).or_default().made += 1;
                }
                if !m.who.dept.is_empty() {
                    depts.entry(m.who.dept.clone()).or_default().made += 1;
                }
                all.made += 1;
            }
            for (k, v) in &b.peak {
                if let Some(u) = k.strip_prefix("unit:") {
                    if want_dept.is_none() && want_unit.map(|x| x == u).unwrap_or(true) {
                        let g = units.entry(safe_id(u)).or_default();
                        g.peak = g.peak.max(*v);
                    }
                } else if let Some(dk) = k.strip_prefix("dept:") {
                    if want_unit.is_none() && want_dept.map(|x| x == dk).unwrap_or(true) {
                        let g = depts.entry(dk.to_string()).or_default();
                        g.peak = g.peak.max(*v);
                    }
                } else if k == "hq" && want_unit.is_none() && want_dept.is_none() {
                    hq.peak = hq.peak.max(*v);
                } else if k == "all" && want_unit.is_none() && want_dept.is_none() {
                    all.peak = all.peak.max(*v);
                }
            }
        }
        let (unit_info, biz_names): (BTreeMap<String, (String, String, String)>, BTreeMap<String, String>) = {
            let d = self.store.data.lock();
            (
                d.units.iter().map(|u| (u.id.clone(), (unit_name(u), u.dept.clone(), u.business_id.clone()))).collect(),
                d.businesses.iter().map(|b| (b.id.clone(), crate::util::clean_label(&b.name, 40))).collect(),
            )
        };
        let out_of = |key: &str, label: String, g: &Agg, extra: Value| -> Value {
            let usage: Vec<Value> = g
                .usage
                .iter()
                .map(|(m, t)| json!({ "model": model_key(m), "input": t.input, "output": t.output, "cacheWrite": t.cache_write, "cacheRead": t.cache_read, "replies": t.replies }))
                .collect();
            let mut tot = Tokens::default();
            for t in g.usage.values() {
                tot.add(t);
            }
            let sub = if g.sub_calls == 0 && g.sub_replies == 0 {
                "none"
            } else if g.sub_replies == 0 {
                "missing"
            } else {
                "counted"
            };
            let mut v = json!({
                "key": key,
                "label": label,
                "sessions": g.sessions.len(),
                "usage": usage,
                "total": { "input": tot.input, "output": tot.output, "cacheWrite": tot.cache_write, "cacheRead": tot.cache_read, "replies": tot.replies },
                "runMinutes": g.run_ms / 60_000,
                "made": g.made,
                "peak": g.peak,
                "subagents": sub,
                // 台帳の数字（受けた人の付け先）
                "returns": g.returns,
                "done": g.done,
                "stalledMinutes": g.stalled_ms / 60_000,
            });
            if sub == "missing" {
                v["subagentsNote"] = json!("サブエージェントの分は数えていない（呼んだ記録はあるが、サブエージェントの記録が見つからない）");
            }
            if let (Value::Object(o), Value::Object(e)) = (&mut v, extra) {
                o.extend(e);
            }
            v
        };
        let unit_rows: Vec<Value> = units
            .iter()
            .map(|(id, g)| {
                let (name, dept, biz) = unit_info.get(id).cloned().unwrap_or_else(|| ("（消した課）".into(), String::new(), String::new()));
                let bname = biz_names.get(&biz).cloned().unwrap_or_default();
                out_of(id, name, g, json!({ "dept": dept, "business": biz, "businessName": bname }))
            })
            .collect();
        let dept_rows: Vec<Value> = ORG_DEPTS
            .iter()
            .filter_map(|k| depts.get(*k).map(|g| out_of(k, dept_def(k).map(|x| x.label.to_string()).unwrap_or_default(), g, json!({}))))
            .collect();
        let mut out = json!({
            "period": if n == 1 { "today" } else { period },
            "from": from,
            "to": to,
            "units": unit_rows,
            "depts": dept_rows,
            "hq": out_of("hq", "社長・秘書".into(), &hq, json!({})),
            "noRole": out_of("none", "役なし".into(), &none, json!({})),
            "all": out_of("all", "全体".into(), &all, json!({})),
            "note": format!("お金には換算しない（量とモデルだけ）。数字は、Hub が動いているあいだに、会話の記録から読んだもの（付け先は、読んだ時点の役・課）。{LEDGER_NOTE}。作った AI は、課長が作った課員（madeBy）"),
        });
        if !warnings.is_empty() {
            out["warnings"] = json!(warnings);
        }
        Ok(out)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::hub::{By, CreateArgs};

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("blh-metrics-{name}-{}", random_hex(4)));
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn line(id: &str, model: &str, ts: &str, u: [u64; 4], extra: &str) -> String {
        format!(
            r#"{{"type":"assistant","timestamp":"{ts}"{extra},"message":{{"id":"{id}","model":"{model}","content":[{{"type":"text","text":"秘密の本文"}}],"usage":{{"input_tokens":{},"output_tokens":{},"cache_creation_input_tokens":{},"cache_read_input_tokens":{}}}}}}}"#,
            u[0], u[1], u[2], u[3]
        )
    }

    #[test]
    fn usage_reads_once_per_message_skips_synthetic_and_broken_and_counts_subagents() {
        let d = tmp("usage");
        let f = d.join("conv.jsonl");
        let ts = "2026-12-16T01:00:00.000Z";
        let day = local_day(parse_iso(ts).unwrap());
        let lines = [
            // 1 つの返事が 3 行に分かれる（あとの行で出力が増える）→ 1 回だけ（出力は最後の量）
            line("msg_a", "claude-opus-4-5", ts, [10, 1, 100, 1000], ""),
            line("msg_a", "claude-opus-4-5", ts, [10, 5, 100, 1000], ""),
            line("msg_a", "claude-opus-4-5", ts, [10, 5, 100, 1000], ""),
            // 別のモデル
            line("msg_b", "claude-sonnet-4-5", ts, [3, 4, 0, 0], ""),
            // <synthetic>（Claude Code が作った返事）は数えない
            line("msg_c", "<synthetic>", ts, [999, 999, 0, 0], ""),
            // 壊れた行・人の行は数えない
            r#"{"type":"assistant","message":{"id":"msg_x","usage":"#.to_string(),
            r#"{"type":"user","message":{"content":"assistant と書いた人の文"}}"#.to_string(),
            // サブエージェント（同じファイルの isSidechain の行）
            line("msg_s", "claude-haiku-4-5", ts, [1, 2, 0, 0], r#","isSidechain":true"#),
            // サブエージェントを呼んだ（道具の名前だけを見る）
            r#"{"type":"assistant","timestamp":"2026-12-16T01:00:01.000Z","message":{"id":"msg_t","model":"claude-opus-4-5","content":[{"type":"tool_use","name":"Task","input":{"prompt":"秘密の引数"}}],"usage":{"input_tokens":1,"output_tokens":1}}}"#.to_string(),
        ];
        std::fs::write(&f, lines.join("\n") + "\n").unwrap();
        let mut st = FileState::default();
        let (out, n) = read_usage(&f, &mut st, false, 0, MAX_CHUNK).unwrap();
        assert!(n > 0);
        let du = &out[&day];
        assert_eq!(du.usage["claude-opus-4-5"], Tokens { input: 11, output: 6, cache_write: 100, cache_read: 1000, replies: 2 });
        assert_eq!(du.usage["claude-sonnet-4-5"], Tokens { input: 3, output: 4, cache_write: 0, cache_read: 0, replies: 1 });
        assert_eq!(du.usage["claude-haiku-4-5"].replies, 1);
        assert!(!du.usage.keys().any(|k| k.contains("synthetic")), "{:?}", du.usage);
        assert_eq!((du.sub_calls, du.sub_replies), (1, 1));
        // 残るのは数字とモデルの名前だけ（本文・道具の引数は残さない）
        let kept = serde_json::to_string(&(&st, format!("{out:?}"))).unwrap();
        assert!(!kept.contains("秘密"), "{kept}");

        // 読んだ位置：増えた分だけ読む。書きかけの行は次の回。前の回の返事の続きの行は、差だけ足す
        let off1 = st.off;
        let mut fh = std::fs::OpenOptions::new().append(true).open(&f).unwrap();
        use std::io::Write;
        write!(fh, "{}\n{}", line("msg_b", "claude-sonnet-4-5", ts, [3, 9, 0, 0], ""), &line("msg_d", "claude-sonnet-4-5", ts, [7, 7, 0, 0], "")[..30]).unwrap();
        drop(fh);
        let (out2, _) = read_usage(&f, &mut st, false, 0, MAX_CHUNK).unwrap();
        assert_eq!(out2[&day].usage["claude-sonnet-4-5"], Tokens { input: 0, output: 5, cache_write: 0, cache_read: 0, replies: 0 });
        assert!(st.off > off1);
        // 書きかけの行（改行の無い末尾）は、次の回に回す
        let off2 = st.off;
        let (out3, _) = read_usage(&f, &mut st, false, 0, MAX_CHUNK).unwrap();
        assert!(out3.is_empty() && st.off == off2, "書きかけの行だけなら、読んだ位置は進めない");
        // 書きかけの行が書き終わったら、その行を数える
        let mut fh = std::fs::OpenOptions::new().append(true).open(&f).unwrap();
        write!(fh, "{}\n", &line("msg_d", "claude-sonnet-4-5", ts, [7, 7, 0, 0], "")[30..]).unwrap();
        drop(fh);
        let (out3b, _) = read_usage(&f, &mut st, false, 0, MAX_CHUNK).unwrap();
        assert_eq!(out3b[&day].usage["claude-sonnet-4-5"], Tokens { input: 7, output: 7, cache_write: 0, cache_read: 0, replies: 1 });

        // サブエージェントの別のファイル：行はすべてサブエージェントの分
        let sf = d.join("agent-1.jsonl");
        std::fs::write(&sf, line("msg_z", "claude-haiku-4-5", ts, [2, 2, 0, 0], "") + "\n").unwrap();
        let mut sst = FileState::default();
        let (so, _) = read_usage(&sf, &mut sst, true, 0, MAX_CHUNK).unwrap();
        assert_eq!((so[&day].sub_calls, so[&day].sub_replies), (0, 1));

        // ファイルが縮んだ（書き直された）：頭から読み直す
        std::fs::write(&f, line("msg_n", "claude-opus-4-5", ts, [1, 1, 0, 0], "") + "\n").unwrap();
        let (o4, _) = read_usage(&f, &mut st, false, 0, MAX_CHUNK).unwrap();
        assert_eq!(o4[&day].usage["claude-opus-4-5"].replies, 1);
        assert_eq!(st.off, std::fs::metadata(&f).unwrap().len());

        // 数え始めより前の行は数えない
        let mut st5 = FileState::default();
        let (o5, _) = read_usage(&f, &mut st5, false, parse_iso(ts).unwrap() + 1, MAX_CHUNK).unwrap();
        assert!(o5.values().all(|x| x.usage.is_empty()), "{o5:?}");

        // 改行の無い巨大な行は、読み飛ばして詰まらない
        let big = d.join("big.jsonl");
        std::fs::write(&big, format!("{}\n{}\n", "x".repeat(300), line("msg_q", "claude-opus-4-5", ts, [1, 1, 0, 0], ""))).unwrap();
        let mut bst = FileState::default();
        let (o6, _) = read_usage(&big, &mut bst, false, 0, 100).unwrap();
        assert!(o6.is_empty() && bst.off == 301, "{}", bst.off);
        let (o7, _) = read_usage(&big, &mut bst, false, 0, 100_000).unwrap();
        assert_eq!(o7[&day].usage["claude-opus-4-5"].replies, 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn run_time_adds_only_running_spans_and_splits_days() {
        let t0 = 1_800_000_000_000i64;
        // 動いている：起動から（数え始めより前は数えない）
        assert_eq!(run_spans(true, Some(t0 - 10_000), None, t0, t0 + 60_000), vec![(t0, t0 + 60_000)]);
        // 次の見回り：前に数えた所から
        assert_eq!(run_spans(true, Some(t0 - 10_000), None, t0 + 60_000, t0 + 120_000), vec![(t0 + 60_000, t0 + 120_000)]);
        // 止まった：終わりの時刻まで（休止・停止のあいだは数えない）
        assert_eq!(run_spans(false, None, Some((t0 + 150_000, 200_000)), t0 + 120_000, t0 + 600_000), vec![(t0 + 120_000, t0 + 150_000)]);
        // 止まったまま：もう数えない
        assert!(run_spans(false, None, Some((t0 + 150_000, 200_000)), t0 + 150_000, t0 + 900_000).is_empty());
        // 見回りのあいだに、止まって起動し直した：前の起動の終わりの部分と、新しい起動の分（止まっていたあいだは除く）
        let sp = run_spans(true, Some(t0 + 200_000), Some((t0 + 170_000, 500_000)), t0 + 150_000, t0 + 240_000);
        assert_eq!(sp, vec![(t0 + 150_000, t0 + 170_000), (t0 + 200_000, t0 + 240_000)]);
        let total: i64 = sp.iter().map(|(a, b)| b - a).sum();
        assert_eq!(total, 60_000);
        // 日をまたぐ：その PC の日付ごとに分ける
        let off = local_offset_ms();
        let midnight = (t0 + off).div_euclid(DAY_MS) * DAY_MS + DAY_MS - off;
        let parts = split_days(midnight - 30_000, midnight + 90_000);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0], (local_day(midnight - 1), 30_000));
        assert_eq!(parts[1], (local_day(midnight), 90_000));
        assert_eq!(day_minus("2026-03-01", 1), "2026-02-28");
        assert_eq!(day_minus("2026-01-01", 30), "2025-12-02");
    }

    /// 試験用の Hub（データも作業フォルダも、試験用のフォルダの中）
    fn append(f: &Path, l: &str) {
        use std::io::Write;
        let mut fh = std::fs::OpenOptions::new().create(true).append(true).open(f).unwrap();
        writeln!(fh, "{l}").unwrap();
    }

    #[test]
    fn subagent_folder_is_read_by_the_sweep() {
        let (hub, d) = mk_hub("subdir");
        let a = hub.create_session(CreateArgs { business_id: "alpha".into(), name: Some("課員".into()), kind: Some("claude".into()), start: Some(false), ..Default::default() }, By::Human).unwrap()["id"].as_str().unwrap().to_string();
        // 会話の記録：<dir>/conv.jsonl。サブエージェント：<dir>/conv/subagents/agent-1.jsonl（Claude Code の新しい版の置き方）
        let main = d.join("conv.jsonl");
        let subdir = d.join("conv").join("subagents");
        std::fs::create_dir_all(&subdir).unwrap();
        let sub = subdir.join("agent-1.jsonl");
        std::fs::write(&main, "").unwrap();
        std::fs::write(&sub, "").unwrap();
        std::fs::write(subdir.join("note.txt"), "読まない").unwrap();
        hub.test_transcripts.lock().insert(a.clone(), main.clone());
        let files = hub.metric_files(&hub.session(&a).unwrap());
        assert_eq!(files, vec![(main.clone(), false), (sub.clone(), true)]);
        let t0 = noon();
        hub.org_metrics_tick(t0).unwrap();
        let ts = crate::util::format_local_iso(t0 + 1000);
        // 本体はサブエージェントを呼ぶ（Task）。サブエージェントの返事は別のファイル
        append(&main, &format!(r#"{{"type":"assistant","timestamp":"{ts}","message":{{"id":"p1","model":"claude-opus-4-5","content":[{{"type":"tool_use","name":"Task","input":{{}}}}],"usage":{{"input_tokens":5,"output_tokens":1}}}}}}"#));
        append(&sub, &line("s1", "claude-haiku-4-5", &ts, [2, 3, 0, 0], ""));
        hub.org_metrics_tick(t0 + 60_000).unwrap();
        let m = hub.org_metrics_at(&json!({}), t0).unwrap();
        assert_eq!(m["all"]["subagents"], json!("counted"), "{m}");
        assert_eq!(m["all"]["total"]["replies"], json!(2), "{m}");
        assert!(m["all"]["usage"].as_array().unwrap().iter().any(|u| u["model"] == "claude-haiku-4-5"), "{m}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn broken_month_is_set_aside_and_unreadable_month_is_not_overwritten() {
        let (hub, d) = mk_hub("broken");
        let a = hub.create_session(CreateArgs { business_id: "alpha".into(), name: Some("人".into()), kind: Some("claude".into()), start: Some(false), ..Default::default() }, By::Human).unwrap()["id"].as_str().unwrap().to_string();
        let f = d.join("a.jsonl");
        std::fs::write(&f, "").unwrap();
        hub.test_transcripts.lock().insert(a.clone(), f.clone());
        let t0 = noon();
        hub.org_metrics_tick(t0).unwrap();
        let ts = crate::util::format_local_iso(t0 + 1000);
        append(&f, &line("m1", "claude-opus-4-5", &ts, [10, 1, 0, 0], ""));
        hub.org_metrics_tick(t0 + 60_000).unwrap();
        let month_path = hub.metrics_month_path(&local_day(t0)[..7]);
        // 壊れた月のファイル：読むときは知らせる（空と見せない）。書くときは控えに移してから
        std::fs::write(&month_path, "{ 壊れた").unwrap();
        let m = hub.org_metrics_at(&json!({}), t0).unwrap();
        assert!(m["warnings"][0].as_str().unwrap().contains("壊れて"), "{m}");
        append(&f, &line("m2", "claude-opus-4-5", &ts, [20, 2, 0, 0], ""));
        hub.org_metrics_tick(t0 + 120_000).unwrap();
        let dir = month_path.parent().unwrap();
        let aside: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.contains(".broken-")).collect();
        assert_eq!(aside.len(), 1, "{aside:?}");
        assert_eq!(std::fs::read_to_string(dir.join(&aside[0])).unwrap(), "{ 壊れた", "控えは、中身を変えない");
        assert_eq!(hub.org_metrics_at(&json!({}), t0).unwrap()["all"]["total"]["input"], json!(20));
        // 読めない（ここではフォルダにして再現）：書かない・読んだ位置も進めない（次の回に、同じ分を数える）
        std::fs::remove_file(&month_path).unwrap();
        std::fs::create_dir_all(&month_path).unwrap();
        let state_before = std::fs::read_to_string(hub.metrics_state_path()).unwrap();
        append(&f, &line("m3", "claude-opus-4-5", &ts, [7, 0, 0, 0], ""));
        let e = hub.org_metrics_tick(t0 + 180_000).unwrap_err().to_string();
        assert!(e.contains("読めません"), "{e}");
        assert!(month_path.is_dir(), "読めないファイルは上書きしない");
        assert_eq!(std::fs::read_to_string(hub.metrics_state_path()).unwrap(), state_before, "読んだ位置を進めない");
        std::fs::remove_dir(&month_path).unwrap();
        hub.org_metrics_tick(t0 + 240_000).unwrap();
        assert_eq!(hub.org_metrics_at(&json!({}), t0).unwrap()["all"]["total"]["input"], json!(7), "読めるようになったら、その分を数える");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn state_is_written_only_when_changed_and_forgets_gone_sessions_and_archived_are_hourly() {
        let (hub, d) = mk_hub("state");
        let mk = |n: &str| hub.create_session(CreateArgs { business_id: "alpha".into(), name: Some(n.into()), kind: Some("claude".into()), start: Some(false), ..Default::default() }, By::Human).unwrap()["id"].as_str().unwrap().to_string();
        let (a, b) = (mk("片付ける人"), mk("消す人"));
        let (fa, fb) = (d.join("a.jsonl"), d.join("b.jsonl"));
        std::fs::write(&fa, "").unwrap();
        std::fs::write(&fb, "").unwrap();
        hub.test_transcripts.lock().insert(a.clone(), fa.clone());
        hub.test_transcripts.lock().insert(b.clone(), fb.clone());
        let t0 = noon();
        hub.org_metrics_tick(t0).unwrap();
        let sp = hub.metrics_state_path();
        // 変わらない回は書かない（印を足しておき、残っているかで見る）
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&sp).unwrap()).unwrap();
        v["mark"] = json!("書いていない");
        std::fs::write(&sp, serde_json::to_string(&v).unwrap()).unwrap();
        hub.org_metrics_tick(t0 + 60_000).unwrap();
        assert!(std::fs::read_to_string(&sp).unwrap().contains("書いていない"), "何も変わらない回は、覚えを書かない");
        // 片付けたセッション：末尾まで読んだら、1 時間に 1 回だけ見る。同じ返事を見分ける覚えは残す
        hub.store.data.lock().sessions.iter_mut().find(|s| s.id == a).unwrap().archived = true;
        let ts = crate::util::format_local_iso(t0 + 1000);
        append(&fa, &line("x1", "claude-opus-4-5", &ts, [1, 1, 0, 0], ""));
        hub.org_metrics_tick(t0 + 120_000).unwrap();
        assert_eq!(hub.org_metrics_at(&json!({}), t0).unwrap()["all"]["total"]["input"], json!(1));
        let st: MetricsState = serde_json::from_str(&std::fs::read_to_string(&sp).unwrap()).unwrap();
        assert_eq!(st.files[&fa.to_string_lossy().to_string()].ids.len(), 1, "片付けても、覚えは消さない（8MB の切れ目をまたいでも二重に数えない）");
        append(&fa, &line("x2", "claude-opus-4-5", &ts, [2, 1, 0, 0], ""));
        hub.org_metrics_tick(t0 + 180_000).unwrap();
        assert_eq!(hub.org_metrics_at(&json!({}), t0).unwrap()["all"]["total"]["input"], json!(1), "1 時間たつまでは見ない");
        hub.org_metrics_tick(t0 + 120_000 + ARCHIVED_EVERY_MS).unwrap();
        assert_eq!(hub.org_metrics_at(&json!({}), t0).unwrap()["all"]["total"]["input"], json!(3));
        // 消えたセッションの覚えは捨てる
        hub.store.data.lock().sessions.retain(|s| s.id != b);
        hub.org_metrics_tick(t0 + 240_000 + ARCHIVED_EVERY_MS).unwrap();
        let st: MetricsState = serde_json::from_str(&std::fs::read_to_string(&sp).unwrap()).unwrap();
        assert!(!st.files.contains_key(&fb.to_string_lossy().to_string()), "{:?}", st.files.keys());
        assert!(st.files.contains_key(&fa.to_string_lossy().to_string()));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn ledger_returns_done_and_stalled_time_are_counted_once_for_the_receiver() {
        use crate::store::{Order, OrderEvent, Unit};
        let (hub, d) = mk_hub("ledger");
        let mk = |n: &str| hub.create_session(CreateArgs { business_id: "alpha".into(), name: Some(n.into()), kind: Some("claude".into()), start: Some(false), ..Default::default() }, By::Human).unwrap()["id"].as_str().unwrap().to_string();
        let (chief, member) = (mk("課長"), mk("課員"));
        {
            let mut dd = hub.store.data.lock();
            dd.units.push(Unit { id: "u1".into(), business_id: "alpha".into(), name: "開発一課".into(), dept: "dev".into(), chief: chief.clone(), ..Default::default() });
            for s in dd.sessions.iter_mut() {
                s.dept = "dev".into();
                s.unit = "u1".into();
            }
        }
        let t0 = noon();
        hub.org_metrics_tick(t0).unwrap();
        let ev = |at: i64, what: &str| OrderEvent { at, who: chief.clone(), what: what.into(), note: "メモは読まない".into() };
        {
            let mut dd = hub.store.data.lock();
            // 数え始めより前の差し戻しは数えない。あとの差し戻し 2 回・OK 1 回を、受けた課員に付ける
            dd.orders.push(Order {
                id: 1,
                kind: "child".into(),
                root: 9,
                from: chief.clone(),
                to: member.clone(),
                unit: "u1".into(),
                business: "alpha".into(),
                title: "秘密の題".into(),
                state: "done".into(),
                history: vec![ev(t0 - 5_000, "return"), ev(t0 + 1_000, "return"), ev(t0 + 2_000, "return"), ev(t0 + 3_000, "ok")],
                ..Default::default()
            });
            // 止まりの印が付いている指示（受けた人がいない：指示の課に付ける）
            dd.orders.push(Order { id: 2, kind: "child".into(), to: "gone-session".into(), unit: "u1".into(), business: "alpha".into(), state: "started".into(), stall: "long".into(), stall_since: t0 + 10_000, ..Default::default() });
            // 引き継ぎの通過は「終えた仕事」。根の通過は数えない
            dd.orders.push(Order { id: 3, kind: "handoff".into(), to: chief.clone(), state: "done".into(), history: vec![ev(t0 + 4_000, "pass")], ..Default::default() });
            dd.orders.push(Order { id: 4, kind: "root".into(), to: chief.clone(), state: "started".into(), history: vec![ev(t0 + 4_000, "pass")], ..Default::default() });
        }
        hub.org_metrics_tick(t0 + 130_000).unwrap();
        // 次の回：同じ履歴を二重に数えない。止まりの時間は、前の回のあとの分だけ足す
        hub.org_metrics_tick(t0 + 190_000).unwrap();
        let m = hub.org_metrics_at(&json!({}), t0).unwrap();
        assert_eq!(m["all"]["returns"], json!(2), "{m}");
        assert_eq!(m["all"]["done"], json!(2), "{m}");
        assert_eq!(m["all"]["stalledMinutes"], json!(3), "止まりの印から 180 秒：{m}");
        let u = m["units"].as_array().unwrap().iter().find(|x| x["key"] == "u1").cloned().unwrap();
        assert_eq!((u["returns"].clone(), u["stalledMinutes"].clone()), (json!(2), json!(3)), "{u}");
        assert!(!m["note"].as_str().unwrap().contains("台帳の入る版"), "{m}");
        let month = std::fs::read_to_string(hub.metrics_month_path(&local_day(t0)[..7])).unwrap();
        assert!(!month.contains("秘密") && !month.contains("メモ"), "台帳の題・メモは残さない：{month}");
        // 何も起きない回は、覚えを書かない（見た時刻を進めない）
        hub.store.data.lock().orders.retain(|o| o.id != 2);
        hub.org_metrics_tick(t0 + 250_000).unwrap();
        let sp = hub.metrics_state_path();
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&sp).unwrap()).unwrap();
        v["mark"] = json!("書いていない");
        std::fs::write(&sp, serde_json::to_string(&v).unwrap()).unwrap();
        hub.org_metrics_tick(t0 + 310_000).unwrap();
        assert!(std::fs::read_to_string(&sp).unwrap().contains("書いていない"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn stalled_time_counts_only_while_the_hub_was_running() {
        use crate::store::Order;
        let (hub, d) = mk_hub("awake");
        let t0 = noon();
        hub.org_metrics_tick(t0).unwrap();
        hub.store.data.lock().orders.push(Order { id: 1, kind: "child".into(), to: "gone-session".into(), unit: "u1".into(), business: "alpha".into(), state: "started".into(), stall: "long".into(), stall_since: t0 + 10_000, ..Default::default() });
        let stalled = |hub: &Arc<Hub>| hub.org_metrics_at(&json!({ "period": "7d" }), t0).unwrap()["all"]["stalledMinutes"].as_i64().unwrap();
        // 前の見回りから 10 分空いた（眠っていた）：1 分前から
        hub.org_metrics_tick(t0 + 600_000).unwrap();
        assert_eq!(stalled(&hub), 1);
        // ふつうの間（1 分）：前の見回りから
        hub.org_metrics_tick(t0 + 660_000).unwrap();
        assert_eq!(stalled(&hub), 2);
        // Hub を閉じて、あとで起動した（このプロセスで初めての見回り）：1 分前から（閉じていたあいだは入れない）
        PREV_TICK.lock().remove(&hub.store.dir());
        hub.org_metrics_tick(t0 + 900_000).unwrap();
        assert_eq!(stalled(&hub), 3);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 今日の昼の 12 時（試験で、見回りの時刻を何分か先へ進めても、日をまたがないように）
    fn noon() -> i64 {
        let now = now_ms();
        let off = local_offset_ms();
        (now + off).div_euclid(DAY_MS) * DAY_MS + DAY_MS / 2 - off
    }

    pub(crate) fn mk_hub(prefix: &str) -> (Arc<Hub>, PathBuf) {
        let d = tmp(prefix);
        let data = d.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let (store, _) = crate::store::Store::open(data.join("hub.json"), Some(d.join("work-default"))).unwrap();
        {
            let mut dd = store.data.lock();
            dd.businesses.clear();
            for (id, name) in [("alpha", "事業A"), ("hqb", "全社")] {
                let w = d.join(format!("work-{id}"));
                std::fs::create_dir_all(&w).unwrap();
                dd.businesses.push(crate::store::Business {
                    id: id.into(),
                    name: name.into(),
                    color: "#9cdcfe".into(),
                    cwd: w.to_string_lossy().to_string(),
                    dirs: vec![],
                    archived: false,
                    note: String::new(),
                    links: vec![],
                    presets: vec![],
                    dept_launch: Default::default(),
                    extra: serde_json::Map::new(),
                });
            }
        }
        let (hub, _rx) = Hub::new(store, Box::new(|_, _| {}));
        hub.ptys.enable_mock();
        (hub, d)
    }

    #[test]
    fn attribution_is_copied_per_day_and_past_does_not_move() {
        let (hub, d) = mk_hub("attr");
        let biz = "alpha".to_string();
        let mk = |name: &str, by: By, dept: Option<&str>| {
            hub.create_session(CreateArgs { business_id: biz.clone(), name: Some(name.into()), kind: Some("claude".into()), dept: dept.map(String::from), start: Some(false), ..Default::default() }, by).unwrap()["id"].as_str().unwrap().to_string()
        };
        let a = mk("開発の人", By::Human, None);
        // 課（部門は開発）に入れる：課員
        {
            let mut dd = hub.store.data.lock();
            dd.units.push(crate::store::Unit { id: "u1".into(), business_id: biz.clone(), name: "開発一課".into(), dept: "dev".into(), ..Default::default() });
            let s = dd.sessions.iter_mut().find(|s| s.id == a).unwrap();
            s.dept = "dev".into();
            s.unit = "u1".into();
        }
        let f = d.join("a.jsonl");
        std::fs::write(&f, line("m0", "claude-opus-4-5", "2020-01-01T00:00:00.000Z", [5, 5, 0, 0], "") + "\n").unwrap();
        hub.test_transcripts.lock().insert(a.clone(), f.clone());
        let t0 = noon();
        // 1 回目：数え始め（いまある記録は数えない）
        hub.org_metrics_tick(t0).unwrap();
        let m = hub.org_metrics_at(&json!({}), t0).unwrap();
        assert_eq!(m["all"]["total"]["replies"], json!(0), "{m}");
        // 返事が来た → 課員の付け先で残る
        let ts = crate::util::format_local_iso(t0 + 1000);
        std::fs::OpenOptions::new().append(true).open(&f).map(|mut fh| {
            use std::io::Write;
            writeln!(fh, "{}", line("m1", "claude-opus-4-5", &ts, [100, 20, 0, 0], "")).unwrap();
        }).unwrap();
        hub.org_metrics_tick(t0 + 60_000).unwrap();
        let m = hub.org_metrics_at(&json!({ "period": "7d" }), t0).unwrap();
        let u = m["units"].as_array().unwrap().iter().find(|x| x["key"] == "u1").cloned().unwrap();
        assert_eq!(u["total"]["input"], json!(100));
        assert_eq!(u["label"], json!("開発一課"));
        assert_eq!(m["depts"][0]["key"], json!("dev"));
        assert_eq!(u["returns"], json!(0), "台帳の数字は数（台帳に何も無ければ 0）");
        // 課を変える（課から外す）→ 過去の数字は動かない。新しい返事は、役なしに付く
        hub.store.data.lock().sessions.iter_mut().find(|s| s.id == a).unwrap().unit.clear();
        std::fs::OpenOptions::new().append(true).open(&f).map(|mut fh| {
            use std::io::Write;
            writeln!(fh, "{}", line("m2", "claude-opus-4-5", &ts, [7, 1, 0, 0], "")).unwrap();
        }).unwrap();
        hub.org_metrics_tick(t0 + 120_000).unwrap();
        let m = hub.org_metrics_at(&json!({ "period": "7d" }), t0).unwrap();
        let u = m["units"].as_array().unwrap().iter().find(|x| x["key"] == "u1").cloned().unwrap();
        assert_eq!(u["total"]["input"], json!(100), "過去は動かない：{m}");
        let dev = m["depts"].as_array().unwrap().iter().find(|x| x["key"] == "dev").cloned().unwrap();
        assert_eq!(dev["total"]["input"], json!(107), "部門のみとして部門には足る：{m}");
        assert_eq!(m["all"]["total"]["input"], json!(107));
        // 絞り込み
        let only = hub.org_metrics_at(&json!({ "period": "7d", "unit": "u1" }), t0).unwrap();
        assert_eq!(only["all"]["total"]["input"], json!(100));
        assert!(hub.org_metrics_at(&json!({ "period": "1y" }), t0).is_err());
        // 日ごとの箱に残るのは、数字と id・役の種類だけ
        let month = std::fs::read_to_string(hub.metrics_month_path(&local_day(t0)[..7])).unwrap();
        assert!(!month.contains("秘密") && !month.contains("開発の人"), "{month}");

        // 動いた時間：止まった起動（Hub が記録した終わりの時刻と長さ）から、数えたあとの分だけ
        hub.store.data.lock().sessions.iter_mut().find(|s| s.id == a).unwrap().last_exit = Some(json!({ "at": t0 + 150_000, "ms": 600_000, "reason": "stopped" }));
        hub.org_metrics_tick(t0 + 180_000).unwrap();
        hub.org_metrics_tick(t0 + 240_000).unwrap();
        let m = hub.org_metrics_at(&json!({ "period": "7d" }), t0).unwrap();
        let run: i64 = m["all"]["runMinutes"].as_i64().unwrap();
        assert_eq!(run, 2, "数え始め（t0）から終わり（t0+150 秒）まで：{m}");
        // 動いている（同時に動いた数）
        hub.ptys.mock.lock().as_mut().unwrap().running.insert(a.clone());
        hub.org_metrics_tick(t0 + 300_000).unwrap();
        let m = hub.org_metrics_at(&json!({}), t0).unwrap();
        assert!(m["all"]["peak"].as_u64().unwrap() >= 1, "{m}");
        // 作った AI：課長が作った課員（madeBy）だけ。AI が部門だけ付けて作ったもの・人が作ったものは数えない
        let agent_made = mk("AI が作った人", By::Agent, Some("dev"));
        let made = mk("作られた課員", By::Human, None);
        for s in hub.store.data.lock().sessions.iter_mut().filter(|s| s.id == made || s.id == agent_made) {
            s.created_at = t0 + 330_000; // 起点（昼）のあとに作ったことにする（流す時刻に左右されないように）
            if s.id == made {
                s.extra.insert("madeBy".into(), json!("chief-1【x】"));
            }
        }
        assert!(!agent_made.is_empty());
        hub.org_metrics_tick(t0 + 360_000).unwrap();
        hub.org_metrics_tick(t0 + 420_000).unwrap();
        let m = hub.org_metrics_at(&json!({}), t0).unwrap();
        assert_eq!(m["all"]["made"], json!(1), "1 回だけ数える・madeBy の印だけ：{m}");
        let month = std::fs::read_to_string(hub.metrics_month_path(&local_day(t0)[..7])).unwrap();
        assert!(month.contains("\"by\": \"chief-1x\""), "作った人は id の形だけ：{month}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
