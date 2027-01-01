// BuildersLoop Hub（Rust 版・V9）— 起動・画面・版のデータの引き継ぎ。
// 画面は WebView2（Windows に入っている Edge の部品）を 1 つだけ使い、中核（セッション・端末・安全装置）は Rust で動かす。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod activity;
mod admin;
mod browser;
mod changelog;
mod chatapprove;
mod chatlog;
mod claude_status;
mod company;
mod connections;
mod crash;
mod crules;
mod goals;
mod guard;
mod hub;
mod inbox;
mod ipc;
mod limits;
mod manage;
mod mcp;
mod meetings;
mod metrics;
mod memory;
mod orders;
mod org;
mod orgfile;
mod orgprop;
mod platform;
mod pty;
mod screenenv;
mod store;
mod tasks;
mod util;

use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use tauri::{Emitter, Manager};

use crate::hub::Hub;
use crate::ipc::UiInfo;

/// 版の名前（データの置き場・MCP のポート・ウィンドウの題名に使う）
const HUB_VERSION: &str = "V10";
const VER_N: u32 = 10;
// 端末の部品（xterm）の無い exe を作らない：build.rs が写したものが、この作業場所に無ければ、組み立てがここで止まる
const _: &[u8] = include_bytes!("../ui/vendor/xterm.js");

pub static APP: OnceLock<tauri::AppHandle> = OnceLock::new();

struct AppState {
    hub: Arc<Hub>,
    info: UiInfo,
}

/// 画面からの操作の入口（チャンネル名と引数）。JS 版と同じく { ok, value } か { ok:false, error } を返す。
#[tauri::command]
async fn hub_invoke(webview: tauri::WebviewWindow, state: tauri::State<'_, AppState>, ch: String, args: Vec<Value>) -> Result<Value, String> {
    if !from_main(webview.label()) {
        return Err("Hub の画面からだけ使えます".into());
    }
    let hub = state.hub.clone();
    let info = UiInfo { version: state.info.version.clone(), notices: state.info.notices.clone() };
    let r = tauri::async_runtime::spawn_blocking(move || ipc::dispatch(&hub, &info, &ch, &args)).await.map_err(|e| e.to_string())?;
    Ok(match r {
        Ok(v) => json!({ "ok": true, "value": v }),
        // 組織のルールのファイルが違っていて起こさなかったとき：画面が、どうするかを聞く（orgfile.rs）
        Err(e) => match e.downcast_ref::<orgfile::OrgFileBlocked>() {
            Some(b) => json!({ "ok": false, "error": e.to_string(), "orgFile": b.public() }),
            None => json!({ "ok": false, "error": e.to_string() }),
        },
    })
}

/// 人の打鍵の入口。画面の糸（届いた順）で受け取り、セッションごとの列に入れるだけ（すぐ戻る）。打鍵の順番が入れ替わらないように、別の入口にしている。
#[tauri::command]
fn hub_write(webview: tauri::WebviewWindow, state: tauri::State<'_, AppState>, id: String, data: String, mark: Option<String>) -> bool {
    from_main(webview.label()) && state.hub.write_ordered(&id, data, chatapprove::Mark::parse(mark.as_deref()))
}

/// 操作と打鍵の入口は、Hub の画面（main）からだけ受ける（アプリ内ブラウザのページなどからは受けない。capabilities/main.json と二重に守る）
fn from_main(label: &str) -> bool {
    label == "main"
}

/// この版のデータの置き場の名前（%APPDATA% の下。V10 なら buildersloop-hub-v10）
fn data_dir_name() -> String {
    format!("buildersloop-hub-{}", HUB_VERSION.to_lowercase())
}

fn app_data() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| util::home_dir().join("AppData").join("Roaming"))
}

