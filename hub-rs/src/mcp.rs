// アプリ自身を、エージェント（Claude など）が操作するための MCP サーバー（127.0.0.1 のみ・トークン必須）。JS 版（src/mcp.js）と同じ決まり：
//  - Host が 127.0.0.1:<port>／localhost:<port> 以外は拒否（DNS リバインディング対策）
//  - Origin ヘッダーつき（ブラウザからの呼び出し）は拒否
//  - Authorization: Bearer <token> を、時間が一定の比べ方で確かめる
//  - POST /mcp だけ。本文は 2MB まで
// ツールの名前・説明・引数の形は、V8 と同じ（mcp-tools.json。V8 の MCP から取り出したもの）。
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::io::Read;
use std::sync::atomic::Ordering;
use std::sync::{Arc, LazyLock};

use crate::hub::{By, CreateArgs, Hub};

static TOOLS: LazyLock<Vec<Value>> = LazyLock::new(|| {
    let mut v: Vec<Value> = serde_json::from_str(include_str!("../mcp-tools.json")).expect("mcp-tools.json");
    for t in v.iter_mut() {
        if let Value::Object(o) = t {
            o.remove("execution");
        }
    }
    v
});
const PROTOCOLS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

fn text(v: impl Into<Value>) -> Value {
    let v: Value = v.into();
    let t = match v {
        Value::String(s) => s,
        other => serde_json::to_string_pretty(&other).unwrap_or_default(),
    };
    json!({ "content": [{ "type": "text", "text": t }] })
}
fn fail(e: &str) -> Value {
    json!({ "isError": true, "content": [{ "type": "text", "text": e }] })
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// 要求を受ける前の検査。通れば None、拒否なら (状態番号, 理由)。
/// 合言葉は、共通のもの（token）か、Hub が起動したセッションごとのもの（session_ok が真）のどちらか。
pub fn check_request(host: Option<&str>, origin: Option<&str>, auth: Option<&str>, path: &str, method: &str, port: u16, token: &str, session_ok: &dyn Fn(&str) -> bool) -> Option<(u16, &'static str)> {
    let h = host.unwrap_or("");
    if h != format!("127.0.0.1:{port}") && h != format!("localhost:{port}") {
        return Some((403, "host"));
    }
    if origin.is_some() {
        return Some((403, "origin"));
    }
    let a = auth.unwrap_or("");
    let global = ct_eq(a.as_bytes(), format!("Bearer {token}").as_bytes());
    let per_session = !global && a.strip_prefix("Bearer ").map(|t| !t.is_empty() && session_ok(t)).unwrap_or(false);
    if !global && !per_session {
        return Some((401, "unauthorized"));
    }
    if !path.starts_with("/mcp") {
        return Some((404, "not found"));
    }
    if method != "POST" {
        return Some((405, "method not allowed"));
    }
    None
}

fn sv<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(|v| v.as_str())
}
fn req<'a>(a: &'a Value, k: &str) -> Result<&'a str> {
    sv(a, k).ok_or_else(|| anyhow!("{k} が必要です"))
}

/// f が、呼び出し元 c 自身を指しているか（ID・ID の頭〔6 文字以上〕・名前・役割。書き方の違いは同じとみなす）。
/// 宛先の探し方（resolve_ref）は、呼び出し元を候補から外すので、自分を指す名乗りは、先にここで見る
fn is_self_ref(hub: &Arc<Hub>, c: &str, f: &str) -> bool {
    let f = f.trim();
    if f == c || (f.chars().count() >= 6 && c.starts_with(f)) {
        return true;
    }
    let d = hub.store.data.lock();
    let Some(me) = d.sessions.iter().find(|s| s.id == c) else { return false };
    let k = Hub::name_key(f);
    !k.is_empty() && (Hub::name_key(&me.name) == k || me.role.as_deref().map(Hub::name_key).as_deref() == Some(k.as_str()))
}

/// 送り主（自分）を決める。Hub が起動したセッション（セッションごとの合言葉）からの呼び出しなら、その呼び出し元（確かめた送り主）。
/// 名乗り（from・owner など）が呼び出し元と違えば、断る。共通の合言葉（Hub の外の claude・試験の道具など）なら、名乗りのまま（確かめられない）。
fn sender_of(hub: &Arc<Hub>, caller: Option<&str>, given: Option<&str>, what: &str) -> Result<(Option<String>, bool)> {
    let given = given.map(str::trim).filter(|f| !f.is_empty());
    let Some(c) = caller else { return Ok((given.map(String::from), false)) };
    if let Some(f) = given {
        // 自分の ID・ID の頭・名前・役割なら通す
        if !is_self_ref(hub, c, f) {
            bail!("{what}（{}）が、呼び出し元のセッションと違います。{what} は、自分のセッション ID（環境変数 BL_HUB_SESSION）にするか、省いてください（Hub が呼び出し元を確かめて付けます）", crate::util::clean_label(f, 60));
        }
    }
    Ok((Some(c.to_string()), true))
}

/// ツールを呼ぶ（JS 版と同じく、呼ばれたこと・引数は、操作ログに残す）。caller：Hub が確かめた呼び出し元のセッション（共通の合言葉なら None）
pub fn call_tool(hub: &Arc<Hub>, name: &str, a: &Value, caller: Option<&str>) -> Value {
    let who = caller.map(|c| format!("（呼び出し元：{c}）")).unwrap_or_default();
    hub.audit("MCP", name, &format!("{}{who}", a));
    match run_tool(hub, name, a, caller) {
        // 出力の文には、合言葉を出さない（画面・会話の記録・共同作業の一覧などに、たまたま写ったものも伏せる）
        Ok(mut v) => {
            if let Some(items) = v.get_mut("content").and_then(|c| c.as_array_mut()) {
                for it in items.iter_mut() {
                    if it.get("type").and_then(|t| t.as_str()) == Some("text") {
                        if let Some(t) = it.get("text").and_then(|t| t.as_str()) {
                            let m = hub.mask_tokens(t);
                            it["text"] = json!(m);
                        }
                    }
                }
            }
            v
        }
        Err(e) => fail(&hub.mask_tokens(&e.to_string())),
    }
}

/// アプリ内ブラウザの道具が使う事業（WebView・Hub なしで試せる形）：Hub が確かめた呼び出し元の事業だけ。
/// 共通の合言葉（呼び出し元が分からない）からは使えない。ほかの事業の指定は断る（全体・戦略も例外にしない）
fn browser_scope(caller_business: Option<&str>, given: Option<&str>) -> Result<String> {
    let Some(b) = caller_business.filter(|x| !x.is_empty()) else {
        bail!("アプリ内ブラウザの道具は、Hub が起動したセッションからだけ使えます（共通の合言葉では使えません）");
    };
    match given.filter(|x| !x.is_empty()) {
        Some(g) if g != b => bail!("ほかの事業のブラウザは使えません（使えるのは、この事業「{b}」のタブだけ）"),
        _ => Ok(b.to_string()),
    }
}
fn browser_business(hub: &Arc<Hub>, caller: Option<&str>, given: Option<&str>) -> Result<String> {
    let biz = caller.and_then(|c| hub.session(c)).map(|s| s.business_id);
    browser_scope(biz.as_deref(), given)
}
/// AI がブラウザの表示を変えたときの、画面の知らせ（事業・セッションの名前は、1 行の表示名）
fn mode_notice(business: &str, session: &str, mode: &str) -> String {
    let l = match mode {
        "mini" => "小",
        "hidden" => "隠す",
        _ => "右",
    };
    format!("{}の AI（{}）が、ブラウザの表示を「{l}」にしました（上の 右・小・隠す で戻せます）", crate::util::clean_label(business, 40), crate::util::clean_label(session, 40))
}
/// 道具が使うタブ（呼び出し元の事業のタブだけ。tab を省いたときの選び方は browser::pick_tab）
fn browser_tab(hub: &Arc<Hub>, caller: Option<&str>, a: &Value) -> Result<(Arc<crate::browser::Browser>, String)> {
    let biz = browser_business(hub, caller, sv(a, "business"))?;
    let b = crate::browser::get()?;
    let tab = b.tab_for(&biz, sv(a, "tab"))?;
    Ok((b, tab))
}

