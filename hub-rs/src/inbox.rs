// 決裁箱の一覧：経営の承認の行（APPROVALS.md）に付ける、番号・棚・名指しの印と、社長の印（MCP の inbox_note）。
//  - 番号（決-数字）：Hub が付ける。全事業を通して 1 つの連番で、使い回さない。行の文の指紋と結ぶ（文が変われば、新しい番号）。
//  - 棚：press（押すだけ）・decide（決める）・later（あとで）・done（済んだ）。社長が付けていない行は「決める」（実行済みの節の行は「済んだ」）。
//    done は実行済みの節の行だけ。承認待ちの行と名指しの行は、press か decide だけ（AI が、承認待ちを目立たない棚に移せないように）。読むときも、もう一度この決まりを通す。
//  - 名指しの印：お金・公開・削除などの語や、URL・owner/repo の形があれば、Hub が付ける。社長は足せるが、外せない。
//  - inbox_note は、AI が書けるデータ（不変条件 20）。承認の記録（companyLedger・approvedInHub）と APPROVALS.md は、ここからは変わらない。
use anyhow::{anyhow, bail, Result};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use crate::company::{data_line, one_line, sha, ApprovalItem};
use crate::guard::{has_invisible, mark_invisible};
use crate::hub::Hub;
use crate::org::OrgRole;
use crate::store::{Data, DecisionRow};
use crate::util::now_ms;

pub const SUMMARY_MAX: usize = 60;
pub const PICK_MAX: usize = 40;
pub const TO_MAX: usize = 120;
/// 「どこへ」の最短（1 文字だと、宛先を特定しない）
const TO_MIN: usize = 2;
/// inbox_note の 1 回で付けられる数
pub const NOTES_PER_CALL: usize = 50;
/// 1 つの事業で、番号を付ける行の数（承認待ちを先に。これを超えた行には番号が付かないが、行そのものは出す）
const NUMBERED_PER_BUSINESS: usize = 500;
/// 1 つの事業で覚えておく番号の数（いまファイルにある行は、必ず残す）
const KEEP_PER_BUSINESS: usize = 1000;
const SEEN_STEP: i64 = 24 * 3600 * 1000;

const SHELVES: [(&str, &str); 4] = [("press", "押すだけ"), ("decide", "決める"), ("later", "あとで"), ("done", "済んだ")];
fn shelf_key(s: &str) -> Option<&'static str> {
    SHELVES.iter().find(|(k, _)| *k == s).map(|(k, _)| *k)
}
fn shelf_label(k: &str) -> &'static str {
    SHELVES.iter().find(|(x, _)| *x == k).map(|(_, l)| *l).unwrap_or("決める")
}

/// 承認の 1 行に付ける、決裁箱の印（番号が無い行は no=0）
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tag {
    pub no: u64,
    /// 番号を付けた時刻
    pub at: i64,
    pub shelf: &'static str,
    pub summary: String,
    pub pick: String,
    pub to: String,
    /// 名指しの印の理由（Hub が見つけた語・社長の印）。空なら、名指しではない
    pub named: Vec<String>,
}

pub fn no_label(no: u64) -> String {
    format!("決-{no}")
}

// ---- 名指しの印

const NAMED_JA: &[&str] = &[
    "お金", "購入", "契約", "カード", "課金", "料金", "有料", "支払", "公開", "配る", "リリース", "デプロイ", "本番", "送信", "送る", "投稿", "メール", "外部", "外に出す", "削除", "消す", "鍵", "トークン",
    "秘密", "権限",
];
const NAMED_EN: &[&str] = &["public", "release", "deploy", "publish", "push", "delete", "payment", "token", "secret"];
static DM_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:^|[^a-z0-9])dm(?:[^a-z0-9]|$)").unwrap());
static URL_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[a-z][a-z0-9+.\-]*://|(?:^|[^a-z0-9])www\.").unwrap());
static SLASH_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([a-z0-9_.\-]+)/([a-z0-9_.\-]+)").unwrap());
/// 「決-12」の形（決・横棒のたぐい・数字）。社長の要約・推しには書けない（Hub が付けた番号と見分けがつくように）
static NUMBER_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"決[-‐‑‒–—―−─ー_~〜]+\p{Nd}").unwrap());

