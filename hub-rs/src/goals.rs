// 事業ごとの方針（#498）：各事業の company/GOALS.md の代わりに、全社の GOALS.md の「## 事業ごとの方針」の下の「### <事業 id>（事業の名前）」の節を使う（docs/v10-org.md §5.10）。
//  - 使うのは、人が画面で「まとめる」を押した事業だけ（hub.json の goalsMerged）。まとめる前の事業は、いまどおり事業の GOALS.md を読む。
//  - 節を渡すのは、全社の GOALS.md が、人が画面で確かめた版のときだけ（自己紹介・company_get）。違えば「未確認」の注だけ。
//  - まとめる・戻す・下書きを見るのは、人の画面の IPC だけ（MCP には足さない。不変条件 16）。
//  - 事業の GOALS.md は消さない（同じフォルダの中で GOALS.md.merged-YYYYMMDD に名前を変えるだけ）。git に入っている company/ は触らない。
use anyhow::{anyhow, bail, Result};
use regex::Regex;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::Path;
use std::sync::LazyLock;

use crate::company::{check_plain_path, move_in_dir, sha, strip_comments, templates, there, today, COMMENT_RE, FILE_MOVE_LOCK, GOALS_MAX};
use crate::guard::{has_invisible, mark_invisible, strip_invisible};
use crate::hub::{By, Hub};
use crate::store::{Business, GoalsMerged, Session};
use crate::util::{clean_label, format_local_datetime, now_ms, slice_utf16};

pub const GOALS_FILE: &str = "GOALS.md";
/// 全社の GOALS.md の、事業ごとの節を置く見出し（##）
pub const SECTION_HEAD: &str = "事業ごとの方針";
/// 1 つの事業の節の長さ（UTF-16 の単位。超えた分は渡さない）
pub const SECTION_MAX: usize = 3000;
const EMPTY: &str = "（まだ書いていない）";
const NOT_CHECKED: &str = "（この事業の GOALS は、持ち主の確かめが無かった）";
/// まとめたあとの名前（hub.json の値も、この形のものだけを使う）
static MERGED_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^GOALS\.md\.merged-\d{8}(-[2-9])?$").unwrap());

fn ulen(s: &str) -> usize {
    s.encode_utf16().count()
}
fn lf(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}
/// 見出しの深さと文（`#` は 1〜6 個で、行の頭から。そのあとは空白か行の終わり）
fn heading(line: &str) -> Option<(usize, &str)> {
    let n = line.bytes().take_while(|b| *b == b'#').count();
    let rest = &line[n..];
    ((1..=6).contains(&n) && (rest.is_empty() || rest.starts_with(char::is_whitespace))).then(|| (n, rest.trim()))
}
/// コメント（<!-- -->）を消した行の並び。行の数と場所は、元の文と同じ（コメントの中の見出しを、見出しと数えないように）
fn masked(text: &str) -> Vec<String> {
    let t = COMMENT_RE.replace_all(text, |c: &regex::Captures| "\n".repeat(c[0].matches('\n').count()));
    t.split('\n').map(String::from).collect()
}
struct Sec {
    id: String,
    /// 見出しの行と、その次の見出し（### か ##）の行
    at: usize,
    end: usize,
}
/// 「## 事業ごとの方針」の範囲（見出しの行・終わりの行）と、その下の節
fn scan(lines: &[String]) -> Option<(usize, usize, Vec<Sec>)> {
    let at = lines.iter().position(|l| heading(l).is_some_and(|(n, t)| n == 2 && t == SECTION_HEAD))?;
    let next = |from: usize, depth: usize, to: usize| (from..to).find(|i| heading(&lines[*i]).is_some_and(|(n, _)| n <= depth)).unwrap_or(to);
    let end = next(at + 1, 2, lines.len());
    let secs = (at + 1..end)
        .filter_map(|i| {
            let (n, t) = heading(&lines[i])?;
            let id = t.split(|c: char| c.is_whitespace() || "（(：:".contains(c)).next().unwrap_or("");
            (n == 3 && !id.is_empty()).then(|| Sec { id: id.to_string(), at: i, end: next(i + 1, 3, end) })
        })
        .collect();
    Some((at, end, secs))
}
/// 全社の GOALS.md の、その事業の節（コメントは除く。切る前の全部）。無ければ None。同じ id が 2 つあれば、先のもの
fn section_full(text: &str, id: &str) -> Option<String> {
    let lines = masked(&lf(text));
    let (_, _, secs) = scan(&lines)?;
    let s = secs.iter().find(|s| s.id == id)?;
    Some(strip_comments(&lines[s.at + 1..s.end].join("\n")))
}
/// 渡す形（3000 字まで）
pub(crate) fn section(text: &str, id: &str) -> Option<String> {
    section_full(text, id).map(|t| if ulen(&t) > SECTION_MAX { format!("{}\n…（長いので、ここまで）", slice_utf16(&t, SECTION_MAX)) } else { t })
}

