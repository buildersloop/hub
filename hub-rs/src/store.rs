// 状態の保存（hub.json）。JS 版（store.js）と同じ形・同じ規則で読み書きする（前の版のデータを、そのまま引き継げるように）。
// 書くときは、一時ファイルに書いてから置き換える（途中で落ちても壊れない）。続けて保存を頼まれても、300ms にまとめて 1 回だけ書く。
use anyhow::{anyhow, bail, Result};
use parking_lot::{Condvar, Mutex};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::util::{civil_from_days, home_dir, now_ms, random_hex};

/// 新しく入れたときの初期設定（JS 版と同じファイル）
pub const DEFAULTS: &str = include_str!("../../config/default.json");

// ---- 読めない値があっても、データ全体を捨てない（その項目だけ既定にする）
fn lenient<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(d: D) -> Result<T, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or_default())
}
fn lenient_vec<'de, D: Deserializer<'de>, T: DeserializeOwned>(d: D) -> Result<Vec<T>, D::Error> {
    let v = Value::deserialize(d)?;
    let Value::Array(items) = v else { return Ok(Vec::new()) };
    Ok(items
        .into_iter()
        .filter_map(|x| match serde_json::from_value(x) {
            Ok(t) => Some(t),
            Err(e) => {
                eprintln!("[store] 読めない項目を飛ばしました：{e}");
                None
            }
        })
        .collect())
}
/// 文字の並び：数・真偽は文字に直して残す（JS 版は、引数の行にそのまま並べていた）。読めない要素だけ飛ばす。
fn lenient_strings<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let v = Value::deserialize(d)?;
    let Value::Array(items) = v else { return Ok(Vec::new()) };
    Ok(items
        .into_iter()
        .filter_map(|x| match x {
            Value::String(s) => Some(s),
            Value::Number(n) => Some(n.to_string()),
            Value::Bool(b) => Some(b.to_string()),
            _ => None,
        })
        .collect())
}
fn lenient_kind<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(v.as_str().map(String::from).unwrap_or_else(d_kind))
}
/// 配列の中のオブジェクトだけを残す（リンク・プリセット。プリセットの by はそのまま残る）
fn lenient_objects<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Value>, D::Error> {
    let v = Value::deserialize(d)?;
    let Value::Array(items) = v else { return Ok(Vec::new()) };
    Ok(items.into_iter().filter(|x| x.is_object()).collect())
}
fn value_to_string(v: Value) -> String {
    match v {
        Value::String(s) => s,
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}
/// 共同作業の宣言：オブジェクトで、areas が配列のものだけ残し、areas の中は文字にそろえる
fn lenient_claims<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Value>, D::Error> {
    let v = Value::deserialize(d)?;
    let Value::Array(items) = v else { return Ok(Vec::new()) };
    Ok(items
        .into_iter()
        .filter_map(|x| {
            let Value::Object(mut obj) = x else { return None };
            // 中身だけを差し替える（項目の並びを変えない）
            let Value::Array(areas) = obj.get_mut("areas")? else { return None };
            for a in areas.iter_mut() {
                if !a.is_string() {
                    *a = Value::String(value_to_string(a.take()));
                }
            }
            Some(Value::Object(obj))
        })
        .collect())
}
/// プロファイル：オブジェクトで、sessions が配列のものだけ残し、sessions の中もオブジェクトだけにする
fn lenient_profiles<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Value>, D::Error> {
    let v = Value::deserialize(d)?;
    let Value::Array(items) = v else { return Ok(Vec::new()) };
    Ok(items
        .into_iter()
        .filter_map(|x| {
            let Value::Object(mut obj) = x else { return None };
            // 中身だけを差し替える（項目の並びを変えない）
            let Value::Array(sessions) = obj.get_mut("sessions")? else { return None };
            sessions.retain(|s| s.is_object());
            Some(Value::Object(obj))
        })
        .collect())
}
/// 登録フォルダ：オブジェクトで、path が空でない文字のものだけ残す
fn lenient_dirs<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Dir>, D::Error> {
    let v = Value::deserialize(d)?;
    let Value::Array(items) = v else { return Ok(Vec::new()) };
    Ok(items
        .into_iter()
        .filter_map(|x| {
            let Value::Object(obj) = x else { return None };
            let path = obj.get("path")?.as_str()?;
            if path.trim().is_empty() {
                return None;
            }
            let label = obj.get("label").and_then(|v| v.as_str()).unwrap_or("").to_string();
            Some(Dir { label, path: path.to_string() })
        })
        .collect())
}
fn d_port() -> u16 {
    17890
}
fn d_cdp_port() -> u16 {
    9333
}
fn d_kind() -> String {
    "claude".into()
}

/// 起動の設定（モデル・effort・mode）。人が画面で決める（セッションごと・事業の部門ごと）。
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LaunchConfig {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub mode: Option<String>,
}
impl LaunchConfig {
    pub fn is_empty(&self) -> bool {
        self.model.as_deref().unwrap_or("").is_empty()
            && self.effort.as_deref().unwrap_or("").is_empty()
            && self.mode.as_deref().unwrap_or("").is_empty()
    }
}

/// 承認の記録の 1 行（hub.json の companyLedger）
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CompanyLedgerEntry {
    pub business: String,
    pub key: String,
    pub action: String,
    #[serde(default, deserialize_with = "lenient_ms")]
    pub at: i64,
    /// どこで決めたか（"chat"：社長のセッションの入力欄に、持ち主が打った 1 行。空：画面のボタン）と、その 1 行・セッション
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub via: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub words: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub session: String,
    /// 承認したときの、名指しの印と「どこへ」（会話では、持ち主が打ったまま）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub named: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub to: String,
}

/// 決裁箱の番号と、社長が付けた印（hub.json の decisionRows。inbox.rs）。番号は Hub が付け、行の文の指紋（hash）と結ぶ。承認の記録（companyLedger）とは別
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DecisionRow {
    #[serde(default, deserialize_with = "lenient")]
    pub no: u64,
    #[serde(default, deserialize_with = "lenient")]
    pub business: String,
    #[serde(default, deserialize_with = "lenient")]
    pub hash: String,
    /// 番号を付けた時刻・最後にファイルで見た時刻
    #[serde(default, deserialize_with = "lenient_ms")]
    pub at: i64,
    #[serde(default, deserialize_with = "lenient_ms")]
    pub seen: i64,
    /// 社長が付けた棚（press・decide）・要約・推し・どこへ
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub shelf: String,
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub summary: String,
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub pick: String,
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub to: String,
    /// 「どこへ」を最後に変えた時刻（人が打ち始めたあとに変わったものは、会話での承認に使わない）
    #[serde(default, skip_serializing_if = "is_zero_i64", deserialize_with = "lenient_ms")]
    pub to_at: i64,
    /// 名指しの印（社長が足した・社長の文にあった）。外れない
    #[serde(default, skip_serializing_if = "std::ops::Not::not", deserialize_with = "lenient")]
    pub named: bool,
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub note_by: String,
    #[serde(default, skip_serializing_if = "is_zero_i64", deserialize_with = "lenient_ms")]
    pub note_at: i64,
    /// 持ち主が、画面で「見た」を押した時刻と、そのとき行があった節（承認ではない。人の画面だけが書く）
    #[serde(default, skip_serializing_if = "is_zero_i64", deserialize_with = "lenient_ms")]
    pub looked_at: i64,
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub looked_in: String,
}
/// 会話での承認の「入」（hub.json の settings.chatApprove）。人が画面で入れたときだけ書く。起動のとき、別の記録と照らして、合わなければ「切」（chatapprove.rs）
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct ChatApprove {
    pub on: bool,
    /// 入にした時刻と、そのときの組織のルールの指紋
    pub at: i64,
    pub rules: String,
}
impl ChatApprove {
    fn is_off(&self) -> bool {
        !self.on
    }
}

/// 番号の無いもの・番号が重なるもの・同じ行を指すものは、捨てる（先にあるほうを残す）
fn lenient_decision_rows<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<DecisionRow>, D::Error> {
    let list: Vec<DecisionRow> = lenient_vec(d)?;
    let (mut nos, mut rows) = (std::collections::HashSet::new(), std::collections::HashSet::new());
    Ok(list.into_iter().filter(|x| x.no > 0 && !x.hash.is_empty() && nos.insert(x.no) && rows.insert((x.business.clone(), x.hash.clone()))).collect())
}

/// 目標（GOALS.md）を人が画面で保存・確認した記録（hub.json の companyGoals）
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CompanyGoalRec {
    pub hash: String,
    #[serde(default, deserialize_with = "lenient_ms")]
    pub at: i64,
}

/// 事業の目標を、全社の GOALS.md の節にまとめた記録（hub.json の goalsMerged。goals.rs）：いつ・事業の GOALS.md を変えた名前（空なら、名前は変えていない）
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GoalsMerged {
    #[serde(default, deserialize_with = "lenient_ms")]
    pub at: i64,
    #[serde(default, deserialize_with = "lenient")]
    pub file: String,
}

/// 組織のルールのファイル（hub.json の orgRuleFiles。orgfile.rs）：Hub が書いた中身の指紋・時刻・書いたフォルダ
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OrgRuleFile {
    #[serde(default, deserialize_with = "lenient")]
    pub hash: String,
    #[serde(default, deserialize_with = "lenient_ms")]
    pub at: i64,
    #[serde(default, deserialize_with = "lenient")]
    pub dir: String,
    /// 中身が違うまま、人が「そのまま起こす」を押した記録（新しい 20 件。時刻と、そのときの中身の指紋）
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "lenient_vec")]
    pub passes: Vec<OrgFilePass>,
}
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OrgFilePass {
    #[serde(default, deserialize_with = "lenient_ms")]
    pub at: i64,
    #[serde(default, deserialize_with = "lenient")]
    pub seen: String,
}