const KANA_HALF: &str = "ｦｧｨｩｪｫｬｭｮｯｰｱｲｳｴｵｶｷｸｹｺｻｼｽｾｿﾀﾁﾂﾃﾄﾅﾆﾇﾈﾉﾊﾋﾌﾍﾎﾏﾐﾑﾒﾓﾔﾕﾖﾗﾘﾙﾚﾛﾜﾝ";
const KANA_FULL: &str = "ヲァィゥェォャュョッーアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン";
const VOICE_BASE: &str = "カキクケコサシスセソタチツテトハヒフヘホかきくけこさしすせそたちつてとはひふへほ";
const VOICE_DAKU: &str = "ガギグゲゴザジズゼゾダヂヅデドバビブベボがぎぐげござじずぜぞだぢづでどばびぶべぼ";
const HANDAKU_BASE: &str = "ハヒフヘホはひふへほ";
const HANDAKU: &str = "パピプペポぱぴぷぺぽ";
fn swap(c: char, from: &str, to: &str) -> Option<char> {
    from.chars().position(|x| x == c).and_then(|i| to.chars().nth(i))
}
/// 比べるための形：全角の英数字・記号 → 半角、半角カナ → 全角（濁点も合わせる）、英字は小文字
fn narrow(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let c = if ('\u{FF01}'..='\u{FF5E}').contains(&c) { char::from_u32(c as u32 - 0xFEE0).unwrap_or(c) } else { c };
        let voiced = match c {
            'ﾞ' | '\u{3099}' | '゛' => out.chars().last().and_then(|p| swap(p, VOICE_BASE, VOICE_DAKU)),
            'ﾟ' | '\u{309A}' | '゜' => out.chars().last().and_then(|p| swap(p, HANDAKU_BASE, HANDAKU)),
            _ => None,
        };
        if let Some(v) = voiced {
            out.pop();
            out.push(v);
            continue;
        }
        let c = swap(c, KANA_HALF, KANA_FULL).unwrap_or(c);
        out.extend(c.to_lowercase());
    }
    out
}
fn no_space(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// 名指しの語・形（お金・公開・削除・秘密など。語は広めにとる）。見つけた語を返す（無ければ空）
pub fn named_words(text: &str) -> Vec<String> {
    let t = narrow(text);
    // 語の間に空白を入れても見つける。横棒は「ー」と同じとみなす（「カ－ド」など）
    let ja: String = no_space(&t).chars().map(|c| if matches!(c, '-' | '‐' | '‑' | '–' | '—' | '―' | '−' | '─') { 'ー' } else { c }).collect();
    let mut out: Vec<String> = NAMED_JA.iter().filter(|w| ja.contains(**w)).map(|w| w.to_string()).collect();
    out.extend(NAMED_EN.iter().filter(|w| t.contains(**w)).map(|w| w.to_string()));
    if DM_RE.is_match(&t) {
        out.push("DM".into());
    }
    if URL_RE.is_match(&t) {
        out.push("URL".into());
    } else if SLASH_RE.captures_iter(&t).any(|c| [&c[1], &c[2]].iter().all(|p| p.chars().any(|x| x.is_ascii_alphabetic()))) {
        out.push("owner/repo".into());
    }
    out
}

/// 「決-12」の形があるか（全角・半角・空白の有無・横棒の種類は、同じとみなす）
fn has_number_form(s: &str) -> bool {
    NUMBER_RE.is_match(&no_space(&narrow(s)))
}

// ---- 棚

/// 決裁箱に出す棚。stored：社長が付けた棚。承認待ち・名指しの行は、押すだけか決めるにしか出さない（保存した値に関わらず）
fn shelf_of(x: &ApprovalItem, named: bool, stored: &str) -> &'static str {
    let s = shelf_key(stored);
    let open = matches!(s, Some("press") | Some("decide"));
    if x.section == "done" && x.checked {
        // 実行済みの節：社長が「押すだけ」「決める」に出さないかぎり、済んだ（記録だけ）
        return if open { s.unwrap() } else if s == Some("later") && !named { "later" } else { "done" };
    }
    // 「済んだ」は、実行済みの節の行だけ
    match s {
        Some(k) if open || (k == "later" && !must_stay_open(x, named)) => k,
        _ => "decide",
    }
}
/// 「済んだ」「あとで」に置けない行（承認待ちの節の行・名指しの行）
fn must_stay_open(x: &ApprovalItem, named: bool) -> bool {
    x.section == "pending" || named
}
/// 番号を付ける行：承認待ちと、[x] の行（記録のある実行済みは、付けない）
fn wants_number(x: &ApprovalItem) -> bool {
    if x.checked {
        !(x.section == "done" && x.approved_in_hub)
    } else {
        x.section == "pending"
    }
}

fn named_of(x: &ApprovalItem, it: &DecisionRow) -> Vec<String> {
    let mut w = named_words(&[x.text.as_str(), &it.summary, &it.pick, &it.to].join("\n"));
    if it.named && w.is_empty() {
        w.push("社長の印".into());
    }
    w
}

