// AI が動かせる数の枠と、全体・戦略部門が依頼を送れる事業（#62）。設計は docs/agent-limits.md。
//  - 決めるのは人（画面の IPC：company:setLimits）だけ。MCP は読むだけ（company_overview の agentLimits・company_get の agentLimit）。
//  - 枠は「いま動いている Claude Code の数」（起動の途中を含む）で見る。AI（MCP）からの起動・再開・プロファイルの起動・
//    セットアップ担当・連絡で起こすこと、は枠に達していれば Hub が理由をつけて断る。人の操作は止めない（超えたことを画面に出す）。
//  - 全体・戦略部門と秘書（Hub が確かめた送り主）は、人が決めた事業（hqTargets。空なら全事業）にだけ、依頼を送れる。
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::Ordering;

use crate::company::HQ_DEPTS;
use crate::hub::{By, Hub};
use crate::store::{limit_value, Business, HqScope};
use crate::util::clean_label;

/// 画面で決められる枠の上限（1 つで数百 MB 使うので、これより大きい数は書き間違いとみなす）
pub const LIMIT_MAX: u32 = 200;

/// 起動の途中の予約。枠を数えてから、プロセスが動き出す（ptys.is_running が真になる）までのあいだ、数に入れておく。
/// 落とすと（起動が終わる・失敗する）、予約を外す。
pub(crate) struct LaunchSlot<'a> {
    hub: &'a Hub,
    key: u64,
}
impl Drop for LaunchSlot<'_> {
    fn drop(&mut self) {
        self.hub.launching.lock().retain(|(k, _, _)| *k != self.key);
    }
}

/// 枠に当たったところ
enum LimitHit {
    Business { name: String, n: usize, limit: u32 },
    Total { n: usize, limit: u32 },
    /// AI が作った事業で、オーナーがまだその事業の枠を決めていない（枠を使っているときだけ）
    Unset { name: String },
}

/// AI の枠で断った印（プロファイルの起動で、その項目だけ「飛ばした」にするため。文は、ふつうのエラーと同じ）
#[derive(Debug)]
pub(crate) struct LimitRefused(pub String);
impl std::fmt::Display for LimitRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for LimitRefused {}

/// AI（MCP の business_upsert）が作った事業か（作ったときに付く印 by=agent。人が作った事業・古い事業には無い）
pub(crate) fn agent_made(b: &Business) -> bool {
    b.extra.get("by").and_then(|v| v.as_str()) == Some("agent")
}
/// AI が作った事業で、オーナーがまだ「AI の枠」でその事業の枠（数）を決めていない：AI からは起動できない（数の枠を使っているときだけ）
fn unset_for_ai(l: &crate::store::AgentLimits, b: Option<&Business>) -> bool {
    l.in_use() && b.map(|b| agent_made(b) && !l.by_business.contains_key(&b.id)).unwrap_or(false)
}

/// 断る文の結び。AI が「ほかのセッションを止めて枠を空けろ」と読まないように、オーナーに知らせるだけにする
const LIMIT_TAIL: &str = "くり返さず、オーナーに知らせてください（枠を空けるために、ほかのセッションを止めたり休ませたりしない。枠を変えるのは、オーナーが「🏛 経営」の「AI の枠」で行います）";

impl Hub {
    /// いま動いている Claude Code の数（事業ごと・全体）。起動の途中（予約）も数える。except のセッションは数えない（これから起動するもの）
    fn counts_with(&self, reserved: &[(u64, String, String)], except: &str) -> (HashMap<String, usize>, usize) {
        let mut seen: HashSet<String> = HashSet::new();
        let mut by: HashMap<String, usize> = HashMap::new();
        {
            let d = self.store.data.lock();
            for s in d.sessions.iter().filter(|s| s.kind == "claude" && s.id != except && self.ptys.is_running(&s.id)) {
                if seen.insert(s.id.clone()) {
                    *by.entry(s.business_id.clone()).or_insert(0) += 1;
                }
            }
        }
        for (_, sid, biz) in reserved.iter().filter(|(_, sid, _)| sid != except) {
            if seen.insert(sid.clone()) {
                *by.entry(biz.clone()).or_insert(0) += 1;
            }
        }
        let total = seen.len();
        (by, total)
    }

    /// いま動いている数（画面・MCP の読み取り用）
    pub fn running_counts(&self) -> (HashMap<String, usize>, usize) {
        let q = self.launching.lock();
        self.counts_with(&q, "")
    }

    /// 1 体ふやすと枠を超えるか（枠に達しているか）。as_over=true なら「超えているか」（人の起動のあとの知らせ用）
    fn limit_hit_with(&self, reserved: &[(u64, String, String)], sid: &str, business_id: &str, as_over: bool) -> Option<LimitHit> {
        let (l, bname, unset) = {
            let d = self.store.data.lock();
            let b = d.businesses.iter().find(|b| b.id == business_id);
            let bname = b.map(|b| b.name.clone()).unwrap_or_default();
            (d.settings.agent_limits.clone(), bname, unset_for_ai(&d.settings.agent_limits, b))
        };
        let label = || if bname.is_empty() { business_id.to_string() } else { clean_label(&bname, 40) };
        // AI が作った事業は、オーナーがその事業の枠を決めるまで、AI からは起動できない（既定の枠を引き継いで、AI が事業を作って数を増やせないように）
        if unset && !as_over {
            return Some(LimitHit::Unset { name: label() });
        }
        let per = l.limit_for(business_id);
        if per == 0 && l.total == 0 {
            return None;
        }
        let (by, total) = self.counts_with(reserved, sid);
        // 起動の前：今の数が枠に達していれば断る。起動のあと（as_over）：自分も入れた数が枠を超えていれば知らせる
        let (n, total) = if as_over {
            (by.get(business_id).copied().unwrap_or(0) + 1, total + 1)
        } else {
            (by.get(business_id).copied().unwrap_or(0), total)
        };
        let hit = |cur: usize, lim: u32| lim > 0 && if as_over { cur > lim as usize } else { cur >= lim as usize };
        if hit(n, per) {
            return Some(LimitHit::Business { name: label(), n, limit: per });
        }
        if hit(total, l.total) {
            return Some(LimitHit::Total { n: total, limit: l.total });
        }
        None
    }

    fn agent_limit_text(h: &LimitHit) -> String {
        match h {
            LimitHit::Business { name, n, limit } => {
                format!("事業「{name}」で動いている AI（Claude Code）は {n} 体で、この事業の枠（{limit} 体）に達しています。AI からの起動・再開は、Hub が断ります。{LIMIT_TAIL}")
            }
            LimitHit::Total { n, limit } => {
                format!("全事業で動いている AI（Claude Code）は {n} 体で、全体の枠（{limit} 体）に達しています。AI からの起動・再開は、Hub が断ります。{LIMIT_TAIL}")
            }
            LimitHit::Unset { name } => format!(
                "事業「{name}」は AI が作った事業で、オーナーが「🏛 経営」の「AI の枠」でこの事業の枠を決めるまで、AI からは起動・再開できません（Hub が断ります）。{LIMIT_TAIL}"
            ),
        }
    }

