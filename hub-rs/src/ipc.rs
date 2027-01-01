// 画面からの操作（IPC）。JS 版（main.js の H('...')）と同じチャンネル名・同じ引数。
// 画面（人）の操作なので、by は Human を明示する（安全の不変条件 11）。
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Map, Value};
use std::sync::Arc;

use crate::hub::{By, CreateArgs, Hub};
use crate::platform;

/// 画面に渡す設定（秘密の値は含めない）
pub struct UiInfo {
    pub version: String,
    pub notices: Vec<String>,
}

/// チャンネルの許可リスト（JS 版の preload.js と同じ頭＋V9 の会話の記録）
pub fn allowed(ch: &str) -> bool {
    let head = ch.split([':', '.']).next().unwrap_or("");
    ch.len() > head.len() && ["state", "session", "pty", "browser", "business", "ui", "mcp", "audit", "settings", "chatlog", "company", "org"].contains(&head)
}

fn s(a: &[Value], i: usize) -> Result<String> {
    a.get(i).and_then(|v| v.as_str()).map(String::from).ok_or_else(|| anyhow!("引数 {} がありません", i + 1))
}
fn opt_s(a: &[Value], i: usize) -> String {
    a.get(i).and_then(|v| v.as_str()).unwrap_or("").to_string()
}
fn obj(a: &[Value], i: usize) -> Map<String, Value> {
    a.get(i).and_then(|v| v.as_object()).cloned().unwrap_or_default()
}
/// 事業の id の並び。無い（null）なら None（＝全部）。形が違えば断る（「全部」と取り違えない）
fn opt_ids(a: &[Value], i: usize) -> Result<Option<Vec<String>>> {
    match a.get(i) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(l)) => l.iter().map(|x| x.as_str().map(String::from).ok_or_else(|| anyhow!("事業の id（文字列）の並びが必要です"))).collect::<Result<Vec<_>>>().map(Some),
        _ => Err(anyhow!("事業の id の並びが必要です")),
    }
}
/// 台帳の番号（数・"12"・"#12"）
fn order_no(a: &[Value], i: usize) -> Result<u64> {
    let n = match a.get(i) {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0),
        Some(Value::String(t)) => t.trim().trim_start_matches('#').parse().unwrap_or(0),
        _ => 0,
    };
    if n == 0 {
        bail!("台帳の番号がありません");
    }
    Ok(n)
}
fn u16_of(a: &[Value], i: usize) -> u16 {
    a.get(i).and_then(|v| v.as_f64()).map(|f| f.clamp(0.0, 1000.0) as u16).unwrap_or(0)
}
fn str_field(o: &Map<String, Value>, k: &str) -> Option<String> {
    o.get(k).and_then(|v| v.as_str()).filter(|v| !v.is_empty()).map(String::from)
}

pub fn ui_settings(hub: &Hub, info: &UiInfo) -> Value {
    let d = hub.store.data.lock();
    json!({
        "mcpPort": d.settings.mcp_port,
        "cdp": d.settings.cdp,
        "orgRules": d.settings.org_rules,
        "sleepIdleMin": d.settings.sleep_idle_min.unwrap_or(0),
        "lowMemory": d.settings.low_memory.unwrap_or(false),
        "chatLog": d.settings.chat_log != Some(false),
        // 全社の事業（全体・戦略）の id。片付けた・決めていないときは空（左の一覧の既定の並び〔組織／事業〕に使う。V10.1）
        "hqBusiness": Hub::hq_id_locked(&d),
        "version": info.version,
        "inheritedFrom": d.settings.inherited_from.clone().unwrap_or_default(),
        "notices": info.notices,
        "engine": "rust",
    })
}

fn mcp_command(hub: &Hub) -> (u16, String) {
    let d = hub.store.data.lock();
    let port = d.settings.mcp_port;
    (port, format!("claude mcp add --transport http --scope user buildersloop-hub http://127.0.0.1:{port}/mcp --header \"Authorization: Bearer {}\"", d.settings.token))
}