impl Hub {
    /// 承認の行に、番号と印を付ける（データの鍵を持ったまま呼ぶ）。戻り値：データを変えたか（変えたら保存する）
    pub(crate) fn inbox_tag_locked(d: &mut Data, business: &str, list: &mut [ApprovalItem], now: i64) -> bool {
        let mut at: HashMap<String, usize> = d.decision_rows.iter().enumerate().filter(|(_, x)| x.business == business).map(|(i, x)| (x.hash.clone(), i)).collect();
        let mut next = d.decision_rows.iter().map(|x| x.no).max().unwrap_or(0).max(d.decision_seq) + 1;
        let mut changed = false;
        let mut live: HashSet<String> = HashSet::new();
        // 承認待ちを先に（行が多すぎても、承認待ちには番号が付くように）
        let mut order: Vec<usize> = (0..list.len()).collect();
        order.sort_by_key(|&i| list[i].section != "pending");
        for i in order {
            let h = sha(&list[i].key);
            let mut found = at.get(&h).copied();
            if found.is_none() && wants_number(&list[i]) && live.len() < NUMBERED_PER_BUSINESS {
                d.decision_rows.push(DecisionRow { no: next, business: business.to_string(), hash: h.clone(), at: now, seen: now, ..Default::default() });
                d.decision_seq = next;
                next += 1;
                changed = true;
                found = Some(d.decision_rows.len() - 1);
                at.insert(h.clone(), d.decision_rows.len() - 1);
            }
            let none = DecisionRow::default();
            let it = match found {
                Some(k) => {
                    live.insert(h);
                    if now - d.decision_rows[k].seen > SEEN_STEP {
                        d.decision_rows[k].seen = now;
                        changed = true;
                    }
                    &d.decision_rows[k]
                }
                None => &none,
            };
            let named = named_of(&list[i], it);
            let tag = Tag {
                no: it.no,
                at: it.at,
                shelf: shelf_of(&list[i], !named.is_empty(), &it.shelf),
                summary: it.summary.clone(),
                pick: it.pick.clone(),
                to: it.to.clone(),
                named,
            };
            list[i].tag = tag;
        }
        // 覚えすぎない：いまファイルに無い行を、長く見ていない順に忘れる（番号は連番なので、忘れても使い回さない）
        let mine = d.decision_rows.iter().filter(|x| x.business == business).count();
        if mine > KEEP_PER_BUSINESS {
            let mut old: Vec<(i64, u64)> = d.decision_rows.iter().filter(|x| x.business == business && !live.contains(&x.hash)).map(|x| (x.seen, x.no)).collect();
            old.sort();
            let drop: HashSet<u64> = old.into_iter().take(mine - KEEP_PER_BUSINESS).map(|(_, n)| n).collect();
            if !drop.is_empty() {
                d.decision_rows.retain(|x| !drop.contains(&x.no));
                changed = true;
            }
        }
        changed
    }

    /// 番号・棚・印を、出す形にする（ui：人の画面。見えない文字を印にする。false：AI に渡すデータとして掃除する）
    pub(crate) fn inbox_tag_out(t: &Tag, ui: bool) -> Map<String, Value> {
        let line = |s: &str, max: usize| if ui { one_line(&mark_invisible(s), max) } else { data_line(s, max) };
        let mut o = Map::new();
        if t.no > 0 {
            o.insert("no".into(), json!(no_label(t.no)));
            o.insert("noAt".into(), json!(t.at));
        }
        o.insert("shelf".into(), json!(t.shelf));
        o.insert("named".into(), json!(t.named));
        for (k, v, max) in [("summary", &t.summary, SUMMARY_MAX * 2), ("pick", &t.pick, PICK_MAX * 2), ("to", &t.to, TO_MAX * 2)] {
            if !v.is_empty() {
                o.insert(k.into(), json!(line(v, max)));
            }
        }
        o
    }

    /// MCP の inbox_note：決裁箱の行に、社長が、棚・1 行の要約・推し・どこへ を付ける（データだけ。承認・却下・記録は変わらない）
    pub fn inbox_note(&self, caller: Option<&str>, a: &Value) -> Result<Value> {
        let c = self.org_caller(caller, "決裁箱の印（inbox_note）")?;
        if c.role != OrgRole::President {
            bail!("決裁箱の印（inbox_note）を付けられるのは、社長だけです");
        }
        if self.store.data.lock().company_global_stop.is_some() || self.company_is_stopped(&c.business) {
            bail!("停止中です（⏸）。停止中は、決裁箱の印を受けません");
        }
        let o = a.as_object().ok_or_else(|| anyhow!("引数は {{items: [...]}} の形で書いてください"))?;
        if let Some(k) = o.keys().find(|k| *k != "items") {
            bail!("「{}」は使えません（使えるのは items だけ）", one_line(k, 30));
        }
        let items = o.get("items").and_then(|v| v.as_array()).ok_or_else(|| anyhow!("items（番号ごとの印の並び）を書いてください"))?;
        if items.is_empty() || items.len() > NOTES_PER_CALL {
            bail!("items は 1〜{NOTES_PER_CALL} 件で書いてください");
        }
        let mut notes = Vec::new();
        let mut seen = HashSet::new();
        for v in items {
            let n = Note::parse(v)?;
            if !seen.insert(n.no) {
                bail!("{} が、2 回書かれています", no_label(n.no));
            }
            notes.push(n);
        }
        // いまのファイルの行と突き合わせる（文が変わった・消えた行の番号には、付けない）
        let mut rows: HashMap<String, HashMap<u64, ApprovalItem>> = HashMap::new();
        for n in &notes {
            let l = no_label(n.no);
            let biz = self.store.data.lock().decision_rows.iter().find(|x| x.no == n.no).map(|x| x.business.clone()).ok_or_else(|| anyhow!("{l} は、ありません（番号は company_get の approvals の no）"))?;
            if !rows.contains_key(&biz) {
                rows.insert(biz.clone(), self.inbox_rows(&biz)?);
            }
            let row = rows[&biz].get(&n.no).ok_or_else(|| anyhow!("{l} の行は、いまのファイルにありません（文が変わったか、消えました。company_get で、いまの番号を確かめる）"))?;
            n.check(row)?;
        }
        // すべて通ったら、まとめて書く（1 つでも断ったら、何も書かない）
        let now = now_ms();
        let mut out = Vec::new();
        {
            let mut d = self.store.data.lock();
            for n in &notes {
                let Some(it) = d.decision_rows.iter_mut().find(|x| x.no == n.no) else { bail!("{} は、ありません", no_label(n.no)) };
                let row = &rows[&it.business][&n.no];
                n.apply(it);
                it.note_by = c.id.clone();
                it.note_at = now;
                // 一度付いた名指しの印は、あとから文を直しても外れない
                let words = named_of(row, it);
                it.named = it.named || !words.is_empty();
                let shelf = shelf_of(row, it.named, &it.shelf);
                out.push(json!({ "no": no_label(n.no), "shelf": shelf, "named": words, "summary": it.summary, "pick": it.pick, "to": it.to }));
            }
        }
        self.store.save();
        self.company_badge_forget();
        self.audit(&c.name, "company", &format!("決裁箱の印を付けました（{} 件。承認ではありません）：{}", out.len(), notes.iter().map(|n| no_label(n.no)).collect::<Vec<_>>().join("・")));
        Ok(json!({
            "saved": out.len(),
            "items": out,
            "note": "決裁箱の並べ方と、読みやすい 1 行を付けただけです。承認ではありません（承認・却下は、オーナーが Hub の画面で行う。進めてよいのは approvedInHub: true だけ）。名指しの印（named）は、Hub が付けたもので、外せません。",
        }))
    }
}

