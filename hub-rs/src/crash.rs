// Hub が正しく終わらなかったことを、次の起動で見つける（#225）。
// 動いているあいだ、データの置き場に「生きている印」（hub-running.json）を置き、30 秒ごとに書き直す。ふつうに終われば消す。
// 次の起動で印が残っていれば、前回は正しく終わらなかった（落ちた・強制終了・PC が止まった など）とみなす。
// 印のファイルには、時刻と件数だけを書く。どのセッションが動いていたかは、hub.json のセッションの runningSince で持つ
// （起動のときに付け、終わりの知らせで消す）。
// 止まったセッションの再開は、人が画面で押したときだけ（自動では起こさない。MCP の道具は足さない。IPC は人の画面だけ）。
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::hub::{By, Hub};
use crate::store::Data;
use crate::util::{clean_label, local_day, local_offset_ms, now_ms, random_hex};

/// 生きている印のファイル（データの置き場の中）
pub const MARK_FILE: &str = "hub-running.json";
/// セッションが動いている印（hub.json のセッションの項目。起動した時刻）
pub const RUNNING_KEY: &str = "runningSince";
/// 生きている印を書き直す間（秒）。落ちた時刻は、最後に書いた時刻から、この間のうち
pub const BEAT_SECS: i64 = 30;
/// 終わりの記録（lastExit）の理由：Hub が正しく終わらなかったため止まった
pub const REASON: &str = "hub-crash";

/// 生きている印の中身：時刻と件数だけ
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AliveMark {
    /// この Hub を起動した時刻
    #[serde(default)]
    pub started_at: i64,
    /// 最後に書き直した時刻
    #[serde(default)]
    pub alive_at: i64,
    /// そのときに動いていたセッションの数
    #[serde(default)]
    pub running: u32,
}

/// 前回、正しく終わらなかったときの続き（画面で再開を聞くまで、Hub が覚えておく）
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Crash {
    /// 最後に生きていた時刻（分からなければ 0）
    pub at: i64,
    /// 前回の Hub を起動した時刻（分からなければ 0）
    pub started_at: i64,
    /// そのとき動いていたセッション（片付けたものは除く）
    pub ids: Vec<String>,
}

pub fn mark_path(dir: &Path) -> PathBuf {
    dir.join(MARK_FILE)
}

/// 残っている印を読む。無ければ None（前回は、ふつうに終わった・初めての起動）。
/// あるのに読めなければ、時刻の分からない印（前回は、正しく終わらなかったとみなす）
pub fn read_mark(dir: &Path) -> Option<AliveMark> {
    let p = mark_path(dir);
    if std::fs::symlink_metadata(&p).is_err() {
        return None;
    }
    Some(std::fs::read_to_string(&p).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default())
}