    /// AI がこの事業で 1 体起動すると枠を超えるなら、その理由（予約はしない。プロファイルの「飛ばした」に使う。起動の直前に reserve_launch で数え直す）
    pub(crate) fn agent_limit_reason(&self, sid: &str, business_id: &str) -> Option<String> {
        let q = self.launching.lock();
        self.limit_hit_with(&q, sid, business_id, false).map(|h| Self::agent_limit_text(&h))
    }

    /// 起動の予約。check=true（AI からの起動）なら、数えて、枠に達していれば断る。数えてから予約するまでを 1 本ずつにする（同時に来た起動で、枠を超えないように）。
    /// 人・Hub の起動（check=false）も、起動の途中として予約に入れる（AI の起動が、それを見落とさないように）
    pub(crate) fn reserve_launch(&self, sid: &str, business_id: &str, check: bool) -> Result<LaunchSlot<'_>> {
        let mut q = self.launching.lock();
        if check {
            if let Some(h) = self.limit_hit_with(&q, sid, business_id, false) {
                return Err(anyhow::Error::new(LimitRefused(Self::agent_limit_text(&h))));
            }
        }
        let key = self.launch_seq.fetch_add(1, Ordering::SeqCst);
        q.push((key, sid.to_string(), business_id.to_string()));
        Ok(LaunchSlot { hub: self, key })
    }

    /// 人が起動したあと、枠を超えて動いていれば、画面に知らせる（止めはしない）
    pub(crate) fn note_human_over_limit(&self, sid: &str, business_id: &str, name: &str) {
        let hit = {
            let q = self.launching.lock();
            self.limit_hit_with(&q, sid, business_id, true)
        };
        let Some(h) = hit else { return };
        let what = match h {
            LimitHit::Business { name: b, n, limit } => format!("事業「{b}」で動いている AI は {n} 体で、枠（{limit} 体）を超えています"),
            LimitHit::Total { n, limit } => format!("全事業で動いている AI は {n} 体で、全体の枠（{limit} 体）を超えています"),
            LimitHit::Unset { .. } => return,
        };
        self.notice(&format!("「{}」を起動しました（人の操作なので、止めません）。{what}。AI からの起動・再開は、Hub が断ります。", clean_label(name, 80)));
    }

    /// 全体・戦略部門・秘書（Hub が確かめた送り主）からの依頼は、人が決めた事業（hqTargets。空なら全事業。全体・戦略の事業そのものは、いつでもよい）にだけ。
    /// 名乗り・未確認の送り主は、全体・戦略部門として扱わない（部門の見出しも付かない、ふつうの送り主のまま）
    pub(crate) fn assert_hq_target(&self, from: Option<&str>, verified: bool, target_business: &str, what: &str) -> Result<()> {
        if !verified {
            return Ok(());
        }
        let Some(f) = from.map(str::trim).filter(|x| !x.is_empty()) else { return Ok(()) };
        let (dept, scope, hq, names) = {
            let d = self.store.data.lock();
            let hq = Self::hq_id_locked(&d);
            let Some(me) = d.sessions.iter().find(|s| s.id == f) else { return Ok(()) };
            // V10：部門長（全社の事業にいる）にも、送れる事業の決まりを効かせる（docs/v10-org.md §2.1・§5.4）
            let dept = if matches!(Self::org_role_locked(&d, &hq, me), crate::org::OrgRole::Head(_)) { "hq" } else { Self::dept_of_with_hq(me, &hq) };
            let scope = d.settings.agent_limits.hq_scope();
            // 文に出すのは、片付けていない事業だけ（片付けた事業の id は、画面で保存しても残る）
            let names: Vec<String> = match &scope {
                HqScope::All => Vec::new(),
                HqScope::Only(v) => v.iter().filter_map(|t| d.businesses.iter().find(|b| b.id == *t && !b.archived).map(|b| clean_label(&b.name, 40))).collect(),
            };
            (dept, scope, hq, names)
        };
        if !HQ_DEPTS.contains(&dept) || target_business == hq {
            return Ok(());
        }
        let HqScope::Only(targets) = scope else { return Ok(()) };
        if targets.iter().any(|t| t == target_business) {
            return Ok(());
        }
        let bname = self.store.data.lock().businesses.iter().find(|b| b.id == target_business).map(|b| clean_label(&b.name, 40)).unwrap_or_default();
        let allowed = if names.is_empty() { "全体・戦略の事業だけです（ほかの事業には送れません）".to_string() } else { format!("「{}」と全体・戦略の事業だけです", names.join("」「")) };
        bail!(
            "社長・秘書・部門長が依頼を送れる事業は、オーナーが「🏛 経営」の「AI の枠」で決めた{allowed}。事業「{}」（id={target_business}）への{what}は、Hub が断ります。くり返さず、必要ならオーナーに頼んでください",
            if bname.is_empty() { target_business.to_string() } else { bname }
        )
    }

    /// 画面・MCP（company_overview）に出す枠と、いまの数
    pub fn agent_limits_info(&self) -> Value {
        let (l, bizs, hq) = {
            let d = self.store.data.lock();
            let l = d.settings.agent_limits.clone();
            let bizs: Vec<(String, bool, bool)> = d.businesses.iter().filter(|b| !b.archived).map(|b| (b.id.clone(), agent_made(b), unset_for_ai(&l, Some(b)))).collect();
            (l, bizs, Self::hq_id_locked(&d))
        };
        let (by, total) = self.running_counts();
        let scope = l.hq_scope();
        let businesses: Vec<Value> = bizs
            .iter()
            .map(|(id, made, unset)| {
                let limit = l.limit_for(id);
                let running = by.get(id).copied().unwrap_or(0);
                json!({
                    "id": id,
                    "limit": limit,
                    "custom": l.by_business.contains_key(id),
                    "running": running,
                    "full": *unset || (limit > 0 && running >= limit as usize),
                    "over": limit > 0 && running > limit as usize,
                    "agentMade": made,
                    "unset": unset,
                    "hqTarget": *id == hq || match &scope { HqScope::All => true, HqScope::Only(v) => v.contains(id) },
                })
            })
            .collect();
        json!({
            "perBusiness": l.per_business,
            "byBusiness": l.by_business,
            "total": l.total,
            "hqAll": scope == HqScope::All,
            "hqTargets": match &scope { HqScope::All => l.hq_target_ids().unwrap_or_default(), HqScope::Only(v) => v.clone() },
            "hqTargetsBroken": l.hq_target_ids().is_none(),
            "running": total,
            "fullTotal": l.total > 0 && total >= l.total as usize,
            "overTotal": l.total > 0 && total > l.total as usize,
            "businesses": businesses,
            "note": "AI の枠（オーナーが画面で決める。0 は枠なし）。limit は事業ごとの枠、total は全事業の枠、running は動いている Claude Code の数（起動の途中を含む）。枠に達した（full）事業では、AI からの起動・再開・プロファイルの起動・セットアップ担当・連絡で起こすこと、を Hub が断る（人の操作は止めない）。AI が作った事業（agentMade）は、枠を使っているあいだ、オーナーがその事業の枠を決めるまで（unset）、AI からは起動できない。hqAll が false なら、全体・戦略部門・秘書が依頼を送れるのは、hqTargets の事業と全体・戦略の事業だけ（hqTarget）。断られたら、くり返さず、オーナーに知らせる（枠を空けるために、ほかのセッションを止めない）。",
        })
    }

    /// 1 つの事業の枠（company_get 用）
    pub fn agent_limit_of(&self, business_id: &str) -> Value {
        let (l, hq, unset) = {
            let d = self.store.data.lock();
            let l = d.settings.agent_limits.clone();
            let unset = unset_for_ai(&l, d.businesses.iter().find(|b| b.id == business_id));
            (l, Self::hq_id_locked(&d), unset)
        };
        let (by, total) = self.running_counts();
        let limit = l.limit_for(business_id);
        let running = by.get(business_id).copied().unwrap_or(0);
        json!({
            "limit": limit,
            "running": running,
            "full": unset || (limit > 0 && running >= limit as usize),
            "unset": unset,
            "total": l.total,
            "totalRunning": total,
            "fullTotal": l.total > 0 && total >= l.total as usize,
            "hqTarget": business_id == hq || match l.hq_scope() { HqScope::All => true, HqScope::Only(v) => v.iter().any(|t| t == business_id) },
        })
    }

    /// 枠を変える（人の画面だけ。IPC：company:setLimits。MCP からは呼ばない：単体試験が検査する）。
    /// o：{perBusiness, byBusiness, total, hqAll, hqTargets}。省いた項目・null は、今の値を残す。byBusiness は、渡したもので置き換える。
    /// hqTargets は、渡したもの（片付けていない事業）に、画面に出ていない事業（片付けた事業など）の、今の id を足して残す。
    /// 数は 0〜LIMIT_MAX の整数（0 は枠なし）。知らない事業・形の違う値は、断る（黙って枠なしにしない）。
    pub fn set_agent_limits(&self, o: &Map<String, Value>, by: By) -> Result<Value> {
        if by != By::Human {
            bail!("AI の枠を変えるのは、人が画面（🏛 経営の「AI の枠」）で行います");
        }
        let given = |k: &str| o.get(k).map(|v| !v.is_null()).unwrap_or(false);
        let num = |what: &str, v: &Value| -> Result<u32> {
            let n = match v {
                Value::Number(n) => n.as_u64().map(|x| x.min(u32::MAX as u64) as u32),
                Value::String(s) if s.trim().is_empty() => Some(0),
                Value::String(s) if s.trim().chars().all(|c| c.is_ascii_digit()) => limit_value(v),
                _ => None,
            };
            match n {
                Some(x) if x <= LIMIT_MAX => Ok(x),
                _ => bail!("{what}は、0〜{LIMIT_MAX} の整数で書いてください（0 は枠なし）"),
            }
        };
        let summary;
        {
            let mut d = self.store.data.lock();
            let mut l = d.settings.agent_limits.clone();
            if given("perBusiness") {
                l.per_business = num("事業ごとの枠", &o["perBusiness"])?;
            }
            if given("total") {
                l.total = num("全体の枠", &o["total"])?;
            }
            if given("byBusiness") {
                let m = o["byBusiness"].as_object().ok_or_else(|| anyhow!("事業ごとの値（byBusiness）は、事業の id → 数の形で渡してください"))?;
                let mut out = BTreeMap::new();
                // 画面に出ていない事業（片付けた事業）の値は、消さずに残す（戻したときに、元の枠に戻るように。送り先と同じ）
                for (k, v) in &l.by_business {
                    if !m.contains_key(k) && d.businesses.iter().any(|b| b.id == *k && b.archived) {
                        out.insert(k.clone(), *v);
                    }
                }
                for (k, v) in m {
                    if !d.businesses.iter().any(|b| b.id == *k) {
                        bail!("事業 {} がありません", clean_label(k, 40));
                    }
                    // 空・null は「既定の値に戻す」
                    if v.is_null() || v.as_str().map(|s| s.trim().is_empty()).unwrap_or(false) {
                        continue;
                    }
                    out.insert(k.clone(), num("事業ごとの値", v)?);
                }
                l.by_business = out;
            }
            if given("hqAll") {
                let b = o["hqAll"].as_bool().ok_or_else(|| anyhow!("「全事業に送れる」（hqAll）は、真偽で渡してください"))?;
                l.hq_all = Some(b);
            }
            if given("hqTargets") {
                let arr = o["hqTargets"].as_array().ok_or_else(|| anyhow!("依頼を送れる事業（hqTargets）は、事業の id の並びで渡してください"))?;
                let mut out: Vec<String> = Vec::new();
                for x in arr {
                    let id = x.as_str().map(str::trim).ok_or_else(|| anyhow!("依頼を送れる事業は、事業の id（文字）で渡してください"))?;
                    if !d.businesses.iter().any(|b| b.id == id && !b.archived) {
                        bail!("依頼を送れる事業 {} がありません（片付けた事業は選べません）", clean_label(id, 40));
                    }
                    if !out.iter().any(|y| y == id) {
                        out.push(id.to_string());
                    }
                }
                // 画面に出ていない事業（片付けた事業・もう無い事業）の id は、消さずに残す（戻したときに、元の選び方に戻るように）
                for t in l.hq_target_ids().unwrap_or_default() {
                    let shown = d.businesses.iter().any(|b| b.id == t && !b.archived);
                    if !shown && !out.contains(&t) {
                        out.push(t);
                    }
                }
                l.hq_targets = Some(Value::Array(out.into_iter().map(Value::String).collect()));
                // 並びを渡したら、スイッチも明示する（古いデータの「空なら全事業」にしない）
                if l.hq_all.is_none() {
                    l.hq_all = Some(false);
                }
            }
            let name_of = |id: &str| d.businesses.iter().find(|b| b.id == id).map(|b| clean_label(&b.name, 40)).unwrap_or_else(|| clean_label(id, 40));
            let n_txt = |n: u32| if n == 0 { "なし".to_string() } else { format!("{n} 体") };
            let ex: Vec<String> = l.by_business.iter().map(|(k, v)| format!("{}={}", name_of(k), n_txt(*v))).collect();
            let scope_txt = match l.hq_scope() {
                HqScope::All => "全事業".to_string(),
                HqScope::Only(v) if v.is_empty() => "全体・戦略の事業だけ".to_string(),
                HqScope::Only(v) => format!("{}（と全体・戦略の事業）", v.iter().map(|t| name_of(t)).collect::<Vec<_>>().join("、")),
            };
            summary = format!(
                "AI の枠を変えました：事業ごと {}{}・全体 {}・全体・戦略部門が依頼を送れる事業：{scope_txt}",
                n_txt(l.per_business),
                if ex.is_empty() { String::new() } else { format!("（{}）", ex.join("、")) },
                n_txt(l.total),
            );
            d.settings.agent_limits = l;
        }
        self.store.save();
        *self.company_badge_cache.lock() = None;
        self.audit("人", "company", &summary);
        Ok(self.agent_limits_info())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::CreateArgs;
    use crate::ipc::{dispatch, UiInfo};
    use crate::store::{Business, Store};
    use crate::util::random_hex;
    use std::path::PathBuf;
    use std::sync::Arc;

    fn mk_hub(prefix: &str) -> (Arc<Hub>, PathBuf) {
        mk_hub_with(prefix, Box::new(|_, _| {}))
    }
    fn mk_hub_with(prefix: &str, emit: Box<dyn Fn(&str, Value) + Send + Sync>) -> (Arc<Hub>, PathBuf) {
        let dir = std::env::temp_dir().join(format!("{prefix}{}", random_hex(4)));
        let data_dir = dir.join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let (store, _) = Store::open(data_dir.join("hub.json"), Some(dir.join("work-default"))).unwrap();
        {
            let mut d = store.data.lock();
            d.businesses.clear();
            for (id, name) in [("alpha", "事業A"), ("beta", "事業B"), ("gamma", "事業C")] {
                let w = dir.join(format!("work-{id}"));
                std::fs::create_dir_all(&w).unwrap();
                d.businesses.push(Business {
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
                    extra: Map::new(),
                });
            }
            d.ui.insert("currentBusiness".into(), json!("alpha"));
        }
        let (hub, _rx) = Hub::new(store, emit);
        hub.ptys.enable_mock();
        (hub, dir)
    }
    fn info() -> UiInfo {
        UiInfo { version: "V9".into(), notices: vec![] }
    }
    fn mk(hub: &Arc<Hub>, biz: &str, name: &str, start: bool, by: By) -> Result<String> {
        let v = hub.create_session(CreateArgs { business_id: biz.into(), name: Some(name.into()), kind: Some("claude".into()), start: Some(start), ..Default::default() }, by)?;
        Ok(v["id"].as_str().unwrap().to_string())
    }
    fn mk_dept(hub: &Arc<Hub>, biz: &str, name: &str, dept: &str) -> String {
        let v = hub
            .create_session(CreateArgs { business_id: biz.into(), name: Some(name.into()), dept: Some(dept.into()), start: Some(true), ..Default::default() }, By::Human)
            .unwrap();
        v["id"].as_str().unwrap().to_string()
    }
    fn set(hub: &Arc<Hub>, v: Value) -> Result<Value> {
        dispatch(hub, &info(), "company:setLimits", &[v])
    }

    #[test]
    fn old_data_without_limits_starts_as_before() {
        let (hub, d) = mk_hub("hublim-old-");
        assert!(hub.store.data.lock().settings.agent_limits.is_empty(), "古いデータは枠なし");
        for i in 0..6 {
            mk(&hub, "alpha", &format!("調べ物{i}"), true, By::Agent).unwrap();
        }
        let st = mk(&hub, "alpha", "止まっている", false, By::Human).unwrap();
        hub.start_session(&st, By::Agent).unwrap();
        hub.store.data.lock().profiles.push(json!({ "name": "朝", "by": "human", "sessions": [{ "business": "alpha", "name": "朝の係", "kind": "claude" }] }));
        assert_eq!(hub.profile_run("朝", By::Agent).unwrap()["sessions"][0]["action"], "新規に起動");
        hub.start_setup_agent(Some("調べて"), None, By::Agent).unwrap();
        assert_eq!(hub.running_counts().1, 9);
        // 枠なしでは、保存しても agentLimits を書かない（古いデータの形のまま）
        hub.store.save_now().unwrap();
        let back: Value = serde_json::from_str(&std::fs::read_to_string(&hub.store.file).unwrap()).unwrap();
        assert!(back["settings"].get("agentLimits").is_none(), "{}", back["settings"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn business_and_total_limits_block_agent_starts_but_not_human() {
        let (hub, d) = mk_hub("hublim-biz-");
        set(&hub, json!({ "perBusiness": 2 })).unwrap();
        let a1 = mk(&hub, "alpha", "A1", true, By::Human).unwrap();
        mk(&hub, "alpha", "A2", true, By::Human).unwrap();
        // AI の作成（起動つき）を断る。理由の文に、数と枠が入る
        let e = mk(&hub, "alpha", "A3", true, By::Agent).unwrap_err().to_string();
        assert!(e.contains("事業「事業A」で動いている AI（Claude Code）は 2 体") && e.contains("枠（2 体）"), "{e}");
        assert!(!hub.store.data.lock().sessions.iter().any(|s| s.name == "A3"), "断ったときは、セッションを作らない");
        // 起動しない作成は、枠に関係ない
        let st = mk(&hub, "alpha", "待機", false, By::Agent).unwrap();
        // AI の再開（MCP の session_resume）を断る
        let e = crate::mcp::call_tool(&hub, "session_resume", &json!({ "id": st }), None);
        assert_eq!(e["isError"], json!(true));
        assert!(e.to_string().contains("枠（2 体）"), "{e}");
        assert!(!hub.ptys.is_running(&st));
        // プロファイル（AI）：再開・新規とも飛ばし、理由に枠が入る
        hub.store.data.lock().profiles.push(json!({ "name": "朝", "by": "human", "sessions": [{ "business": "alpha", "name": "待機", "kind": "claude" }, { "business": "alpha", "name": "新人", "kind": "claude" }] }));
        let r = hub.profile_run("朝", By::Agent).unwrap();
        for i in 0..2 {
            let a = r["sessions"][i]["action"].as_str().unwrap();
            assert!(a.contains("飛ばした") && a.contains("枠（2 体）"), "{r}");
        }
        assert!(!hub.store.data.lock().sessions.iter().any(|s| s.name == "新人"));
        // セットアップ担当（AI）も断る（いまの事業は alpha）
        let e = hub.start_setup_agent(Some("設定して"), None, By::Agent).unwrap_err().to_string();
        assert!(e.contains("枠（2 体）"), "{e}");
        // 人の起動は断らない（枠を超えて動く）。画面には over が出る
        hub.start_session(&st, By::Human).unwrap();
        assert!(hub.ptys.is_running(&st));
        let info = hub.agent_limits_info();
        let a = info["businesses"].as_array().unwrap().iter().find(|b| b["id"] == "alpha").unwrap().clone();
        assert_eq!((a["running"].clone(), a["limit"].clone(), a["over"].clone()), (json!(3), json!(2), json!(true)), "{info}");
        // 人のプロファイル・人の作成も断らない
        assert_eq!(hub.profile_run("朝", By::Human).unwrap()["sessions"][1]["action"], "新規に起動");
        mk(&hub, "alpha", "人の追加", true, By::Human).unwrap();
        // ほかの事業は、空いていれば AI も起動できる
        mk(&hub, "beta", "B1", true, By::Agent).unwrap();
        // 全体の枠：全事業で 6 体（alpha 5・beta 1）。全体の枠 6 で、gamma への AI の起動も断る
        set(&hub, json!({ "total": 6 })).unwrap();
        let e = mk(&hub, "gamma", "C1", true, By::Agent).unwrap_err().to_string();
        assert!(e.contains("全事業で動いている AI（Claude Code）は 6 体") && e.contains("全体の枠（6 体）"), "{e}");
        hub.store.data.lock().ui.insert("currentBusiness".into(), json!("gamma"));
        let e = hub.start_setup_agent(None, None, By::Agent).unwrap_err().to_string();
        assert!(e.contains("全体の枠（6 体）"), "{e}");
        // 事業ごとの値：alpha だけ枠なし（0）。全体の枠を外すと、alpha にも AI が起動できる。beta は既定の 2
        set(&hub, json!({ "total": 0, "byBusiness": { "alpha": 0, "beta": "1" } })).unwrap();
        mk(&hub, "alpha", "A9", true, By::Agent).unwrap();
        let e = mk(&hub, "beta", "B2", true, By::Agent).unwrap_err().to_string();
        assert!(e.contains("枠（1 体）"), "{e}");
        // 休ませた会話を、AI の連絡で起こすのも、枠を確かめる（預かるだけで、起こさない）
        hub.sleep_session(&a1, "試験");
        hub.store.data.lock().sessions.iter_mut().find(|x| x.id == a1).unwrap().last_exit = Some(json!({ "reason": "slept" }));
        set(&hub, json!({ "byBusiness": {} })).unwrap(); // alpha も既定の 2 に戻す（いま 5 体）
        let r = hub.send_from_agent(&a1, "依頼です", true, None, None).unwrap();
        assert_eq!(r["queued"], true);
        assert!(r.get("woke").is_none() && r["wakeBlocked"].as_str().unwrap().contains("枠（2 体）"), "{r}");
        assert!(!hub.ptys.is_running(&a1));
        // 人の「▶ 営業を開始」も断らない
        hub.company_set_hq("gamma", None).unwrap();
        set(&hub, json!({ "total": 1 })).unwrap();
        hub.start_lead("gamma").unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn concurrent_agent_starts_do_not_exceed_limit() {
        let (hub, d) = mk_hub("hublim-race-");
        set(&hub, json!({ "perBusiness": 3, "total": 5 })).unwrap();
        mk(&hub, "beta", "B0", true, By::Human).unwrap();
        let mut hs = Vec::new();
        for i in 0..12 {
            let h = hub.clone();
            let biz = if i % 2 == 0 { "alpha" } else { "gamma" };
            hs.push(std::thread::spawn(move || mk(&h, biz, &format!("並{i}"), true, By::Agent).is_ok()));
        }
        let ok = hs.into_iter().map(|h| h.join().unwrap()).filter(|x| *x).count();
        let (by, total) = hub.running_counts();
        assert_eq!(total, 5, "全体の枠を超えない：{by:?}");
        assert_eq!(ok, 4);
        assert!(by.get("alpha").copied().unwrap_or(0) <= 3 && by.get("gamma").copied().unwrap_or(0) <= 3, "{by:?}");
        assert!(hub.launching.lock().is_empty(), "予約は、起動が終われば外れる");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn hq_targets_limit_requests_from_verified_hq_and_secretary_only() {
        let (hub, d) = mk_hub("hublim-hq-");
        hub.company_set_hq("beta", None).unwrap();
        let hq = mk_dept(&hub, "beta", "全体", "hq");
        let sec = mk_dept(&hub, "beta", "秘書", "secretary");
        let a_dev = mk_dept(&hub, "alpha", "A開発", "dev");
        let c_dev = mk_dept(&hub, "gamma", "C開発", "dev");
        let b_plain = mk(&hub, "beta", "B係", true, By::Human).unwrap();
        // 空なら全事業
        hub.send_from_agent_v(&c_dev, "依頼", true, None, Some(&hq), true).unwrap();
        set(&hub, json!({ "hqTargets": ["alpha"] })).unwrap();
        // 全体・戦略部門・秘書（確かめた送り主）から、外の事業へは断る
        let e = hub.send_from_agent_v(&c_dev, "依頼", true, None, Some(&hq), true).unwrap_err().to_string();
        assert!(e.contains("事業「事業C」（id=gamma）") && e.contains("「事業A」"), "{e}");
        assert!(hub.send_from_agent_v(&c_dev, "依頼", true, None, Some(&sec), true).is_err());
        // Enter だけも断る
        assert!(hub.send_from_agent_v(&c_dev, "", true, Some(""), Some(&hq), true).unwrap_err().to_string().contains("依頼を送れる"));
        // 対象の事業・全体・戦略の事業そのものへは送れる
        hub.send_from_agent_v(&a_dev, "依頼", true, None, Some(&hq), true).unwrap();
        hub.send_from_agent_v(&b_plain, "相談", true, None, Some(&sec), true).unwrap();
        // ふつうの部門・名乗り（未確認）の送り主は、全体・戦略部門として扱わない（断らない）
        hub.send_from_agent_v(&c_dev, "連絡", true, None, Some(&a_dev), true).unwrap();
        hub.send_from_agent_v(&c_dev, "連絡", true, None, Some(&hq), false).unwrap();
        hub.send_from_agent_v(&c_dev, "連絡", true, None, Some(&b_plain), true).unwrap();
        // MCP の入口：呼び出し元（セッションごとの合言葉）が全体・戦略部門なら、session_send・session_create も断る
        let r = crate::mcp::call_tool(&hub, "session_send", &json!({ "id": c_dev, "text": "依頼です" }), Some(&hq));
        assert_eq!(r["isError"], json!(true), "{r}");
        let r = crate::mcp::call_tool(&hub, "session_create", &json!({ "business": "gamma", "name": "C新人", "prompt": "やって" }), Some(&hq));
        assert_eq!(r["isError"], json!(true), "{r}");
        let r = crate::mcp::call_tool(&hub, "session_create", &json!({ "business": "alpha", "name": "A新人", "prompt": "やって" }), Some(&hq));
        assert_ne!(r["isError"], json!(true), "{r}");
        let r = crate::mcp::call_tool(&hub, "session_send", &json!({ "id": c_dev, "text": "連絡です" }), Some(&a_dev));
        assert_ne!(r["isError"], json!(true), "{r}");
        // 共通の合言葉（呼び出し元が分からない）からの名乗りは、断らない（部門の見出しも付かない）
        let r = crate::mcp::call_tool(&hub, "session_send", &json!({ "id": c_dev, "from": hq, "text": "名乗り" }), None);
        assert_ne!(r["isError"], json!(true), "{r}");
        // プロファイル（AI）：全体・戦略部門が動かすと、外の事業の分は飛ばす
        hub.store.data.lock().profiles.push(json!({ "name": "p", "by": "human", "sessions": [{ "business": "gamma", "name": "C係", "kind": "claude" }, { "business": "alpha", "name": "A係", "kind": "claude" }] }));
        let r = crate::mcp::call_tool(&hub, "profile_run", &json!({ "name": "p" }), Some(&hq));
        let t = r["content"][0]["text"].as_str().unwrap_or("").to_string();
        assert!(t.contains("依頼を送れる事業") && t.contains("新規に起動"), "{t}");
        // セットアップ担当（いまの事業が gamma）も断る
        hub.store.data.lock().ui.insert("currentBusiness".into(), json!("gamma"));
        assert!(hub.start_setup_agent_v(Some("設定して"), Some(&hq), true, By::Agent).unwrap_err().to_string().contains("依頼を送れる"));
        // 人の画面からの入力は、そのまま
        assert!(dispatch(&hub, &info(), "pty:write", &[json!(c_dev), json!("x")]).is_ok());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn set_limits_is_human_only_validated_and_mcp_reads_only() {
        let (hub, d) = mk_hub("hublim-set-");
        let o = json!({ "perBusiness": 3 }).as_object().cloned().unwrap();
        for by in [By::Agent, By::Profile, By::System] {
            assert!(hub.set_agent_limits(&o, by).unwrap_err().to_string().contains("人が画面"));
        }
        assert!(hub.store.data.lock().settings.agent_limits.is_empty());
        // MCP の settings_set では変えられない（受け取るのは coordination だけ）
        let r = crate::mcp::call_tool(&hub, "settings_set", &json!({ "agentLimits": { "perBusiness": 1 } }), None);
        assert_eq!(r["isError"], json!(true), "{r}");
        assert!(hub.store.data.lock().settings.agent_limits.is_empty());
        // 形の違う値は断る（黙って枠なしにしない）
        for bad in [
            json!({ "perBusiness": -1 }),
            json!({ "perBusiness": 2.5 }),
            json!({ "perBusiness": "abc" }),
            json!({ "total": 201 }),
            json!({ "total": true }),
            json!({ "byBusiness": { "nope": 2 } }),
            json!({ "byBusiness": { "alpha": -3 } }),
            json!({ "byBusiness": [1] }),
            json!({ "hqTargets": ["nope"] }),
            json!({ "hqTargets": "alpha" }),
            json!({ "hqTargets": [3] }),
            json!({ "hqAll": "yes" }),
            json!({ "hqAll": 1 }),
        ] {
            assert!(set(&hub, bad.clone()).is_err(), "{bad}");
        }
        assert!(hub.store.data.lock().settings.agent_limits.is_empty(), "断ったときは、何も変えない");
        let v = set(&hub, json!({ "perBusiness": "4", "total": 10, "byBusiness": { "alpha": 2, "beta": "", "gamma": null }, "hqTargets": ["alpha", "alpha", "gamma"] })).unwrap();
        assert_eq!(v["perBusiness"], 4);
        assert_eq!(v["byBusiness"], json!({ "alpha": 2 }));
        assert_eq!(v["hqTargets"], json!(["alpha", "gamma"]));
        assert_eq!(v["hqAll"], json!(false), "並びを渡したら、スイッチも明示する（空なら全事業、にしない）");
        // 省いた項目は、今の値を残す
        set(&hub, json!({ "total": 0 })).unwrap();
        let l = hub.store.data.lock().settings.agent_limits.clone();
        assert_eq!((l.per_business, l.total, l.limit_for("alpha"), l.limit_for("beta")), (4, 0, 2, 4));
        // MCP は読むだけ：company_overview に agentLimits、company_get に agentLimit
        let r = crate::mcp::call_tool(&hub, "company_overview", &json!({}), None);
        let ov: Value = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(ov["agentLimits"]["perBusiness"], 4);
        assert_eq!(ov["agentLimits"]["hqTargets"], json!(["alpha", "gamma"]));
        let r = crate::mcp::call_tool(&hub, "company_get", &json!({ "business": "alpha" }), None);
        let g: Value = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(g["agentLimit"]["limit"], 2, "{g}");
        // 画面の上の数（バッジ）にも、全体の枠を出す（オフィスの情報パネル用）
        set(&hub, json!({ "total": 7 })).unwrap();
        assert_eq!(hub.company_badge()["limitTotal"], 7);
        // mcp.rs は、枠を変える関数を呼ばない（tool_definitions_match_v8 でも検査する）
        let code = include_str!("mcp.rs").split("#[cfg(test)]").next().unwrap();
        assert!(!code.contains("set_agent_limits") && !code.contains("setLimits"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn limits_read_write_keeps_unknown_and_broken_values_mean_no_limit() {
        let raw = r#"{ "settings": { "agentLimits": { "perBusiness": "3", "total": -2, "byBusiness": { "alpha": 1, "beta": "x", "gamma": 2.9, "": 5 }, "hqTargets": ["alpha", null], "future": { "x": 1 } }, "other": 1 } }"#;
        let (data, _) = crate::store::parse_data(raw).unwrap();
        let l = &data.settings.agent_limits;
        assert_eq!(l.per_business, 3);
        assert_eq!(l.total, 0, "負の数は枠なし");
        assert_eq!(l.by_business.get("alpha"), Some(&1));
        assert_eq!(l.by_business.get("beta"), None, "読めない値は、既定の値に戻る");
        assert_eq!(l.by_business.get("gamma"), Some(&2));
        assert!(!l.by_business.contains_key(""));
        assert_eq!(l.hq_scope(), HqScope::Only(vec![]), "hqTargets が壊れている（文字でない要素）：どこにも送れない（安全な側）");
        assert_eq!(l.extra.get("future"), Some(&json!({ "x": 1 })), "知らない項目は残す");
        let back = serde_json::to_value(&data).unwrap();
        assert_eq!(back["settings"]["agentLimits"]["future"], json!({ "x": 1 }));
        assert_eq!(back["settings"]["agentLimits"]["perBusiness"], 3);
        assert_eq!(back["settings"]["agentLimits"]["hqTargets"], json!(["alpha", null]), "壊れた値も、人が画面で保存するまで、そのまま残す");
        assert_eq!(back["settings"]["other"], 1);
        // 形そのものが違えば、枠なし
        for broken in [r#"{ "settings": { "agentLimits": "broken" } }"#, r#"{ "settings": { "agentLimits": [1, 2] } }"#, r#"{ "settings": { "agentLimits": null } }"#] {
            assert!(crate::store::parse_data(broken).unwrap().0.settings.agent_limits.is_empty(), "{broken}");
        }
        // 画面で変えても、知らない項目は残る
        let (hub, d) = mk_hub("hublim-rw-");
        hub.store.data.lock().settings.agent_limits.extra.insert("future".into(), json!(true));
        set(&hub, json!({ "perBusiness": 2 })).unwrap();
        hub.store.save_now().unwrap();
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&hub.store.file).unwrap()).unwrap();
        assert_eq!(saved["settings"]["agentLimits"], json!({ "perBusiness": 2, "future": true }));
        let _ = std::fs::remove_dir_all(&d);
    }

    fn scope_of(raw_limits: &str) -> HqScope {
        let raw = format!(r#"{{ "settings": {{ "agentLimits": {raw_limits} }} }}"#);
        crate::store::parse_data(&raw).unwrap().0.settings.agent_limits.hq_scope()
    }

    #[test]
    fn hq_all_switch_is_explicit_old_data_reads_as_all_and_broken_means_nowhere() {
        // 古いデータ（hqAll が無い）：空・無しなら全事業、並びがあればその事業だけ（移し方：画面で保存すると hqAll を明示して書く）
        assert_eq!(scope_of("{}"), HqScope::All);
        assert_eq!(scope_of(r#"{ "perBusiness": 2 }"#), HqScope::All);
        assert_eq!(scope_of(r#"{ "hqTargets": [] }"#), HqScope::All);
        assert_eq!(scope_of(r#"{ "hqTargets": null }"#), HqScope::All);
        assert_eq!(scope_of(r#"{ "hqTargets": ["alpha"] }"#), HqScope::Only(vec!["alpha".into()]));
        // 明示：切で空なら、どこにも送れない（全体・戦略の事業だけ）。入なら全事業（並びは残る）
        assert_eq!(scope_of(r#"{ "hqAll": false, "hqTargets": [] }"#), HqScope::Only(vec![]));
        assert_eq!(scope_of(r#"{ "hqAll": false }"#), HqScope::Only(vec![]));
        assert_eq!(scope_of(r#"{ "hqAll": true, "hqTargets": ["alpha"] }"#), HqScope::All);
        // 壊れている：どこにも送れない（安全な側）
        for broken in [r#"{ "hqTargets": "alpha" }"#, r#"{ "hqTargets": [1] }"#, r#"{ "hqTargets": {} }"#, r#"{ "hqTargets": ["", " "] }"#, r#"{ "hqAll": "yes" }"#, r#"{ "hqAll": 1, "hqTargets": [] }"#] {
            assert_eq!(scope_of(broken), HqScope::Only(vec![]), "{broken}");
        }

        let (hub, d) = mk_hub("hublim-hqall-");
        hub.company_set_hq("beta", None).unwrap();
        let hq = mk_dept(&hub, "beta", "全体", "hq");
        let a_dev = mk_dept(&hub, "alpha", "A開発", "dev");
        let c_dev = mk_dept(&hub, "gamma", "C開発", "dev");
        let b_plain = mk(&hub, "beta", "B係", true, By::Human).unwrap();
        // スイッチ切・チェックなし：どこにも送れない（全体・戦略の事業だけ）
        set(&hub, json!({ "hqAll": false, "hqTargets": [] })).unwrap();
        let e = hub.send_from_agent_v(&a_dev, "依頼", true, None, Some(&hq), true).unwrap_err().to_string();
        assert!(e.contains("全体・戦略の事業だけです"), "{e}");
        hub.send_from_agent_v(&b_plain, "相談", true, None, Some(&hq), true).unwrap();
        let info = hub.agent_limits_info();
        assert_eq!((info["hqAll"].clone(), info["hqTargets"].clone()), (json!(false), json!([])), "{info}");
        // スイッチ入：全事業（チェックは残る）
        set(&hub, json!({ "hqAll": true, "hqTargets": ["alpha"] })).unwrap();
        hub.send_from_agent_v(&c_dev, "依頼", true, None, Some(&hq), true).unwrap();
        let info = hub.agent_limits_info();
        assert_eq!((info["hqAll"].clone(), info["hqTargets"].clone()), (json!(true), json!(["alpha"])), "{info}");
        // 画面に出ていない事業（片付けた事業）の id は、保存で消さない
        set(&hub, json!({ "hqAll": false, "hqTargets": ["alpha", "gamma"] })).unwrap();
        hub.business_archive("gamma", true, By::Human).unwrap();
        set(&hub, json!({ "hqAll": false, "hqTargets": [], "perBusiness": 5 })).unwrap();
        let l = hub.store.data.lock().settings.agent_limits.clone();
        assert_eq!(l.hq_scope(), HqScope::Only(vec!["gamma".into()]), "片付けた事業だけが残る（全事業には広がらない）");
        let e = hub.send_from_agent_v(&a_dev, "依頼", true, None, Some(&hq), true).unwrap_err().to_string();
        assert!(e.contains("全体・戦略の事業だけです"), "文には、片付けた事業を出さない：{e}");
        hub.business_archive("gamma", false, By::Human).unwrap();
        hub.send_from_agent_v(&c_dev, "依頼", true, None, Some(&hq), true).unwrap();
        // hub.json の hqTargets が壊れていれば、どこにも送れない
        {
            let mut dd = hub.store.data.lock();
            dd.settings.agent_limits.hq_all = None;
            dd.settings.agent_limits.hq_targets = Some(json!("alpha"));
        }
        assert!(hub.send_from_agent_v(&a_dev, "依頼", true, None, Some(&hq), true).is_err());
        assert_eq!(hub.agent_limits_info()["hqTargetsBroken"], json!(true));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn hq_targets_do_not_apply_to_unverified_from_or_without_hq_business() {
        let (hub, d) = mk_hub("hublim-hqnone-");
        hub.company_set_hq("beta", None).unwrap();
        let hq = mk_dept(&hub, "beta", "全体", "hq");
        let c_dev = mk_dept(&hub, "gamma", "C開発", "dev");
        set(&hub, json!({ "hqAll": false, "hqTargets": [] })).unwrap();
        // 名乗り（共通の合言葉）の from での session_create は、全体・戦略部門として扱わない
        let r = crate::mcp::call_tool(&hub, "session_create", &json!({ "business": "gamma", "name": "名乗りの依頼", "from": hq, "prompt": "やって" }), None);
        assert_ne!(r["isError"], json!(true), "{r}");
        // 確かめた送り主なら断る
        let r = crate::mcp::call_tool(&hub, "session_create", &json!({ "business": "gamma", "name": "確かめた依頼", "prompt": "やって" }), Some(&hq));
        assert_eq!(r["isError"], json!(true), "{r}");
        // 全体・戦略の事業を片付けたら、全体・戦略部門ではなくなる（制限はかからない）
        hub.business_archive("beta", true, By::Human).unwrap();
        hub.send_from_agent_v(&c_dev, "依頼", true, None, Some(&hq), true).unwrap();
        // 全体・戦略の指定が無いときも、かからない
        hub.business_archive("beta", false, By::Human).unwrap();
        assert!(hub.send_from_agent_v(&c_dev, "依頼", true, None, Some(&hq), true).is_err());
        hub.company_set_hq("", None).unwrap();
        hub.send_from_agent_v(&c_dev, "依頼", true, None, Some(&hq), true).unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn ai_made_business_needs_owner_limit_before_ai_starts() {
        let (hub, d) = mk_hub("hublim-made-");
        // 枠を使っていないうちは、これまでどおり（AI が作った事業でも、AI が起動できる）
        hub.business_upsert("delta", Some("AIの事業"), None, None, None, By::Agent).unwrap();
        hub.business_upsert("omega", Some("人の事業"), None, None, None, By::Human).unwrap();
        mk(&hub, "delta", "D1", true, By::Agent).unwrap();
        // AI が、人の事業を書き換えても、AI が作った事業にはならない
        hub.business_upsert("omega", Some("人の事業2"), None, None, None, By::Agent).unwrap();
        // 枠を使い始めたら、AI が作った事業は、オーナーがその事業の枠を決めるまで、AI からは起動できない（既定の枠を引き継がない）
        set(&hub, json!({ "perBusiness": 3 })).unwrap();
        let e = mk(&hub, "delta", "D2", true, By::Agent).unwrap_err();
        assert!(e.downcast_ref::<LimitRefused>().is_some());
        let e = e.to_string();
        assert!(e.contains("AI が作った事業") && e.contains("くり返さず、オーナーに知らせて"), "{e}");
        assert!(!e.contains("休ませてください"), "AI に、ほかのセッションを止めさせる文にしない：{e}");
        mk(&hub, "omega", "O1", true, By::Agent).unwrap();
        let info = hub.agent_limits_info();
        let dl = info["businesses"].as_array().unwrap().iter().find(|b| b["id"] == "delta").unwrap().clone();
        assert_eq!((dl["agentMade"].clone(), dl["unset"].clone(), dl["full"].clone()), (json!(true), json!(true), json!(true)), "{info}");
        assert_eq!(hub.agent_limit_of("delta")["unset"], json!(true));
        assert_eq!(hub.agent_limit_of("omega")["unset"], json!(false));
        // 人の起動は止めない
        mk(&hub, "delta", "D人", true, By::Human).unwrap();
        // プロファイル（AI）も飛ばす
        hub.store.data.lock().profiles.push(json!({ "name": "p", "by": "human", "sessions": [{ "business": "delta", "name": "D係", "kind": "claude" }] }));
        assert!(hub.profile_run("p", By::Agent).unwrap()["sessions"][0]["action"].as_str().unwrap().contains("AI が作った事業"));
        // オーナーがその事業の枠を決めたら、ふつうの事業と同じ（いま 2 体・枠 3）
        set(&hub, json!({ "byBusiness": { "delta": 3 } })).unwrap();
        assert_eq!(hub.agent_limit_of("delta")["unset"], json!(false));
        mk(&hub, "delta", "D3", true, By::Agent).unwrap();
        assert!(mk(&hub, "delta", "D4", true, By::Agent).unwrap_err().to_string().contains("枠（3 体）"));
        // 0（この事業だけ枠なし）も、オーナーが決めた値
        set(&hub, json!({ "byBusiness": { "delta": 0 } })).unwrap();
        mk(&hub, "delta", "D5", true, By::Agent).unwrap();
        // 既定に戻す（空欄）と、また決めていない扱い
        set(&hub, json!({ "byBusiness": { "delta": "" } })).unwrap();
        assert!(mk(&hub, "delta", "D6", true, By::Agent).unwrap_err().to_string().contains("AI が作った事業"));
        // 0（枠なし）だけの指定は「数の枠を使っている」に入らない（どこにも枠が無いのに、AI が作った事業が止まらない）
        set(&hub, json!({ "perBusiness": 0, "byBusiness": { "omega": 0 } })).unwrap();
        assert!(!hub.store.data.lock().settings.agent_limits.in_use());
        mk(&hub, "delta", "D7", true, By::Agent).unwrap();
        // 片付けた事業の値は、画面に出ていないあいだに保存しても消えない
        set(&hub, json!({ "byBusiness": { "omega": 1 } })).unwrap();
        hub.business_archive("omega", true, By::Human).unwrap();
        set(&hub, json!({ "byBusiness": { "delta": 4 } })).unwrap();
        hub.business_archive("omega", false, By::Human).unwrap();
        assert_eq!(hub.store.data.lock().settings.agent_limits.by_business.get("omega"), Some(&1), "片付けを通しても、事業ごとの値が残る");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn wake_by_message_uses_free_room_and_total_limit_refuses() {
        let (hub, d) = mk_hub("hublim-wake-");
        set(&hub, json!({ "total": 3 })).unwrap();
        let sleep = |id: &str| {
            hub.sleep_session(id, "試験");
            hub.store.data.lock().sessions.iter_mut().find(|x| x.id == id).unwrap().last_exit = Some(json!({ "reason": "slept" }));
        };
        let a1 = mk(&hub, "alpha", "A1", true, By::Human).unwrap();
        let b1 = mk(&hub, "beta", "B1", true, By::Human).unwrap();
        sleep(&a1);
        // 枠が空いていれば、連絡で起こす（2／3）
        let r = hub.send_from_agent(&a1, "依頼です", true, None, None).unwrap();
        assert_eq!(r["woke"], json!(true), "{r}");
        assert!(hub.ptys.is_running(&a1));
        // 全体の枠（3／3）に達していれば、起こさずに預かる
        mk(&hub, "gamma", "C1", true, By::Human).unwrap();
        mk(&hub, "gamma", "C2", true, By::Human).unwrap();
        sleep(&b1);
        assert_eq!(hub.running_counts().1, 3);
        let r = hub.send_from_agent(&b1, "依頼です", true, None, None).unwrap();
        assert_eq!(r["queued"], true);
        let why = r["wakeBlocked"].as_str().unwrap_or("");
        assert!(why.contains("全体の枠（3 体）") && why.contains("くり返さず"), "{r}");
        assert!(!hub.ptys.is_running(&b1));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn human_starts_notice_only_when_over_including_human_profiles() {
        let notes: Arc<parking_lot::Mutex<Vec<String>>> = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let n2 = notes.clone();
        let (hub, d) = mk_hub_with(
            "hublim-note-",
            Box::new(move |ch, v| {
                if ch == "ui:notice" {
                    n2.lock().push(v[0].as_str().unwrap_or("").to_string());
                }
            }),
        );
        set(&hub, json!({ "perBusiness": 2 })).unwrap();
        let over = |notes: &Arc<parking_lot::Mutex<Vec<String>>>| notes.lock().iter().filter(|m| m.contains("超えています")).count();
        mk(&hub, "alpha", "A1", true, By::Human).unwrap();
        let a2 = mk(&hub, "alpha", "A2", false, By::Human).unwrap();
        hub.start_session(&a2, By::Human).unwrap();
        assert_eq!(over(&notes), 0, "ちょうど枠（2／2）では知らせない：{:?}", notes.lock());
        mk(&hub, "alpha", "A3", true, By::Human).unwrap();
        assert_eq!(over(&notes), 1, "{:?}", notes.lock());
        assert!(notes.lock().iter().any(|m| m.contains("3 体") && m.contains("枠（2 体）") && m.contains("止めません")));
        // 人のプロファイル（By::Profile で作る）でも知らせる
        hub.store.data.lock().profiles.push(json!({ "name": "朝", "by": "human", "sessions": [{ "business": "alpha", "name": "朝の係", "kind": "claude" }] }));
        assert_eq!(hub.profile_run("朝", By::Human).unwrap()["sessions"][0]["action"], "新規に起動");
        assert_eq!(over(&notes), 2, "{:?}", notes.lock());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn resume_while_stopping_is_refused_now_not_later() {
        let (hub, d) = mk_hub("hublim-stopping-");
        set(&hub, json!({ "perBusiness": 1 })).unwrap();
        mk(&hub, "alpha", "A1", true, By::Human).unwrap();
        let a2 = mk(&hub, "alpha", "A2", true, By::Human).unwrap();
        // 止める途中（要求は出たが、まだ動いている）の会話を、AI が再開しようとする：あとで断られるのではなく、いま断る
        hub.test_mark_stop_requested(&a2);
        let r = crate::mcp::call_tool(&hub, "session_resume", &json!({ "id": a2 }), None);
        assert_eq!(r["isError"], json!(true), "{r}");
        assert!(r.to_string().contains("枠（1 体）"), "{r}");
        // 断る印（プロファイルで、その項目だけ飛ばすため）
        let e = hub.start_session(&a2, By::Agent).unwrap_err();
        assert!(e.downcast_ref::<LimitRefused>().is_some(), "{e}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