/// inbox_note の 1 件（省いた項目は、いまのまま）
struct Note {
    no: u64,
    shelf: Option<&'static str>,
    summary: Option<String>,
    pick: Option<String>,
    to: Option<String>,
    named: bool,
}
impl Note {
    fn parse(v: &Value) -> Result<Note> {
        let o = v.as_object().ok_or_else(|| anyhow!("items の 1 件は {{no, shelf, summary, pick, to, named}} の形で書いてください"))?;
        let no = match o.get("no") {
            Some(Value::Number(n)) => n.as_u64(),
            Some(Value::String(s)) => no_space(&narrow(s)).trim_start_matches("決-").parse::<u64>().ok(),
            _ => None,
        }
        .filter(|n| *n > 0)
        .ok_or_else(|| anyhow!("no（番号。company_get の approvals の no）を書いてください"))?;
        let l = no_label(no);
        if let Some(k) = o.keys().find(|k| !["no", "shelf", "summary", "pick", "to", "named"].contains(&k.as_str())) {
            bail!("{l}：「{}」は使えません（使えるのは no・shelf・summary・pick・to・named）", one_line(k, 30));
        }
        let shelf = match o.get("shelf") {
            None | Some(Value::Null) => None,
            Some(s) => Some(s.as_str().and_then(shelf_key).ok_or_else(|| anyhow!("{l}：shelf は press（押すだけ）・decide（決める）・later（あとで）・done（済んだ）のどれか"))?),
        };
        let named = match o.get("named") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(true)) => true,
            _ => bail!("{l}：名指しの印は、足せますが、外せません（named は true だけ）"),
        };
        let text = |k: &str, what: &str, max: usize| -> Result<Option<String>> {
            match o.get(k) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(s)) => note_text(s, max).map(Some).map_err(|e| anyhow!("{l}：{what}：{e}")),
                Some(_) => bail!("{l}：{what} は文字で書いてください"),
            }
        };
        let n = Note { no, shelf, named, summary: text("summary", "summary（要約）", SUMMARY_MAX)?, pick: text("pick", "pick（推し）", PICK_MAX)?, to: text("to", "to（どこへ）", TO_MAX)? };
        if n.shelf.is_none() && n.summary.is_none() && n.pick.is_none() && n.to.is_none() && !n.named {
            bail!("{l}：shelf・summary・pick・to・named のどれかを書いてください");
        }
        Ok(n)
    }
    /// 行の、いまの文と照らす
    fn check(&self, row: &ApprovalItem) -> Result<()> {
        let l = no_label(self.no);
        if row.approved_in_hub {
            bail!("{l} は、もうオーナーが承認しています（印は付けられません）");
        }
        if let Some(to) = self.to.as_deref().filter(|t| !t.is_empty()) {
            if to.chars().count() < TO_MIN || !row.text.contains(to) {
                bail!("{l}：to（どこへ）は、その行の本文に、同じ文字で書いてあるものだけ（{TO_MIN} 字から）");
            }
        }
        if let Some(s @ ("later" | "done")) = self.shelf {
            let named = self.named || !row.tag.named.is_empty() || !named_words(&[&self.summary, &self.pick, &self.to].map(|x| x.clone().unwrap_or_default()).join("\n")).is_empty();
            if must_stay_open(row, named) {
                bail!("{l}：{}の行は、「{}」に置けません（press〔押すだけ〕か decide〔決める〕だけ）", if row.section == "pending" { "承認待ち" } else { "名指し" }, shelf_label(s));
            }
            if s == "done" && row.section != "done" {
                bail!("{l}：「済んだ」に置けるのは、実行済みの節の行だけです");
            }
        }
        Ok(())
    }
    fn apply(&self, it: &mut DecisionRow) {
        if let Some(s) = self.shelf {
            it.shelf = s.into();
        }
        for (v, t) in [(&self.summary, &mut it.summary), (&self.pick, &mut it.pick), (&self.to, &mut it.to)] {
            if let Some(v) = v {
                *t = v.clone();
            }
        }
        it.named = it.named || self.named;
    }
}