/// 緊急停止の記録（hub.json の companyStops・companyGlobalStop）
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CompanyStopRec {
    #[serde(default, deserialize_with = "lenient_ms")]
    pub at: i64,
}

fn parse_ms_val(v: Option<&Value>) -> i64 {
    v.and_then(|x| x.as_i64().or_else(|| x.as_f64().map(|f| f as i64))).unwrap_or(0)
}
fn parse_launch_val(v: &Value) -> Option<LaunchConfig> {
    let Value::Object(obj) = v else { return None };
    let get_s = |k: &str| obj.get(k).and_then(|x| x.as_str()).filter(|s| !s.is_empty()).map(String::from);
    let cfg = LaunchConfig { model: get_s("model"), effort: get_s("effort"), mode: get_s("mode") };
    if cfg.is_empty() { None } else { Some(cfg) }
}
fn lenient_launch_opt<'de, D: Deserializer<'de>>(d: D) -> Result<Option<LaunchConfig>, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(parse_launch_val(&v))
}
fn lenient_dept_launch<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, LaunchConfig>, D::Error> {
    let v = Value::deserialize(d)?;
    let Value::Object(map) = v else { return Ok(BTreeMap::new()) };
    let mut out = BTreeMap::new();
    for (k, val) in map {
        if let Some(cfg) = parse_launch_val(&val) {
            out.insert(k, cfg);
        }
    }
    Ok(out)
}
fn lenient_company_ledger<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<CompanyLedgerEntry>, D::Error> {
    let v = Value::deserialize(d)?;
    let Value::Array(items) = v else { return Ok(Vec::new()) };
    Ok(items
        .into_iter()
        .filter_map(|x| {
            let Value::Object(obj) = x else { return None };
            let business = obj.get("business")?.as_str()?.to_string();
            let key = obj.get("key")?.as_str()?.to_string();
            let action = obj.get("action")?.as_str()?.to_string();
            let text = |k: &str| obj.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
            let named = obj.get("named").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
            Some(CompanyLedgerEntry { business, key, action, at: parse_ms_val(obj.get("at")), via: text("via"), words: text("words"), session: text("session"), named, to: text("to") })
        })
        .collect())
}
fn lenient_company_goals<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, CompanyGoalRec>, D::Error> {
    let v = Value::deserialize(d)?;
    let Value::Object(map) = v else { return Ok(BTreeMap::new()) };
    let mut out = BTreeMap::new();
    for (k, val) in map {
        if let Value::Object(obj) = val {
            if let Some(hash) = obj.get("hash").and_then(|h| h.as_str()) {
                out.insert(k, CompanyGoalRec { hash: hash.to_string(), at: parse_ms_val(obj.get("at")) });
            }
        }
    }
    Ok(out)
}
/// 読めない値があっても、まとめた事業だったことは残す（黙って、前の事業の目標に戻さない）
fn lenient_goals_merged<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, GoalsMerged>, D::Error> {
    let Value::Object(map) = Value::deserialize(d)? else { return Ok(BTreeMap::new()) };
    Ok(map.into_iter().filter(|(_, v)| v.is_object()).map(|(k, v)| (k, serde_json::from_value(v).unwrap_or_default())).collect())
}
/// 指紋かフォルダの無いものは、捨てる
fn lenient_org_rule_files<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, OrgRuleFile>, D::Error> {
    let Value::Object(map) = Value::deserialize(d)? else { return Ok(BTreeMap::new()) };
    Ok(map.into_iter().filter_map(|(k, v)| serde_json::from_value::<OrgRuleFile>(v).ok().map(|r| (k, r))).filter(|(_, r)| !r.hash.is_empty() && !r.dir.is_empty()).collect())
}
fn lenient_company_stops<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, CompanyStopRec>, D::Error> {
    let v = Value::deserialize(d)?;
    let Value::Object(map) = v else { return Ok(BTreeMap::new()) };
    let mut out = BTreeMap::new();
    for (k, val) in map {
        match val {
            Value::Object(obj) => {
                out.insert(k, CompanyStopRec { at: parse_ms_val(obj.get("at")) });
            }
            // true と書かれていても停止側に倒す（安全側）
            Value::Bool(true) => {
                out.insert(k, CompanyStopRec { at: 0 });
            }
            _ => {}
        }
    }
    Ok(out)
}
fn lenient_stop_opt<'de, D: Deserializer<'de>>(d: D) -> Result<Option<CompanyStopRec>, D::Error> {
    let v = Value::deserialize(d)?;
    match v {
        Value::Object(obj) => Ok(Some(CompanyStopRec { at: parse_ms_val(obj.get("at")) })),
        Value::Bool(true) => Ok(Some(CompanyStopRec { at: 0 })),
        _ => Ok(None),
    }
}