fn run_tool(hub: &Arc<Hub>, name: &str, a: &Value, caller: Option<&str>) -> Result<Value> {
    Ok(match name {
        "hub_overview" => text(hub.overview(false)),
        "session_create" => {
            let given = |k: &str| a.get(k).map(|v| !v.is_null()).unwrap_or(false);
            // 起動の方式（権限のモード）は、AI からは決めない（オーナーの Claude Code の設定のまま。不変条件 7）
            if given("mode") {
                bail!("session_create では mode（権限のモード）を指定できません。起動の方式は、オーナーの Claude Code の設定のままです");
            }
            // V10：部門だけのセッションは、AI からは作らない。部門のセッション（課員）は、課長が unit（自分の課）を付けて作る（不変条件 16）
            if given("dept") {
                bail!("dept（部門だけ）は指定できません。部門のセッション（課員）は、その課の課長が unit（自分の課の id）を付けて作ります（部門は、課から決まります）");
            }
            let (from, from_verified) = sender_of(hub, caller, sv(a, "from"), "from")?;
            if sv(a, "unit").map(|u| !u.trim().is_empty()).unwrap_or(false) {
                return Ok(text(hub.org_create_member(a, from.as_deref(), from_verified)?));
            }
            for k in ["model", "effort", "duty", "order"] {
                if given(k) {
                    bail!("{k} は、課員を作るとき（その課の課長が unit を付けて作る）だけ指定できます");
                }
            }
            text(hub.create_session(
            CreateArgs {
                business_id: req(a, "business")?.to_string(),
                name: sv(a, "name").map(String::from),
                role: sv(a, "role").map(String::from),
                kind: Some("claude".into()),
                cwd: sv(a, "cwd").map(String::from),
                prompt: sv(a, "prompt").map(String::from),
                from,
                from_verified,
                ..Default::default()
            },
            By::Agent,
        )?)
        }
        "session_list" => {
            let biz = sv(a, "business");
            let arch = a.get("include_archived").and_then(|v| v.as_bool()).unwrap_or(false);
            let d = hub.store.data.lock();
            text(Value::Array(
                d.sessions.iter().filter(|s| biz.map(|b| s.business_id == b).unwrap_or(true) && (arch || !s.archived)).map(|s| hub.public_session(s)).collect(),
            ))
        }
        "session_read" => {
            let id = hub.resolve_ref(req(a, "id")?, None)?.id;
            let max = a.get("max_chars").and_then(|v| v.as_u64()).map(|n| n.clamp(200, 20000) as usize).unwrap_or(6000);
            text(hub.read_session(&id, max)?)
        }
        "session_send" => {
            let (from, verified) = sender_of(hub, caller, sv(a, "from"), "from")?;
            let from = from.as_deref();
            let to = hub.resolve_ref(req(a, "id")?, from)?;
            let body = sv(a, "text").unwrap_or("");
            hub.refresh_status(true); // Claude Code 自身の「答えを待っている」を、新しくしてから判断する
            // V10：台帳（order）付きの送信。関係を Hub が確かめ、【指示】【報告】【連絡】の見出しを付けて、台帳に記録する（不変条件 17・18）
            let (r, rec) = match a.get("order").filter(|v| !v.is_null()) {
                Some(o) => {
                    if a.get("enter").and_then(|v| v.as_bool()) == Some(false) {
                        bail!("台帳（order）付きの送信は、enter:false（打つだけ）にできません");
                    }
                    let (r, n) = hub.order_send(&to.id, body, from, verified, o)?;
                    (r, format!("{n}。"))
                }
                None => {
                    let full = if body.trim().is_empty() { body.to_string() } else { format!("{}{}", hub.sender_tag_v(from, verified), Hub::agent_text(body)) };
                    (hub.send_from_agent_v(&to.id, &full, a.get("enter").and_then(|v| v.as_bool()) != Some(false), Some(body), from, verified)?, String::new())
                }
            };
            let out = if r.get("queued") == Some(&json!(true)) {
                let n = r["count"].as_u64().unwrap_or(0);
                if r["woke"] == json!(true) {
                    text(format!("「{}」は休止中でした。起こしています。送信を預かりました（{n} 件目）。起きて、入力を受けられるようになったら、自動で渡します。", to.name))
                } else if let Some(why) = r["wakeHeld"].as_str() {
                    text(format!("{why}（{n} 件目）。相手が起動したときに、自動で渡します。"))
                } else if let Some(why) = r["wakeBlocked"].as_str() {
                    text(format!("「{}」は休止中です。送信は預かりました（{n} 件目）。相手が起動したときに、自動で渡します。AI の枠のため、起こしませんでした：{why}", to.name))
                } else if r["why"] == json!("stopped") {
                    text(format!("「{}」は停止中です。送信を預かりました（{n} 件目）。相手が起動したときに、自動で渡します。急ぐときは、人に「{}」の再開を頼んでください。", to.name, to.name))
                } else {
                    text(format!("「{}」は起動の途中です（または、先に預かった送信があります）。送信を預かりました（{n} 件目）。入力を受けられるようになったら、順に渡します。", to.name))
                }
            } else {
                text(format!("送信しました（宛先：{}／ID={}）", to.name, to.id))
            };
            if rec.is_empty() {
                out
            } else {
                text(format!("{rec}{}", out["content"][0]["text"].as_str().unwrap_or("")))
            }
        }
        // ---- V10 の台帳：段階の変更（文は送らない）と、読むこと。書けるのは、Hub が確かめた呼び出し元だけ（不変条件 17・18）
        "order_update" => {
            let (me, verified) = sender_of(hub, caller, sv(a, "from"), "from")?;
            let v = hub.order_update(me.as_deref(), verified, a.get("ref").unwrap_or(&Value::Null), sv(a, "act").unwrap_or(""), sv(a, "note").unwrap_or(""))?;
            text(v)
        }
        "order_list" => text(hub.order_list(caller, a)),
        "whoami" => {
            // id を省くと、呼び出し元のセッション（Hub が確かめたもの）
            let id = match sv(a, "id").map(str::trim).filter(|x| !x.is_empty()) {
                Some(x) => x.to_string(),
                None => caller.map(String::from).ok_or_else(|| anyhow!("id が必要です（自分のセッション ID：環境変数 BL_HUB_SESSION）"))?,
            };
            let s = match caller {
                Some(c) if is_self_ref(hub, c, &id) => hub.resolve_ref(c, None)?,
                _ => hub.resolve_ref(&id, caller)?,
            };
            let peers: Vec<Value> = hub.directory(Some(&s.id), false).into_iter().filter(|x| x["self"] != json!(true)).collect();
            let bname = hub.store.data.lock().businesses.iter().find(|b| b.id == s.business_id).map(|b| b.name.clone());
            let role = s.role.clone().filter(|r| !r.is_empty()).unwrap_or_else(|| s.name.clone());
            let verified = caller == Some(s.id.as_str());
            let unit = hub.unit_of(&s).map(|u| crate::company::unit_label(&u.name)).unwrap_or_default();
            // V10 の役（Hub が割り出した値。名前・役割の文字ではなく、これで確かめる）
            let org = hub.org_role(&s);
            text(json!({ "you": { "id": s.id, "name": s.name, "role": role, "dept": hub.dept_label(&s), "unit": unit, "orgRole": org.key(), "orgRoleLabel": hub.org_role_label(&s), "business": bname, "businessId": s.business_id }, "verified": verified, "peers": peers }))
        }
        "directory" => {
            let me = match sv(a, "me").filter(|m| !m.trim().is_empty()) {
                Some(m) => Some(hub.resolve_ref(m, None)?.id),
                None => caller.map(String::from),
            };
            text(Value::Array(hub.directory(me.as_deref(), a.get("all").and_then(|v| v.as_bool()).unwrap_or(false))))
        }
        "session_key" => {
            let id = hub.resolve_ref(req(a, "id")?, None)?.id;
            let key = req(a, "key")?;
            hub.refresh_status(true);
            let times = a.get("times").and_then(|v| v.as_u64()).unwrap_or(1).clamp(1, 10) as u32;
            hub.send_key_as(&id, key, times, By::Agent, caller, caller.is_some())?;
            text(format!("{key} を送りました"))
        }
        "work_board" => text(hub.board()),
        "work_claim" => {
            let areas: Vec<String> = a.get("areas").and_then(|v| v.as_array()).map(|x| x.iter().filter_map(|y| y.as_str().map(String::from)).collect()).unwrap_or_default();
            let (owner, _) = sender_of(hub, caller, sv(a, "owner"), "owner")?;
            text(hub.claim(owner.as_deref().unwrap_or(""), &areas, sv(a, "summary").unwrap_or(""))?)
        }
        "work_release" => {
            let has_owner = sv(a, "owner").map(|o| !o.trim().is_empty()).unwrap_or(false);
            let has_claim = sv(a, "claim_id").map(|o| !o.trim().is_empty()).unwrap_or(false);
            let owner = if has_owner || (caller.is_some() && has_claim) { sender_of(hub, caller, sv(a, "owner"), "owner")?.0 } else { None };
            // 呼び出し元が分かるときは、claim_id を指定しても、自分の宣言だけを消す
            text(hub.release_v(owner.as_deref(), sv(a, "claim_id"), caller.is_some()))
        }
        "session_interrupt" => {
            let s = hub.resolve_ref(req(a, "id")?, None)?;
            if s.kind != "claude" {
                bail!("シェル・コマンドのセッションです。エージェントからは入力できません");
            }
            hub.interrupt(&s.id, sv(a, "how").unwrap_or("esc"), By::Agent, caller, caller.is_some())?;
            text("送信しました")
        }
        "session_resume" => {
            let t = hub.resolve_ref(req(a, "id")?, None)?;
            // V10：役のある相手は、直属の上（Hub が確かめた呼び出し元）だけが起こせる（社長・秘書・前の版の社長は、人だけ）
            hub.org_assert_agent_may_start(&t, caller, caller.is_some())?;
            text(hub.start_session_as(&t.id, By::Agent, caller, caller.is_some())?)
        }
        "session_stop" => {
            let id = req(a, "id")?;
            // V10：役のある相手は、AI からは止めない（課員は、その課長と本人だけ）
            if let Some(t) = hub.session(id) {
                hub.org_assert_agent_may_stop(&t, caller, caller.is_some(), "止める")?;
            }
            hub.stop_session_as_agent(id, caller, caller.is_some())?;
            text("停止しました")
        }
        "session_rename" => {
            let id = req(a, "id")?;
            if let Some(c) = caller {
                if id != c {
                    bail!("エージェントが変えられるのは、自分のセッションの名前だけです（ほかのセッションの名前は、人が画面で変えます）");
                }
            }
            hub.rename_session(id, req(a, "name")?, By::Agent)?;
            text("変更しました")
        }
        "session_note" => {
            let id = req(a, "id")?;
            if let Some(c) = caller {
                if id != c {
                    bail!("エージェントが書けるのは、自分のセッションのメモだけです");
                }
            }
            hub.set_session_note(id, req(a, "note")?)?;
            text("保存しました")
        }
        "session_archive" => {
            let id = req(a, "id")?;
            // V10：役のある相手は、AI からは片付けない（課員は、その課長と本人だけ）
            if let Some(t) = hub.session(id) {
                hub.org_assert_agent_may_stop(&t, caller, caller.is_some(), "片付ける")?;
            }
            hub.archive_session_as_agent(id, caller, caller.is_some())?;
            text("片付けました")
        }
        "session_focus" => {
            let id = req(a, "id")?;
            if hub.session_public(id).is_none() {
                bail!("セッションがありません");
            }
            hub.open_pane(id);
            text("開きました")
        }
        "business_note" => {
            hub.set_business_note(req(a, "business")?, req(a, "note")?)?;
            text("保存しました")
        }
        // ---- 経営（全体・戦略部門と、事業ごとの管理）。**読むだけ**。目標の編集・承認・却下・停止・仕組みの導入・全体の指定は、人が画面（🏛 経営）で行う。
        "company_overview" => text(hub.company_overview(false)),
        "company_get" => {
            let reports = a.get("reports").and_then(|v| v.as_u64()).map(|n| n as usize).unwrap_or(1);
            text(hub.company_get(req(a, "business")?, reports, false)?)
        }
        // ---- 決裁箱の印（inbox.rs）：社長が、番号ごとに、棚・要約・推し・どこへ を付けるだけ（確かめた呼び出し元の社長だけ）。承認・却下・記録は、ここからは変わらない（不変条件 1・16・20）
        "inbox_note" => text(hub.inbox_note(caller, a)?),
        // ---- 日報・数字・経営会議（V10 ③。meetings.rs・metrics.rs）。書けるのは、確かめた呼び出し元の自分の日報と、社長（議題は秘書も）の会議の記録だけ（不変条件 19）。
        // 「持ち主が決めること」の印と「▶ 経営会議」は、人の画面（IPC）だけ（ここからは呼ばない）
        "daily_report" => text(hub.daily_report(caller, a)?),
        "meeting_record" => text(hub.meeting_record(caller, a)?),
        "org_reports" => text(hub.org_reports(a)?),
        "org_metrics" => text(hub.org_metrics(a)?),
        "meeting_list" => text(hub.meeting_list(a)?),
        // ---- 組織の変更案（V10.1。orgprop.rs）：AI は提案まで（org_propose）と、読むだけ（org_proposals）。確かめた呼び出し元（caller）で受ける。
        // 反映・却下は、人の画面（IPC）だけで、ここからは呼ばない（不変条件 16 の例外 ④）
        "org_propose" => text(hub.org_propose(caller, a)?),
        "org_proposals" => text(hub.org_proposals(caller, a)?),
        "ui_layout" => {
            let cols = a.get("cols").and_then(|v| v.as_u64()).filter(|n| (1..=4).contains(n)).ok_or_else(|| anyhow!("cols は 1〜4"))?;
            let mut p = serde_json::Map::new();
            p.insert("cols".into(), json!(cols));
            hub.set_ui(p);
            text("変更しました")
        }
        "session_adopt" => text(hub.adopt_session(req(a, "business")?, req(a, "claude_session_id")?, sv(a, "name"), sv(a, "cwd"), sv(a, "note"), By::Agent)?),
        // ---- 設定（セットアップ担当が使う）。安全に関わる設定は、ここでは変えられない
        "business_upsert" => text(hub.business_upsert(req(a, "id")?, sv(a, "name"), sv(a, "color"), sv(a, "cwd"), sv(a, "note"), By::Agent)?),
        "preset_upsert" => text(hub.preset_upsert(req(a, "business")?, req(a, "name")?, req(a, "prompt")?, By::Agent)?),
        "preset_delete" => text(hub.preset_delete(req(a, "business")?, req(a, "name")?)?),
        "link_upsert" => text(hub.link_upsert(req(a, "business")?, req(a, "name")?, req(a, "url")?)?),
        "link_delete" => text(hub.link_delete(req(a, "business")?, req(a, "name")?)?),
        "profile_list" => text(hub.overview(true)["profiles"].clone()),
        "profile_upsert" => {
            let sessions = a.get("sessions").and_then(|v| v.as_array()).cloned().unwrap_or_default();
            text(hub.profile_upsert(req(a, "name")?, sv(a, "description"), &sessions, By::Agent)?)
        }
        "profile_delete" => text(hub.profile_delete(req(a, "name")?, By::Agent)?),
        "profile_run" => {
            // 呼び出し元（確かめた送り主）を渡す：全体・戦略部門・秘書なら、依頼を送れる事業の外の分を飛ばす（#62）
            let (from, verified) = sender_of(hub, caller, None, "from")?;
            text(hub.profile_run_v(req(a, "name")?, By::Agent, from.as_deref(), verified)?)
        }
        "settings_get" => text(hub.settings_get()),
        "settings_set" => text(hub.settings_set(&a.as_object().cloned().unwrap_or_default())?),
        "business_archive" => text(hub.business_archive(req(a, "id")?, a.get("archived").and_then(|v| v.as_bool()).unwrap_or(true), By::Agent)?),
        "dir_upsert" => text(hub.dir_upsert(req(a, "business")?, req(a, "label")?, req(a, "path")?, By::Agent)?),
        "dir_delete" => text(hub.dir_delete(req(a, "business")?, req(a, "label")?, By::Agent)?),
        "dir_tree" => {
            let depth = a.get("depth").and_then(|v| v.as_u64()).map(|n| n.min(4) as usize).unwrap_or(2);
            text(hub.dir_tree(req(a, "business")?, sv(a, "dir"), depth, 150)?)
        }
        "claudemd_list" => text(hub.claude_md_list(req(a, "business")?)?),
        "claudemd_get" => text(hub.claude_md_get(req(a, "business")?, sv(a, "dir"))?),
        "claudemd_template" => text(hub.claude_md_template(req(a, "business")?)?),
        "claudemd_propose" => text(hub.claude_md_propose(req(a, "business")?, sv(a, "dir"), req(a, "content")?, sv(a, "reason").unwrap_or(""), By::Agent)?),
        "claudemd_pending" => text(hub.claude_pending_list(sv(a, "business"))),
        "setup_agent_start" => {
            let (from, verified) = sender_of(hub, caller, sv(a, "from"), "from")?;
            text(hub.start_setup_agent_v(sv(a, "task"), from.as_deref(), verified, By::Agent)?)
        }
        // ---- アプリ内ブラウザ（事業ごとにログインを分離。http／https のみ）。
        // 使えるのは、Hub が確かめた呼び出し元の事業のタブだけ（browser_business・browser_tab。共通の合言葉からは使えない）
        "browser_open" => {
            let biz = browser_business(hub, caller, sv(a, "business"))?;
            text(json!({ "tab": crate::browser::get()?.open_tab(req(a, "url")?, &biz)? }))
        }
        "browser_tabs" => {
            let biz = browser_business(hub, caller, sv(a, "business"))?;
            text(json!(crate::browser::get()?.info_of(&biz)))
        }
        "browser_navigate" => {
            let (b, tab) = browser_tab(hub, caller, a)?;
            text(b.navigate(req(a, "url")?, Some(&tab))?)
        }
        "browser_snapshot" => {
            let (b, tab) = browser_tab(hub, caller, a)?;
            let s = b.snapshot(Some(&tab))?;
            let items: Vec<String> = s["items"].as_array().map(|x| x.iter().filter_map(|i| i.as_str().map(String::from)).collect()).unwrap_or_default();
            text(format!(
                "URL: {}\nタイトル: {}\n\n--- 操作できる要素 ---\n{}\n\n--- 本文 ---\n{}",
                s["url"].as_str().unwrap_or(""),
                s["title"].as_str().unwrap_or(""),
                items.join("\n"),
                s["text"].as_str().unwrap_or("")
            ))
        }
        "browser_click" => {
            let (b, tab) = browser_tab(hub, caller, a)?;
            text(b.click(a.get("ref").and_then(|v| v.as_i64()).ok_or_else(|| anyhow!("ref が必要です"))?, Some(&tab))?)
        }
        "browser_type" => {
            let (b, tab) = browser_tab(hub, caller, a)?;
            text(b.type_text(
                a.get("ref").and_then(|v| v.as_i64()).ok_or_else(|| anyhow!("ref が必要です"))?,
                req(a, "text")?,
                a.get("submit").and_then(|v| v.as_bool()).unwrap_or(false),
                a.get("clear").and_then(|v| v.as_bool()) != Some(false),
                Some(&tab),
            )?)
        }
        "browser_press" => {
            let (b, tab) = browser_tab(hub, caller, a)?;
            text(b.press(req(a, "key")?, Some(&tab))?)
        }
        "browser_eval" => {
            let (b, tab) = browser_tab(hub, caller, a)?;
            text(b.evaluate(req(a, "code")?, Some(&tab))?.to_string())
        }
        "browser_screenshot" => {
            let (b, tab) = browser_tab(hub, caller, a)?;
            let w = a.get("width").and_then(|v| v.as_u64()).map(|n| n.clamp(300, 1600) as u32).unwrap_or(900);
            json!({ "content": [{ "type": "image", "data": b.screenshot(Some(&tab), w)?, "mimeType": "image/png" }] })
        }
        "browser_close_tab" => {
            let biz = browser_business(hub, caller, sv(a, "business"))?;
            let b = crate::browser::get()?;
            let tab = b.tab_for(&biz, Some(req(a, "tab")?))?;
            b.close_tab(&tab)?;
            text("閉じました")
        }
        "browser_mode" => {
            // 表示の切り替えも、Hub が起動したセッションからだけ（事業は問わない）
            let biz = browser_business(hub, caller, None)?;
            let m = req(a, "mode")?;
            if !["dock", "mini", "hidden"].contains(&m) {
                bail!("mode は dock／mini／hidden");
            }
            let mut p = serde_json::Map::new();
            p.insert("dock".into(), json!(m));
            hub.set_ui(p);
            // AI が変えたときは、だれが変えたかを画面に 1 行で出す（ログインの窓などが見えなくなっても、人が気づけるように）
            if crate::browser::get()?.set_mode(m) {
                let b = hub.store.data.lock().businesses.iter().find(|b| b.id == biz).map(|b| b.name.clone()).unwrap_or_default();
                let s = caller.and_then(|c| hub.session(c)).map(|s| s.name).unwrap_or_default();
                hub.notice(&mode_notice(&b, &s, m));
            }
            text("変更しました")
        }
        // ---- アプリ全体の画面
        "ui_screenshot" => {
            let app = crate::APP.get().ok_or_else(|| anyhow!("画面がありません"))?;
            json!({ "content": [{ "type": "image", "data": crate::browser::ui_screenshot(app)?, "mimeType": "image/png" }] })
        }
        _ => bail!("このツールは、Rust 版（V9 の試作）では、まだ使えません：{name}"),
    })
}