fn template() -> String {
    templates(false).into_iter().find(|(n, _)| *n == GOALS_FILE).map(|x| x.1).unwrap_or_default()
}
/// ひな形のまま（書き足した行が 1 つも無い）か
fn is_template(text: &str) -> bool {
    let t = strip_comments(&template());
    let known: HashSet<&str> = t.lines().map(str::trim).collect();
    strip_comments(&lf(text)).lines().map(str::trim).all(|l| l.is_empty() || known.contains(l))
}
/// 事業の GOALS.md を、節の中身にする：コメントと、ひな形の頭（題と説明）を除き、見出しは「####」より下にそろえる（節の区切りとまざらないように）
fn body_of(text: &str) -> String {
    let t = strip_comments(&template());
    let intro: HashSet<&str> = t.lines().map(str::trim).filter(|l| l.starts_with("# ") || l.starts_with('>')).collect();
    let out: Vec<String> = strip_comments(&lf(text))
        .lines()
        .filter(|l| !intro.contains(l.trim()))
        .map(|l| match heading(l) {
            Some((n, t)) => format!("{} {t}", "#".repeat((n + 2).clamp(4, 6))).trim_end().to_string(),
            None => l.to_string(),
        })
        .collect();
    strip_comments(&out.join("\n"))
}
/// 全社の GOALS.md に、事業の節を足した下書き。list は（id・名前・中身）。
/// もう節があれば、中身のあるものだけを入れ替える（中身が無い事業の節は、持ち主がもう書いたものを残す）
fn draft(hq: &str, list: &[(String, String, Option<String>)]) -> String {
    let mut raw: Vec<String> = lf(&strip_invisible(hq)).trim_end().split('\n').map(String::from).collect();
    if scan(&masked(&raw.join("\n"))).is_none() {
        raw.extend(["".into(), format!("## {SECTION_HEAD}")]);
    }
    for (id, name, body) in list {
        let Some((at, end, secs)) = scan(&masked(&raw.join("\n"))) else { continue };
        let text: Vec<String> = body.as_deref().unwrap_or(EMPTY).split('\n').map(String::from).collect();
        if let Some(s) = secs.iter().find(|s| s.id == *id) {
            if body.is_some() {
                let mut new = vec![String::new()];
                new.extend(text);
                new.push(String::new());
                raw.splice(s.at + 1..s.end, new);
            }
            continue;
        }
        let mut to = end;
        while to > at + 1 && raw[to - 1].trim().is_empty() {
            to -= 1;
        }
        let mut new = vec![String::new(), format!("### {id}（{name}）"), String::new()];
        new.extend(text);
        raw.splice(to..to, new);
    }
    raw.join("\n").trim_end().to_string() + "\n"
}

/// まとめた事業の方針（全社の GOALS.md の節）
pub(crate) struct Policy {
    /// 全社の目標が、人が画面で確かめた版か（None は、確かめた記録が無い）
    pub verified: Option<bool>,
    pub at: Option<i64>,
    /// 節の文（確かめた版でなくても入る。AI に渡すかは、呼ぶ側が verified で決める）
    pub text: Option<String>,
    /// 渡せないわけ（空なら、渡せる）
    pub note: String,
}

impl Hub {
    /// まとめた事業か（全社の事業は、まとめた記録があっても、自分の GOALS.md を読む）
    pub(crate) fn goals_merged(&self, id: &str) -> Option<GoalsMerged> {
        if id == self.company_hq_id() {
            return None;
        }
        self.store.data.lock().goals_merged.get(id).cloned()
    }
    /// まとめた事業の目標は、事業の側では保存・確認しない
    pub(crate) fn assert_goals_here(&self, b: &Business) -> Result<()> {
        if self.goals_merged(&b.id).is_some() {
            bail!("「{}」の目標は、全社の目標（GOALS.md）の「{SECTION_HEAD}」の節にまとめてあります。全社の目標のほうを直してください", clean_label(&b.name, 40));
        }
        Ok(())
    }
    fn hq_biz(&self) -> Result<Business> {
        let hq = self.company_hq_id();
        if hq.is_empty() {
            bail!("全社の事業（全体・戦略）が、まだ決まっていません");
        }
        self.company_biz(&hq)
    }
    /// まとめた事業の方針。まとめていない事業・全社の事業なら None
    pub(crate) fn company_policy(&self, b: &Business) -> Option<Policy> {
        self.goals_merged(&b.id)?;
        let none = |note: String| Some(Policy { verified: None, at: None, text: None, note });
        let raw = match self.hq_biz().and_then(|hq| Ok((self.company_read_full(&hq, &[GOALS_FILE])?, hq))) {
            Ok((Some(t), hq)) => (t, hq),
            Ok((None, _)) => return none("全社の目標（GOALS.md）が、まだありません（この事業の方針は、全社の目標の節に書く）".into()),
            Err(e) => return none(format!("全社の目標を読めません：{e}")),
        };
        let (verified, at) = self.goals_state(&raw.1, Some(&raw.0));
        let text = section(&raw.0, &b.id);
        let note = match (verified, &text) {
            (None, _) => "全社の目標を、オーナーがまだ画面で確かめていません（この事業の方針は未確認。本文は出しません）".into(),
            (Some(false), _) => "全社の目標が、オーナーが画面で確かめた内容から変わっています（この事業の方針は未確認。本文は出しません。オーナーに確かめる）".into(),
            (Some(true), None) => format!("全社の GOALS.md の「{SECTION_HEAD}」に、この事業の節（### {}）がありません（オーナーに確かめる）", b.id),
            (Some(true), Some(_)) => String::new(),
        };
        Some(Policy { verified, at, text, note })
    }
    /// 自己紹介に入れる、この事業の方針（組織のルールの前）。まとめていない事業には、何も足さない
    pub(crate) fn policy_block(&self, s: &Session) -> String {
        let Ok(b) = self.company_biz(&s.business_id) else { return String::new() };
        let Some(p) = self.company_policy(&b) else { return String::new() };
        let head = format!("この事業の方針（全社の GOALS.md の「{SECTION_HEAD}」の節");
        match (&p.text, p.at) {
            (Some(t), Some(at)) if p.note.is_empty() => {
                let when = format_local_datetime(at);
                format!("\n\n【{head}。持ち主が {} に画面で確かめた版）】\n{}", slice_utf16(&when, 16), crate::company::data_text(t, SECTION_MAX + 40))
            }
            _ => format!("\n\n【{head}）】\n未確認：{}", crate::company::data_text(&p.note, 400)),
        }
    }
    /// 同じ company/ を、まとめていない別の事業（全社の事業を含む）も使っているか（使っていれば、名前を変えない・「使っていない」と言わない）
    fn goals_shared(&self, b: &Business, picks: &HashSet<String>) -> bool {
        let hq = self.company_hq_id();
        let d = self.store.data.lock();
        let key = Self::company_dir_key(b);
        d.businesses.iter().any(|x| x.id != b.id && !x.archived && (x.id == hq || !(picks.contains(&x.id) || d.goals_merged.contains_key(&x.id))) && Self::company_dir_key(x) == key)
    }
    /// まとめた事業に、使っていない GOALS.md があるか（だれかが作り直した・git に入っていて残した など）
    pub(crate) fn goals_unused(&self, b: &Business) -> bool {
        self.goals_merged(&b.id).is_some() && self.company_path(b, &[GOALS_FILE]).and_then(|p| there(&p)).unwrap_or(false) && !self.goals_shared(b, &HashSet::new())
    }
    /// 名前を変えないわけ（None なら、変えてよい）
    fn goals_keep_why(&self, b: &Business, picks: &HashSet<String>) -> Result<Option<String>> {
        if self.goals_shared(b, picks) {
            return Ok(Some("同じフォルダを、まとめていない事業（か、全社の事業）も使っている".into()));
        }
        Ok(match crate::orgfile::dir_in_git(&self.company_dir(b)?) {
            Ok(false) => None,
            Ok(true) => Some("company/ が git に入っている（Hub は触らないので、この事業の課が PR で片付ける）".into()),
            Err(e) => Some(e.to_string()),
        })
    }