/// 経営の「課」（部門の下の組織。#61）。人が画面で作る・変える・消す（MCP は読むだけ）。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Unit {
    #[serde(default, deserialize_with = "lenient")]
    pub id: String,
    /// 置く事業
    #[serde(default, deserialize_with = "lenient")]
    pub business_id: String,
    /// 1 行の表示名（部門の見出しに入るので、／・/ も除いてある）
    #[serde(default, deserialize_with = "lenient")]
    pub name: String,
    /// 担当範囲（1 行）
    #[serde(default, deserialize_with = "lenient")]
    pub scope: String,
    /// 完了の前に通す先の課の id（順に）。自分の id は「課の中で確かめる」
    #[serde(default, deserialize_with = "lenient_strings")]
    pub checks: Vec<String>,
    /// 全社で共有の課（全体・戦略の事業に置くときだけ）
    #[serde(default, skip_serializing_if = "is_false", deserialize_with = "lenient")]
    pub shared: bool,
    /// 共有の課が受け持つ事業の id（空なら全事業）
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "lenient_strings")]
    pub serves: Vec<String>,
    /// V10：課の部門（dev・qa・security・marketing のどれか）。空なら決めていない（課長を付けられない。docs/v10-org.md §2.3）
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient_unit_dept")]
    pub dept: String,
    /// V10：課長のセッション id（人が画面で決める）
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub chief: String,
    /// V10：この課の仕事が、完了の前に通す工程（qa・security）。無い（None）なら既定（開発の課は qa、ほかは なし）
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient_gates")]
    pub gates: Option<Vec<String>>,
    /// V10：課員の既定のモデル・effort（mode は持たない。使うのは課員を作るとき〔のちの版〕）
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient_unit_launch")]
    pub launch: Option<LaunchConfig>,
    /// まだ扱っていない項目も残す
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
/// V10 の組織の部門（部門長・課を置ける部門）。company::AGENT_DEPTS と同じ
pub const ORG_DEPTS: &[&str] = &["dev", "qa", "security", "marketing"];
/// V10：課の仕事が通す工程（この順に通す）
pub const GATE_KEYS: &[&str] = &["qa", "security"];
impl Unit {
    /// いま効いている工程：人が決めたもの。決めていなければ、開発の課は品質保証、ほかは なし
    pub fn gates_eff(&self) -> Vec<String> {
        match &self.gates {
            Some(g) => g.clone(),
            None if self.dept == "dev" => vec!["qa".into()],
            None => Vec::new(),
        }
    }
}
/// 工程の並びを整える：知らない値・重なりを除き、決まった順（品質保証 → セキュリティ）にする
pub fn norm_gates<'a>(it: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let given: Vec<&str> = it.into_iter().map(str::trim).collect();
    GATE_KEYS.iter().filter(|k| given.contains(k)).map(|k| k.to_string()).collect()
}
fn lenient_unit_dept<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(v.as_str().map(str::trim).filter(|s| ORG_DEPTS.contains(s)).unwrap_or("").to_string())
}
/// 工程：並びでなければ None（既定＝開発の課は品質保証を通す。少ない側に倒さない）。読めない要素だけ捨てる
fn lenient_gates<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<String>>, D::Error> {
    let v = Value::deserialize(d)?;
    let Value::Array(items) = v else { return Ok(None) };
    Ok(Some(norm_gates(items.iter().filter_map(|x| x.as_str()))))
}
/// 課の既定の起動の設定：モデル・effort だけ（mode は読まない）
/// 課の既定の起動：モデル・effort だけ。読むときにも、画面で保存するときと同じ確かめ方（clean_launch）で、項目ごとに確かめる（手で直した hub.json の、通らない値は捨てる。② で課員の起動に使うため）
fn lenient_unit_launch<'de, D: Deserializer<'de>>(d: D) -> Result<Option<LaunchConfig>, D::Error> {
    let v = Value::deserialize(d)?;
    let Some(c) = parse_launch_val(&v) else { return Ok(None) };
    let ok = |l: LaunchConfig| crate::hub::clean_launch(&l).ok();
    let model = c.model.and_then(|m| ok(LaunchConfig { model: Some(m), ..Default::default() })).and_then(|l| l.model);
    let effort = c.effort.and_then(|e| ok(LaunchConfig { effort: Some(e), ..Default::default() })).and_then(|l| l.effort);
    let out = LaunchConfig { model, effort, mode: None };
    Ok((!out.is_empty()).then_some(out))
}
/// 課：オブジェクトで、id と置く事業が空でないものだけ残す（同じ id は、最初のものだけ）
fn lenient_units<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Unit>, D::Error> {
    let list: Vec<Unit> = lenient_vec(d)?;
    let mut seen = std::collections::HashSet::new();
    Ok(list.into_iter().filter(|u| !u.id.is_empty() && !u.business_id.is_empty() && seen.insert(u.id.clone())).collect())
}
/// V10：部門 → 部門長のセッション id。知らない部門・文字でない値・空は捨てる
fn lenient_org_heads<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, String>, D::Error> {
    let v = Value::deserialize(d)?;
    let Value::Object(map) = v else { return Ok(BTreeMap::new()) };
    Ok(map
        .into_iter()
        .filter(|(k, _)| ORG_DEPTS.contains(&k.as_str()))
        .filter_map(|(k, x)| x.as_str().map(str::trim).filter(|s| !s.is_empty()).map(|s| (k, s.to_string())))
        .collect())
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Data {
    #[serde(default, deserialize_with = "lenient")]
    pub settings: Settings,
    #[serde(default, deserialize_with = "lenient")]
    pub ui: Map<String, Value>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub sessions: Vec<Session>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub businesses: Vec<Business>,
    #[serde(default, deserialize_with = "lenient_claims")]
    pub claims: Vec<Value>,
    #[serde(default, deserialize_with = "lenient_profiles")]
    pub profiles: Vec<Value>,
    #[serde(default, deserialize_with = "lenient")]
    pub claude_pending: Vec<Value>,
    /// 経営：人が画面で承認した行の記録（V8 と同じ形）
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "lenient_company_ledger")]
    pub company_ledger: Vec<CompanyLedgerEntry>,
    /// 決裁箱の番号と、社長が付けた印（inbox.rs）
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "lenient_decision_rows")]
    pub decision_rows: Vec<DecisionRow>,
    /// 決裁箱の番号（最後に使った番号。全事業で 1 つの連番）
    #[serde(default, skip_serializing_if = "is_zero_u64", deserialize_with = "lenient")]
    pub decision_seq: u64,
    /// 経営：人が画面で保存・確認した目標のハッシュ（V8 と同じ形）
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", deserialize_with = "lenient_company_goals")]
    pub company_goals: BTreeMap<String, CompanyGoalRec>,
    /// 経営：目標を、全社の GOALS.md の「事業ごとの方針」の節にまとめた事業（事業の id → 記録。goals.rs）。人が画面で押した事業だけ
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", deserialize_with = "lenient_goals_merged")]
    pub goals_merged: BTreeMap<String, GoalsMerged>,
    /// 組織のルールのファイル（事業の id → Hub が書いたもの。orgfile.rs）。人が画面で「置く」を押した事業だけ
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", deserialize_with = "lenient_org_rule_files")]
    pub org_rule_files: BTreeMap<String, OrgRuleFile>,
    /// 経営：事業ごとの緊急停止（V8 と同じ形）
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", deserialize_with = "lenient_company_stops")]
    pub company_stops: BTreeMap<String, CompanyStopRec>,
    /// 経営：全体の緊急停止（V8 と同じ形）
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient_stop_opt")]
    pub company_global_stop: Option<CompanyStopRec>,
    /// 経営：課（部門の下の組織。#61）。人が画面で決める
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "lenient_units")]
    pub units: Vec<Unit>,
    /// 全社の組織（V10）：部門 → 部門長のセッション id。人が画面で決める（IPC の org:setHead。MCP は読むだけ）
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", deserialize_with = "lenient_org_heads")]
    pub org_heads: BTreeMap<String, String>,
    /// 台帳（V10。指示と報告。docs/v10-org.md §5）：開いているものと、閉じて 30 日以内のもの。承認の記録（companyLedger）とは別
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "lenient_orders")]
    pub orders: Vec<Order>,
    /// 台帳の番号（最後に使った番号）
    #[serde(default, skip_serializing_if = "is_zero_u64", deserialize_with = "lenient")]
    pub order_seq: u64,
    /// まだ Rust 版で扱っていない項目（mcpConnections・mcpSecrets など）も、消さずに残す
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    #[serde(default = "d_port", deserialize_with = "lenient_port")]
    pub mcp_port: u16,
    #[serde(default, deserialize_with = "lenient")]
    pub cdp: bool,
    #[serde(default = "d_cdp_port", deserialize_with = "lenient_cdp")]
    pub cdp_port: u16,
    #[serde(default, deserialize_with = "lenient_strings")]
    pub claude_args: Vec<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub org_rules: String,
    #[serde(default, deserialize_with = "lenient")]
    pub token: String,
    #[serde(default, deserialize_with = "lenient")]
    pub mcp_override: bool,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub inherited_from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub secrets_reset: Option<Vec<String>>,
    /// false のときだけ、自己紹介を渡さない
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub identity: Option<bool>,
    /// false のときだけ、共同作業の約束を付けない
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub coordination: Option<bool>,
    /// false のときだけ、エージェントからのキー入力を止める
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub agent_keys: Option<bool>,
    /// 休ませる：この分数、動きの無い claude の会話を止める（0・無し＝しない）。人が画面で決める
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub sleep_idle_min: Option<u32>,
    /// 省メモリの設定（claude のメモリの返し方）を、Hub が起動する claude に渡す。人が画面で決める
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub low_memory: Option<bool>,
    /// 会話の記録を残すか（false のときだけ残さない。既定は残す）。人が画面で決める
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub chat_log: Option<bool>,
    /// 経営：全体・戦略の事業の id。人が画面で決める
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub hq_business: String,
    /// 経営：ルール 2（#461 PR 5）のニュースの案を作る事業の id。人が画面で決める（IPC の org:setNews。MCP は読むだけ）
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub news_business: String,
    /// 経営：AI が動かせる数の枠と、全体・戦略部門が依頼を送れる事業（#62）。人が画面で決める（MCP は読むだけ）
    #[serde(default, skip_serializing_if = "AgentLimits::is_empty", deserialize_with = "lenient")]
    pub agent_limits: AgentLimits,
    /// V10：課長が課員に選べるモデル・effort と、課員の上限。人が画面で決める（IPC の org:setAgentLaunch。MCP は読むだけ）
    #[serde(default, skip_serializing_if = "AgentLaunch::is_empty", deserialize_with = "lenient_agent_launch")]
    pub agent_launch: AgentLaunch,
    /// V10：台帳の「止まっている」とみなす時間（分）。人が画面で決める（IPC の org:setStall）
    #[serde(default, skip_serializing_if = "OrgStall::is_empty", deserialize_with = "lenient")]
    pub org_stall: OrgStall,
    /// V10：工程の決まり（開発の仕事は、いつもセキュリティを通すか）。人が画面で決める（IPC の org:setStall）
    #[serde(default, skip_serializing_if = "OrgFlow::is_empty", deserialize_with = "lenient")]
    pub org_flow: OrgFlow,
    /// 会話での承認の「入」（無ければ「切」）
    #[serde(default, skip_serializing_if = "ChatApprove::is_off", deserialize_with = "lenient")]
    pub chat_approve: ChatApprove,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// 課長が課員に選べるモデルの既定（画面の選択肢のすべて。docs/v10-org.md §2.1）
pub const AGENT_MODELS_DEFAULT: &[&str] = &["opus", "sonnet", "haiku", "fable"];
/// 課長が課員に選べる effort の既定（max は、持ち主が足したときだけ）
pub const AGENT_EFFORTS_DEFAULT: &[&str] = &["low", "medium", "high", "xhigh"];
/// 課員の上限の既定
pub const MEMBERS_PER_UNIT_DEFAULT: u32 = 4;
/// モデルの名前の形（起動の引数に渡すため。英数字・.・-・_）
pub fn model_name_ok(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty() && b.len() <= 64 && b[0].is_ascii_alphanumeric() && b.iter().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
}