pub fn dispatch(hub: &Arc<Hub>, info: &UiInfo, ch: &str, a: &[Value]) -> Result<Value> {
    if !allowed(ch) {
        bail!("不許可のチャンネル：{ch}");
    }
    Ok(match ch {
        "state:get" => {
            let mut ov = hub.overview(true);
            if let Value::Object(o) = &mut ov {
                o.insert("settings".into(), ui_settings(hub, info));
                o.insert("audit".into(), Value::Array(hub.audit_tail(100)));
            }
            ov
        }
        // 組織のルール：人（画面）だけが変える。MCP からは、読むだけ。
        "settings:orgRules" => {
            hub.set_org_rules(&opt_s(a, 0))?;
            ui_settings(hub, info)
        }
        // 組織のルールのファイル（事業の作業フォルダ）：置く・外す・そのまま起こす・動いているセッションに知らせる は、人（画面）だけ（orgfile.rs。不変条件 23）
        "settings:orgFiles" => hub.org_files(),
        "settings:orgFilePlace" => hub.org_file_place(&s(a, 0)?, By::Human)?,
        "settings:orgFileRemove" => hub.org_file_remove(&s(a, 0)?, By::Human)?,
        "settings:orgFileShow" => hub.org_file_show(&s(a, 0)?)?,
        "settings:orgFileAllow" => hub.org_file_allow(&s(a, 0)?, &s(a, 1)?, By::Human)?,
        "settings:orgRulesNotify" => hub.org_rules_notify(By::Human)?,
        "session:create" => {
            let o = obj(a, 0);
            let args = CreateArgs {
                business_id: str_field(&o, "businessId").unwrap_or_default(),
                name: str_field(&o, "name"),
                role: str_field(&o, "role"),
                kind: str_field(&o, "kind"),
                cwd: str_field(&o, "cwd"),
                prompt: str_field(&o, "prompt"),
                command: str_field(&o, "command"),
                start: o.get("start").and_then(|v| v.as_bool()),
                args: o.get("args").and_then(|v| v.as_array()).map(|x| x.iter().filter_map(|y| y.as_str().map(String::from)).collect()),
                no_preamble: o.get("noPreamble").and_then(|v| v.as_bool()).unwrap_or(false),
                preset: str_field(&o, "preset"),
                dept: {
                    let d = str_field(&o, "dept");
                    // V10：前の版の「事業の社長」（lead）は、新しくは付けない
                    if d.as_deref() == Some("lead") {
                        bail!("{}", crate::hub::LEAD_GONE);
                    }
                    d
                },
                ..Default::default()
            };
            hub.create_session(args, By::Human)?
        }
        "session:start" => hub.start_session(&s(a, 0)?, By::Human)?,
        // 前回、Hub が正しく終わらなかったとき（#225）：止まったセッションの再開は、人が画面で押したときだけ（MCP の道具は無い）
        "session:crashInfo" => hub.crash_info(),
        "session:crashResume" => {
            let ids: Vec<String> = a.first().and_then(|v| v.as_array()).map(|x| x.iter().filter_map(|y| y.as_str().map(String::from)).collect()).unwrap_or_default();
            hub.crash_resume(&ids)
        }
        "session:crashDismiss" => {
            hub.crash_dismiss();
            Value::Null
        }
        "session:stop" => {
            hub.stop_session(&s(a, 0)?);
            Value::Null
        }
        "session:rename" => {
            hub.rename_session(&s(a, 0)?, &opt_s(a, 1), By::Human)?;
            Value::Null
        }
        "session:role" => {
            hub.set_role(&s(a, 0)?, &opt_s(a, 1))?;
            Value::Null
        }
        "session:note" => {
            hub.set_session_note(&s(a, 0)?, &opt_s(a, 1))?;
            Value::Null
        }
        "session:archive" => {
            hub.archive_session(&s(a, 0)?)?;
            Value::Null
        }
        "session:inbox" => hub.inbox_of(&s(a, 0)?)?,
        "session:inboxClear" => hub.inbox_clear(&s(a, 0)?)?,
        "session:openPane" => {
            hub.open_pane(&s(a, 0)?);
            Value::Null
        }
        "session:closePane" => {
            hub.close_pane(&s(a, 0)?);
            Value::Null
        }
        "session:key" => json!(hub.send_key(&s(a, 0)?, &s(a, 1)?, 1, By::Human)?),
        // 端末の再現を作り直したあとの止めを、人が画面で確かめて外す（この口だけ。MCP には無い）
        "session:rebuiltClear" => hub.clear_rebuilt_hold(&s(a, 0)?)?,
        // 画面の打鍵は hub_write（main.rs）を通る。ここから来たものは、会話での承認には使わない
        "pty:write" => json!(hub.write_ordered(&s(a, 0)?, opt_s(a, 1), crate::chatapprove::Mark::Other)),
        "pty:resize" => {
            hub.ptys.resize(&s(a, 0)?, u16_of(a, 1), u16_of(a, 2));
            Value::Null
        }
        // Rust 版：描き直しの控えと、その時点の通しのバイト数（あとから届く出力との重なりを見分ける）
        // 先に受け取りを始めてから、控えを取る（あいだの出力は、控えにも入り、知らせにも来る。画面は、通しの番号で重なりを捨てる）
        "pty:snapshot" => {
            let id = s(a, 0)?;
            hub.attach_one(&id, a.get(1).and_then(|v| v.as_u64()).unwrap_or(0));
            let (text, end, gen) = hub.ptys.snapshot(&id);
            json!({ "text": text, "end": end, "gen": gen })
        }
        // Rust 版：画面がいま描いている区画（ここにあるセッションだけ、出力を送る）
        "pty:attach" => {
            let ids = a.first().and_then(|v| v.as_array()).map(|x| x.iter().filter_map(|y| y.as_str().map(String::from)).collect()).unwrap_or_default();
            hub.set_attached(ids, a.get(1).and_then(|v| v.as_u64()).unwrap_or(0));
            Value::Null
        }
        // ---- 事業の管理（人の画面。CLAUDE.md の書き込み・変更案の反映は、ここだけ）
        "business:upsert" => {
            let o = obj(a, 0);
            hub.business_upsert(
                &str_field(&o, "id").unwrap_or_default(),
                o.get("name").and_then(|v| v.as_str()),
                o.get("color").and_then(|v| v.as_str()),
                o.get("cwd").and_then(|v| v.as_str()),
                o.get("note").and_then(|v| v.as_str()),
                By::Human,
            )?
        }
        "business:archive" => hub.business_archive(&s(a, 0)?, a.get(1).and_then(|v| v.as_bool()).unwrap_or(true), By::Human)?,
        "business:dirUpsert" => hub.dir_upsert(&s(a, 0)?, &opt_s(a, 1), &opt_s(a, 2), By::Human)?,
        "business:dirDelete" => hub.dir_delete(&s(a, 0)?, &opt_s(a, 1), By::Human)?,
        // 登録したフォルダに引き直し、フォルダのときだけ開く
        "business:dirOpen" => {
            let idx = a.get(1).and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            json!(platform::open_folder(&hub.openable_dir(&s(a, 0)?, idx)?))
        }
        "business:claudeList" => hub.claude_md_list(&s(a, 0)?)?,
        "business:claudeGet" => hub.claude_md_get(&s(a, 0)?, a.get(1).and_then(|v| v.as_str()))?,
        "business:claudeSet" => {
            // 中身が無い（届いていない）ときは、空で上書きしない（JS 版と同じく断る）
            let content = a.get(2).and_then(|v| v.as_str()).ok_or_else(|| anyhow!("content が必要です"))?;
            hub.claude_md_set(&s(a, 0)?, a.get(1).and_then(|v| v.as_str()), content)?
        }
        "business:claudeTemplate" => json!(hub.claude_md_template(&s(a, 0)?)?),
        "business:claudeBackups" => hub.claude_md_backups(&s(a, 0)?),
        // 決裁箱（V10.1・#78）：全事業の CLAUDE.md の変更案の一覧（読むだけ。反映・却下は、いまどおり下の 2 つ）
        "business:pendingList" => hub.claude_pending_list_ui(),
        "business:pendingGet" => hub.claude_pending_get(&s(a, 0)?)?,
        "business:pendingApply" => hub.claude_pending_apply(&s(a, 0)?)?,
        "business:pendingReject" => hub.claude_pending_reject(&s(a, 0)?),
        "session:setupAgent" => hub.start_setup_agent(a.first().and_then(|v| v.as_str()), None, By::Human)?,
        "session:profileRun" => hub.profile_run(&s(a, 0)?, By::Human)?,
        "business:note" => {
            hub.set_business_note(&s(a, 0)?, &opt_s(a, 1))?;
            Value::Null
        }
        "ui:set" => {
            hub.set_ui(obj(a, 0));
            Value::Null
        }
        "ui:board" => hub.board(),
        // この版の変更点（同梱の CHANGELOG.md を読むだけ。人の画面だけで、MCP には足さない）（#2）
        "ui:changelog" => {
            let name = crate::changelog::release_name(env!("CARGO_PKG_VERSION"));
            let section = crate::changelog::version_section(crate::changelog::CHANGELOG, &name);
            json!({ "name": name, "section": section, "full": crate::changelog::CHANGELOG })
        }
        "ui:office" => hub.office_state(),
        // オフィスの組織（V10 ④）：部門ごとの課・開いている指示と止まっている指示の数・持ち主が決めることの数・開いている経営会議（読むだけ。MCP には足さない）
        "ui:officeOrg" => hub.office_org(),
        "ui:copy" => {
            let t = crate::util::slice_utf16(&opt_s(a, 0), 1_000_000);
            platform::set_clipboard(&t)?;
            json!(true)
        }
        "ui:paste" => json!(platform::get_clipboard()),
        "ui:memory" => crate::memory::report(hub),
        // 軽くする設定（人だけが変える。MCP には足さない）
        "settings:light" => {
            let o = obj(a, 0);
            let mins = o.get("sleepIdleMin").and_then(|v| v.as_f64()).map(|f| f.clamp(0.0, 1440.0) as u32);
            hub.set_light(mins, o.get("lowMemory").and_then(|v| v.as_bool()));
            ui_settings(hub, info)
        }
        "session:mcpMode" => {
            hub.set_mcp_mode(&s(a, 0)?, &opt_s(a, 1))?;
            Value::Null
        }
        "session:sleep" => {
            hub.sleep_session(&s(a, 0)?, "人が画面で休ませました");
            Value::Null
        }
        "mcp:info" => {
            let (port, cmd) = mcp_command(hub);
            // 画面には、合言葉を渡さない（伏せた形だけ。本物は「コマンドをコピー」でクリップボードにだけ入る）
            let tok = hub.store.data.lock().settings.token.clone();
            let cmd = if tok.is_empty() { cmd } else { cmd.replace(&tok, "●●●●●●（コピーすると、本物が入ります）") };
            // override：Hub が起動するセッションに、Hub の MCP を渡す設定か（作り直したあとの案内を分けるため）
            let over = hub.store.data.lock().settings.mcp_override;
            json!({ "port": port, "cmd": cmd, "override": over })
        }
        "mcp:copyCommand" => {
            let (_, cmd) = mcp_command(hub);
            platform::set_clipboard(&cmd)?;
            json!(true)
        }
        // 共通の合言葉を作り直す（人の画面だけ。新しい値は返さない。#227）
        "mcp:regenToken" => {
            hub.regen_global_token()?;
            json!(true)
        }
        // ---- アプリ内ブラウザ（人の画面）
        "browser:tabs" => json!(crate::browser::get().map(|b| b.info()).unwrap_or_default()),
        "browser:bounds" => {
            if let Ok(b) = crate::browser::get() {
                b.set_bounds(a.first().unwrap_or(&Value::Null));
            }
            Value::Null
        }
        "browser:visible" => {
            if let Ok(b) = crate::browser::get() {
                b.set_visible(a.first().and_then(|v| v.as_bool()).unwrap_or(true));
            }
            Value::Null
        }
        "browser:mode" => {
            let m = a.first().and_then(|v| v.as_str()).filter(|m| ["dock", "mini", "hidden"].contains(m)).unwrap_or("dock").to_string();
            let mut p = Map::new();
            p.insert("dock".into(), json!(m));
            hub.set_ui(p);
            if let Ok(b) = crate::browser::get() {
                b.set_mode(&m);
            }
            Value::Null
        }
        "browser:open" => {
            let biz = a.get(1).and_then(|v| v.as_str()).filter(|x| !x.is_empty()).map(String::from).unwrap_or_else(|| hub.current_business());
            json!(crate::browser::get()?.open_tab(&opt_s(a, 0), &biz)?)
        }
        "browser:navigate" => crate::browser::get()?.navigate(&opt_s(a, 0), None)?,
        "browser:back" => {
            crate::browser::get()?.back()?;
            Value::Null
        }
        "browser:forward" => {
            crate::browser::get()?.forward()?;
            Value::Null
        }
        "browser:reload" => {
            crate::browser::get()?.reload()?;
            Value::Null
        }
        "browser:close" => {
            crate::browser::get()?.close_tab(&s(a, 0)?)?;
            Value::Null
        }
        "browser:activate" => {
            crate::browser::get()?.activate(&s(a, 0)?);
            Value::Null
        }
        // ---- MCP の接続（人が画面で行う IPC だけ。MCP のツールには足さない。秘密の値は画面に返さない：不変条件 8）
        "mcp:catalog" => hub.conn_catalog(),
        "mcp:conns" => hub.conn_list(),
        "mcp:connUpsert" => hub.conn_upsert(&obj(a, 0))?,
        "mcp:connDelete" => {
            hub.conn_remove(&s(a, 0)?)?;
            json!(true)
        }
        "session:mcpGet" => {
            let id = s(a, 0)?;
            if hub.session_public(&id).is_none() {
                bail!("セッションがありません");
            }
            json!({ "ids": hub.conn_session_ids(&id), "conns": hub.conn_list() })
        }
        "session:mcpSet" => {
            let ids: Vec<String> = a.get(1).and_then(|v| v.as_array()).map(|x| x.iter().filter_map(|y| y.as_str().map(String::from)).collect()).unwrap_or_default();
            hub.conn_set_session(&s(a, 0)?, &ids)?
        }
        // ---- 会話の記録（人の画面だけ。MCP には足さない）
        "chatlog:info" => hub.chatlog_info(),
        "chatlog:read" => {
            let o = obj(a, 0);
            let day = str_field(&o, "day").ok_or_else(|| anyhow!("day が必要です"))?;
            let business = str_field(&o, "business");
            let session = str_field(&o, "session");
            let q = str_field(&o, "q");
            let limit = o.get("limit").and_then(|v| v.as_u64()).map(|n| n as usize).unwrap_or(crate::chatlog::MAX_READ_LIMIT);
            Value::Array(hub.chatlog.read_day(&day, business.as_deref(), session.as_deref(), q.as_deref(), limit)?)
        }
        "chatlog:set" => {
            let o = obj(a, 0);
            let enabled = o.get("enabled").and_then(|v| v.as_bool()).ok_or_else(|| anyhow!("enabled（true／false）が必要です"))?;
            hub.set_chatlog_enabled(enabled);
            hub.chatlog_info()
        }
        "chatlog:openDir" => {
            let dir = hub.chatlog.dir();
            let _ = std::fs::create_dir_all(dir);
            json!(platform::open_folder(&dir.to_string_lossy()))
        }
        // ---- 経営（全体・戦略部門と、事業ごとの管理）。目標・承認・却下・停止・仕組みの導入・全体の指定・部門の割り当て・社長と秘書の起動は、人（画面）だけ。MCP は読むだけ（不変条件 16）。
        "company:overview" => hub.company_overview(true),
        "company:badge" => hub.company_badge(),
        "company:get" => hub.company_get(&s(a, 0)?, 1, true)?,
        // 日報は AI が書いた文：見えない文字を、見える印（⟦?⟧）にして見せる
        "company:report" => json!(crate::guard::mark_invisible(&hub.company_report(&s(a, 0)?, &opt_s(a, 1))?)),
        "company:setGoals" => {
            // 中身が無い（届いていない）ときは、空で上書きしない
            let text = a.get(1).and_then(|v| v.as_str()).ok_or_else(|| anyhow!("目標の内容（文字列）が必要です"))?;
            hub.company_set_goals(&s(a, 0)?, text, a.get(2).and_then(|v| v.as_str()))?
        }
        "company:ackGoals" => hub.company_acknowledge_goals(&s(a, 0)?, a.get(1).and_then(|v| v.as_str()))?,
        // 全社の必ず守るルール（RULES.md。crules.rs）：保存して確かめる・いまのファイルを確かめる。人の画面だけ（MCP からは呼ばない。不変条件 16）
        "company:setRules" => {
            let text = a.first().and_then(|v| v.as_str()).ok_or_else(|| anyhow!("全社のルールの内容（文字列）が必要です"))?;
            hub.company_set_rules(text, a.get(1).and_then(|v| v.as_str()))?
        }
        "company:ackRules" => hub.company_ack_rules(a.first().and_then(|v| v.as_str()))?,
        "company:approve" => hub.company_decide(&s(a, 0)?, &opt_s(a, 1), true)?,
        "company:reject" => hub.company_decide(&s(a, 0)?, &opt_s(a, 1), false)?,
        "company:acknowledge" => hub.company_acknowledge(&s(a, 0)?, &opt_s(a, 1))?,
        // 承認の記録の無い [x] を「見た」（上の ⚠ の数から外すだけ。承認ではない。不変条件 16・20）
        "company:looked" => hub.company_mark_looked(&s(a, 0)?, &opt_s(a, 1), &opt_s(a, 2))?,
        // 取り消し（まだ使われていない承認。不変条件 16）
        "company:revoke" => hub.company_revoke(&s(a, 0)?, &opt_s(a, 1))?,
        // 会話での承認の「入・切」（人の画面だけ。不変条件 16・21）
        "company:chatApprove" => hub.chat_set(a.first().and_then(|v| v.as_bool()).unwrap_or(false), By::Human)?,
        "company:addTask" => {
            let o = obj(a, 1);
            hub.company_add_task(&s(a, 0)?, o.get("dept").and_then(|v| v.as_str()), o.get("prio").and_then(|v| v.as_str()), o.get("text").and_then(|v| v.as_str()))?
        }
        // 事業の目標を、全社の GOALS.md の「事業ごとの方針」の節にまとめる：下書き（読むだけ）・まとめる・戻す。人の画面だけ（MCP からは呼ばない。不変条件 16）
        "company:goalsDraft" => hub.company_goals_draft(opt_ids(a, 0)?.as_deref())?,
        "company:goalsMerge" => {
            // 中身が無い（届いていない）ときは、空で上書きしない
            let items = a.get(2).and_then(|v| v.as_array()).ok_or_else(|| anyhow!("まとめる事業の並びが必要です"))?;
            let items = items.iter().map(|x| Ok((s(&[x["id"].clone()], 0)?, s(&[x["sha"].clone()], 0)?))).collect::<Result<Vec<_>>>()?;
            hub.company_goals_merge(&s(a, 0)?, &s(a, 1)?, &items, By::Human)?
        }
        "company:goalsRestore" => hub.company_goals_restore(opt_ids(a, 0)?.as_deref(), By::Human)?,
        // タスクの一覧の名前（BACKLOG.md → TASK.md）：ようすを見る・変える・戻す。人の画面だけ（MCP からは呼ばない。不変条件 16）
        "company:taskFiles" => hub.company_task_files(&s(a, 0)?)?,
        "company:taskRename" => hub.company_task_rename(&s(a, 0)?, By::Human)?,
        "company:taskRestore" => hub.company_task_restore(&s(a, 0)?, By::Human)?,
        "company:setStop" => hub.company_set_stop(&s(a, 0)?, a.get(1).and_then(|v| v.as_bool()).unwrap_or(false), a.get(2).and_then(|v| v.as_bool()).unwrap_or(false))?,
        "company:setGlobalStop" => hub.company_set_global_stop(a.first().and_then(|v| v.as_bool()).unwrap_or(false), a.get(1).and_then(|v| v.as_bool()).unwrap_or(false)),
        "company:install" => hub.company_install(&s(a, 0)?)?,
        "company:setHq" => {
            let r = hub.company_set_hq(&opt_s(a, 0), a.get(1).and_then(|v| v.as_str()))?;
            hub.emit_ui();
            r
        }
        "company:startLead" => hub.start_lead(&s(a, 0)?)?,
        // 秘書の起動（人の画面だけ。全体・戦略の事業の中だけ）
        "company:startSecretary" => hub.start_secretary(&s(a, 0)?)?,
        "company:createDepts" => hub.create_depts(&s(a, 0)?, None)?,
        "company:openDir" => json!(platform::open_folder(&hub.company_open_target(&s(a, 0)?)?)),
        "session:dept" => hub.set_dept(&s(a, 0)?, &opt_s(a, 1))?,
        // 課（部門の下の組織。#61）：作る・変える・消す・セッションを入れる／外すのは、人（画面）だけ。MCP は読むだけ（不変条件 16）。
        "company:unitUpsert" => hub.company_unit_upsert(&s(a, 0)?, &obj(a, 1), By::Human)?,
        "company:unitDelete" => hub.company_unit_delete(&s(a, 0)?, By::Human)?,
        "session:unit" => hub.set_session_unit(&s(a, 0)?, &opt_s(a, 1), By::Human)?,
        // AI が動かせる数の枠と、全体・戦略部門が依頼を送れる事業（#62）：変えるのは、人（画面）だけ。MCP は読むだけ（不変条件 16）。
        "company:setLimits" => hub.set_agent_limits(&obj(a, 0), By::Human)?,
        // V10 の全社の組織（人の画面だけ。MCP からは呼ばない：不変条件 16）
        "org:chart" => hub.org_chart(),
        "org:setHead" => hub.org_set_head(&s(a, 0)?, &opt_s(a, 1), By::Human)?,
        "org:setChief" => hub.org_set_chief(&s(a, 0)?, &opt_s(a, 1), By::Human)?,
        "org:startRole" => hub.org_start_role(&s(a, 0)?, &opt_s(a, 1), By::Human)?,
        "org:clearOldLead" => hub.org_clear_old_lead(&s(a, 0)?, By::Human)?,
        // V10 の ②：AI が選べるモデル・effort・課員の上限、止まりの時間・工程の決まり、台帳（読む・取り消す・メモ）。どれも人の画面だけ
        "org:settings" => hub.org_settings_info(),
        "org:setAgentLaunch" => hub.org_set_agent_launch(&obj(a, 0), By::Human)?,
        "org:setStall" => hub.org_set_stall(&obj(a, 0), By::Human)?,
        // 人の画面の口：指示書の本文も返す（MCP の order_list の共通の合言葉〔呼び出し元なし〕とは分ける）
        "org:orders" => hub.order_list_for_screen(a.first().filter(|v| v.is_object()).unwrap_or(&json!({ "state": "all", "limit": 300 }))),
        "org:orderCancel" => hub.order_cancel_human(order_no(a, 0)?, &opt_s(a, 1), By::Human)?,
        "org:orderMemo" => hub.order_memo_human(order_no(a, 0)?, &opt_s(a, 1), By::Human)?,
        // ルール 2（#461 PR 5）：根の印の付け外しと、ニュースの事業（人の画面だけ）
        "org:orderNews" => hub.order_news_human(order_no(a, 0)?, &opt_s(a, 1), By::Human)?,
        "org:setNews" => hub.org_set_news(&opt_s(a, 0), By::Human)?,
        // 起動の設定（モデル・effort・mode）と、計画（plan mode）の承認待ちの一覧：人（画面）だけ。計画への答えは、端末で人が選ぶ（Hub は選ばない）。
        "session:launchGet" => hub.launch_info(&s(a, 0)?)?,
        "session:launchSet" => hub.set_session_launch(&s(a, 0)?, &obj(a, 1))?,
        "company:setDeptLaunch" => hub.set_dept_launch(&s(a, 0)?, &opt_s(a, 1), &obj(a, 2))?,
        "company:plans" => hub.plans_for_ui(a.first().and_then(|v| v.as_str()).filter(|x| !x.is_empty())),
        // 日報・数字・経営会議（V10 ③。meetings.rs）：読む（org:metrics・org:reports・org:meetings）と、人だけの操作（「持ち主が決めること」の印 org:meetingMark・「▶ 経営会議」org:meetingStart）。MCP からは呼ばない（不変条件 16・18）
        ch if crate::meetings::IPC.contains(&ch) => crate::meetings::ipc(hub, ch, a)?,
        // 組織の変更案（V10.1。orgprop.rs）：一覧・1 件を読む（org:proposals・org:proposalGet）と、人だけの反映・却下（org:proposalApply・org:proposalReject）。MCP からは呼ばない（不変条件 16 の例外 ④）
        ch if crate::orgprop::IPC.contains(&ch) => crate::orgprop::ipc(hub, ch, a)?,
        _ => bail!("この操作は、Rust 版（V9 の試作）では、まだ使えません：{ch}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_allowlist() {
        assert!(allowed("state:get"));
        assert!(allowed("pty:write"));
        assert!(allowed("ui:office"));
        assert!(allowed("ui:officeOrg"));
        assert!(allowed("ui:changelog"));
        assert!(allowed("chatlog:info"));
        assert!(allowed("chatlog:read"));
        assert!(allowed("company:overview"));
        assert!(allowed("company:approve"));
        assert!(allowed("company:taskRename"));
        assert!(allowed("company:goalsMerge"));
        assert!(allowed("company:goalsRestore"));
        assert!(allowed("company:taskRestore"));
        assert!(allowed("session:dept"));
        assert!(allowed("session:launchGet"));
        assert!(allowed("company:startSecretary"));
        assert!(allowed("company:unitUpsert"));
        assert!(allowed("company:unitDelete"));
        assert!(allowed("session:unit"));
        assert!(allowed("company:setLimits"));
        assert!(allowed("org:chart"));
        assert!(allowed("org:setHead"));
        assert!(allowed("org:setChief"));
        assert!(allowed("org:startRole"));
        assert!(allowed("org:clearOldLead"));
        assert!(allowed("org:settings"));
        assert!(allowed("org:setAgentLaunch"));
        assert!(allowed("org:setStall"));
        assert!(allowed("org:orders"));
        assert!(allowed("org:orderCancel"));
        assert!(allowed("org:orderMemo"));
        assert!(allowed("org:orderNews"));
        assert!(allowed("org:setNews"));
        assert!(allowed("business:pendingList"));
        for ch in crate::meetings::IPC {
            assert!(allowed(ch), "{ch}");
        }
        for ch in crate::orgprop::IPC {
            assert!(allowed(ch), "{ch}");
        }
        assert!(!allowed("org"));
        assert!(!allowed("shell:exec"));
        assert!(!allowed("state"));
        assert!(!allowed("evil:x"));
    }

    #[test]
    fn ui_settings_reports_effective_hq_business() {
        // 左の一覧の既定の並び（V10.1）：全社の事業があれば「組織」。画面に渡すのは、効いている全社の事業の id だけ
        let d = std::env::temp_dir().join(format!("blh-ipc-{}", crate::util::random_hex(4)));
        std::fs::create_dir_all(&d).unwrap();
        let (store, _) = crate::store::Store::open(d.join("hub.json"), Some(d.clone())).unwrap();
        let (hub, _rx) = Hub::new(store, Box::new(|_, _| {}));
        let info = UiInfo { version: "V10".into(), notices: vec![] };
        assert_eq!(ui_settings(&hub, &info)["hqBusiness"], "", "決めていなければ空");
        let biz = hub.store.data.lock().businesses[0].id.clone();
        hub.store.data.lock().settings.hq_business = biz.clone();
        assert_eq!(ui_settings(&hub, &info)["hqBusiness"], json!(biz));
        hub.store.data.lock().businesses[0].archived = true;
        assert_eq!(ui_settings(&hub, &info)["hqBusiness"], "", "片付けた事業は、全社の事業として扱わない");
        hub.store.data.lock().settings.hq_business = "nope".into();
        assert_eq!(ui_settings(&hub, &info)["hqBusiness"], "", "無い事業も空");
        let _ = std::fs::remove_dir_all(&d);
    }
}