    /// 事業の GOALS.md を、全社の GOALS.md の節にまとめる下書き（人の画面だけ。読むだけ）。ids が None なら、まとめていない事業の全部
    pub fn company_goals_draft(&self, ids: Option<&[String]>) -> Result<Value> {
        let hq = self.hq_biz()?;
        let base = self.company_read_for_edit(&hq, &[GOALS_FILE])?;
        let (all, merged) = {
            let d = self.store.data.lock();
            (d.businesses.iter().filter(|b| !b.archived && b.id != hq.id).cloned().collect::<Vec<_>>(), d.goals_merged.clone())
        };
        if let Some(x) = ids.and_then(|l| l.iter().find(|x| !all.iter().any(|b| b.id == **x) || merged.contains_key(*x))) {
            bail!("事業 {} は、まとめられません（登録が無い・片付けた・全社の事業・もうまとめた）", clean_label(x, 60));
        }
        let picks: HashSet<String> = all.iter().filter(|b| !merged.contains_key(&b.id) && ids.map_or(true, |l| l.contains(&b.id))).map(|b| b.id.clone()).collect();
        let (mut items, mut list) = (Vec::new(), Vec::new());
        for b in all.iter().filter(|b| !merged.contains_key(&b.id)) {
            let name = clean_label(&b.name, 40);
            let cur = match self.company_read_for_edit(b, &[GOALS_FILE]) {
                Ok(c) => c,
                Err(e) => {
                    items.push(json!({ "id": b.id, "name": name, "picked": false, "error": e.to_string() }));
                    continue;
                }
            };
            let (state, body) = match &cur {
                None => ("none", None),
                Some(t) if is_template(t) => ("template", None),
                Some(t) if self.goals_state(b, Some(t)).0 == Some(true) => ("verified", Some(body_of(t))),
                Some(t) => ("unverified", Some(format!("{NOT_CHECKED}\n\n{}", body_of(&strip_invisible(t))))),
            };
            let keep = if cur.is_some() { self.goals_keep_why(b, &picks)?.unwrap_or_default() } else { String::new() };
            let picked = picks.contains(&b.id);
            items.push(json!({
                "id": b.id, "name": name, "picked": picked, "state": state, "keep": keep,
                "long": body.as_deref().is_some_and(|t| ulen(t) > SECTION_MAX),
                "sha": sha(cur.as_deref().unwrap_or("")),
            }));
            if picked {
                list.push((b.id.clone(), name, body));
            }
        }
        // 全社の GOALS.md がまだ無ければ、ひな形から始める
        let start = base.clone().unwrap_or_else(|| templates(true).into_iter().find(|(n, _)| *n == GOALS_FILE).map(|x| x.1).unwrap_or_default());
        let text = draft(&start, &list);
        let done: Vec<Value> = all
            .iter()
            .filter_map(|b| merged.get(&b.id).map(|m| json!({ "id": b.id, "name": clean_label(&b.name, 40), "at": m.at, "file": m.file, "unused": self.goals_unused(b) })))
            .collect();
        Ok(json!({
            "hq": { "id": hq.id, "name": clean_label(&hq.name, 40) },
            "base": base.as_deref().unwrap_or(""),
            "baseShow": mark_invisible(&lf(base.as_deref().unwrap_or(""))),
            "verified": self.goals_state(&hq, base.as_deref()).0,
            "invisible": base.as_deref().is_some_and(has_invisible),
            "over": ulen(&text) > GOALS_MAX,
            "text": text, "items": items, "merged": done,
        }))
    }