/// V10：課長が課員に選べるモデル・effort と、課員の上限（docs/v10-org.md §2.1）。
/// 無い（古いデータ）ときは既定。並びでない壊れた値は「空」（選べない。安全な側）として読み、読めない要素だけ捨てる。知らない項目は残す
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentLaunch {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient_model_list")]
    pub models: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient_effort_list")]
    pub efforts: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient_members_per_unit")]
    pub members_per_unit: Option<u32>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
impl AgentLaunch {
    pub fn is_empty(&self) -> bool {
        self.models.is_none() && self.efforts.is_none() && self.members_per_unit.is_none() && self.extra.is_empty()
    }
    pub fn models_eff(&self) -> Vec<String> {
        self.models.clone().unwrap_or_else(|| AGENT_MODELS_DEFAULT.iter().map(|s| s.to_string()).collect())
    }
    pub fn efforts_eff(&self) -> Vec<String> {
        self.efforts.clone().unwrap_or_else(|| AGENT_EFFORTS_DEFAULT.iter().map(|s| s.to_string()).collect())
    }
    pub fn members_eff(&self) -> u32 {
        self.members_per_unit.unwrap_or(MEMBERS_PER_UNIT_DEFAULT)
    }
}
/// 一覧の全体が壊れている（オブジェクトでない）ときは、選べない（空）として読む（安全な側）
fn lenient_agent_launch<'de, D: Deserializer<'de>>(d: D) -> Result<AgentLaunch, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(match v {
        Value::Null => AgentLaunch::default(),
        Value::Object(_) => serde_json::from_value(v).unwrap_or_default(),
        _ => AgentLaunch { models: Some(Vec::new()), efforts: Some(Vec::new()), ..Default::default() },
    })
}
fn lenient_model_list<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<String>>, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(match v {
        Value::Null => None,
        Value::Array(a) => {
            let mut out: Vec<String> = Vec::new();
            for s in a.iter().filter_map(|x| x.as_str()).map(str::trim).filter(|s| model_name_ok(s)) {
                if !out.iter().any(|o| o == s) {
                    out.push(s.to_string());
                }
            }
            Some(out)
        }
        _ => Some(Vec::new()),
    })
}
fn lenient_effort_list<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<String>>, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(match v {
        Value::Null => None,
        // 決まった順（low → max）・重なりなし・知らない値は捨てる
        Value::Array(a) => {
            let given: Vec<&str> = a.iter().filter_map(|x| x.as_str()).map(str::trim).collect();
            Some(crate::hub::LAUNCH_EFFORTS.iter().filter(|k| given.contains(k)).map(|k| k.to_string()).collect())
        }
        _ => Some(Vec::new()),
    })
}
fn lenient_members_per_unit<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(limit_value(&v).filter(|n| (1..=20).contains(n)))
}

/// V10：台帳の「止まっている」とみなす時間（分）。読めない値は既定に戻る
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OrgStall {
    /// 依頼のまま（受けていない）
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient_minutes")]
    pub requested: Option<u32>,
    /// 着手のまま（長い作業）
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient_minutes")]
    pub started: Option<u32>,
    /// 報告のまま（確認待ち）
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient_minutes")]
    pub reported: Option<u32>,
    /// 通過のあと、次の工程への引き継ぎが無いまま（工程の待ち）
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient_minutes")]
    pub gate: Option<u32>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
impl OrgStall {
    pub fn is_empty(&self) -> bool {
        self.requested.is_none() && self.started.is_none() && self.reported.is_none() && self.gate.is_none() && self.extra.is_empty()
    }
    /// （受けていない・長い作業・確認待ち・工程の待ち）の分
    pub fn eff(&self) -> (u32, u32, u32, u32) {
        (self.requested.unwrap_or(30), self.started.unwrap_or(180), self.reported.unwrap_or(60), self.gate.unwrap_or(180))
    }
}
fn lenient_minutes<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(limit_value(&v).filter(|n| (1..=7 * 24 * 60).contains(n)))
}

/// V10：工程の決まり
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OrgFlow {
    /// 開発の仕事は、いつもセキュリティを通す（既定は偽。真偽でない値は偽）
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient_opt_bool")]
    pub security_always: Option<bool>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
impl OrgFlow {
    pub fn is_empty(&self) -> bool {
        self.security_always.is_none() && self.extra.is_empty()
    }
}

/// V10：台帳の 1 件（docs/v10-org.md §5.2）。AI が書ける Hub のデータ（不変条件 18）。指示の本文は hub.json に残さない
/// （指示書として事業の company/tasks/<番号>_TASK.md と、Hub の控え org/tasks/<番号>.md に書き、台帳には相対のパスと指紋だけを残す。tasks.rs）
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Order {
    #[serde(default, deserialize_with = "lenient")]
    pub id: u64,
    /// root（社長 → 部門長）・child（直属の上 → 下）・handoff（前の工程の部門長 → 次の工程の部門長）
    #[serde(default, deserialize_with = "lenient")]
    pub kind: String,
    #[serde(default, deserialize_with = "lenient")]
    pub root: u64,
    #[serde(default, skip_serializing_if = "is_zero_u64", deserialize_with = "lenient")]
    pub parent: u64,
    /// 担当の事業
    #[serde(default, deserialize_with = "lenient")]
    pub business: String,
    #[serde(default, deserialize_with = "lenient")]
    pub from: String,
    /// 出したときの役の写し（表示用）と、役の印（渡す直前の見直しに使う）
    #[serde(default, deserialize_with = "lenient")]
    pub from_role: String,
    #[serde(default, deserialize_with = "lenient")]
    pub from_key: String,
    #[serde(default, deserialize_with = "lenient")]
    pub to: String,
    #[serde(default, deserialize_with = "lenient")]
    pub to_role: String,
    #[serde(default, deserialize_with = "lenient")]
    pub to_key: String,
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub unit: String,
    #[serde(default, deserialize_with = "lenient")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub done_when: String,
    /// requested（依頼）・started（着手）・reported（報告）・returned（差し戻し）・review（社長の確認。根だけ）・done（完了）・canceled（取り消し）
    #[serde(default, deserialize_with = "lenient")]
    pub state: String,
    /// 根だけ：通す工程（部門。最初は受け手の部門）
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "lenient_strings")]
    pub gates: Vec<String>,
    /// 根：いまの工程（部門・review）。子・引き継ぎ：作ったときの工程
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub gate: String,
    /// 報告の結果（done・partial・failed）
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub result: String,
    #[serde(default, skip_serializing_if = "is_zero", deserialize_with = "lenient_limit")]
    pub returns: u32,
    /// 結びつけた、タスクの一覧（TASK.md）の行（データ。欄の名前は前のまま）
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub backlog: String,
    /// 根だけ：ルール 2 の印（release＝新しい版・business＝新しい事業・空）。付けるのは、根を出す社長と、持ち主（画面）
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub news: String,
    /// 根だけ：ルール 2 で Hub が作った指示の番号（作ったら、2 度は作らない）と、作れなかった理由（決裁箱に出す。作り直さない）
    #[serde(default, skip_serializing_if = "is_zero_u64", deserialize_with = "lenient")]
    pub news_order: u64,
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub news_error: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "lenient_vec")]
    pub history: Vec<OrderEvent>,
    /// 止まっている印（Hub の見回りが付ける。理由の種類）と、付けた時刻
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub stall: String,
    #[serde(default, skip_serializing_if = "is_zero_i64", deserialize_with = "lenient_ms")]
    pub stall_since: i64,
    #[serde(default, deserialize_with = "lenient_ms")]
    pub created_at: i64,
    #[serde(default, deserialize_with = "lenient_ms")]
    pub updated_at: i64,
    /// 段階（state）が、最後に変わった時刻（止まりの印に使う）
    #[serde(default, deserialize_with = "lenient_ms")]
    pub state_at: i64,
    /// 根だけ：いまの工程が始まった時刻（最初の工程は着手、2 つ目からと社長の確認は、前の工程の通過）。ルール 3 の「工程が始まったあとの日報」に使う。
    /// 前の版で記録した根には無い（0。そのときは history から取る）
    #[serde(default, skip_serializing_if = "is_zero_i64", deserialize_with = "lenient_ms")]
    pub gate_at: i64,
    /// 指示書（tasks.rs）：事業の作業フォルダからの相対のパス（company\tasks\<番号>_TASK.md）と、いまの中身の指紋（sha256）。本文は hub.json に入れない（Hub の控えは org/tasks/<番号>.md）
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub task_path: String,
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub task_sha: String,
    /// 指示書の頭（「## 結果」の行まで）のバイト数。結果の欄は、台帳から、そのつど作り直す
    #[serde(default, skip_serializing_if = "is_zero_u64", deserialize_with = "lenient")]
    pub task_head_len: u64,
    /// 指示書の頭の指紋（sha256）。頭は作ったあと変わらないので、Hub の控え（無ければ事業の指示書）の頭は、これと照らす（結果の欄は信じず、台帳から作り直す）
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub task_head_sha: String,
    /// 事業の指示書に、Hub が最後に書けた中身の指紋。書けなかったあいだ（ほかのプログラムが開いている など）の前の版を、書き換えと数えないため
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub task_file_sha: String,
    /// 受けた人が order_list で指示書を読んだ時刻と、そのときの指紋（ルール 1。着手は、いまの指紋を読んだ記録があるときだけ）
    #[serde(default, skip_serializing_if = "is_zero_i64", deserialize_with = "lenient_ms")]
    pub task_read_at: i64,
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub task_read_sha: String,
    /// 指示書が書き換えられているのを、見回りが最後に見つけた時刻（止まりの印「指示書が変わった」）と、.changed- へ移した数（5 つまで）
    #[serde(default, skip_serializing_if = "is_zero_i64", deserialize_with = "lenient_ms")]
    pub task_changed_at: i64,
    #[serde(default, skip_serializing_if = "is_zero", deserialize_with = "lenient_limit")]
    pub task_moved: u32,
    /// 最後の報告の文（AI の文。2000 字まで。指示書の結果の欄に入れる）
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub report_text: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
/// 台帳の履歴の 1 行（いつ・だれが・何を・短いメモ）
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct OrderEvent {
    #[serde(default, deserialize_with = "lenient_ms")]
    pub at: i64,
    #[serde(default, deserialize_with = "lenient")]
    pub who: String,
    #[serde(default, deserialize_with = "lenient")]
    pub what: String,
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub note: String,
}
/// 台帳：番号が 0・同じ番号のものは捨てる（最初のものだけ）
fn lenient_orders<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Order>, D::Error> {
    let list: Vec<Order> = lenient_vec(d)?;
    let mut seen = std::collections::HashSet::new();
    Ok(list.into_iter().filter(|o| o.id > 0 && seen.insert(o.id)).collect())
}
fn is_zero_u64(n: &u64) -> bool {
    *n == 0
}
fn is_zero_i64(n: &i64) -> bool {
    *n == 0
}