fn main() {
    // いちばん初めに：画面（WebView2）の起動の設定を、環境変数から受け取らないようにする（ほかの糸・画面を作る前）
    let screen_told = screenenv::clean();
    let title = format!("BuildersLoop Hub {}", changelog::release_name(env!("CARGO_PKG_VERSION")));
    // データの置き場：版ごと（buildersloop-hub-v10）。試験では BL_HUB_USERDATA で指定する（そのときは引き継がない）。
    let custom = std::env::var_os("BL_HUB_USERDATA").map(PathBuf::from);
    let data_dir = custom.clone().unwrap_or_else(|| app_data().join(data_dir_name()));
    // 同じデータを、2 つの Hub が同時に使わない（データの置き場が違う Hub は、同時に動かせる。V10.1 など小さな修正の版は、前の版と同じ置き場）。前の版のデータのコピーより先に取る。
    let lock_key = format!("{:x}", fxhash(&data_dir.to_string_lossy().to_lowercase()));
    if !platform::single_instance(&lock_key) {
        platform::message_box(&title, &format!("同じデータ（{}）を使う Hub（{HUB_VERSION}・{HUB_VERSION}.1 など）が、すでに動いています。\n同じデータを、2 つの Hub で同時には使えません。\nタスクバーを確認するか、動いている Hub を閉じてから、開き直してください。", data_dir_name()));
        return;
    }
    let hub_json = data_dir.join("hub.json");
    let mut first_run = false;
    let mut inherited_from = String::new();
    let mut inherit_error = String::new();
    if custom.is_none() && !hub_json.exists() {
        first_run = true;
        // 初回だけ、前の版の hub.json をコピーして、事業・セッション・設定を引き継ぐ（元のデータは、変えない）
        if let Some((src, from)) = store::find_inherit_source(&app_data(), VER_N) {
            match std::fs::create_dir_all(&data_dir).and_then(|_| std::fs::copy(&src, &hub_json)) {
                Ok(_) => inherited_from = from,
                Err(e) => inherit_error = format!("{from} からの引き継ぎに失敗しました：{e}"),
            }
        }
    }
    let (store, open_info) = match store::Store::open(hub_json, None) {
        Ok(x) => x,
        Err(e) => {
            platform::message_box(&title, &e.to_string());
            std::process::exit(1);
        }
    };
    if let Ok(p) = std::env::var("BL_HUB_PORT") {
        if let Ok(n) = p.parse::<u16>() {
            store.data.lock().settings.mcp_port = n;
        }
    }
    // 版の初回：この版用のポートと合言葉を作り直す（前の版と同じにしない）
    let mut notices: Vec<String> = screen_told;
    if first_run {
        let reset = {
            let mut d = store.data.lock();
            store::apply_first_run(&mut d, VER_N, &inherited_from)
        };
        let _ = store.save_now();
        if !inherited_from.is_empty() && !open_info.fresh {
            notices.push(format!("{title}：{inherited_from} の設定を引き継ぎました（{inherited_from} のデータは、そのままです）。"));
        } else if !inherited_from.is_empty() {
            notices.push(format!("{inherited_from} のデータを写しましたが、読めなかったため、新しく始めました（{inherited_from} のデータは、そのままです）。"));
        }
        if !inherit_error.is_empty() {
            notices.push(format!("{inherit_error}（新しく始めました）"));
        }
        if !reset.is_empty() {
            notices.push(format!("MCP の接続の秘密の値は、この版では読めないため、消しました。「接続」で入れ直してください：{}", reset.join("、")));
        }
        // 前の版から入れ替えたときだけ、この版の主な変更（同梱の CHANGELOG.md）を 1 行で知らせる
        if !inherited_from.is_empty() && !open_info.fresh {
            let m = changelog::version_notice(changelog::CHANGELOG, HUB_VERSION, 3);
            if !m.is_empty() {
                notices.push(m);
            }
        }
    }

    // 同じ版の中の更新（V9 → V9.1 など。データの置き場は同じ）：前に動かしたものと番号が違えば、この版の主な変更を 1 行で知らせる（新しく始めたときは出さない）
    {
        let cur = env!("CARGO_PKG_VERSION");
        let prev = store.data.lock().extra.get("appVersion").and_then(|v| v.as_str()).map(String::from);
        if prev.as_deref() != Some(cur) {
            store.data.lock().extra.insert("appVersion".into(), json!(cur));
            let _ = store.save_now();
            let rel = changelog::release_name(cur);
            let started_fresh = open_info.fresh || (first_run && inherited_from.is_empty());
            if rel != HUB_VERSION && !started_fresh {
                let m = changelog::version_notice(changelog::CHANGELOG, &rel, 3);
                if !m.is_empty() {
                    notices.push(m);
                }
            }
        }
    }
    if let Some(b) = &open_info.broken {
        notices.push(format!("データ（hub.json）を読めなかったため、新しく始めました。元のファイルは {} に残しています。", b.display()));
    }
    if let Some(b) = &open_info.repaired {
        notices.push(format!("データ（hub.json）に読めない値があったため、読めた分で始めました。元のファイルは {} に残しています。", b.display()));
    }
    let emit: Box<dyn Fn(&str, Value) + Send + Sync> = Box::new(|ch: &str, args: Value| {
        if let Some(app) = APP.get() {
            let _ = app.emit_to("main", "hub", json!({ "ch": ch, "args": args }));
        }
    });
    let (hub, rx) = Hub::new(store.clone(), emit);
    // 前回、Hub が正しく終わらなかったか（生きている印が残っているか）を、セッション・MCP・画面より先に見る。
    // 止まったセッションは、画面で人に聞く（ここでは起こさない。#225）
    hub.crash_start();
    // 会話での承認の「入」が、記録と合わずに「切」に戻したとき
    let chat_warn = hub.chat_warn.lock().clone();
    if !chat_warn.is_empty() {
        notices.push(format!("⚠ {chat_warn}"));
    }
    for m in &notices {
        eprintln!("[hub] {m}");
        hub.audit("Hub", "version", m);
    }
    hub.audit("Hub", "chatlog", &format!("会話の記録の置き場：{}（{}）", hub.chatlog.dir().display(), hub.chatlog.source().label()));
    hub.run_events(rx);
    // 数字（使った量・動いた時間など）の見回りと、経営会議の時間切れ（1 分ごと。V10 ③）
    hub.run_org_metrics();
    hub.run_sleeper();
    hub.run_chatlog();
    hub.run_org_patrol();
    // 最後に操作した時刻を、まとめて保存する（打鍵のたびに保存しない）
    {
        let h = hub.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs(5));
            h.flush_touched();
        });
    }
    // エージェントが操作する入口（MCP）。起動できなくても、画面は動かす（理由は、操作ログに出す）
    let port = store.data.lock().settings.mcp_port;
    match mcp::start(hub.clone(), port) {
        Ok(()) => println!("[hub] MCP: http://127.0.0.1:{port}/mcp"),
        Err(e) => {
            eprintln!("[hub] MCP を起動できません：{e}");
            hub.audit("Hub", "mcp", &e.to_string());
        }
    }

    let hub_for_exit = hub.clone();
    let webview_dir = data_dir.join("webview");
    let browser_dir = data_dir.clone();
    let hub_for_browser = hub.clone();
    let test = std::env::var("BL_HUB_TEST").as_deref() == Ok("1");
    let app = tauri::Builder::default()
        .manage(AppState { hub: hub.clone(), info: UiInfo { version: changelog::release_name(env!("CARGO_PKG_VERSION")), notices } })
        .invoke_handler(tauri::generate_handler![hub_invoke, hub_write])
        .setup(move |app| {
            let _ = APP.set(app.handle().clone());
            let mut b = tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::App("index.html".into()))
                .title(&title)
                .inner_size(1560.0, 960.0)
                .min_inner_size(1000.0, 640.0)
                .background_color(tauri::window::Color(0x1e, 0x1e, 0x1e, 0xff))
                .data_directory(webview_dir.clone())
                // 画面は、アプリの中のページだけ（外のページへ移らない）
                .on_navigation(|url| {
                    url.scheme() == "tauri"
                        || (matches!(url.scheme(), "http" | "https") && url.host_str() == Some("tauri.localhost") && url.port().is_none())
                })
                // 新しい窓は開かない（http／https のリンクは、外のブラウザで開く）
                .on_new_window(|url, _features| {
                    platform::open_external(url.as_str());
                    tauri::webview::NewWindowResponse::Deny
                });
            if test {
                b = b.position(40.0, 40.0).skip_taskbar(true);
            }
            let win = b.build()?;
            // アプリ内ブラウザ（タブは、開いたときに作る）
            let dock = hub_for_browser.store.data.lock().ui.get("dock").and_then(|v| v.as_str()).unwrap_or("dock").to_string();
            let browser_emit: Arc<dyn Fn(&str, Value) + Send + Sync> = Arc::new(|ch: &str, args: Value| {
                if let Some(app) = APP.get() {
                    let _ = app.emit_to("main", "hub", json!({ "ch": ch, "args": args }));
                }
            });
            browser::init(app.handle().clone(), browser_dir.clone(), dock, browser_emit);
            if test {
                use std::io::Write;
                println!("[hub] ready"); // 通しの試験が待つ合図（JS 版と同じ）
                let _ = std::io::stdout().flush();
            }
            // 試験専用（開発用のビルドと、--features test-hooks で作った版だけ）：画面で JavaScript を実行する（JS 版の BL_HUB_SHOT_JS と同じ。配る exe では効かない）
            if (cfg!(debug_assertions) || cfg!(feature = "test-hooks")) && test {
                if let Ok(js_path) = std::env::var("BL_HUB_SHOT_JS") {
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_secs(3));
                        if let Ok(js) = std::fs::read_to_string(&js_path) {
                            let _ = win.eval(&js);
                        }
                    });
                }
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("画面を作れません");
    app.run(move |handle, event| {
        if let tauri::RunEvent::ExitRequested { .. } = event {
            hub_for_exit.shutdown();
        }
        // Windows の終了・再起動・サインアウト（WM_ENDSESSION）では、tao は ExitRequested を出さず、Exit だけを出して終わる。
        // ここでも片付ける（ふつうに閉じたときは、ExitRequested で済んでいるので何もしない）
        if let tauri::RunEvent::Exit = event {
            hub_for_exit.shutdown_as(true);
        }
        if let tauri::RunEvent::WindowEvent { label, event: tauri::WindowEvent::Destroyed, .. } = &event {
            if label == "main" {
                handle.exit(0);
            }
        }
        let _ = handle.get_webview_window("main");
    });
}