/// 印を書く（一時ファイル → 置き換え。書きかけの印を残さない）
pub fn write_mark(dir: &Path, m: &AliveMark) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{MARK_FILE}.{}.tmp", random_hex(4)));
    std::fs::write(&tmp, serde_json::to_vec(m).unwrap_or_default())?;
    std::fs::rename(&tmp, mark_path(dir)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// 起動のとき（セッションを起こす前に 1 回）：前回の続きを決める。
/// 印が残っていれば、動いていた印のあるセッションの終わりの記録を「Hub が落ちた（見込みの時刻）」にし、その ID を返す（片付けたものは返さない）。
/// 印が無ければ（ふつうに終わった）、動いていた印を消すだけ（終わりの記録は、終わるときに書いてある）。
pub fn recover(d: &mut Data, mark: Option<&AliveMark>) -> Vec<String> {
    let mut out = Vec::new();
    for s in d.sessions.iter_mut() {
        let Some(v) = s.extra.remove(RUNNING_KEY) else { continue };
        let Some(m) = mark else { continue };
        let since = v.as_i64().unwrap_or(0);
        // 最後に生きていた時刻（印を書いたあとに起動したセッションは、その起動の時刻）。長さは、動いた時間の数字に使う
        let at = m.alive_at.max(since);
        s.last_exit = Some(json!({ "reason": REASON, "at": at, "ms": (at - since).max(0), "code": Value::Null }));
        if !s.archived {
            out.push(s.id.clone());
        }
    }
    out
}

/// 記録に出す時刻（その PC の時刻。年-月-日 時:分）
fn local_hm(ms: i64) -> String {
    let m = (ms + local_offset_ms()).rem_euclid(86_400_000) / 60_000;
    format!("{} {:02}:{:02}", local_day(ms), m / 60, m % 60)
}

impl Hub {
    /// 起動のとき（main。MCP・画面より前）：前回の印を読んで続きを決め、この起動の印を置き、30 秒ごとに書き直す。
    /// 前回が正しく終わらなかったときは、その続き（止まったセッション）を返す。どのセッションも、ここでは起こさない
    pub fn crash_start(self: &Arc<Self>) -> Option<Crash> {
        let dir = self.store.dir();
        let prev = read_mark(&dir);
        let ids = {
            let mut d = self.store.data.lock();
            recover(&mut d, prev.as_ref())
        };
        let _ = self.store.save_now();
        let info = prev.map(|m| Crash { at: m.alive_at, started_at: m.started_at, ids });
        if let Some(c) = &info {
            let when = if c.at > 0 { format!("{} ごろ", local_hm(c.at)) } else { "時刻は分かりません".into() };
            self.audit("Hub", "crash", &format!("前回、Hub が正しく終わりませんでした（止まったのは {when}）。そのとき動いていたセッション {} 件の再開を、画面で聞きます（押すまで起こしません）", c.ids.len()));
        }
        *self.crash.lock() = info.clone();
        *self.alive.lock() = Some((dir, now_ms()));
        self.beat();
        let h = self.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(BEAT_SECS as u64));
            if !h.beat() {
                break;
            }
        });
        info
    }

    /// 生きている印を書き直す。終わったあと（印を消したあと）は書かず、false を返す
    fn beat(&self) -> bool {
        let running = self.ptys.running_pids().len() as u32;
        let g = self.alive.lock();
        let Some((dir, started)) = g.as_ref() else { return false };
        if let Err(e) = write_mark(dir, &AliveMark { started_at: *started, alive_at: now_ms(), running }) {
            eprintln!("[hub] 生きている印を書けません：{e}");
        }
        true
    }

    /// ふつうに終わるとき（shutdown の最後。終わりの記録を保存したあと）：印を消す。このあとは書かない
    pub(crate) fn crash_close(&self) {
        if let Some((dir, _)) = self.alive.lock().take() {
            let _ = std::fs::remove_file(mark_path(&dir));
        }
    }

    /// 画面（人）に出す：前回落ちたときに止まったセッションのうち、いま止まっていて、片付けていないもの。無ければ null。
    /// 行は 1 セッションずつ（あとで、行ごとに「どの会話の記録で再開するか」を足せる形。#215）。
    /// stopped：停止中の事業（全体の停止・停止中の事業のフォルダも）のセッション。画面は「停止中」と出し、既定では選ばない
    pub fn crash_info(&self) -> Value {
        let Some(c) = self.crash.lock().clone() else { return Value::Null };
        let rows: Vec<(crate::store::Session, Value)> = {
            let d = self.store.data.lock();
            let hq = Self::hq_id_locked(&d);
            c.ids
                .iter()
                .filter_map(|id| d.sessions.iter().find(|s| &s.id == id))
                .filter(|s| !s.archived)
                .map(|s| {
                    let org = Self::org_role_locked(&d, &hq, s);
                    (s.clone(), json!({ "id": s.id, "name": clean_label(&s.name, 80), "businessId": s.business_id, "kind": s.kind, "org": org.key() }))
                })
                .collect()
        };
        // 停止中かは、データの鍵を放したあとで見る（stopped_for が鍵を取る）
        let rows: Vec<Value> = rows
            .into_iter()
            .filter(|(s, _)| !self.ptys.is_running(&s.id))
            .map(|(s, mut v)| {
                v["stopped"] = json!(self.stopped_for(&s));
                v
            })
            .collect();
        if rows.is_empty() {
            return Value::Null;
        }
        json!({ "at": c.at, "startedAt": c.started_at, "beatSec": BEAT_SECS, "rows": rows })
    }

    /// 画面（人）の「まとめて再開」：選んだもののうち、前回落ちたときに止まったものだけを、人の起動として起こす。
    /// 起こしたものは、聞く一覧から外す
    pub fn crash_resume(self: &Arc<Self>, ids: &[String]) -> Value {
        let listed: Vec<String> = self.crash.lock().as_ref().map(|c| c.ids.clone()).unwrap_or_default();
        let mut results = Vec::new();
        let mut started = Vec::new();
        for id in ids {
            if !listed.contains(id) || started.contains(id) {
                results.push(json!({ "id": id, "ok": false, "error": "前回落ちたときに止まったセッションではありません" }));
                continue;
            }
            match self.start_session(id, By::Human) {
                Ok(_) => {
                    started.push(id.clone());
                    results.push(json!({ "id": id, "ok": true }));
                }
                Err(e) => results.push(json!({ "id": id, "ok": false, "error": e.to_string() })),
            }
        }
        if let Some(c) = self.crash.lock().as_mut() {
            c.ids.retain(|x| !started.contains(x));
        }
        json!({ "results": results, "info": self.crash_info() })
    }

    /// 画面（人）の「あとで」：聞くのをやめる（止まったセッションは、それぞれの「▶ 続きから再開」から）
    pub fn crash_dismiss(&self) {
        *self.crash.lock() = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{CompanyStopRec, Store};

    fn hub_in(dir: &Path) -> Arc<Hub> {
        std::fs::create_dir_all(dir).unwrap();
        let (store, _) = Store::open(dir.join("hub.json"), Some(dir.to_path_buf())).unwrap();
        let (hub, _rx) = Hub::new(store, Box::new(|_, _| {}));
        hub
    }
    fn tmp() -> PathBuf {
        std::env::temp_dir().join(format!("blh-crash-{}", random_hex(4)))
    }
    /// セッションを足す（起動はしない）。running：前回、動いていた印（起動の時刻）
    fn add(hub: &Hub, id: &str, running: Option<i64>, archived: bool) {
        let mut d = hub.store.data.lock();
        let biz = d.businesses[0].id.clone();
        let mut s: crate::store::Session = serde_json::from_value(json!({ "id": id, "businessId": biz, "kind": "claude", "name": id, "cwd": "" })).unwrap();
        s.archived = archived;
        s.last_exit = Some(json!({ "reason": "app-quit", "at": 1, "code": 1, "ms": 1 }));
        if let Some(t) = running {
            s.extra.insert(RUNNING_KEY.into(), json!(t));
        }
        d.sessions.push(s);
    }
    fn reason(hub: &Hub, id: &str) -> Value {
        hub.store.data.lock().sessions.iter().find(|s| s.id == id).unwrap().last_exit.clone().unwrap()
    }
    fn flag(hub: &Hub, id: &str) -> bool {
        hub.store.data.lock().sessions.iter().find(|s| s.id == id).unwrap().extra.contains_key(RUNNING_KEY)
    }

    #[test]
    fn mark_holds_only_times_and_a_count() {
        let d = tmp();
        write_mark(&d, &AliveMark { started_at: 10, alive_at: 20, running: 3 }).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(mark_path(&d)).unwrap()).unwrap();
        assert_eq!(v, json!({ "startedAt": 10, "aliveAt": 20, "running": 3 }), "時刻と件数だけ");
        assert_eq!(read_mark(&d), Some(AliveMark { started_at: 10, alive_at: 20, running: 3 }));
        // 読めない印も「正しく終わらなかった」（時刻は分からない）
        std::fs::write(mark_path(&d), "{壊れ").unwrap();
        assert_eq!(read_mark(&d), Some(AliveMark::default()));
        std::fs::remove_file(mark_path(&d)).unwrap();
        assert_eq!(read_mark(&d), None);
        assert!(std::fs::read_dir(&d).unwrap().count() == 0, "一時ファイルを残さない");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn crashed_start_lists_running_sessions_and_starts_nothing() {
        // 落ちた形：生きている印が残り、hub.json に動いていた印がある
        let d = tmp();
        let hub = hub_in(&d);
        add(&hub, "s-run", Some(1_000), false);
        add(&hub, "s-run2", Some(50_000), false);
        add(&hub, "s-gone", Some(1_000), true);
        add(&hub, "s-idle", None, false);
        hub.store.save_now().unwrap();
        write_mark(&d, &AliveMark { started_at: 500, alive_at: 40_000, running: 3 }).unwrap();
        let c = hub.crash_start().expect("前回は正しく終わらなかった");
        assert_eq!(c, Crash { at: 40_000, started_at: 500, ids: vec!["s-run".into(), "s-run2".into()] }, "片付けたものは聞かない");
        assert_eq!(reason(&hub, "s-run"), json!({ "reason": REASON, "at": 40_000, "ms": 39_000, "code": null }));
        assert_eq!(reason(&hub, "s-run2")["at"], 50_000, "印のあとに起動したものは、その起動の時刻");
        assert_eq!(reason(&hub, "s-gone")["reason"], REASON);
        assert_eq!(reason(&hub, "s-idle")["reason"], "app-quit", "動いていなかったものは変えない");
        assert!(!flag(&hub, "s-run") && !flag(&hub, "s-gone"), "動いていた印は消す");
        // 押さなければ、どのセッションも起こさない
        assert!(hub.ptys.running_pids().is_empty());
        let info = hub.crash_info();
        let ids: Vec<&str> = info["rows"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["s-run", "s-run2"]);
        assert_eq!(info["at"], 40_000);
        assert!(hub.ptys.running_pids().is_empty(), "聞くだけでは起こさない");
        // 保存したデータにも残る（次に開いても、区画に「Hub が落ちたため」と出る）
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(d.join("hub.json")).unwrap()).unwrap();
        let s = saved["sessions"].as_array().unwrap().iter().find(|s| s["id"] == "s-run").unwrap();
        assert_eq!(s["lastExit"]["reason"], REASON);
        assert!(s.get(RUNNING_KEY).is_none());
        // この起動の印を置いている
        let m = read_mark(&d).unwrap();
        assert!(m.started_at > 0 && m.alive_at >= m.started_at && m.running == 0, "{m:?}");
        // ふつうに終わると、印を消す。そのあとは書かない
        hub.shutdown();
        assert_eq!(read_mark(&d), None);
        assert!(!hub.beat(), "終わったあとは書かない");
        assert_eq!(read_mark(&d), None);
        // 次の起動では、聞かない
        let hub2 = hub_in(&d);
        assert_eq!(hub2.crash_start(), None);
        assert_eq!(hub2.crash_info(), Value::Null);
        hub2.shutdown();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn sessions_of_a_stopped_business_are_marked_as_stopped() {
        // 停止中の事業のセッションも一覧には出すが、停止中の印を付ける（画面は、印のあるものを既定では選ばない）
        let d = tmp();
        let hub = hub_in(&d);
        add(&hub, "s-run", Some(1_000), false);
        add(&hub, "s-held", Some(1_000), false);
        {
            let mut g = hub.store.data.lock();
            let mut b = g.businesses[0].clone();
            b.id = "held".into();
            b.name = "止めた事業".into();
            g.businesses.push(b);
            g.sessions.iter_mut().find(|s| s.id == "s-held").unwrap().business_id = "held".into();
        }
        hub.store.save_now().unwrap();
        write_mark(&d, &AliveMark { started_at: 1, alive_at: 2_000, running: 2 }).unwrap();
        hub.crash_start().unwrap();
        let marks = |hub: &Hub| -> Vec<(String, bool)> {
            hub.crash_info()["rows"].as_array().unwrap().iter().map(|r| (r["id"].as_str().unwrap().to_string(), r["stopped"].as_bool().unwrap())).collect()
        };
        assert_eq!(marks(&hub), [("s-run".to_string(), false), ("s-held".to_string(), false)]);
        hub.store.data.lock().company_stops.insert("held".into(), CompanyStopRec { at: 1 });
        assert_eq!(marks(&hub), [("s-run".to_string(), false), ("s-held".to_string(), true)], "止めた事業のものだけ");
        hub.store.data.lock().company_stops.remove("held");
        assert_eq!(marks(&hub)[1].1, false, "停止を解けば、ふつうの行");
        hub.store.data.lock().company_global_stop = Some(CompanyStopRec { at: 1 });
        assert!(marks(&hub).iter().all(|(_, s)| *s), "全体の停止なら、すべて");
        assert!(hub.ptys.running_pids().is_empty(), "印を付けるだけで、起こさない");
        hub.shutdown();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn normal_end_leaves_no_question_and_clears_stale_flags() {
        // 印が無い（ふつうに終わった）：動いていた印が残っていても、聞かず、終わりの記録も変えない
        let d = tmp();
        let hub = hub_in(&d);
        add(&hub, "s-a", Some(1_000), false);
        assert_eq!(hub.crash_start(), None);
        assert_eq!(hub.crash_info(), Value::Null);
        assert_eq!(reason(&hub, "s-a")["reason"], "app-quit");
        assert!(!flag(&hub, "s-a"));
        hub.shutdown();
        assert_eq!(read_mark(&d), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn windows_session_end_clears_the_mark_first_and_shutdown_runs_once() {
        // Windows の終了・再起動・サインアウト（WM_ENDSESSION → RunEvent::Exit）：ふつうの終わりとして、印を消す
        let d = tmp();
        let hub = hub_in(&d);
        assert_eq!(hub.crash_start(), None);
        assert!(read_mark(&d).is_some(), "動いているあいだは、印がある");
        hub.shutdown_as(true);
        assert_eq!(read_mark(&d), None, "Windows の終了でも、印を消す");
        // 片付けは 1 回だけ：もう一度呼んでも（ふつうに閉じると ExitRequested と Exit の両方が来る）、何もしない
        write_mark(&d, &AliveMark { started_at: 1, alive_at: 2, running: 0 }).unwrap();
        hub.shutdown();
        hub.shutdown_as(true);
        assert!(read_mark(&d).is_some(), "2 回目の片付けは走らない");
        // 道の作り：Exit で session_end の片付けを呼ぶ。印を最初に消すのは session_end の道だけで、ふつうの道は片付けのあと
        let main = include_str!("main.rs").replace('\r', "");
        assert!(main.contains("if let tauri::RunEvent::Exit = event {") && main.contains("hub_for_exit.shutdown_as(true);"));
        let hub_src = include_str!("hub.rs").replace('\r', "");   // 作業コピーの改行が CRLF でも同じに見る
        let body = hub_src.split("pub fn shutdown_as(&self, session_end: bool) {").nth(1).unwrap().split("\n    }\n").next().unwrap();
        let first = body.find("if session_end {\n            self.crash_close();").expect("session_end の道は、印を最初に消す");
        assert!(first < body.find("self.mark_quitting();").unwrap());
        assert!(body.rfind("self.crash_close();").unwrap() > body.find("self.store.save_now()").unwrap(), "ふつうの道は、片付けのあとで印を消す");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn resume_only_listed_sessions_and_dismiss_stops_asking() {
        let d = tmp();
        let hub = hub_in(&d);
        add(&hub, "s-run", Some(1_000), false);
        add(&hub, "s-other", None, false);
        hub.store.save_now().unwrap();
        write_mark(&d, &AliveMark { started_at: 1, alive_at: 2_000, running: 1 }).unwrap();
        hub.crash_start().unwrap();
        // 一覧に無いものは、起こさない（作業フォルダの無い試験のセッションなので、一覧にあるものも起動には失敗する）
        let r = hub.crash_resume(&["s-other".into(), "s-run".into()]);
        assert_eq!(r["results"][0], json!({ "id": "s-other", "ok": false, "error": "前回落ちたときに止まったセッションではありません" }));
        assert_eq!(r["results"][1]["ok"], false);
        assert!(r["results"][1]["error"].as_str().unwrap().contains("作業フォルダ"), "{r}");
        assert!(hub.ptys.running_pids().is_empty());
        assert_eq!(r["info"]["rows"][0]["id"], "s-run", "起こせなかったものは、聞く一覧に残す");
        hub.crash_dismiss();
        assert_eq!(hub.crash_info(), Value::Null, "あとで、を押したら聞かない");
        assert_eq!(hub.crash_resume(&["s-run".into()])["results"][0]["ok"], false, "聞くのをやめたあとは、ここからは起こさない");
        hub.shutdown();
        let _ = std::fs::remove_dir_all(&d);
    }
}