/// AI が動かせる数の枠（#62）。0・無し＝枠なし。古い hub.json（この項目が無いもの）は、枠なしとして読む。
/// 読めない値は、その値だけ捨てる（数：枠なし。事業ごとの値：既定の値に戻る）。知らない項目は extra に残す。
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentLimits {
    /// 事業ごとの枠の既定（その事業で動いている Claude Code が、この数に達していたら、AI からの起動・再開を断る）
    #[serde(default, skip_serializing_if = "is_zero", deserialize_with = "lenient_limit")]
    pub per_business: u32,
    /// 事業ごとの値（事業の id → 枠。0 は、その事業だけ枠なし）。無い事業は per_business
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", deserialize_with = "lenient_limit_map")]
    pub by_business: BTreeMap<String, u32>,
    /// 全事業で動いている Claude Code の枠
    #[serde(default, skip_serializing_if = "is_zero", deserialize_with = "lenient_limit")]
    pub total: u32,
    /// 全体・戦略部門と秘書が、全事業に依頼を送れるか（画面の「全事業に送れる」のスイッチ）。
    /// 無い（古いデータ）ときは、hqTargets が空・無しなら全事業として読む。真偽でない値は false（安全な側）
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient_opt_bool")]
    pub hq_all: Option<bool>,
    /// 全体・戦略部門と秘書が、依頼（session_send など）を送れる事業の id の並び（hq_all が切のとき）。
    /// 元の値のまま持つ（hub.json を手で壊したときも、人が画面で保存するまで書き換えない）。壊れていれば、どこにも送れない（hq_scope）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hq_targets: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
/// 全体・戦略部門と秘書が、依頼を送れる範囲
#[derive(Clone, Debug, PartialEq)]
pub enum HqScope {
    /// 全事業
    All,
    /// この事業と、全体・戦略の事業だけ（空なら、全体・戦略の事業だけ）
    Only(Vec<String>),
}
impl AgentLimits {
    pub fn is_empty(&self) -> bool {
        self.per_business == 0 && self.by_business.is_empty() && self.total == 0 && self.hq_all.is_none() && self.hq_targets.is_none() && self.extra.is_empty()
    }
    /// 数の枠を使っているか（事業ごと・全体のどれか）。使っていなければ、これまでどおり（AI が作った事業も、ふつうの事業と同じ）
    pub fn in_use(&self) -> bool {
        self.per_business > 0 || self.total > 0 || self.by_business.values().any(|v| *v > 0)
    }
    /// その事業の枠（0＝枠なし）
    pub fn limit_for(&self, business_id: &str) -> u32 {
        self.by_business.get(business_id).copied().unwrap_or(self.per_business)
    }
    /// hqTargets の id（読めるときだけ。壊れていれば None）
    pub fn hq_target_ids(&self) -> Option<Vec<String>> {
        match &self.hq_targets {
            None => Some(Vec::new()),
            Some(Value::Array(a)) => a
                .iter()
                .map(|x| x.as_str().map(|s| s.trim().to_string()))
                .collect::<Option<Vec<String>>>()
                .map(|v| v.into_iter().filter(|s| !s.is_empty()).collect()),
            Some(_) => None,
        }
    }
    /// 全体・戦略部門と秘書が、依頼を送れる範囲。
    /// スイッチ（hqAll）が入っていれば全事業。古いデータ（hqAll が無い）で、hqTargets が空・無しなら全事業（これまでと同じ）。
    /// hqTargets が壊れている（並びでない・文字でない要素がある）ときは、どこにも送れない（安全な側）
    pub fn hq_scope(&self) -> HqScope {
        if self.hq_all == Some(true) {
            return HqScope::All;
        }
        match self.hq_target_ids() {
            None => HqScope::Only(Vec::new()),
            Some(v) if v.is_empty() && self.hq_all.is_none() && !matches!(self.hq_targets, Some(Value::Array(ref a)) if !a.is_empty()) => HqScope::All,
            Some(v) => HqScope::Only(v),
        }
    }
}
/// 真偽：無い・null は None。真偽でない値は Some(false)（安全な側）
fn lenient_opt_bool<'de, D: Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(match v {
        Value::Null => None,
        Value::Bool(b) => Some(b),
        _ => Some(false),
    })
}
fn is_zero(n: &u32) -> bool {
    *n == 0
}
/// 枠の数：0 以上の整数（小数は切り捨て・数字だけの文字も読む）。それ以外（負の数・文字・真偽など）は None
pub fn limit_value(v: &Value) -> Option<u32> {
    match v {
        Value::Number(n) => n
            .as_u64()
            .or_else(|| n.as_f64().filter(|f| f.is_finite() && *f >= 0.0).map(|f| f.floor() as u64))
            .map(|x| x.min(u32::MAX as u64) as u32),
        Value::String(s) => s.trim().parse::<u32>().ok(),
        _ => None,
    }
}
fn lenient_limit<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(limit_value(&v).unwrap_or(0))
}
fn lenient_limit_map<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, u32>, D::Error> {
    let v = Value::deserialize(d)?;
    let Value::Object(map) = v else { return Ok(BTreeMap::new()) };
    Ok(map.into_iter().filter(|(k, _)| !k.trim().is_empty()).filter_map(|(k, x)| limit_value(&x).map(|n| (k, n))).collect())
}
fn lenient_port<'de, D: Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(v.as_u64().and_then(|n| u16::try_from(n).ok()).unwrap_or_else(d_port))
}
fn lenient_cdp<'de, D: Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(v.as_u64().and_then(|n| u16::try_from(n).ok()).unwrap_or_else(d_cdp_port))
}
impl Default for Settings {
    fn default() -> Self {
        serde_json::from_value(Value::Object(Map::new())).expect("既定の設定")
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct InboxItem {
    #[serde(default)]
    pub at: i64,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// V10 で預かった連絡の印。印の無いもの（前の版で預かったもの）は、部門の見出しを外して渡す（docs/v10-org.md §2.7）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tag_v10: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub id: String,
    #[serde(default, deserialize_with = "lenient")]
    pub business_id: String,
    #[serde(default = "d_kind", deserialize_with = "lenient_kind")]
    pub kind: String,
    #[serde(default, deserialize_with = "lenient")]
    pub name: String,
    #[serde(default, deserialize_with = "lenient")]
    pub cwd: String,
    #[serde(default, deserialize_with = "lenient")]
    pub command: Option<String>,
    #[serde(default, deserialize_with = "lenient_strings")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub role: Option<String>,
    /// 経営：部門（hq／lead／secretary／dev／qa／security／marketing）
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub dept: String,
    /// 経営：部門を付けた人（human／agent）
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub dept_by: String,
    /// 経営：入っている課の id（空なら課なし）。人が画面で決める（#61）
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "lenient")]
    pub unit: String,
    /// 起動の設定（モデル・effort・mode）。人が画面で決める
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient_launch_opt")]
    pub launch: Option<LaunchConfig>,
    #[serde(default, deserialize_with = "lenient")]
    pub note: String,
    #[serde(default, deserialize_with = "lenient")]
    pub archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub adopted: Option<bool>,
    #[serde(default, deserialize_with = "lenient_ms")]
    pub created_at: i64,
    #[serde(default, deserialize_with = "lenient_ms")]
    pub last_active_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub inbox: Option<Vec<InboxItem>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_exit: Option<Value>,
    /// まだ扱っていない項目（mcp など）も残す
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
fn lenient_ms<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).unwrap_or(0))
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Dir {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub path: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Business {
    pub id: String,
    #[serde(default, deserialize_with = "lenient")]
    pub name: String,
    #[serde(default, deserialize_with = "lenient")]
    pub color: String,
    #[serde(default, deserialize_with = "lenient")]
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "lenient_dirs")]
    pub dirs: Vec<Dir>,
    #[serde(default, skip_serializing_if = "is_false", deserialize_with = "lenient")]
    pub archived: bool,
    #[serde(default, deserialize_with = "lenient")]
    pub note: String,
    #[serde(default, deserialize_with = "lenient_objects")]
    pub links: Vec<Value>,
    #[serde(default, deserialize_with = "lenient_objects")]
    pub presets: Vec<Value>,
    /// 経営：部門ごとの起動の設定の既定。人が画面で決める
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", deserialize_with = "lenient_dept_launch")]
    pub dept_launch: BTreeMap<String, LaunchConfig>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