    /// まとめる（人の画面だけ）：画面で直した下書き（text）を全社の目標として保存し、そのあと、まとめた事業の GOALS.md の名前を変える（消さない）。
    /// base は下書きを作ったときの全社の目標、items は（事業 id・そのときの事業の目標の指紋）。どれかが変わっていれば、何も変えない
    pub fn company_goals_merge(&self, text: &str, base: &str, items: &[(String, String)], by: By) -> Result<Value> {
        if by != By::Human {
            bail!("事業の目標をまとめる・戻すのは、人が画面（🏛 経営）で行います");
        }
        let hq = self.hq_biz()?;
        let _g = FILE_MOVE_LOCK.lock();
        let picks: HashSet<String> = items.iter().map(|x| x.0.clone()).collect();
        if items.is_empty() || picks.len() != items.len() {
            bail!("まとめる事業を選んでください");
        }
        // 先に、全部を確かめる（途中で断って、半分だけまとまらないように）
        let clean = strip_invisible(text);
        let mut plan: Vec<(Business, String, String)> = Vec::new();
        for (id, was) in items {
            let b = self.company_biz(id)?;
            if b.archived || b.id == hq.id || self.goals_merged(id).is_some() {
                bail!("「{}」は、まとめられません（片付けた・全社の事業・もうまとめた）", b.name);
            }
            let cur = self.company_read_for_edit(&b, &[GOALS_FILE])?;
            if sha(cur.as_deref().unwrap_or("")) != *was {
                bail!("「{}」の目標（GOALS.md）が、下書きを作ったあとに変わりました。下書きを作り直してください", b.name);
            }
            if section_full(&clean, id).map_or(true, |t| t.is_empty()) {
                bail!("「{SECTION_HEAD}」の下に、「### {id}」の節と中身がありません（「{}」の方針が無くなるため、まとめません。まだ無いときは {EMPTY} と書く）", b.name);
            }
            let (mut file, mut note) = (String::new(), String::new());
            if cur.is_some() {
                match self.goals_keep_why(&b, &picks)? {
                    Some(w) => note = w,
                    None => {
                        let dir = self.company_dir(&b)?;
                        check_plain_path(&dir.join(GOALS_FILE))?;
                        let day = today().replace('-', "");
                        file = Self::free_name(&dir, &day)?;
                    }
                }
            }
            plan.push((b, file, note));
        }
        self.company_set_goals(&hq.id, text, Some(base))?;
        {
            let mut d = self.store.data.lock();
            for (b, file, _) in &plan {
                d.goals_merged.insert(b.id.clone(), GoalsMerged { at: now_ms(), file: file.clone() });
            }
        }
        self.store.save();
        let mut out = Vec::new();
        // 同じフォルダを使う事業を一緒にまとめたとき、名前を変えるのは 1 回だけ
        let mut done: HashSet<String> = HashSet::new();
        for (b, mut file, mut note) in plan {
            if !file.is_empty() && !done.contains(&Self::company_dir_key(&b)) {
                let moved = self.company_dir(&b).and_then(|dir| move_in_dir(&dir, &Self::company_dir_key(&b), GOALS_FILE, &file));
                if let Err(e) = moved {
                    note = format!("名前を変えられませんでした（{e}）");
                    file = String::new();
                    if let Some(m) = self.store.data.lock().goals_merged.get_mut(&b.id) {
                        m.file.clear();
                    }
                    self.store.save();
                } else {
                    done.insert(Self::company_dir_key(&b));
                }
            }
            out.push(json!({ "id": b.id, "name": clean_label(&b.name, 40), "file": file, "note": note }));
        }
        self.company_badge_forget();
        self.audit("人", "company", &format!("事業の目標を、全社の目標の「{SECTION_HEAD}」にまとめました（{}）", items.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join("、")));
        Ok(json!({ "merged": out }))
    }
    /// まだ無い控えの名前（同じ日に 2 回目なら -2…）
    fn free_name(dir: &Path, day: &str) -> Result<String> {
        for n in 1..=9 {
            let name = if n == 1 { format!("{GOALS_FILE}.merged-{day}") } else { format!("{GOALS_FILE}.merged-{day}-{n}") };
            if !there(&dir.join(&name))? {
                return Ok(name);
            }
        }
        bail!("GOALS.md.merged-{day} が、もういくつもあります。片付けてから、もう一度押してください")
    }