/// 小さなハッシュ（鍵の名前用。秘密ではない）
fn fxhash(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    // T21：操作と打鍵の入口は、Hub の画面（main）からだけ
    #[test]
    fn only_the_main_screen_can_call_the_hub() {
        assert!(from_main("main"));
        for l in ["", "main2", "Main", "popup", "browser", "tab-1"] {
            assert!(!from_main(l), "{l}");
        }
        let cap: Value = serde_json::from_str(include_str!("../capabilities/main.json")).unwrap();
        assert_eq!(cap["windows"], json!(["main"]));
        assert!(cap.get("remote").is_none(), "外のページに、入口を開けない");
    }

    #[test]
    fn version_data_dir_port_and_inherit_source() {
        // 版の名前・データの置き場・MCP のポートは、組み立ての版（Cargo.toml）とそろえる（V10：buildersloop-hub-v10・17900）
        assert_eq!(HUB_VERSION, "V10");
        assert_eq!(format!("V{VER_N}"), HUB_VERSION);
        // 同じ版の中の更新（V10.1 など）は、データの置き場とポートが同じなので、頭の番号だけをそろえる
        let rel = changelog::release_name(env!("CARGO_PKG_VERSION"));
        assert!(rel == HUB_VERSION || rel.starts_with(&format!("{HUB_VERSION}.")), "Cargo.toml の version の頭の番号と HUB_VERSION をそろえる：{rel}");
        assert_eq!(data_dir_name(), "buildersloop-hub-v10");
        // exe のファイルのプロパティの版（tauri.conf.json）も、Cargo.toml とそろえる
        let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(conf["version"].as_str(), Some(env!("CARGO_PKG_VERSION")), "tauri.conf.json と Cargo.toml の version をそろえる");
        let mut d = store::Data::default();
        store::apply_first_run(&mut d, VER_N, "V9");
        assert_eq!(d.settings.mcp_port, 17900);
        // 初回は、V9 のデータを引き継ぐ（より新しい版・同じ版のデータは使わない）
        let dir = std::env::temp_dir().join(format!("blh-ver-{}", util::random_hex(4)));
        for v in ["buildersloop-hub-v8", "buildersloop-hub-v9", "buildersloop-hub-v10", "buildersloop-hub-v11"] {
            std::fs::create_dir_all(dir.join(v)).unwrap();
            std::fs::write(dir.join(v).join("hub.json"), "{}").unwrap();
        }
        let (f, from) = store::find_inherit_source(&dir, VER_N).unwrap();
        assert_eq!(from, "V9");
        assert!(f.parent().unwrap().ends_with("buildersloop-hub-v9"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