fn is_false(b: &bool) -> bool {
    !*b
}

pub struct Store {
    pub file: PathBuf,
    pub data: Mutex<Data>,
    dirty: Mutex<bool>,
    cv: Condvar,
    /// 保存は 1 つずつ（保存の係と、終わるときの保存が重ならないように）
    save_lock: Mutex<()>,
}

/// 読んだときの様子（画面に知らせるため）
#[derive(Default, Debug)]
pub struct OpenInfo {
    /// 新しく始めた（ファイルが無い・読めない）
    pub fresh: bool,
    /// 読めなかったファイルを残した場所
    pub broken: Option<PathBuf>,
    /// 読めない値があったので、元のファイルを残した場所（読めた分で続ける）
    pub repaired: Option<PathBuf>,
}

/// Node の JSON.stringify は、片方だけの代理（例：\ud83d。名前などを絵文字の途中で切ったとき）を、そのまま書く。
/// serde_json は読めないので、読む前に U+FFFD（置き換えの文字）に直す。文字列の中の \u の並びだけを見る。
pub fn fix_lone_surrogates(raw: &str) -> String {
    let b = raw.as_bytes();
    let hex4 = |i: usize| -> Option<u32> {
        let s = raw.get(i..i + 4)?;
        if s.chars().all(|c| c.is_ascii_hexdigit()) {
            u32::from_str_radix(s, 16).ok()
        } else {
            None
        }
    };
    let mut out = String::with_capacity(raw.len());
    let (mut i, mut last, mut in_str) = (0usize, 0usize, false);
    while i < b.len() {
        let c = b[i];
        if !in_str {
            if c == b'"' {
                in_str = true;
            }
            i += 1;
            continue;
        }
        match c {
            b'"' => {
                in_str = false;
                i += 1;
            }
            b'\\' if b.get(i + 1) == Some(&b'u') => {
                let Some(u) = hex4(i + 2) else {
                    i += 2;
                    continue;
                };
                let high = (0xD800..=0xDBFF).contains(&u);
                let low = (0xDC00..=0xDFFF).contains(&u);
                if high {
                    let pair = b.get(i + 6) == Some(&b'\\') && b.get(i + 7) == Some(&b'u') && hex4(i + 8).map(|v| (0xDC00..=0xDFFF).contains(&v)).unwrap_or(false);
                    if pair {
                        i += 12;
                        continue;
                    }
                }
                if high || low {
                    out.push_str(&raw[last..i]);
                    out.push_str("\\ufffd");
                    i += 6;
                    last = i;
                } else {
                    i += 6;
                }
            }
            b'\\' => i += 2,
            _ => i += 1,
        }
    }
    out.push_str(&raw[last.min(raw.len())..]);
    out
}

/// hub.json の中身を読む（BOM・片方だけの代理を直してから）。読めた値と、元の形（失った値を見つけるため）を返す。
pub fn parse_data(raw: &str) -> Result<(Data, Value)> {
    let fixed = fix_lone_surrogates(raw.trim_start_matches('\u{feff}'));
    let orig: Value = serde_json::from_str(&fixed)?;
    if !orig.is_object() {
        bail!("データの形が違います");
    }
    let data: Data = serde_json::from_value(orig.clone())?;
    Ok((data, orig))
}

/// 元のデータ（a）の値が、読んだあとの形（b）で失われたか。空の値（null・false・""・[]・{}）が省かれたのは、失ったとみなさない。
fn lost(a: &Value, b: &Value) -> bool {
    let empty = |v: &Value| match v {
        Value::Null => true,
        Value::Bool(x) => !*x,
        Value::String(s) => s.is_empty(),
        Value::Array(x) => x.is_empty(),
        Value::Object(x) => x.is_empty(),
        _ => false,
    };
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => x.iter().any(|(k, v)| match y.get(k) {
            None => !empty(v),
            Some(w) => lost(v, w),
        }),
        (Value::Array(x), Value::Array(y)) => x.len() != y.len() || x.iter().zip(y).any(|(v, w)| lost(v, w)),
        (Value::Number(x), Value::Number(y)) => x.as_f64() != y.as_f64(),
        (v, Value::Null) => !empty(v),
        _ => a != b,
    }
}

/// 見本の事業の作業フォルダを置く場所（ホームフォルダそのものは、作業フォルダにしない）
pub fn default_work_root() -> PathBuf {
    home_dir().join("BuildersLoopHub")
}

impl Store {
    /// データを読む。新しく始めてよいのは「ファイルが無い」ときだけ（ロック中などに新規扱いにすると、既存のデータを上書きしてしまう）。
    pub fn open(file: PathBuf, work_root: Option<PathBuf>) -> Result<(Arc<Store>, OpenInfo)> {
        let mut info = OpenInfo::default();
        let defaults: Data = serde_json::from_str(DEFAULTS)?;
        let raw = match std::fs::read_to_string(&file) {
            Ok(s) => Some(s),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                return Err(anyhow!(
                    "データ（{}）を読めませんでした（{}）。ほかのプログラムが使っていないか確かめて、開き直してください。",
                    file.display(),
                    e
                ))
            }
        };
        let mut data: Option<Data> = None;
        if let Some(raw) = raw {
            match parse_data(&raw) {
                Ok((d, orig)) => {
                    // 読めない値（型の違う値など）があって、読んだ形で失われるなら、上書きする前に、元のファイルを残す
                    let now = serde_json::to_value(&d).unwrap_or(Value::Null);
                    if lost(&orig, &now) {
                        let bak = PathBuf::from(format!("{}.bak-{}", file.display(), chrono_like_stamp()));
                        if std::fs::copy(&file, &bak).is_ok() {
                            info.repaired = Some(bak);
                        }
                    }
                    data = Some(d);
                }
                Err(_) => {
                    // 読めない（手で直して書き間違えた等）：上書きする前に、元のファイルを残す
                    let broken = PathBuf::from(format!("{}.broken-{}", file.display(), chrono_like_stamp()));
                    if std::fs::rename(&file, &broken).is_ok() {
                        info.broken = Some(broken);
                    }
                }
            }
        }
        let fresh = data.is_none();
        info.fresh = fresh;
        let mut data = data.unwrap_or_else(|| defaults.clone());
        // 足りない設定・画面の状態は、既定で埋める（既存の値が優先）
        let mut ui = defaults.ui.clone();
        for (k, v) in std::mem::take(&mut data.ui) {
            ui.insert(k, v);
        }
        data.ui = ui;
        if data.businesses.is_empty() {
            data.businesses = defaults.businesses.clone();
        }
        // 作業フォルダが空の事業（既定の見本）は、専用のフォルダを作って使う
        let root = work_root.unwrap_or_else(default_work_root);
        for b in data.businesses.iter_mut() {
            if !b.cwd.is_empty() {
                continue;
            }
            let id: String = (if b.id.is_empty() { "general" } else { &b.id })
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
                .collect();
            let dir = root.join(id);
            let _ = std::fs::create_dir_all(&dir);
            b.cwd = dir.to_string_lossy().to_string();
        }
        let cur = data.ui.get("currentBusiness").and_then(|v| v.as_str()).unwrap_or("").to_string();
        if !data.businesses.iter().any(|b| b.id == cur) {
            let first = data.businesses.iter().find(|b| !b.archived).or(data.businesses.first()).map(|b| b.id.clone()).unwrap_or_default();
            data.ui.insert("currentBusiness".into(), Value::String(first));
        }
        if !data.ui.get("open").map(|v| v.is_array()).unwrap_or(false) {
            data.ui.insert("open".into(), Value::Array(vec![]));
        }
        if data.settings.token.is_empty() {
            data.settings.token = random_hex(24);
        }
        let store = Arc::new(Store { file, data: Mutex::new(data), dirty: Mutex::new(false), cv: Condvar::new(), save_lock: Mutex::new(()) });
        if fresh {
            store.save_now()?;
        }
        // 保存の係（まとめて書く）
        let weak = Arc::downgrade(&store);
        std::thread::Builder::new()
            .name("store-saver".into())
            .spawn(move || loop {
                let Some(s) = weak.upgrade() else { return };
                {
                    let mut d = s.dirty.lock();
                    if !*d {
                        s.cv.wait_for(&mut d, Duration::from_secs(5));
                    }
                    if !*d {
                        continue;
                    }
                }
                std::thread::sleep(Duration::from_millis(300));
                *s.dirty.lock() = false;
                if let Err(e) = s.save_now() {
                    eprintln!("[store] 保存できません：{e}");
                }
            })?;
        Ok((store, info))
    }

    /// 保存を頼む（300ms にまとめて書く）
    pub fn save(&self) {
        *self.dirty.lock() = true;
        self.cv.notify_one();
    }

    /// いますぐ書く（一時ファイル → 置き換え）
    pub fn save_now(&self) -> Result<()> {
        // 保存は 1 つずつ。一時ファイルの名前も毎回変える（重なっても、ほかの保存の途中のファイルを使わない）
        let _g = self.save_lock.lock();
        let text = {
            let d = self.data.lock();
            serde_json::to_string_pretty(&*d)?
        };
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = PathBuf::from(format!("{}.{}.tmp", self.file.display(), random_hex(4)));
        std::fs::write(&tmp, text.as_bytes())?;
        if let Err(e) = std::fs::rename(&tmp, &self.file) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.into());
        }
        Ok(())
    }

    /// データのフォルダ（hub.json のあるところ）
    pub fn dir(&self) -> PathBuf {
        self.file.parent().map(Path::to_path_buf).unwrap_or_default()
    }
}