    /// 事業の GOALS.md に戻す（人の画面だけ）。ids が None なら、まとめた事業の全部。事業ごとに、結果を返す（断った事業は、そのまま）。
    /// 目標を確かめた記録（companyGoals）は、まとめても戻しても消さないので、字が同じなら、確かめずみのまま戻る
    pub fn company_goals_restore(&self, ids: Option<&[String]>, by: By) -> Result<Value> {
        if by != By::Human {
            bail!("事業の目標をまとめる・戻すのは、人が画面（🏛 経営）で行います");
        }
        let _g = FILE_MOVE_LOCK.lock();
        let list: Vec<String> = match ids {
            Some(l) => l.to_vec(),
            None => self.store.data.lock().goals_merged.keys().cloned().collect(),
        };
        if list.is_empty() {
            bail!("まとめた事業がありません");
        }
        let mut out = Vec::new();
        for id in &list {
            let r = self.goals_restore_one(id);
            if r.is_ok() {
                self.store.data.lock().goals_merged.remove(id);
                self.store.save();
                self.audit("人", "company", &format!("事業 {id} の目標を、事業の GOALS.md に戻しました"));
            }
            out.push(match r {
                Ok(note) => json!({ "id": id, "ok": true, "note": note }),
                Err(e) => json!({ "id": id, "ok": false, "error": e.to_string() }),
            });
        }
        self.company_badge_forget();
        Ok(json!({ "restored": out }))
    }
    fn goals_restore_one(&self, id: &str) -> Result<String> {
        let m = self.store.data.lock().goals_merged.get(id).cloned().ok_or_else(|| anyhow!("事業 {} は、まとめていません", clean_label(id, 60)))?;
        // 名前を変えていない（git に入っていた・GOALS.md が無かった など）なら、記録を外すだけ
        if m.file.is_empty() {
            return Ok(String::new());
        }
        if !MERGED_NAME.is_match(&m.file) {
            bail!("控えの名前が読めません（hub.json の goalsMerged）");
        }
        let b = self.company_biz(id)?;
        let dir = self.company_dir(&b)?;
        let (now, kept) = (there(&dir.join(GOALS_FILE))?, there(&dir.join(&m.file))?);
        match (now, kept) {
            (true, true) => bail!("GOALS.md が、もうあります。上書きしないので、戻しません（いまの GOALS.md を片付けてから）"),
            // 名前を変える前に止まっていた：GOALS.md は、そのまま
            (true, false) => return Ok(String::new()),
            (false, false) => return Ok(format!("控え（{}）が見つからないので、目標のファイルはありません", m.file)),
            (false, true) => {}
        }
        check_plain_path(&dir.join(&m.file))?;
        match crate::orgfile::dir_in_git(&dir) {
            Ok(false) => {}
            Ok(true) => bail!("この事業の company/ は git に入っているので、Hub は触りません。その事業の課が、PR で company/{} を company/{GOALS_FILE} に戻してください", m.file),
            Err(e) => bail!("{e}。名前は変えません"),
        }
        move_in_dir(&dir, &Self::company_dir_key(&b), &m.file, GOALS_FILE)
            .map_err(|e| anyhow!("{} の名前を戻せませんでした（{e}）。ほかのプログラムが開いていれば、閉じてから、もう一度押してください", m.file))?;
        self.company_dir(&b)?;
        Ok(String::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company::tests::{co_file, mk_co_hub};
    use crate::ipc::{dispatch, UiInfo};
    use std::sync::Arc;

    const HQ: &str = "# 全社\n\n## 重点\n公開を終える\n\n## 事業ごとの方針\n<!-- 例\n### beta（コメントの中）\n使わない\n-->\n\n### beta（事業ベータ）\n守りだけ。\n#### 細かい\n- 1 つ\n\n### nobody（登録なし）\n渡さない\n\n### beta（2 つ目）\n使わない\n\n## やらないこと\n### gamma（節の外）\n使わない\n";

    fn ipc(hub: &Arc<Hub>, ch: &str, a: &[Value]) -> Result<Value> {
        dispatch(hub, &UiInfo { version: "x".into(), notices: vec![] }, ch, a)
    }
    fn goals(hub: &Hub, id: &str) -> std::path::PathBuf {
        co_file(hub, id, GOALS_FILE)
    }
    fn put(hub: &Hub, id: &str, t: &str) {
        let f = goals(hub, id);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, t).unwrap();
    }
    /// alpha が全社の事業。残りの 2 つ（beta・gamma）が、まとめる先
    fn setup(tag: &str) -> (Arc<Hub>, std::path::PathBuf) {
        let (hub, d) = mk_co_hub(tag);
        hub.company_set_hq("alpha", None).unwrap();
        (hub, d)
    }
    fn picks(dr: &Value) -> Value {
        Value::Array(dr["items"].as_array().unwrap().iter().filter(|x| x["picked"] == true).map(|x| json!({ "id": x["id"], "sha": x["sha"] })).collect())
    }
    fn merge(hub: &Arc<Hub>, ids: Value) -> Result<Value> {
        let dr = ipc(hub, "company:goalsDraft", &[ids])?;
        ipc(hub, "company:goalsMerge", &[dr["text"].clone(), dr["base"].clone(), picks(&dr)])
    }
    fn item<'a>(dr: &'a Value, id: &str) -> &'a Value {
        dr["items"].as_array().unwrap().iter().find(|x| x["id"] == json!(id)).unwrap()
    }
    fn intro(hub: &Arc<Hub>, id: &str) -> String {
        let s: Session = serde_json::from_value(json!({ "id": "s-goals", "businessId": id, "kind": "claude", "name": "試し", "cwd": "", "createdAt": 1 })).unwrap();
        hub.identity_text(&s)
    }

    #[test]
    fn section_is_cut_by_headings_ids_comments_and_length() {
        assert_eq!(section(HQ, "beta").unwrap(), "守りだけ。\n#### 細かい\n- 1 つ", "先の節だけ・次の見出しまで");
        assert_eq!(section(&HQ.replace('\n', "\r\n"), "beta"), section(HQ, "beta"));
        // 節の外・頭だけ同じ id・大文字違いは、その事業の節ではない
        for id in ["gamma", "bet", "Beta", "beta（事業ベータ）", ""] {
            assert!(section(HQ, id).is_none(), "{id}");
        }
        assert!(section("## 事業ごとの方針（案）\n### beta\nx", "beta").is_none() && section("### beta\nx", "beta").is_none());
        // 3000 字まで（UTF-16。絵文字の途中で切らない）
        let at = |n: usize| section(&format!("## 事業ごとの方針\n### beta\n{}", "あ".repeat(n)), "beta").unwrap();
        assert_eq!(ulen(&at(SECTION_MAX)), SECTION_MAX);
        assert!(at(SECTION_MAX + 1).starts_with(&format!("{}\n…", "あ".repeat(SECTION_MAX))));
    }

    #[test]
    fn draft_keeps_the_company_goals_and_never_breaks_the_sections() {
        assert!(is_template(&template()) && is_template(&template().replace('\n', "\r\n")) && is_template(""));
        assert!(!is_template(&template().replace("2.\n", "2. 売上\n")) && !is_template("## 自分で足した見出し"));
        // 事業の目標の見出しは下げる（「## 」「### 」のままだと、節が途中で切れる）
        let body = body_of("# GOALS.md — オーナーが書く目標\n\n> 社長は、このファイルを判断の基準にします。書き換えるのは、オーナーだけです（Hub の「🏛 経営」から編集できます）。\n\n## ミッション\n<!-- x -->\n役に立つ\n### gamma\n#タグ\n###### 深い");
        assert_eq!(body, "#### ミッション\n\n役に立つ\n##### gamma\n#タグ\n###### 深い");
        let l = |id: &str, b: Option<&str>| (id.to_string(), format!("名前{id}"), b.map(String::from));
        let t = draft(HQ, &[l("beta", None), l("gamma", Some(&body)), l("delta", None)]);
        assert_eq!(section(&t, "beta"), section(HQ, "beta"), "中身の無い事業は、もう書いてある節を残す");
        assert_eq!(section(&t, "gamma").unwrap(), body);
        assert_eq!(section(&t, "delta").unwrap(), EMPTY);
        assert!(t.contains("### gamma（名前gamma）\n") && t.contains("\n\n## やらないこと\n### gamma（節の外）\n使わない\n"), "{t}");
        // 足した行のほかは、元の行がそのまま残る
        let mut left = t.lines();
        assert!(HQ.lines().all(|x| left.any(|y| x == y)), "{t}");
        // 中身のある事業は、節を入れ替える
        assert_eq!(section(&draft(HQ, &[l("beta", Some("新しい"))]), "beta").unwrap(), "新しい");
        // 見出しが無い・空の全社の目標
        for hq in ["", "# 全社\n本文"] {
            let t = draft(hq, &[l("beta", None)]);
            assert!(section(&t, "beta").as_deref() == Some(EMPTY) && t.starts_with(hq), "{t}");
        }
        assert!(templates(true).iter().any(|(n, t)| *n == GOALS_FILE && scan(&masked(t)).is_some_and(|x| x.2.is_empty())), "全社のひな形に見出しがある（例はコメントの中）");
    }

    #[test]
    fn merge_and_restore_keep_files_and_checks() {
        let (hub, d) = setup("hubgoal-m-");
        hub.company_install("alpha").unwrap();
        hub.company_install("beta").unwrap();
        hub.company_install("gamma").unwrap();
        hub.company_set_goals("gamma", "# 目標\n## 今期\nガンマの目標\n", None).unwrap();
        let gamma = std::fs::read(goals(&hub, "gamma")).unwrap();
        // 前：どちらも事業の GOALS.md を読む。自己紹介には足さない
        assert!(hub.company_get("gamma", 1, false).unwrap().get("goalsSource").is_none());
        assert!(!intro(&hub, "gamma").contains("この事業の方針"));
        // 全部をまとめる：ひな形の事業は空の節、確かめずみの事業は中身
        let dr = ipc(&hub, "company:goalsDraft", &[]).unwrap();
        assert_eq!((item(&dr, "beta")["state"].clone(), item(&dr, "gamma")["state"].clone(), dr["items"].as_array().unwrap().len()), (json!("template"), json!("verified"), 2));
        let t = dr["text"].as_str().unwrap();
        assert_eq!(section(t, "beta").unwrap(), EMPTY);
        assert!(section(t, "gamma").unwrap().contains("ガンマの目標") && !t.contains(NOT_CHECKED));
        assert!(goals(&hub, "gamma").exists(), "下書きは読むだけ");
        // 人だけ
        let its = [("beta".to_string(), item(&dr, "beta")["sha"].as_str().unwrap().to_string())];
        for by in [By::Agent, By::Profile, By::System] {
            assert!(hub.company_goals_merge(t, dr["base"].as_str().unwrap(), &its, by).unwrap_err().to_string().contains("人が画面"));
            assert!(hub.company_goals_restore(None, by).unwrap_err().to_string().contains("人が画面"));
        }
        let r = ipc(&hub, "company:goalsMerge", &[dr["text"].clone(), dr["base"].clone(), picks(&dr)]).unwrap();
        let file = format!("GOALS.md.merged-{}", today().replace('-', ""));
        assert!(r["merged"].as_array().unwrap().iter().all(|x| x["file"] == json!(file) && x["note"] == ""), "{r}");
        assert!(!goals(&hub, "beta").exists() && !goals(&hub, "gamma").exists());
        assert_eq!(std::fs::read(co_file(&hub, "gamma", &file)).unwrap(), gamma, "消さない・中身は同じ");
        // 後：全社の目標の節を返し、自己紹介に組織のルールの前で足す
        hub.store.data.lock().settings.org_rules = "試しの決まり".into();
        let g = hub.company_get("gamma", 1, false).unwrap();
        assert_eq!((g["goalsSource"].clone(), g["goalsVerified"].clone(), g["installed"].clone()), (json!("hq-section"), json!(true), json!(true)));
        assert!(g["goals"].as_str().unwrap().contains("ガンマの目標") && g.get("goalsNote").is_none());
        let me = intro(&hub, "gamma");
        let (a, b) = (me.find("【この事業の方針（全社の GOALS.md の「事業ごとの方針」の節。持ち主が 20").unwrap(), me.find("【組織のルール（").unwrap());
        assert!(a < b && me[a..b].contains("ガンマの目標") && me[a..b].contains("に画面で確かめた版）】"), "{me}");
        assert!(!intro(&hub, "alpha").contains("この事業の方針"), "全社の事業には足さない");
        // まとめた事業の目標は、事業の画面・変更案からは保存しない。導入しても GOALS.md を作らない
        for e in [hub.company_set_goals("gamma", "x", None).unwrap_err(), hub.company_acknowledge_goals("gamma", Some("x")).unwrap_err()] {
            assert!(e.to_string().contains("全社の目標"), "{e}");
        }
        assert!(hub.company_install("gamma").unwrap()["skipped"].as_array().unwrap().contains(&json!(GOALS_FILE)) && !goals(&hub, "gamma").exists());
        // だれかが作り直した GOALS.md は、使わずに知らせる。あるあいだは、戻すを断る
        assert_eq!(hub.company_get("gamma", 1, true).unwrap()["goalsUnused"], json!(false));
        put(&hub, "gamma", "作り直した目標");
        let g = hub.company_get("gamma", 1, true).unwrap();
        assert!(g["goalsUnused"] == json!(true) && !g["goals"].as_str().unwrap().contains("作り直した"), "{g}");
        let r = ipc(&hub, "company:goalsRestore", &[json!(["gamma"])]).unwrap();
        assert!(r["restored"][0]["ok"] == json!(false) && r["restored"][0]["error"].as_str().unwrap().contains("もうあります"), "{r}");
        assert_eq!(std::fs::read_to_string(goals(&hub, "gamma")).unwrap(), "作り直した目標");
        std::fs::remove_file(goals(&hub, "gamma")).unwrap();
        // 戻す（全部）：名前が戻り、確かめた記録も残っている
        let r = ipc(&hub, "company:goalsRestore", &[]).unwrap();
        assert!(r["restored"].as_array().unwrap().len() == 2 && r["restored"].as_array().unwrap().iter().all(|x| x["ok"] == json!(true)), "{r}");
        assert_eq!(std::fs::read(goals(&hub, "gamma")).unwrap(), gamma);
        let g = hub.company_get("gamma", 1, false).unwrap();
        assert!(g["goalsVerified"] == json!(true) && g.get("goalsSource").is_none() && hub.store.data.lock().goals_merged.is_empty());
        assert!(!intro(&hub, "gamma").contains("この事業の方針"), "全社に節が残っていても、戻した事業には使わない");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn unverified_company_goals_are_never_passed() {
        let (hub, d) = setup("hubgoal-u-");
        put(&hub, "beta", "## 今期\n確かめていない目標\n");
        // 事業ごとにまとめる：選んだ事業だけ。未確認の印が付き、選ばなかった事業は、いまどおり
        let dr = ipc(&hub, "company:goalsDraft", &[json!(["beta"])]).unwrap();
        assert!(item(&dr, "beta")["state"] == json!("unverified") && item(&dr, "gamma")["picked"] == json!(false));
        assert!(section(dr["text"].as_str().unwrap(), "beta").unwrap().starts_with(NOT_CHECKED) && section(dr["text"].as_str().unwrap(), "gamma").is_none());
        merge(&hub, json!(["beta"])).unwrap();
        assert_eq!(hub.company_get("beta", 1, true).unwrap()["installed"], json!(true), "GOALS.md しか無かった事業も、仕組みを入れた事業のまま");
        assert!(hub.goals_merged("beta").is_some() && hub.goals_merged("gamma").is_none());
        // 画面の外で全社の目標が変わったら、本文は渡さず、注だけ（人の画面には出す）
        put(&hub, "alpha", &format!("{}\nあとから足した", std::fs::read_to_string(goals(&hub, "alpha")).unwrap().replace("確かめていない目標", "差し替えた方針")));
        for ov in [hub.company_get("beta", 1, false).unwrap(), hub.company_summary(&hub.company_biz("beta").unwrap(), false)] {
            assert!(ov["goals"] == json!("") && ov["goalsVerified"] == json!(false) && ov["goalsNote"].as_str().unwrap().contains("未確認"), "{ov}");
        }
        assert!(hub.company_get("beta", 1, true).unwrap()["goals"].as_str().unwrap().contains("差し替えた方針"));
        let me = intro(&hub, "beta");
        assert!(me.contains("の節）】\n未確認：") && !me.contains("差し替えた方針"), "{me}");
        // 確かめた記録が無い・見えない文字がある・節が無い・全社の事業が無い
        let hidden = "## 事業ごとの方針\n### beta\n隠\u{200B}し方針\n";
        put(&hub, "alpha", hidden);
        hub.store.data.lock().company_goals.insert("alpha".into(), crate::store::CompanyGoalRec { hash: sha(hidden), at: 1 });
        assert!(!intro(&hub, "beta").contains("し方針"));
        hub.store.data.lock().company_goals.remove("alpha");
        assert!(!intro(&hub, "beta").contains("し方針") && intro(&hub, "beta").contains("未確認："));
        hub.company_set_goals("alpha", "# 節なし", None).unwrap();
        assert!(hub.company_get("beta", 1, false).unwrap()["goalsNote"].as_str().unwrap().contains("### beta"));
        hub.company_set_hq("", None).unwrap();
        assert!(hub.company_get("beta", 1, false).unwrap()["goalsNote"].as_str().unwrap().contains("決まっていません"));
        // まとめた事業が全社の事業になったら、自分の GOALS.md を使う
        hub.company_set_hq("beta", None).unwrap();
        hub.company_set_goals("beta", "# 全社の目標", None).unwrap();
        assert_eq!(hub.company_get("beta", 1, false).unwrap()["goals"], json!("# 全社の目標"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn merged_records_survive_the_file_and_broken_values() {
        let d: crate::store::Data = serde_json::from_value(json!({ "goalsMerged": { "a": { "at": 5, "file": "GOALS.md.merged-20261231" }, "b": { "at": "x", "file": 3 }, "c": 1 } })).unwrap();
        assert_eq!(d.goals_merged.len(), 2, "読めない値でも、まとめた事業だったことは残す");
        assert!(d.goals_merged["b"].file.is_empty());
        let back = serde_json::to_value(&d).unwrap();
        assert_eq!(back["goalsMerged"]["a"], json!({ "at": 5, "file": "GOALS.md.merged-20261231" }));
        let d: crate::store::Data = serde_json::from_value(json!({ "goalsMerged": [1] })).unwrap();
        assert!(d.goals_merged.is_empty());
    }

    #[test]
    fn businesses_sharing_one_folder_merge_and_restore_together() {
        let (hub, d) = setup("hubgoal-s-");
        {
            let mut dt = hub.store.data.lock();
            let cwd = dt.businesses.iter().find(|b| b.id == "beta").unwrap().cwd.clone();
            dt.businesses.iter_mut().find(|b| b.id == "gamma").unwrap().cwd = cwd;
        }
        put(&hub, "beta", "ふたりの目標");
        // 片方だけなら、名前は変えない
        let one = ipc(&hub, "company:goalsDraft", &[json!(["beta"])]).unwrap();
        assert!(item(&one, "beta")["keep"].as_str().unwrap().contains("同じフォルダ"));
        let r = merge(&hub, Value::Null).unwrap();
        assert!(r["merged"].as_array().unwrap().iter().all(|x| x["note"] == "" && x["file"].as_str().unwrap().starts_with("GOALS.md.merged-")), "{r}");
        assert!(!goals(&hub, "beta").exists());
        let r = ipc(&hub, "company:goalsRestore", &[]).unwrap();
        assert!(r["restored"].as_array().unwrap().iter().all(|x| x["ok"] == json!(true) && x["note"] == ""), "{r}");
        assert_eq!(std::fs::read_to_string(goals(&hub, "gamma")).unwrap(), "ふたりの目標");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn merge_refuses_stale_or_missing_sections_and_leaves_git_and_shared_folders() {
        let (hub, d) = setup("hubgoal-g-");
        put(&hub, "beta", "ベータ");
        put(&hub, "gamma", "ガンマ");
        let dr = ipc(&hub, "company:goalsDraft", &[]).unwrap();
        let send = |text: Value, items: Value| ipc(&hub, "company:goalsMerge", &[text, dr["base"].clone(), items]);
        let same = || !goals(&hub, "alpha").exists() && goals(&hub, "beta").exists() && goals(&hub, "gamma").exists() && hub.store.data.lock().goals_merged.is_empty();
        // 節が消えた・空の下書き、選んでいない、二重、知らない事業、全社の事業：何も変えない
        for (t, i, has) in [
            (json!(dr["text"].as_str().unwrap().replace("### gamma", "### gamm")), picks(&dr), "### gamma"),
            (json!("## 事業ごとの方針\n### beta\nx\n### gamma\n"), picks(&dr), "### gamma"),
            (dr["text"].clone(), json!([]), "選んで"),
            (dr["text"].clone(), json!([picks(&dr)[0], picks(&dr)[0]]), "選んで"),
            (dr["text"].clone(), json!([{ "id": "nobody", "sha": "" }]), "ありません"),
            (dr["text"].clone(), json!([{ "id": "alpha", "sha": sha("") }]), "まとめられません"),
        ] {
            let e = send(t, i).unwrap_err().to_string();
            assert!(e.contains(has), "{e}");
            assert!(same(), "{has}");
        }
        assert!(ipc(&hub, "company:goalsMerge", &[Value::Null, dr["base"].clone(), picks(&dr)]).is_err(), "中身が届いていなければ断る");
        for bad in ["nobody", "alpha"] {
            assert!(ipc(&hub, "company:goalsDraft", &[json!([bad])]).is_err());
        }
        // 下書きのあとに、事業の目標・全社の目標が変わったら断る
        put(&hub, "gamma", "ガンマ 2");
        assert!(send(dr["text"].clone(), picks(&dr)).unwrap_err().to_string().contains("下書きを作ったあとに変わりました"));
        put(&hub, "gamma", "ガンマ");
        put(&hub, "alpha", "ほかで書いた");
        assert!(send(dr["text"].clone(), picks(&dr)).unwrap_err().to_string().contains("開いたあとに変わりました"));
        assert!(hub.store.data.lock().goals_merged.is_empty() && goals(&hub, "beta").exists());
        std::fs::remove_file(goals(&hub, "alpha")).unwrap();
        // git に入っている company/ は触らない（方針は全社の節を使い、ファイルは残っていると知らせる）
        let g = goals(&hub, "beta").parent().unwrap().parent().unwrap().join(".git");
        std::fs::create_dir_all(&g).unwrap();
        std::fs::write(g.join("HEAD"), "x").unwrap();
        std::fs::write(g.join("index"), crate::orgfile::tests::index(2, 20, &[("company/GOALS.md", 0o100644)], &[])).unwrap();
        // 開いたままのファイルは、名前を変えられなくても、まとめは済む
        #[cfg(windows)]
        let holder = std::fs::File::open(goals(&hub, "gamma")).unwrap();
        let r = merge(&hub, Value::Null).unwrap();
        #[cfg(windows)]
        {
            drop(holder);
            assert!(r["merged"][1]["file"] == json!("") && r["merged"][1]["note"].as_str().unwrap().contains("変えられません"), "{r}");
            assert!(goals(&hub, "gamma").exists());
        }
        assert!(r["merged"][0]["file"] == json!("") && r["merged"][0]["note"].as_str().unwrap().contains("git"), "{r}");
        assert_eq!(std::fs::read_to_string(goals(&hub, "beta")).unwrap(), "ベータ");
        let b = hub.company_get("beta", 1, true).unwrap();
        assert!(b["goalsSource"] == json!("hq-section") && b["goalsUnused"] == json!(true));
        // 名前を変えていない事業は、GOALS.md があっても戻せる（記録を外すだけ）
        assert!(ipc(&hub, "company:goalsRestore", &[json!(["beta"])]).unwrap()["restored"][0]["ok"] == json!(true));
        assert!(goals(&hub, "beta").exists() && hub.goals_merged("beta").is_none());
        // hub.json の控えの名前が、決まった形でなければ使わない
        hub.store.data.lock().goals_merged.insert("beta".into(), GoalsMerged { at: 1, file: "..\\x.md".into() });
        assert!(ipc(&hub, "company:goalsRestore", &[json!(["beta"])]).unwrap()["restored"][0]["ok"] == json!(false));
        // 全社の事業と同じフォルダの事業：全社の GOALS.md の名前を変えない
        {
            let mut dt = hub.store.data.lock();
            dt.goals_merged.clear();
            let cwd = dt.businesses.iter().find(|b| b.id == "alpha").unwrap().cwd.clone();
            dt.businesses.iter_mut().find(|b| b.id == "gamma").unwrap().cwd = cwd;
        }
        let r = merge(&hub, json!(["gamma"])).unwrap();
        assert!(r["merged"][0]["file"] == json!("") && r["merged"][0]["note"].as_str().unwrap().contains("同じフォルダ"), "{r}");
        assert!(goals(&hub, "alpha").exists() && hub.company_get("gamma", 1, true).unwrap()["goalsUnused"] == json!(false));
        let _ = std::fs::remove_dir_all(&d);
    }
}