/// 社長が書く短い文：1 行にそろえる。見えない文字・制御文字・確認の画面の語・番号の形は断る。【】は［］にする
fn note_text(s: &str, max: usize) -> Result<String> {
    if has_invisible(s) {
        bail!("見えない文字（幅のない文字・文字の向きの制御）があります");
    }
    Hub::assert_agent_text(s)?;
    let t = one_line(&Hub::agent_text(s), usize::MAX);
    let n = t.chars().count();
    if n > max {
        bail!("長すぎます（{n} 字。{max} 字まで）");
    }
    if has_number_form(&t) {
        bail!("「決-数字」の形は書けません（番号は、Hub が付けます）");
    }
    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company::parse_approvals;
    use crate::meetings::tests::org_hub;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    const PLAIN: &str = "2026-12-10 一覧の並びを新しい順にする — 見やすい";
    const MONEY: &str = "2026-12-11 監査を頼む（お金がかかる）。頼む先は 山田監査事務所 — 安心のため";
    const OLD: &str = "2026-12-01 色をそろえた — 見やすい";
    const OLD_REL: &str = "2026-12-02 リリースした — 配布のため";

    fn file(hub: &Hub, biz: &str) -> PathBuf {
        let cwd = hub.store.data.lock().businesses.iter().find(|b| b.id == biz).unwrap().cwd.clone();
        Path::new(&cwd).join("company").join("APPROVALS.md")
    }
    fn write(hub: &Hub, biz: &str, pending: &[&str], waiting: &[&str], done: &[&str]) {
        let sec = |h: &str, b: &str, l: &[&str]| format!("## {h}\n{}\n", l.iter().map(|x| format!("- [{b}] {x}\n")).collect::<String>());
        let f = file(hub, biz);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, format!("# APPROVALS.md\n\n{}{}{}", sec("承認待ち", " ", pending), sec("承認済み（実行待ち）", "x", waiting), sec("実行済み", "x", done))).unwrap();
    }
    fn rows(hub: &Hub, biz: &str, ui: bool) -> Vec<Value> {
        hub.company_get(biz, 0, ui).unwrap()["approvals"].as_array().unwrap().clone()
    }
    fn row(hub: &Hub, biz: &str, part: &str) -> Value {
        rows(hub, biz, false).into_iter().find(|x| x["text"].as_str().unwrap().contains(part)).unwrap_or_else(|| panic!("{part} の行が無い"))
    }
    fn setup(prefix: &str) -> (Arc<Hub>, PathBuf, [String; 6]) {
        let (hub, d, ids) = org_hub(prefix);
        for b in ["alpha", "hqb"] {
            hub.company_install(b).unwrap();
        }
        write(&hub, "alpha", &[PLAIN, MONEY], &[], &[OLD, OLD_REL]);
        (hub, d, ids)
    }
    fn refuse(hub: &Hub, pres: &str, item: Value) -> String {
        let before = serde_json::to_string(&hub.store.data.lock().decision_rows).unwrap();
        let e = hub.inbox_note(Some(pres), &json!({ "items": [item.clone()] })).expect_err(&format!("断るはず：{item}")).to_string();
        assert_eq!(before, serde_json::to_string(&hub.store.data.lock().decision_rows).unwrap(), "断ったら、何も変わらない：{item}");
        e
    }

    #[test]
    fn named_words_are_found_in_any_writing() {
        for (t, w) in [
            ("お金がかかる", "お金"),
            ("お 金 が かかる", "お金"),
            ("ｸﾚｼﾞｯﾄｶｰﾄﾞを使う", "カード"),
            ("カ－ドを使う", "カード"),
            ("ﾃﾞﾌﾟﾛｲする", "デプロイ"),
            ("新しい版をＲＥＬＥＡＳＥする", "release"),
            ("Publicにする", "public"),
            ("相手に DM を出す", "DM"),
            ("https://example.com に載せる", "URL"),
            ("ｈｔｔｐｓ：／／example.com", "URL"),
            ("owner-a/repo.b に出す", "owner/repo"),
            ("古い控えを消す", "消す"),
        ] {
            assert!(named_words(t).iter().any(|x| x == w), "{t} → {:?}", named_words(t));
        }
        for t in ["一覧の並びを新しい順にする", "12/17 までに決める", "admin の画面の色", "見出しを 1/2 の大きさに"] {
            assert_eq!(named_words(t), Vec::<String>::new(), "{t}");
        }
    }

    #[test]
    fn number_form_is_found_in_any_writing() {
        for t in ["決-12", "決 - 12", "決－１２", "決ー3", "先に 決—7 を", "決‐9"] {
            assert!(has_number_form(t), "{t}");
        }
        for t in ["決める", "解決 3 件", "12 を決める", "決定-案"] {
            assert!(!has_number_form(t), "{t}");
        }
    }

    #[test]
    fn numbers_are_serial_across_businesses_and_follow_the_text() {
        let (hub, d, _) = setup("ibno");
        write(&hub, "hqb", &["2026-12-12 全社の目標を見直す"], &[], &[]);
        let a = row(&hub, "alpha", "新しい順")["no"].as_str().unwrap().to_string();
        let b = row(&hub, "alpha", "監査")["no"].as_str().unwrap().to_string();
        let c = row(&hub, "hqb", "目標を見直す")["no"].as_str().unwrap().to_string();
        assert_eq!(HashSet::from([a.clone(), b.clone(), c.clone()]).len(), 3, "全事業で 1 つの連番");
        assert!(a.starts_with("決-"));
        // 何度読んでも、画面から読んでも、同じ番号。読み直しだけでは、データを書き換えない
        let saved = serde_json::to_string(&hub.store.data.lock().decision_rows).unwrap();
        assert_eq!(rows(&hub, "alpha", true).iter().find(|x| x["text"].as_str().unwrap().contains("監査")).unwrap()["no"], json!(b));
        assert_eq!(saved, serde_json::to_string(&hub.store.data.lock().decision_rows).unwrap());
        // 文が変われば、新しい番号（古い番号は、どの行も指さない）
        let money2 = MONEY.replace("山田監査事務所", "鈴木監査事務所");
        write(&hub, "alpha", &[PLAIN, &money2], &[], &[]);
        let b2 = row(&hub, "alpha", "監査")["no"].as_str().unwrap().to_string();
        assert!(b2 != b && b2 != c, "{b} → {b2}");
        assert!(!rows(&hub, "alpha", false).iter().any(|x| x["no"] == json!(b)));
        // 行が消えても、番号は使い回さない
        write(&hub, "alpha", &["2026-12-13 別の行"], &[], &[]);
        let n = row(&hub, "alpha", "別の行")["no"].as_str().unwrap().to_string();
        assert!(![a, b, b2, c].contains(&n));
        // 承認しても、番号は同じ（文が同じなので）
        let key = parse_approvals(&std::fs::read_to_string(file(&hub, "alpha")).unwrap())[0].key.clone();
        hub.company_decide("alpha", &key, true).unwrap();
        let r = row(&hub, "alpha", "別の行");
        assert_eq!((r["no"].as_str().unwrap(), r["approvedInHub"].as_bool().unwrap()), (n.as_str(), true));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn many_rows_keep_pending_numbers_and_stay_bounded() {
        let (hub, d, _) = setup("ibmany");
        let many: Vec<String> = (0..700).map(|i| format!("2026-12-01 前からある行 {i}")).collect();
        let many: Vec<&str> = many.iter().map(|s| s.as_str()).collect();
        write(&hub, "alpha", &[PLAIN], &many, &[]);
        assert!(row(&hub, "alpha", "新しい順")["no"].is_string(), "承認待ちを先に数える");
        let n1 = hub.store.data.lock().decision_rows.len();
        assert_eq!(n1, NUMBERED_PER_BUSINESS);
        rows(&hub, "alpha", false);
        assert_eq!(hub.store.data.lock().decision_rows.len(), n1, "読み直しても増えない");
        for r in 0..4 {
            let next: Vec<String> = (0..400).map(|i| format!("2026-12-02 {r} 回目の行 {i}")).collect();
            write(&hub, "alpha", &[PLAIN], &next.iter().map(|s| s.as_str()).collect::<Vec<_>>(), &[]);
            rows(&hub, "alpha", false);
        }
        let dd = hub.store.data.lock();
        assert!(dd.decision_rows.len() <= KEEP_PER_BUSINESS);
        assert_eq!(dd.decision_rows.iter().map(|x| x.no).max().unwrap(), dd.decision_seq);
        drop(dd);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn shelves_default_and_badge_counts_only_what_needs_the_owner() {
        let (hub, d, [pres, ..]) = setup("ibshelf");
        write(&hub, "alpha", &[PLAIN, MONEY], &["2026-12-05 記録の無い実行待ち"], &[OLD, OLD_REL]);
        assert_eq!(row(&hub, "alpha", "新しい順")["shelf"], json!("decide"), "社長が付けていない行は「決める」");
        assert_eq!(row(&hub, "alpha", "実行待ち")["shelf"], json!("decide"));
        assert_eq!(row(&hub, "alpha", "色をそろえた")["shelf"], json!("done"), "実行済みの節は「済んだ」");
        assert_eq!(row(&hub, "alpha", "リリースした")["shelf"], json!("done"));
        let b = hub.company_badge();
        assert_eq!((b["pending"].as_u64(), b["unverified"].as_u64()), (Some(2), Some(1)), "{b}");
        // 「あとで」に置いた、記録の無い行は、上の数に入れない。すぐ減る（覚えを捨てる）
        let no = row(&hub, "alpha", "実行待ち")["no"].clone();
        hub.inbox_note(Some(&pres), &json!({ "items": [{ "no": no, "shelf": "later" }] })).unwrap();
        assert_eq!(hub.company_badge()["unverified"], json!(0));
        // 実行済みの行も、社長が聞きたければ「決める」に出せる
        let no = row(&hub, "alpha", "リリースした")["no"].clone();
        hub.inbox_note(Some(&pres), &json!({ "items": [{ "no": no, "shelf": "decide" }] })).unwrap();
        assert_eq!(hub.company_badge()["unverified"], json!(1));
        let _ = std::fs::remove_dir_all(&d);
    }

    // T14：inbox_note は、承認待ち・名指しを隠せない・宛先を作れない・印を外せない・番号を書けない
    #[test]
    fn inbox_note_only_from_verified_president() {
        let (hub, d, [pres, sec, head, chief, member, none]) = setup("ibwho");
        let no = row(&hub, "alpha", "新しい順")["no"].clone();
        let a = json!({ "items": [{ "no": no, "shelf": "press", "summary": "一覧を新しい順にする", "pick": "する" }] });
        assert!(hub.inbox_note(None, &a).unwrap_err().to_string().contains("名乗り・未確認"));
        for who in [&sec, &head, &chief, &member, &none] {
            assert!(hub.inbox_note(Some(who), &a).unwrap_err().to_string().contains("社長だけ"));
        }
        let ledger = hub.store.data.lock().company_ledger.clone();
        let text = std::fs::read_to_string(file(&hub, "alpha")).unwrap();
        let r = hub.inbox_note(Some(&pres), &a).unwrap();
        assert_eq!(r["saved"], json!(1));
        let x = row(&hub, "alpha", "新しい順");
        assert_eq!((&x["shelf"], &x["summary"], &x["pick"]), (&json!("press"), &json!("一覧を新しい順にする"), &json!("する")));
        // 承認の記録と、ファイルは変わらない
        assert_eq!(x["approvedInHub"], json!(false));
        assert_eq!(x["checked"], json!(false));
        assert_eq!(hub.store.data.lock().company_ledger, ledger);
        assert_eq!(std::fs::read_to_string(file(&hub, "alpha")).unwrap(), text);
        // 停止中は受けない
        hub.company_set_global_stop(true, false);
        assert!(hub.inbox_note(Some(&pres), &a).unwrap_err().to_string().contains("停止中"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn inbox_note_cannot_hide_rows_or_forge_marks() {
        let (hub, d, [pres, ..]) = setup("ibt14");
        write(&hub, "alpha", &[PLAIN, MONEY], &["2026-12-05 記録の無い 外部 への実行待ち", "2026-12-06 ふつうの実行待ち"], &[OLD, OLD_REL]);
        let no = |part: &str| row(&hub, "alpha", part)["no"].clone();
        let (plain, money, ext, usual, rel) = (no("新しい順"), no("監査"), no("外部"), no("ふつう"), no("リリースした"));
        // 承認待ちの行・名指しの行は、「済んだ」「あとで」に置けない
        for s in ["done", "later"] {
            assert!(refuse(&hub, &pres, json!({ "no": plain, "shelf": s })).contains("承認待ち"));
            assert!(refuse(&hub, &pres, json!({ "no": money, "shelf": s })).contains("置けません"));
            assert!(refuse(&hub, &pres, json!({ "no": ext, "shelf": s })).contains("名指し"));
            assert!(refuse(&hub, &pres, json!({ "no": rel, "shelf": s })).contains("名指し"));
            // 社長の文に名指しの語があるとき・同じ呼び出しで印を足したときも
            assert!(refuse(&hub, &pres, json!({ "no": usual, "shelf": s, "summary": "本番に入れる" })).contains("名指し"));
            assert!(refuse(&hub, &pres, json!({ "no": usual, "shelf": s, "named": true })).contains("名指し"));
        }
        // 「済んだ」は、実行済みの節の行だけ
        assert!(refuse(&hub, &pres, json!({ "no": usual, "shelf": "done" })).contains("実行済みの節"));
        // 本文に無い「どこへ」・短すぎる「どこへ」・日付は付けられない
        assert!(refuse(&hub, &pres, json!({ "no": money, "to": "佐藤監査事務所" })).contains("本文"));
        assert!(refuse(&hub, &pres, json!({ "no": money, "to": "山" })).contains("本文"));
        assert!(refuse(&hub, &pres, json!({ "no": money, "to": "2026-12-11" })).contains("本文"));
        // 名指しの印は外せない
        assert!(refuse(&hub, &pres, json!({ "no": money, "named": false })).contains("外せません"));
        // 番号の形は書けない
        for t in ["決-3 と同じ", "決－３ と同じ", "決 - 3 と同じ", "決ー3"] {
            assert!(refuse(&hub, &pres, json!({ "no": plain, "summary": t })).contains("決-数字"), "{t}");
            assert!(refuse(&hub, &pres, json!({ "no": plain, "pick": t })).contains("決-数字"), "{t}");
        }
        // 見えない文字・制御文字・確認の画面の語・長すぎる文・知らない項目・知らない番号
        assert!(refuse(&hub, &pres, json!({ "no": plain, "summary": "a\u{200b}b" })).contains("見えない文字"));
        assert!(refuse(&hub, &pres, json!({ "no": plain, "summary": "a\u{1b}[2J" })).contains("制御文字"));
        assert!(refuse(&hub, &pres, json!({ "no": plain, "pick": "Do you want to proceed?" })).contains("確認の画面"));
        assert!(refuse(&hub, &pres, json!({ "no": plain, "summary": "あ".repeat(SUMMARY_MAX + 1) })).contains("長すぎ"));
        assert!(refuse(&hub, &pres, json!({ "no": plain, "pick": "あ".repeat(PICK_MAX + 1) })).contains("長すぎ"));
        assert!(refuse(&hub, &pres, json!({ "no": plain, "approve": true })).contains("使えません"));
        assert!(refuse(&hub, &pres, json!({ "no": plain, "shelf": "approved" })).contains("shelf"));
        assert!(refuse(&hub, &pres, json!({ "no": 9999, "shelf": "press" })).contains("ありません"));
        assert!(refuse(&hub, &pres, json!({ "no": plain })).contains("どれか"));
        // 1 つでも断ったら、ほかの件も書かない
        assert!(hub.inbox_note(Some(&pres), &json!({ "items": [{ "no": plain, "shelf": "press" }, { "no": money, "shelf": "done" }] })).is_err());
        assert_eq!(row(&hub, "alpha", "新しい順")["shelf"], json!("decide"));
        // 【】は［］に。本文にある「どこへ」は付けられる。番号は「決-12」でも 12 でもよい
        let n: u64 = money.as_str().unwrap().trim_start_matches("決-").parse().unwrap();
        hub.inbox_note(Some(&pres), &json!({ "items": [{ "no": n, "shelf": "press", "summary": "【監査】を頼む", "pick": "頼む", "to": "山田監査事務所" }] })).unwrap();
        let x = row(&hub, "alpha", "監査");
        assert_eq!((&x["shelf"], &x["summary"], &x["to"]), (&json!("press"), &json!("［監査］を頼む"), &json!("山田監査事務所")));
        assert_eq!(x["named"], json!(["お金"]));
        // 社長が足した名指しの印は、あとの呼び出しで文を変えても残る
        hub.inbox_note(Some(&pres), &json!({ "items": [{ "no": usual, "summary": "本番に入れる" }] })).unwrap();
        hub.inbox_note(Some(&pres), &json!({ "items": [{ "no": usual, "summary": "ふつうの作業" }] })).unwrap();
        assert_eq!(row(&hub, "alpha", "ふつう")["named"], json!(["社長の印"]));
        assert!(refuse(&hub, &pres, json!({ "no": usual, "shelf": "later" })).contains("名指し"));
        // 文が変わった行の古い番号には、付けられない
        write(&hub, "alpha", &["2026-12-10 一覧の並びを古い順にする"], &[], &[]);
        assert!(row(&hub, "alpha", "古い順")["no"] != plain);
        assert!(refuse(&hub, &pres, json!({ "no": plain, "shelf": "press" })).contains("いまのファイルにありません"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 「あとで」に置いた行が、あとで承認待ちの節に移っても、隠れたままにならない（読むときに、もう一度決まりを通す）
    #[test]
    fn later_row_moved_to_pending_comes_back_to_decide() {
        let (hub, d, [pres, ..]) = setup("ibmove");
        let t = "2026-12-06 ふつうの実行待ち";
        write(&hub, "alpha", &[], &[t], &[]);
        let no = row(&hub, "alpha", "ふつう")["no"].clone();
        hub.inbox_note(Some(&pres), &json!({ "items": [{ "no": no, "shelf": "later" }] })).unwrap();
        assert_eq!(row(&hub, "alpha", "ふつう")["shelf"], json!("later"));
        write(&hub, "alpha", &[t], &[], &[]);
        let r = row(&hub, "alpha", "ふつう");
        assert_eq!((&r["no"], &r["shelf"]), (&no, &json!("decide")));
        // hub.json を直接書き換えて「済んだ」にしても、承認待ちは「決める」に出る
        hub.store.data.lock().decision_rows.iter_mut().for_each(|x| x.shelf = "done".into());
        assert_eq!(row(&hub, "alpha", "ふつう")["shelf"], json!("decide"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