/// 「2026-11-27T01-02-03-456Z」の形（壊れたファイルの控えの名前。JS 版と同じ形）
/// 控えの名前に使う時刻（JS 版と同じ形）
pub fn stamp() -> String {
    chrono_like_stamp()
}
fn chrono_like_stamp() -> String {
    let ms = now_ms();
    let secs = ms.div_euclid(1000);
    let (y, mo, d) = civil_from_days(secs.div_euclid(86400));
    let rem = secs.rem_euclid(86400);
    format!("{y:04}-{mo:02}-{d:02}T{:02}-{:02}-{:02}-{:03}Z", rem / 3600, (rem / 60) % 60, rem % 60, ms.rem_euclid(1000))
}

/// 引き継げるか：起動のときと同じ読み方で、読めるか
fn readable_json(f: &Path) -> bool {
    std::fs::read_to_string(f).ok().map(|s| parse_data(&s).is_ok()).unwrap_or(false)
}

/// 版の引き継ぎ：新しい版（V<n>）を初めて起動したとき、どのデータ（hub.json）をコピーするか。
/// 直前の版から順に探し、読める hub.json がある、いちばん新しい版を使う。どれも無ければ、版のない旧版（buildersloop-hub）。
pub fn find_inherit_source(app_data: &Path, ver_n: u32) -> Option<(PathBuf, String)> {
    let base = "buildersloop-hub";
    let mut cands: Vec<(u32, PathBuf, String)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(app_data) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_lowercase();
            let Some(rest) = name.strip_prefix(&format!("{base}-v")) else { continue };
            let Ok(k) = rest.parse::<u32>() else { continue };
            if k < ver_n {
                cands.push((k, e.path().join("hub.json"), format!("V{k}")));
            }
        }
    }
    cands.sort_by(|a, b| b.0.cmp(&a.0));
    cands.push((0, app_data.join(base).join("hub.json"), base.to_string()));
    cands.into_iter().find(|c| c.1.exists() && readable_json(&c.1)).map(|c| (c.1, c.2))
}