/// JSON-RPC の 1 件を処理する。通知（id なし）は None。
pub fn handle_rpc(hub: &Arc<Hub>, msg: &Value, caller: Option<&str>) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let id = id?; // 通知・応答には返さない
    let params = msg.get("params").cloned().unwrap_or(json!({}));
    let result: Result<Value, (i64, String)> = match method {
        "initialize" => {
            let want = params.get("protocolVersion").and_then(|v| v.as_str()).unwrap_or("");
            let ver = if PROTOCOLS.contains(&want) { want } else { PROTOCOLS[1] };
            Ok(json!({ "protocolVersion": ver, "capabilities": { "tools": { "listChanged": true } }, "serverInfo": { "name": "buildersloop-hub", "version": env!("CARGO_PKG_VERSION") } }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": *TOOLS })),
        "tools/call" => {
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if !TOOLS.iter().any(|t| t["name"] == json!(name)) {
                Err((-32602, format!("ツールがありません：{name}")))
            } else {
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                Ok(call_tool(hub, name, &args, caller))
            }
        }
        _ => Err((-32601, format!("Method not found: {method}"))),
    };
    Some(match result {
        Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
        Err((code, m)) => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": m } }),
    })
}

/// MCP サーバーを起動する（127.0.0.1 だけで待つ）。要求ごとに、別の糸で処理する。
/// 共通の合言葉は、要求のたびに、いまの値を読む（人が画面で作り直したら、前の値は次の要求から通らない。#227）
pub fn start(hub: Arc<Hub>, port: u16) -> Result<()> {
    const MAX_INFLIGHT: usize = 32;
    const MAX_BATCH: usize = 50;
    let server = tiny_http::Server::http(("127.0.0.1", port)).map_err(|e| anyhow!("MCP を起動できません（127.0.0.1:{port}）：{e}"))?;
    let server = Arc::new(server);
    let inflight = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    hub.mcp_running.store(true, Ordering::SeqCst);
    std::thread::Builder::new().name("mcp".into()).spawn(move || {
        for mut rq in server.incoming_requests() {
            // 同時に処理する要求は 32 まで（超えたら 503 を返す）
            let acquired = loop {
                let n = inflight.load(Ordering::SeqCst);
                if n >= MAX_INFLIGHT {
                    break false;
                }
                if inflight.compare_exchange_weak(n, n + 1, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
                    break true;
                }
            };
            if !acquired {
                let resp = tiny_http::Response::from_string(json!({ "error": "too many requests" }).to_string())
                    .with_status_code(503)
                    .with_header(tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).unwrap());
                let _ = rq.respond(resp);
                continue;
            }
            let hub = hub.clone();
            let inflight_c = inflight.clone();
            std::thread::spawn(move || {
                struct Guard(Arc<std::sync::atomic::AtomicUsize>);
                impl Drop for Guard {
                    fn drop(&mut self) {
                        self.0.fetch_sub(1, Ordering::SeqCst);
                    }
                }
                let _guard = Guard(inflight_c);
                let header = |n: &'static str| rq.headers().iter().find(|h| h.field.equiv(n)).map(|h| h.value.as_str().to_string());
                let (host, origin, auth) = (header("Host"), header("Origin"), header("Authorization"));
                let method = rq.method().as_str().to_string();
                let path = rq.url().to_string();
                let json_resp = |code: u16, body: String| {
                    tiny_http::Response::from_string(body).with_status_code(code).with_header(tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).unwrap())
                };
                // 呼び出し元：セッションごとの合言葉なら、そのセッション（共通の合言葉なら None）。
                // 1 回だけ引き、その結果で入口も判断する（あいだに合言葉が替わっても、「通ったのに呼び出し元が無い」にならない）
                let caller: Option<String> = auth.as_deref().and_then(|a| a.strip_prefix("Bearer ")).and_then(|t| hub.caller_of_token(t));
                let session_ok = |_t: &str| caller.is_some();
                let token = hub.store.data.lock().settings.token.clone();
                if let Some((code, why)) = check_request(host.as_deref(), origin.as_deref(), auth.as_deref(), &path, &method, port, &token, &session_ok) {
                    let _ = rq.respond(json_resp(code, json!({ "error": why }).to_string()));
                    return;
                }
                let mut body = Vec::new();
                if rq.as_reader().take(2_000_001).read_to_end(&mut body).is_err() || body.len() > 2_000_000 {
                    let _ = rq.respond(json_resp(413, json!({ "error": "too large" }).to_string()));
                    return;
                }
                let caller = caller.as_deref();
                let Ok(msg) = serde_json::from_slice::<Value>(&body) else {
                    let _ = rq.respond(json_resp(400, json!({ "error": "bad json" }).to_string()));
                    return;
                };
                let out = match &msg {
                    Value::Array(items) => {
                        // JSON-RPC のバッチは 50 件まで（超えたら 400）
                        if items.len() > MAX_BATCH {
                            let _ = rq.respond(json_resp(400, json!({ "error": "batch too large" }).to_string()));
                            return;
                        }
                        let rs: Vec<Value> = items.iter().filter_map(|m| handle_rpc(&hub, m, caller)).collect();
                        if rs.is_empty() {
                            None
                        } else {
                            Some(Value::Array(rs))
                        }
                    }
                    m => handle_rpc(&hub, m, caller),
                };
                let _ = match out {
                    Some(v) => rq.respond(json_resp(200, v.to_string())),
                    None => rq.respond(tiny_http::Response::empty(202)),
                };
            });
        }
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_checks() {
        let ok = |h, o, a, p, m| check_request(h, o, a, p, m, 17899, "tok", &|t: &str| t == "sess-tok");
        assert_eq!(ok(Some("127.0.0.1:17899"), None, Some("Bearer tok"), "/mcp", "POST"), None);
        assert_eq!(ok(Some("localhost:17899"), None, Some("Bearer tok"), "/mcp", "POST"), None);
        assert_eq!(ok(Some("evil.example:17899"), None, Some("Bearer tok"), "/mcp", "POST"), Some((403, "host")));
        assert_eq!(ok(Some("127.0.0.1:17899"), Some("https://evil.example"), Some("Bearer tok"), "/mcp", "POST"), Some((403, "origin")));
        assert_eq!(ok(Some("127.0.0.1:17899"), None, Some("Bearer nope"), "/mcp", "POST"), Some((401, "unauthorized")));
        assert_eq!(ok(Some("127.0.0.1:17899"), None, None, "/mcp", "POST"), Some((401, "unauthorized")));
        assert_eq!(ok(Some("127.0.0.1:17899"), None, Some("Bearer tok"), "/x", "POST"), Some((404, "not found")));
        assert_eq!(ok(Some("127.0.0.1:17899"), None, Some("Bearer tok"), "/mcp", "GET"), Some((405, "method not allowed")));
        // セッションごとの合言葉も通る。知らない合言葉・空の合言葉は断る
        assert_eq!(ok(Some("127.0.0.1:17899"), None, Some("Bearer sess-tok"), "/mcp", "POST"), None);
        assert_eq!(ok(Some("127.0.0.1:17899"), None, Some("Bearer sess-other"), "/mcp", "POST"), Some((401, "unauthorized")));
        assert_eq!(ok(Some("127.0.0.1:17899"), None, Some("Bearer "), "/mcp", "POST"), Some((401, "unauthorized")));
    }

    #[test]
    fn regen_token_refuses_the_old_value_and_mcp_cannot_regen() {
        use std::io::{Read, Write};
        let (hub, d, a, _b) = mk_hub2();
        // 空いているポートで、本物の入口を起こす（要求のたびに、いまの合言葉で確かめることを見る）
        let port = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
        start(hub.clone(), port).unwrap();
        let post = |tok: &str| -> u16 {
            let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
            let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            let head = format!("POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {tok}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            s.write_all(head.as_bytes()).unwrap();
            s.write_all(body.as_bytes()).unwrap();
            // 応答はバイトのまま読む（大きい応答は分けて送られ、区切りの行が字の途中に入るので、文字としては読めない）
            let mut r = Vec::new();
            let _ = s.read_to_end(&mut r);
            String::from_utf8_lossy(&r).split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0)
        };
        let old = hub.store.data.lock().settings.token.clone();
        assert_eq!(post(&old), 200, "作り直す前は、いまの値で通る");

        // MCP からは作り直せない：道具の一覧に無い。設定を変える道具でも、合言葉は断る
        let names: Vec<String> = TOOLS.iter().map(|t| t["name"].as_str().unwrap_or("").to_string()).collect();
        assert!(names.iter().all(|n| !n.contains("token") && !n.contains("regen")), "{names:?}");
        for caller in [None, Some(a.as_str())] {
            let r = call_tool(&hub, "settings_set", &json!({ "token": "0".repeat(48) }), caller);
            assert_eq!(r["isError"], json!(true), "{r}");
        }
        assert_eq!(hub.store.data.lock().settings.token, old, "MCP から呼んでも、合言葉は変わらない");
        assert!(!include_str!("mcp.rs").split("#[cfg(test)]").next().unwrap().contains("regen_global_token"), "MCP の道具から呼ばない");

        // 人の画面（IPC の mcp:regenToken）が呼ぶ関数で作り直す
        hub.regen_global_token().unwrap();
        let new = hub.store.data.lock().settings.token.clone();
        assert_ne!(old, new);
        assert_eq!(new.len(), 48);
        assert_eq!(post(&old), 401, "前の値は、次の要求から通らない");
        assert_eq!(post(&new), 200);
        // ファイルにも新しい値（次の起動で、前の値に戻らない）
        let file = std::fs::read_to_string(d.join("data").join("hub.json")).unwrap();
        assert!(file.contains(&new) && !file.contains(&old));
        // 記録・知らせに、前の値も新しい値も出さない
        let audit = serde_json::to_string(&hub.audit_tail(300)).unwrap();
        assert!(audit.contains("作り直しました") && !audit.contains(&old) && !audit.contains(&new), "{audit}");
        // 伏せ字は、新しい値にも効く
        assert!(!hub.mask_tokens(&format!("Bearer {new}")).contains(&new));
        let _ = std::fs::remove_dir_all(&d);
    }

    fn mk_hub2() -> (Arc<Hub>, std::path::PathBuf, String, String) {
        let d = std::env::temp_dir().join(format!("blh-mcp-{}", crate::util::random_hex(4)));
        let data = d.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let (store, _) = crate::store::Store::open(data.join("hub.json"), Some(d.join("work"))).unwrap();
        let (hub, _rx) = Hub::new(store, Box::new(|_, _| {}));
        let biz = hub.store.data.lock().businesses[0].id.clone();
        let mk = |name: &str| {
            let v = hub
                .create_session(CreateArgs { business_id: biz.clone(), name: Some(name.into()), kind: Some("claude".into()), start: Some(false), ..Default::default() }, By::Human)
                .unwrap();
            v["id"].as_str().unwrap().to_string()
        };
        let a = mk("開発");
        let b = mk("レビュー");
        (hub, d, a, b)
    }

    fn inbox_text(hub: &Arc<Hub>, id: &str) -> String {
        hub.store.data.lock().sessions.iter().find(|s| s.id == id).and_then(|s| s.inbox.clone()).and_then(|v| v.last().map(|x| x.text.clone())).unwrap_or_default()
    }

    #[test]
    fn caller_tokens_are_per_session_and_replaced_on_restart() {
        let (hub, d, a, b) = mk_hub2();
        let t1 = hub.issue_caller_token(&a);
        hub.bind_caller_token(&t1, 1);
        let tb = hub.issue_caller_token(&b);
        hub.bind_caller_token(&tb, 1);
        assert_eq!(hub.caller_of_token(&t1).as_deref(), Some(a.as_str()));
        assert_eq!(hub.caller_of_token(&tb).as_deref(), Some(b.as_str()));
        // 起動の途中（番号なし）：前の合言葉は、まだ効く（起動しなければ、動いているプロセスの合言葉を消さない）
        let t2 = hub.issue_caller_token(&a);
        assert_ne!(t1, t2);
        assert_eq!(hub.caller_of_token(&t1).as_deref(), Some(a.as_str()));
        // 前のプロセス（番号 1）の終了の知らせ：起動の途中の合言葉は消さない
        hub.revoke_caller_token_gen(&a, 1);
        assert_eq!(hub.caller_of_token(&t1), None);
        assert_eq!(hub.caller_of_token(&t2).as_deref(), Some(a.as_str()));
        // 起動できた（番号 2）：同じセッションの前のプロセスの合言葉は消える。ほかのセッションの合言葉は残る。
        // 同時に作られた起動の途中の合言葉は、その起動の道（結びつける・消す）に任せる
        let t3 = hub.issue_caller_token(&a); // 同時に押された、もう 1 回の起動（すでに動いていたので、起動しない）
        hub.bind_caller_token(&t2, 2);
        assert_eq!(hub.caller_of_token(&t3).as_deref(), Some(a.as_str()));
        hub.drop_caller_token(&t3);
        assert_eq!(hub.caller_of_token(&t3), None);
        assert_eq!(hub.caller_of_token(&t2).as_deref(), Some(a.as_str()));
        assert_eq!(hub.caller_of_token(&tb).as_deref(), Some(b.as_str()));
        // 古い番号の終了の知らせは、新しい合言葉を消さない。起動しなかった合言葉は、その分だけ消す
        hub.revoke_caller_token_gen(&a, 1);
        assert_eq!(hub.caller_of_token(&t2).as_deref(), Some(a.as_str()));
        let t4 = hub.issue_caller_token(&a);
        hub.drop_caller_token(&t4);
        assert_eq!(hub.caller_of_token(&t4), None);
        assert_eq!(hub.caller_of_token(&t2).as_deref(), Some(a.as_str()));
        assert_eq!(hub.caller_of_token(""), None);
        let tok = hub.store.data.lock().settings.token.clone();
        assert_eq!(hub.caller_of_token(&tok), None, "共通の合言葉は、呼び出し元にならない");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn caller_limits_rename_note_release_and_tokens_are_revoked_and_masked() {
        let (hub, d, a, b) = mk_hub2();
        // 名前・メモ：呼び出し元が分かるときは、自分のセッションだけ
        assert_eq!(call_tool(&hub, "session_rename", &json!({ "id": b, "name": "別名" }), Some(&a))["isError"], json!(true));
        assert_eq!(call_tool(&hub, "session_note", &json!({ "id": b, "note": "x" }), Some(&a))["isError"], json!(true));
        assert_ne!(call_tool(&hub, "session_note", &json!({ "id": a, "note": "自分のメモ" }), Some(&a))["isError"], json!(true));
        // 同じ事業の、ほかのセッションと同じ名前にはできない
        let r = call_tool(&hub, "session_rename", &json!({ "id": a, "name": "レビュー" }), Some(&a));
        assert_eq!(r["isError"], json!(true), "{r}");
        assert_ne!(call_tool(&hub, "session_rename", &json!({ "id": a, "name": "開発2" }), Some(&a))["isError"], json!(true));
        // 自分の名前を from に入れても通る
        assert_eq!(sender_of(&hub, Some(&a), Some("開発2"), "from").unwrap(), (Some(a.clone()), true));

        // 宣言の解除：claim_id を指定しても、ほかのセッションの宣言は消せない
        let r = call_tool(&hub, "work_claim", &json!({ "areas": ["src/b.rs"] }), Some(&b));
        assert_ne!(r["isError"], json!(true), "{r}");
        let cid = hub.store.data.lock().claims.iter().find(|c| c["owner"] == json!(b)).map(|c| c["id"].as_str().unwrap_or("").to_string()).unwrap();
        let r = call_tool(&hub, "work_release", &json!({ "claim_id": cid }), Some(&a));
        assert_eq!(serde_json::from_str::<Value>(r["content"][0]["text"].as_str().unwrap()).unwrap()["released"], json!(0), "{r}");
        let r = call_tool(&hub, "work_release", &json!({ "claim_id": cid }), Some(&b));
        assert_eq!(serde_json::from_str::<Value>(r["content"][0]["text"].as_str().unwrap()).unwrap()["released"], json!(1), "{r}");

        // 名乗り（共通の合言葉）からの連絡：部門の見出し・送り主の ID を残さない
        let r = call_tool(&hub, "session_send", &json!({ "id": b, "from": a, "text": "名乗りの連絡" }), None);
        assert_ne!(r["isError"], json!(true), "{r}");
        let last = hub.store.data.lock().sessions.iter().find(|s| s.id == b).and_then(|s| s.inbox.clone()).and_then(|v| v.last().cloned()).unwrap();
        assert!(last.text.contains("（名乗り・未確認）】") && !last.text.contains("送信元の部門"), "{}", last.text);
        assert!(last.from_id.as_deref().unwrap_or("").is_empty(), "確かめていない送り主の ID は残さない");
        assert!(last.from.as_deref().unwrap_or("").contains("名乗り・未確認"));

        // 合言葉：読み取りでは伏せる。片付けたら効かない
        let t = hub.issue_caller_token(&b);
        let masked = hub.mask_tokens(&format!("BLH_HUB_TOKEN={t}"));
        assert!(!masked.contains(&t) && masked.contains("伏せ字"));
        let g = hub.store.data.lock().settings.token.clone();
        assert!(!hub.mask_tokens(&g).contains(&g));
        hub.archive_session(&b).unwrap();
        assert_eq!(hub.caller_of_token(&t), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn agent_names_cannot_collide_across_businesses_archived_roles_or_widths() {
        let (hub, d, a, b) = mk_hub2();
        // まぎらわしさの形：全角・半角・大文字・空白・濁点の書き方の違いを、同じに見る
        assert_eq!(Hub::name_key("Ｄｅｖ 1"), Hub::name_key("dev1"));
        assert_eq!(Hub::name_key("レビュー"), Hub::name_key("レヒ\u{3099}ュー"));
        assert_eq!(Hub::name_key("ガイド"), Hub::name_key("カイト"));
        // ほかの事業のセッションの名前も、取れない
        let bv = hub.business_upsert("other-biz", Some("別の事業"), None, None, None, By::Human).unwrap();
        let other_biz = "other-biz".to_string();
        assert!(!other_biz.is_empty(), "{bv}");
        let c = hub
            .create_session(CreateArgs { business_id: other_biz.clone(), name: Some("営業".into()), role: Some("窓口".into()), kind: Some("claude".into()), start: Some(false), ..Default::default() }, By::Human)
            .unwrap()["id"].as_str().unwrap().to_string();
        assert!(hub.rename_session(&a, "営業", By::Agent).is_err());
        assert!(hub.rename_session(&a, "ｴｲｷﾞｮｳ", By::Agent).is_ok(), "半角カナは別の字（低い心配のため見ない）");
        // 役割とも重ねない
        assert!(hub.rename_session(&a, "窓口", By::Agent).is_err());
        // 片付けた相手の名前も、取れない（片付けてから名前を取る、を防ぐ）
        hub.archive_session(&b).unwrap();
        assert!(hub.rename_session(&a, "レビュー", By::Agent).is_err());
        assert!(hub.rename_session(&a, "ﾚﾋﾞｭｰ", By::Agent).is_ok());
        // 人は、画面で自由に付けられる
        assert!(hub.rename_session(&a, "営業", By::Human).is_ok());
        // AI が作るセッションも、同じ
        let r = hub.create_session(CreateArgs { business_id: other_biz.clone(), name: Some("営 業".into()), kind: Some("claude".into()), start: Some(false), ..Default::default() }, By::Agent);
        assert!(r.is_err());
        let r = hub.create_session(CreateArgs { business_id: other_biz.clone(), name: Some("新人".into()), role: Some("営業".into()), kind: Some("claude".into()), start: Some(false), ..Default::default() }, By::Agent);
        assert!(r.is_err(), "役割を、ほかのセッションの名前に重ねない");
        let _ = c;
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn tokens_are_masked_in_all_tool_text_even_when_wrapped() {
        let (hub, d, a, _b) = mk_hub2();
        let t = hub.issue_caller_token(&a);
        // メモに、たまたま合言葉が写った（折り返し・途中の改行も）
        let wrapped = format!("{}\n{}", &t[..32], &t[32..]);
        hub.set_session_note(&a, &format!("全体：{t}／折り返し：{wrapped}")).unwrap();
        let r = call_tool(&hub, "directory", &json!({ "all": true }), None);
        let s = r.to_string();
        assert!(!s.contains(&t[..16]) && !s.contains(&t[16..32]) && !s.contains(&t[32..48]) && !s.contains(&t[48..]), "{s}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn exact_match_elsewhere_beats_partial_in_same_business_and_profiles_check_names() {
        let (hub, d, a, b) = mk_hub2();
        hub.business_upsert("other-biz", Some("別の事業"), None, None, None, By::Human).unwrap();
        let keiri = hub
            .create_session(CreateArgs { business_id: "other-biz".into(), name: Some("経理".into()), kind: Some("claude".into()), start: Some(false), ..Default::default() }, By::Human)
            .unwrap()["id"].as_str().unwrap().to_string();
        // 同じ事業の b が「経理担当」になっても、a から「経理」へ宛てた連絡は、ほかの事業の「経理」に届く
        hub.rename_session(&b, "経理担当", By::Agent).unwrap();
        assert_eq!(hub.resolve_ref("経理", Some(&a)).unwrap().id, keiri);
        // 完全一致が無く、部分一致が全体で 2 件以上なら、選ばずに断る
        hub.create_session(CreateArgs { business_id: "other-biz".into(), name: Some("経理補助".into()), kind: Some("claude".into()), start: Some(false), ..Default::default() }, By::Human).unwrap();
        assert!(hub.resolve_ref("経理担", Some(&a)).is_ok(), "全体で 1 件なら選ぶ");
        assert!(hub.resolve_ref("理", Some(&a)).is_err());
        // AI が作ったプロファイルは、ほかのセッションの名前を付けたセッションを作らない（飛ばす）
        hub.store.data.lock().profiles.push(json!({ "name": "p1", "by": "agent", "sessions": [{ "business": "other-biz", "name": "開発", "kind": "claude" }] }));
        let r = hub.profile_run("p1", By::Human).unwrap();
        assert!(r["sessions"][0]["action"].as_str().unwrap().contains("飛ばした"), "{r}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn masks_any_wrap_position_and_errors() {
        let (hub, d, a, _b) = mk_hub2();
        let t = hub.issue_caller_token(&a);
        for cut in [5usize, 13, 21, 37, 50] {
            // 改行・空白での折り返し：どのかけらも残らない
            for sep in ["\n", "\r\n  ", " "] {
                let m = hub.mask_tokens(&format!("前{}{sep}{}後", &t[..cut], &t[cut..]));
                for w in 0..(t.len() - 3) {
                    assert!(!m.contains(&t[w..w + 4]), "cut={cut} w={w}: {m}");
                }
                assert!(m.starts_with('前') && m.ends_with('後'));
            }
            // 枠の線をはさむ折り返し：16 文字以上のかけらは残らない
            let m = hub.mask_tokens(&format!("{}│\n│{}", &t[..cut], &t[cut..]));
            for w in 0..=(t.len() - 16) {
                assert!(!m.contains(&t[w..w + 16]), "cut={cut} w={w}: {m}");
            }
        }
        // 呼び出し元が、自分の名前・役割・ID の頭で whoami・from を書いても、自分になる（ほかの事業の同じ名前に取られない）
        let my_name = hub.store.data.lock().sessions.iter().find(|s| s.id == a).unwrap().name.clone();
        hub.business_upsert("other-biz", Some("別の事業"), None, None, None, By::Human).unwrap();
        hub.create_session(CreateArgs { business_id: "other-biz".into(), name: Some(my_name.clone()), kind: Some("claude".into()), start: Some(false), ..Default::default() }, By::Human).unwrap();
        for f in [my_name.as_str(), &a[..8]] {
            let w = call_tool(&hub, "whoami", &json!({ "id": f }), Some(&a));
            assert!(w.to_string().contains(&a) && w.to_string().contains("\\\"verified\\\": true"), "{f}: {w}");
            assert!(sender_of(&hub, Some(&a), Some(f), "from").is_ok(), "{f}");
        }
        // 起動が重なる：A が作る → B が作る → A が結びつける（B の途中のものは残す）→ B が結びつける（A のものは消える）
        let ta = hub.issue_caller_token(&a);
        let tb2 = hub.issue_caller_token(&a);
        hub.bind_caller_token(&ta, 1_000_001);
        assert!(hub.caller_of_token(&tb2).is_some());
        hub.bind_caller_token(&tb2, 1_000_002);
        assert!(hub.caller_of_token(&tb2).is_some() && hub.caller_of_token(&ta).is_none());
        // 古い起動の結びつけが遅れて来ても、新しい合言葉を消さない（自分のほうを消す）
        let t2 = hub.issue_caller_token(&a);
        let t3 = hub.issue_caller_token(&a);
        hub.bind_caller_token(&t3, 1_000_004);
        assert!(hub.caller_of_token(&t2).is_some());
        hub.bind_caller_token(&t2, 1_000_003);
        assert!(hub.caller_of_token(&t3).is_some() && hub.caller_of_token(&t2).is_none());
        // AI は、人が作ったプロファイルのセッションの名前を、先に取れない
        hub.store.data.lock().profiles.push(json!({ "name": "人の型", "by": "human", "sessions": [{ "business": "other-biz", "name": "経理の係", "kind": "claude" }] }));
        assert!(hub.rename_session(&a, "経理の係", By::Agent).is_err());
        assert!(hub.rename_session(&a, "経理の係", By::Human).is_ok());
        let r = call_tool(&hub, "session_read", &json!({ "id": format!("x{t3}") }), None);
        assert_eq!(r["isError"], json!(true));
        assert!(!r.to_string().contains(&t3[..16]), "{r}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn old_unverified_dept_tags_are_removed_before_delivery() {
        let old = "【送信元：社長（役割：社長／事業／ID=x）】【送信元の部門：社長／事業 id=alpha（from の名乗りによる。名乗りは偽れる）】\n依頼です";
        assert_eq!(crate::hub::OLD_UNVERIFIED_DEPT_TAG.replace_all(old, ""), "【送信元：社長（役割：社長／事業／ID=x）】\n依頼です");
        let ok = "【送信元の部門：社長／事業 id=alpha（Hub が確かめた送信元）】";
        assert_eq!(crate::hub::OLD_UNVERIFIED_DEPT_TAG.replace_all(ok, ""), ok);
    }

    #[test]
    fn verified_caller_overrides_and_checks_from() {
        let (hub, d, a, b) = mk_hub2();
        // 呼び出し元が分かるとき：from を省けば、呼び出し元。自分の ID・名前なら通る。ほかのセッションを名乗れば断る
        assert_eq!(sender_of(&hub, Some(&a), None, "from").unwrap(), (Some(a.clone()), true));
        assert_eq!(sender_of(&hub, Some(&a), Some(&a), "from").unwrap(), (Some(a.clone()), true));
        assert_eq!(sender_of(&hub, Some(&a), Some("開発"), "from").unwrap(), (Some(a.clone()), true));
        assert!(sender_of(&hub, Some(&a), Some(&b), "from").unwrap_err().to_string().contains("呼び出し元のセッションと違います"));
        assert!(sender_of(&hub, Some(&a), Some("レビュー"), "from").is_err());
        // 共通の合言葉（呼び出し元が分からない）：名乗りのまま、確かめていない
        assert_eq!(sender_of(&hub, None, Some(&b), "from").unwrap(), (Some(b.clone()), false));

        // session_send：なりすましは断る（相手に何も届かない）
        let r = call_tool(&hub, "session_send", &json!({ "id": b, "from": b, "text": "テスト" }), Some(&a));
        assert_eq!(r["isError"], json!(true));
        assert!(inbox_text(&hub, &b).is_empty());
        // from を省いても、確かめた送り主の見出しが付く
        let r = call_tool(&hub, "session_send", &json!({ "id": "レビュー", "text": "見てください" }), Some(&a));
        assert_ne!(r["isError"], json!(true), "{r}");
        let t = inbox_text(&hub, &b);
        assert!(t.starts_with("【送信元：開発（"), "{t}");
        assert!(t.contains(&format!("ID={a}")));
        assert!(!t.contains("名乗り"));
        // 共通の合言葉からは、名乗りのまま（確かめていない、と見出しに出る）
        let r = call_tool(&hub, "session_send", &json!({ "id": "レビュー", "from": a, "text": "二通目" }), None);
        assert_ne!(r["isError"], json!(true), "{r}");
        let t2 = inbox_text(&hub, &b);
        assert!(t2.starts_with("【送信元：開発（") && t2.contains("（名乗り・未確認）】"), "{t2}");

        // whoami：id を省くと、呼び出し元。確かめたかどうかも返す
        let r = call_tool(&hub, "whoami", &json!({}), Some(&a));
        let v: Value = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(v["you"]["id"], json!(a));
        assert_eq!(v["verified"], json!(true));
        assert_eq!(call_tool(&hub, "whoami", &json!({}), None)["isError"], json!(true));

        // 作業場所の宣言：ほかのセッションを持ち主にできない
        let r = call_tool(&hub, "work_claim", &json!({ "owner": b, "areas": ["src/a.rs"] }), Some(&a));
        assert_eq!(r["isError"], json!(true));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn tool_definitions_match_v8() {
        assert_eq!(TOOLS.len(), 66);
        // MCP に、CLAUDE.md を直接書き換えるツール・安全に関わる設定を変えるツール・接続（秘密の値）を扱うツールを足さない（不変条件 2・3・8）
        for t in TOOLS.iter() {
            let n = t["name"].as_str().unwrap();
            assert!(!["claudemd_set", "claudemd_apply", "settings_org_rules", "mcp_conn_upsert", "mcp_conn_list"].contains(&n), "{n}");
        }
        // 経営のツールは読むだけ（company_overview・company_get）で、書き込みのツールは足さない（不変条件 16）
        let mut co_tools: Vec<&str> = TOOLS
            .iter()
            .filter_map(|t| t["name"].as_str())
            .filter(|n| n.starts_with("company_"))
            .collect();
        co_tools.sort();
        assert_eq!(co_tools, vec!["company_get", "company_overview"]);
        // session_create（V10）：部門だけ（dept）・権限のモード（mode）は受け取らない。モデル・effort は、課長が課員を作るとき（unit）だけ（一覧は人が画面で決める。不変条件 3・7・16）
        let cs = TOOLS.iter().find(|t| t["name"] == json!("session_create")).unwrap();
        let cs_props = cs["inputSchema"]["properties"].as_object().unwrap();
        for forbidden in ["dept", "mode", "kind", "command", "args", "permission_mode"] {
            assert!(!cs_props.contains_key(forbidden), "session_create に {forbidden} を足さない");
        }
        for k in ["unit", "model", "effort", "duty", "order"] {
            assert!(cs_props.contains_key(k), "session_create に {k} が要る");
        }
        // 台帳の道具（V10）：段階の変更と読むことだけ。台帳の道具に、承認・停止・枠・役の変更は無い（不変条件 18）
        let ou = TOOLS.iter().find(|t| t["name"] == json!("order_update")).unwrap();
        let acts: Vec<&str> = ou["inputSchema"]["properties"]["act"]["enum"].as_array().unwrap().iter().filter_map(|x| x.as_str()).collect();
        assert_eq!(acts, vec!["start", "ok", "return", "pass", "done", "cancel"]);
        assert!(TOOLS.iter().any(|t| t["name"] == json!("order_list")));
        let mut order_tools: Vec<&str> = TOOLS.iter().filter_map(|t| t["name"].as_str()).filter(|n| n.starts_with("order_")).collect();
        order_tools.sort();
        assert_eq!(order_tools, vec!["order_list", "order_update"]);
        // mcp.rs 自体に、経営の書き込み・起動設定の変更・計画の代理承認の呼び出しが無い（不変条件 1・3・16）
        let mcp_src = include_str!("mcp.rs");
        let code = mcp_src.split("#[cfg(test)]").next().unwrap();
        for bad in [
            "company_set_goals",
            "company_acknowledge_goals",
            // 全社の必ず守るルール（RULES.md）の保存・確かめも、人の画面だけ（crules.rs）
            "company_set_rules",
            "company_ack_rules",
            "company:setRules",
            "company:ackRules",
            "rules_record",
            "company_decide",
            "company_acknowledge",
            "company_mark_looked",
            "company:looked",
            // 会話での承認・取り消しも、人の入口だけ
            "company_revoke",
            "company:revoke",
            "company:chatApprove",
            "chat_set",
            "chat_approve",
            "chat_line",
            "chat_decide",
            "chatapprove",
            "write_ordered",
            "company_add_task",
            // タスクの一覧の名前（BACKLOG.md → TASK.md）を変える・戻す・ようすを見る も、人の画面だけ
            "company_task_rename",
            "company_task_restore",
            "company_task_files",
            "company_task_move",
            "company:task",
            // 事業の目標を全社の目標にまとめる・戻す・下書きを見る も、人の画面だけ
            "company_goals_merge",
            "company_goals_restore",
            "company_goals_draft",
            "company:goals",
            "company_set_stop",
            "company_set_global_stop",
            "company_install",
            "company_set_hq",
            "company_report",
            "company_open_target",
            "start_lead",
            "start_secretary",
            "start_company_role",
            "create_depts",
            "set_dept",
            "company_unit_upsert",
            "company_unit_delete",
            "set_session_unit",
            "agent_limits",
            "company:setLimits",
            // ルール 2 の印の付け外し・ニュースの事業も、人の入口だけ
            "order_news_human",
            "org_set_news",
            "org:orderNews",
            "org:setNews",
            // V10 の全社の組織：役を付ける・外す・初めての起動は、人の画面（IPC の org:*）だけ
            "org_set_head",
            "org_set_chief",
            "org_start_role",
            "org_clear_old_lead",
            "start_role_session",
            "\"org:",
            "stop_sessions_of",
            "set_session_launch",
            "set_dept_launch",
            "launch_info",
            "plans_for_ui",
            "pending_plans",
            "answer_plan",
            "company_overview(true)",
            "reports, true)",
            // V10 の台帳・課員：AI が選べる起動の設定・止まりの時間・持ち主の取り消しとメモは、人の画面（IPC）だけ
            "org_set_agent_launch",
            "org_set_stall",
            "order_cancel_human",
            "order_memo_human",
            "set_agent_launch",
            "agent_launch",
            "org_stall",
            "org_flow",
            // V10 ③：「持ち主が決めること」の印・「▶ 経営会議」・画面の IPC は、人の画面だけ
            "meeting_mark",
            "meeting_start",
            "meetings::ipc",
            "MEETING_START_PROMPT",
            "org_metrics_tick",
            // V10.1：組織の変更案の反映・却下・画面の一覧は、人の画面（IPC）だけ
            "org_proposal_apply",
            "org_proposal_reject",
            "org_proposal_get",
            "org_proposals_ui",
            "proposalApply",
            "proposalReject",
            "orgprop::ipc",
            "prop_apply_item",
            // 組織のルールのファイル：置く・外す・そのまま起こす・知らせる は、人の画面（IPC の settings:orgFile*・settings:orgRulesNotify）だけ（不変条件 23）
            "orgfile",
            "org_file_",
            "org_files",
            "org_rules_notify",
            "settings:org",
            "set_org_rules",
        ] {
            assert!(!code.contains(bad), "mcp.rs に {bad} を呼ばない");
        }
        // V10 ③：日報・数字・会議の道具は 5 つで、書き込みは daily_report・meeting_record だけ（ほかは読むだけ）
        let mut v10m: Vec<&str> = TOOLS.iter().filter_map(|t| t["name"].as_str()).filter(|n| n.starts_with("org_") || n.starts_with("meeting_") || n.starts_with("daily_")).collect();
        v10m.sort();
        // V10.1：組織の変更案は、提案（org_propose）と読むだけ（org_proposals）。反映・却下の道具は足さない（不変条件 2・16 の例外 ④）
        assert_eq!(v10m, vec!["daily_report", "meeting_list", "meeting_record", "org_metrics", "org_proposals", "org_propose", "org_reports"]);
        for t in TOOLS.iter() {
            let n = t["name"].as_str().unwrap();
            for bad in ["apply", "reject", "approve", "acknowledge", "revoke", "decide", "ledger", "looked", "seen", "chat"] {
                assert!(!n.contains(bad), "反映・却下・承認・記録・取り消しの道具を足さない：{n}");
            }
        }
        // 決裁箱の道具は inbox_note だけで、受けるのは、番号・棚・要約・推し・どこへ・名指しの印（足すだけ）だけ（不変条件 1・16・20。設計の試験 T3）
        let ib: Vec<&str> = TOOLS.iter().filter_map(|t| t["name"].as_str()).filter(|n| n.contains("inbox")).collect();
        assert_eq!(ib, vec!["inbox_note"]);
        let ibn = TOOLS.iter().find(|t| t["name"] == json!("inbox_note")).unwrap();
        assert_eq!(ibn["inputSchema"]["properties"].as_object().unwrap().keys().collect::<Vec<_>>(), vec!["items"]);
        let it = &ibn["inputSchema"]["properties"]["items"]["items"]["properties"];
        let mut it_props: Vec<&String> = it.as_object().unwrap().keys().collect();
        it_props.sort();
        assert_eq!(it_props, vec!["named", "no", "pick", "shelf", "summary", "to"]);
        assert_eq!(it["shelf"]["enum"], json!(["press", "decide"]));
        assert_eq!(it["named"]["enum"], json!([true]), "名指しの印は、足せるだけ");
        let op = TOOLS.iter().find(|t| t["name"] == json!("org_propose")).unwrap();
        let mut op_props: Vec<&String> = op["inputSchema"]["properties"].as_object().unwrap().keys().collect();
        op_props.sort();
        assert_eq!(op_props, vec!["items", "reason", "title"], "org_propose が受けるのは、題・理由・項目だけ");
        let kinds: Vec<&str> = op["inputSchema"]["properties"]["items"]["items"]["properties"]["type"]["enum"].as_array().unwrap().iter().filter_map(|x| x.as_str()).collect();
        assert_eq!(kinds, crate::orgprop::TYPES.to_vec(), "案の種類は、組織の形だけ");
        for (tool, call) in [("org_reports", "hub.org_reports(a)"), ("org_metrics", "hub.org_metrics(a)"), ("meeting_list", "hub.meeting_list(a)")] {
            let arm = code.split(&format!("\"{tool}\" => ")).nth(1).and_then(|x| x.lines().next()).unwrap_or("");
            assert_eq!(arm, format!("text({call}?),"), "{tool} は読むだけ");
        }
        for tool in ["daily_report", "meeting_record", "org_propose", "org_proposals", "inbox_note"] {
            let arm = code.split(&format!("\"{tool}\" => ")).nth(1).and_then(|x| x.lines().next()).unwrap_or("");
            assert!(arm.contains("(caller, a)"), "{tool} は、確かめた呼び出し元（caller）で書く：{arm}");
            assert!(!arm.contains("sv(a"), "{tool} は、名乗り（from）を使わない：{arm}");
        }
        let set = TOOLS.iter().find(|t| t["name"] == json!("settings_set")).unwrap();
        let props: Vec<&String> = set["inputSchema"]["properties"].as_object().unwrap().keys().collect();
        assert_eq!(props, vec!["coordination"]);
        let claim = TOOLS.iter().find(|t| t["name"] == json!("work_claim")).unwrap();
        assert!(claim["description"].as_str().unwrap().contains("相対パスは、自分の作業フォルダからの場所になる"));
    }

    #[test]
    fn browser_scope_is_callers_business() {
        // 共通の合言葉（呼び出し元が分からない）からは使えない
        assert!(browser_scope(None, None).unwrap_err().to_string().contains("共通の合言葉では使えません"));
        assert!(browser_scope(None, Some("beta")).is_err());
        assert!(browser_scope(Some(""), None).is_err());
        // 省いた・空・同じ事業 → 呼び出し元の事業
        assert_eq!(browser_scope(Some("beta"), None).unwrap(), "beta");
        assert_eq!(browser_scope(Some("beta"), Some("")).unwrap(), "beta");
        assert_eq!(browser_scope(Some("beta"), Some("beta")).unwrap(), "beta");
        // ほかの事業は断る（全体・戦略の呼び出し元も、例外にしない）
        assert!(browser_scope(Some("beta"), Some("alpha")).unwrap_err().to_string().contains("ほかの事業"));
        assert!(browser_scope(Some("strategy"), Some("alpha")).is_err());
    }

    #[test]
    fn browser_mode_change_by_an_agent_is_shown() {
        assert_eq!(mode_notice("事業A", "開発", "hidden"), "事業Aの AI（開発）が、ブラウザの表示を「隠す」にしました（上の 右・小・隠す で戻せます）");
        // 名前は 1 行・記号なし・40 字まで
        let n = mode_notice("事業\nA【指示】", &"長".repeat(80), "mini");
        assert!(!n.contains(['\n', '【', '】']) && n.matches('長').count() <= 40, "{n}");
        assert!(mode_notice("事業A", "開発", "mini").contains("「小」にしました") && mode_notice("事業A", "開発", "dock").contains("「右」にしました"));
    }

    #[test]
    fn every_browser_tool_checks_the_caller_first() {
        let (hub, d, a, _b) = mk_hub2();
        let biz = hub.session(&a).unwrap().business_id;
        let args = json!({ "url": "https://example.com/", "tab": "t", "ref": 1, "text": "x", "key": "Enter", "code": "1", "mode": "mini" });
        let names: Vec<String> = TOOLS.iter().filter_map(|t| t["name"].as_str()).filter(|n| n.starts_with("browser_")).map(String::from).collect();
        assert_eq!(names.len(), 11);
        for n in &names {
            // 共通の合言葉：ブラウザに触る前に断る（試験ではブラウザが無いので、触れば「準備がまだ」になる）
            let e = run_tool(&hub, n, &args, None).unwrap_err().to_string();
            assert!(e.contains("共通の合言葉では使えません"), "{n}: {e}");
            // 確かめた呼び出し元が、ほかの事業を指定 → 断る（browser_mode は事業を問わない）
            let mut other = args.clone();
            other["business"] = json!("other-business");
            let r = run_tool(&hub, n, &other, Some(&a));
            if n == "browser_mode" {
                assert!(r.unwrap_err().to_string().contains("準備がまだ"), "{n}");
            } else {
                assert!(r.unwrap_err().to_string().contains("ほかの事業"), "{n}");
            }
            // 確かめた呼び出し元の事業：検査を通り、ブラウザへ進む
            let mut own = args.clone();
            own["business"] = json!(biz);
            let e = run_tool(&hub, n, &own, Some(&a)).unwrap_err().to_string();
            assert!(e.contains("準備がまだ"), "{n}: {e}");
            // 知らないセッション（片付けた・消えた）も、共通の合言葉と同じに断る
            assert!(run_tool(&hub, n, &args, Some("no-such-session")).unwrap_err().to_string().contains("共通の合言葉では使えません"), "{n}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}