/// 版の初回の起動：ポート（17890＋版の番号）と合言葉を作り直し、この版の MCP をセッションに渡す。
/// 引き継いだ場合、MCP の接続の秘密の値は消す（暗号化の鍵が違い、新しい版では復号できないため）。消した接続の名前を返す。
pub fn apply_first_run(data: &mut Data, ver_n: u32, inherited_from: &str) -> Vec<String> {
    data.settings.mcp_port = 17890 + ver_n as u16;
    data.settings.token = random_hex(24);
    data.settings.mcp_override = true;
    data.settings.inherited_from = Some(inherited_from.to_string());
    // 会話での承認は、版ごとに「切」から始める（入れるのは、人が画面で）
    data.settings.chat_approve = ChatApprove::default();
    let mut reset = Vec::new();
    if !inherited_from.is_empty() {
        if let Some(Value::Object(secrets)) = data.extra.get("mcpSecrets") {
            let conns = data.extra.get("mcpConnections").and_then(|v| v.as_array()).cloned().unwrap_or_default();
            for id in secrets.keys() {
                let name = conns
                    .iter()
                    .find(|c| c.get("id").and_then(|x| x.as_str()) == Some(id))
                    .and_then(|c| c.get("name").and_then(|x| x.as_str()))
                    .unwrap_or(id);
                reset.push(name.to_string());
            }
            data.extra.insert("mcpSecrets".into(), Value::Object(Map::new()));
        }
    }
    data.settings.secrets_reset = Some(reset.clone());
    reset
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("blh-rs-{name}-{}", random_hex(4)));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn reads_js_data_and_keeps_unknown_fields() {
        let d = tmpdir("store");
        let f = d.join("hub.json");
        std::fs::write(
            &f,
            r##"{"settings":{"mcpPort":17898,"token":"abc","orgRules":5,"future":1},"ui":{"open":["x"]},
            "sessions":[{"id":"s1","businessId":"b","kind":"claude","name":"n","cwd":"C:\\w","command":null,"args":[],"note":"","archived":false,"createdAt":1,"lastActiveAt":2,"mcp":["gh"]},{"bad":true}],
            "businesses":[{"id":"b","name":"B","color":"#fff","cwd":"C:\\w","links":[],"presets":[],"note":""}],
            "mcpConnections":[{"id":"gh","name":"GitHub"}],"mcpSecrets":{"gh":"zzz"}}"##,
        )
        .unwrap();
        let (s, info) = Store::open(f.clone(), Some(d.clone())).unwrap();
        assert!(!info.fresh);
        {
            let data = s.data.lock();
            assert_eq!(data.settings.mcp_port, 17898);
            assert_eq!(data.settings.org_rules, ""); // 文字でない値は、空にする（JS 版と同じ）
            assert_eq!(data.sessions.len(), 1);
            assert_eq!(data.sessions[0].extra.get("mcp").unwrap(), &serde_json::json!(["gh"]));
            assert!(data.extra.contains_key("mcpConnections"));
            assert_eq!(data.ui.get("cols").unwrap(), 2); // 既定で埋める
        }
        s.save_now().unwrap();
        let back: Value = serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
        assert_eq!(back["settings"]["future"], 1);
        assert_eq!(back["mcpSecrets"]["gh"], "zzz");
        let mut data = s.data.lock().clone();
        let reset = apply_first_run(&mut data, 9, "V8");
        assert_eq!(reset, vec!["GitHub".to_string()]);
        assert_eq!(data.settings.mcp_port, 17899);
    }

    #[test]
    fn lone_surrogates_from_node_are_read() {
        // Node が名前を絵文字の途中で切って書いた形（片方だけの代理）
        let raw = r#"{"sessions":[{"id":"s1","name":"あ\ud83d","note":"\\ud83d は文字のまま","cwd":"C:\\w"}],"x":"ok \ud83d\ude80 \udc00"}"#;
        let fixed = fix_lone_surrogates(raw);
        assert!(fixed.contains(r#""あ\ufffd""#));
        assert!(fixed.contains(r#"\\ud83d は文字のまま"#), "エスケープされた \\ は、そのまま");
        assert!(fixed.contains(r#"\ud83d\ude80"#), "そろった代理は、そのまま");
        assert!(fixed.contains(r#" \ufffd""#));
        let (d, _) = parse_data(raw).unwrap();
        assert_eq!(d.sessions[0].name, "あ\u{fffd}");
    }

    #[test]
    fn values_that_cannot_be_read_are_kept_in_a_backup() {
        let d = tmpdir("repair");
        let f = d.join("hub.json");
        std::fs::write(&f, r#"{"settings":{"claudeArgs":["--model",5],"orgRules":7},"sessions":[{"id":"a","kind":null,"args":[1,true]}],"businesses":[{"id":"b","name":"B","cwd":"C:\\w","archived":false,"dirs":[]}]}"#).unwrap();
        let (s, info) = Store::open(f.clone(), Some(d.clone())).unwrap();
        assert!(!info.fresh);
        let data = s.data.lock();
        assert_eq!(data.settings.claude_args, vec!["--model", "5"], "数は文字にして残す");
        assert_eq!(data.sessions[0].kind, "claude");
        assert_eq!(data.sessions[0].args, vec!["1", "true"]);
        // orgRules の 7 は読めない → 元のファイルを残す
        assert!(info.repaired.as_ref().map(|p| p.exists()).unwrap_or(false));
        // 空の値が省かれただけなら、残さない
        let f2 = d.join("hub2.json");
        std::fs::write(&f2, r#"{"settings":{"orgRules":""},"businesses":[{"id":"b","name":"B","cwd":"C:\\w","archived":false,"dirs":[]}]}"#).unwrap();
        let (_s2, info2) = Store::open(f2, Some(d.clone())).unwrap();
        assert!(info2.repaired.is_none());
    }

    #[test]
    fn saving_from_two_threads_never_breaks_the_file() {
        let d = tmpdir("race");
        let f = d.join("hub.json");
        let (s, _) = Store::open(f.clone(), Some(d.clone())).unwrap();
        let hs: Vec<_> = (0..2)
            .map(|_| {
                let s = s.clone();
                std::thread::spawn(move || {
                    for _ in 0..100 {
                        s.save_now().unwrap();
                    }
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        assert!(parse_data(&std::fs::read_to_string(&f).unwrap()).is_ok());
        let leftovers = std::fs::read_dir(&d).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".tmp")).count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn broken_file_is_kept_aside() {
        let d = tmpdir("broken");
        let f = d.join("hub.json");
        std::fs::write(&f, "{ not json").unwrap();
        let (_s, info) = Store::open(f.clone(), Some(d.clone())).unwrap();
        assert!(info.fresh && info.broken.is_some());
        let kept = std::fs::read_dir(&d).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("hub.json.broken-"));
        assert!(kept);
    }

    #[test]
    fn inherit_picks_newest_older_version() {
        let d = tmpdir("inherit");
        for v in ["buildersloop-hub-v7", "buildersloop-hub-v8", "buildersloop-hub-v10"] {
            std::fs::create_dir_all(d.join(v)).unwrap();
            std::fs::write(d.join(v).join("hub.json"), "{}").unwrap();
        }
        let (f, from) = find_inherit_source(&d, 9).unwrap();
        assert_eq!(from, "V8");
        assert!(f.ends_with("buildersloop-hub-v8\\hub.json") || f.ends_with("buildersloop-hub-v8/hub.json"));
    }

    #[test]
    fn civil_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20419), (2025, 11, 27));
    }

    #[test]
    fn company_fields_roundtrip_and_malformed_values_are_dropped() {
        let d = tmpdir("co-store");
        let f = d.join("hub.json");
        std::fs::write(
            &f,
            r##"{
              "settings": { "hqBusiness": "hq", "orgRules": "" },
              "businesses": [
                { "id": "hq", "name": "本社", "cwd": "C:\\w\\hq", "deptLaunch": { "hq": { "model": "opus", "effort": "high", "mode": "plan" }, "bad": 123 } },
                { "id": "a", "name": "A", "cwd": "C:\\w\\a", "deptLaunch": "broken" }
              ],
              "sessions": [
                { "id": "s1", "businessId": "hq", "kind": "claude", "name": "全体", "cwd": "C:\\w\\hq", "dept": "hq", "deptBy": "human", "launch": { "model": "sonnet", "mode": "plan" } },
                { "id": "s2", "businessId": "a", "kind": "claude", "name": "壊", "cwd": "C:\\w\\a", "dept": 5, "deptBy": null, "launch": "bad" }
              ],
              "companyLedger": [
                { "business": "a", "key": "k1", "action": "approved", "at": 1000 },
                null,
                { "business": "a", "key": 123 }
              ],
              "companyGoals": {
                "a": { "hash": "abc", "at": 2000 },
                "bad": "nope"
              },
              "companyStops": {
                "a": { "at": 3000 },
                "bad": "nope"
              },
              "companyGlobalStop": { "at": 4000 }
            }"##,
        )
        .unwrap();
        let (s, info) = Store::open(f.clone(), Some(d.clone())).unwrap();
        assert!(!info.fresh && info.broken.is_none());
        assert!(info.repaired.is_some(), "形の違う項目があったので控えを残す");
        {
            let data = s.data.lock();
            assert_eq!(data.settings.hq_business, "hq");
            assert_eq!(data.businesses[0].dept_launch.get("hq").and_then(|l| l.model.as_deref()), Some("opus"));
            assert!(!data.businesses[0].dept_launch.contains_key("bad"));
            assert!(data.businesses[1].dept_launch.is_empty());
            assert_eq!(data.sessions[0].dept, "hq");
            assert_eq!(data.sessions[0].dept_by, "human");
            assert_eq!(data.sessions[0].launch.as_ref().and_then(|l| l.mode.as_deref()), Some("plan"));
            assert_eq!(data.sessions[1].dept, "");
            assert!(data.sessions[1].launch.is_none());
            assert_eq!(data.company_ledger.len(), 1);
            assert_eq!(data.company_ledger[0].key, "k1");
            assert_eq!(data.company_goals.len(), 1);
            assert_eq!(data.company_goals["a"].hash, "abc");
            assert_eq!(data.company_stops.len(), 1);
            assert_eq!(data.company_stops["a"].at, 3000);
            assert_eq!(data.company_global_stop.as_ref().map(|x| x.at), Some(4000));
        }
        s.save_now().unwrap();
        let back: Value = serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
        assert_eq!(back["settings"]["hqBusiness"], "hq");
        assert_eq!(back["companyLedger"][0]["action"], "approved");
        assert_eq!(back["companyGoals"]["a"]["hash"], "abc");
        assert!(back.get("goalsMerged").is_none(), "まとめた事業が無ければ、書かない（前の版の hub.json と同じ形）");
        assert_eq!(back["companyStops"]["a"]["at"], 3000);
        assert_eq!(back["companyGlobalStop"]["at"], 4000);
        assert_eq!(back["sessions"][0]["dept"], "hq");
        assert_eq!(back["sessions"][0]["deptBy"], "human");
        assert_eq!(back["sessions"][0]["launch"]["model"], "sonnet");
        assert_eq!(back["businesses"][0]["deptLaunch"]["hq"]["mode"], "plan");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn units_roundtrip_old_data_without_units_and_unknown_fields_kept() {
        // 課の無い古い hub.json：読めて、書いても units・unit を足さない
        let (old, _) = parse_data(r#"{"sessions":[{"id":"s1","businessId":"b","dept":"dev"}],"businesses":[{"id":"b","name":"B","cwd":"C:\\w"}]}"#).unwrap();
        assert!(old.units.is_empty());
        assert_eq!(old.sessions[0].unit, "");
        let v = serde_json::to_value(&old).unwrap();
        assert!(v.get("units").is_none());
        assert!(v["sessions"][0].get("unit").is_none());
        // 課のある形：知らない項目（課の中・全体）は残す。id・事業の無いもの・同じ id・オブジェクトでないものは飛ばす
        let raw = r#"{
          "units": [
            { "id": "u1", "businessId": "b", "name": "開発1課", "scope": "画面", "checks": ["u1", "u2"], "shared": false, "future": 7 },
            { "id": "u2", "businessId": "hq", "name": "全社QA", "shared": true, "serves": ["b"] },
            { "id": "", "businessId": "b", "name": "空" },
            { "id": "u3", "name": "事業なし" },
            { "id": "u1", "businessId": "b", "name": "重なり" },
            "bad"
          ],
          "sessions": [{ "id": "s1", "businessId": "b", "dept": "dev", "unit": "u1" }],
          "businesses": [{ "id": "b", "name": "B", "cwd": "C:\\w" }],
          "somethingNew": { "x": 1 }
        }"#;
        let (data, _) = parse_data(raw).unwrap();
        assert_eq!(data.units.len(), 2);
        assert_eq!(data.units[0].name, "開発1課");
        assert_eq!(data.units[0].checks, vec!["u1", "u2"]);
        assert!(data.units[1].shared && data.units[1].serves == vec!["b"]);
        assert_eq!(data.sessions[0].unit, "u1");
        let back = serde_json::to_value(&data).unwrap();
        assert_eq!(back["units"][0]["future"], 7);
        assert_eq!(back["units"][0]["businessId"], "b");
        assert!(back["units"][0].get("shared").is_none(), "false は書かない");
        assert_eq!(back["units"][1]["serves"][0], "b");
        assert_eq!(back["sessions"][0]["unit"], "u1");
        assert_eq!(back["somethingNew"]["x"], 1);
    }
}
