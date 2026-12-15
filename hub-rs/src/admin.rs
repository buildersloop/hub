// 事業の管理（フォルダ）。JS 版（hub.js の dirUpsert・openableDir・dirDelete・dirTree・businessArchive）と同じ規則。
// 登録できるフォルダは、安全な場所だけ（不変条件 6）。一覧の道具は、登録したフォルダの中だけ（`..` の脱出を拒否）。
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::path::Path;

use crate::hub::{By, Hub};
use crate::store::Dir;
use crate::util::slice_utf16;

impl Hub {
    fn business_clone(&self, id: &str) -> Result<crate::store::Business> {
        self.store.data.lock().businesses.iter().find(|b| b.id == id).cloned().ok_or_else(|| anyhow!("事業 {id} がありません"))
    }

    pub fn dir_upsert(&self, business: &str, label: &str, p: &str, by: By) -> Result<Value> {
        self.business_clone(business)?;
        if label.is_empty() || p.is_empty() {
            bail!("label と path が必要です");
        }
        let meta = std::fs::metadata(p).map_err(|_| anyhow!("フォルダが見つかりません：{p}"))?;
        if !meta.is_dir() {
            bail!("フォルダを指定してください");
        }
        self.assert_safe_folder(p)?;
        if by == By::Agent {
            self.assert_not_stopped(business, "フォルダの登録")?;
            self.assert_folder_not_stopped(p, "フォルダの登録", true)?;
        }
        // 探すときも、保存する名前（40 文字まで）で比べる（長い名前で登録し直すと、増えるため）
        let key = slice_utf16(label, 40);
        let dirs = {
            let mut d = self.store.data.lock();
            let b = d.businesses.iter_mut().find(|b| b.id == business).ok_or_else(|| anyhow!("事業 {business} がありません"))?;
            match b.dirs.iter_mut().find(|x| x.label == key) {
                Some(x) => x.path = p.to_string(),
                None => b.dirs.push(Dir { label: key, path: p.to_string() }),
            }
            Hub::dirs_of(b)
        };
        self.store.save();
        self.emit_ui();
        Ok(Value::Array(dirs))
    }

    /// 「開く」（人の画面）：登録したフォルダ（index 番目。0 は作業フォルダ）を、フォルダのときだけ返す（ファイルは開かない）
    pub fn openable_dir(&self, business: &str, index: usize) -> Result<String> {
        let b = self.business_clone(business)?;
        let dirs = Hub::dirs_of(&b);
        let d = dirs.get(index).ok_or_else(|| anyhow!("そのフォルダは登録されていません"))?;
        let p = d["path"].as_str().unwrap_or("").to_string();
        let meta = std::fs::metadata(&p).map_err(|_| anyhow!("フォルダが見つかりません：{p}"))?;
        if !meta.is_dir() {
            bail!("フォルダではないので、開きません：{p}");
        }
        Ok(p)
    }

    pub fn dir_delete(&self, business: &str, label: &str, by: By) -> Result<Value> {
        if by == By::Agent {
            self.assert_not_stopped(business, "登録フォルダの削除")?;
        }
        let key = slice_utf16(label, 40);
        let dirs = {
            let mut d = self.store.data.lock();
            let b = d.businesses.iter_mut().find(|b| b.id == business).ok_or_else(|| anyhow!("事業 {business} がありません"))?;
            b.dirs.retain(|x| x.label != key);
            Hub::dirs_of(b)
        };
        self.store.save();
        self.emit_ui();
        Ok(Value::Array(dirs))
    }

    /// フォルダの一覧（読み取り専用・登録フォルダの中だけ・深さと件数に上限）
    pub fn dir_tree(&self, business: &str, dir: Option<&str>, depth: usize, max: usize) -> Result<String> {
        let b = self.business_clone(business)?;
        let root = dir.filter(|d| !d.is_empty()).map(String::from).unwrap_or_else(|| b.cwd.clone());
        if !Hub::in_dirs(&b, &root) {
            bail!("登録されたフォルダの外です：{root}（dir_upsert で、先に登録する）");
        }
        // 会話の記録のフォルダ（とその中）は見せない
        let log_key = Hub::key(&self.chatlog.dir().to_string_lossy());
        let root_key = Hub::key(&root);
        if root_key == log_key || root_key.starts_with(&format!("{log_key}\\")) {
            bail!("Hub の会話の記録のフォルダは、見られません");
        }
        const SKIP: &[&str] = &["node_modules", ".git", ".playwright-mcp", "dist", "__pycache__", ".venv"];
        let mut lines: Vec<String> = Vec::new();
        fn walk(d: &Path, lvl: usize, depth: usize, max: usize, skip_key: &str, lines: &mut Vec<String>) {
            if lines.len() >= max {
                return;
            }
            let Ok(rd) = std::fs::read_dir(d) else { return };
            let mut ents: Vec<(bool, String)> = rd.flatten().map(|e| (e.file_type().map(|t| t.is_dir()).unwrap_or(false), e.file_name().to_string_lossy().to_string())).collect();
            ents.sort_by(|x, y| y.0.cmp(&x.0).then_with(|| x.1.cmp(&y.1)));
            for (is_dir, name) in ents {
                if lines.len() >= max {
                    lines.push("…（件数の上限）".into());
                    return;
                }
                if SKIP.contains(&name.as_str()) {
                    continue;
                }
                let child = d.join(&name);
                let ck = Hub::key(&child.to_string_lossy());
                if ck == skip_key || ck.starts_with(&format!("{skip_key}\\")) {
                    continue;
                }
                lines.push(format!("{}{}", "  ".repeat(lvl), if is_dir { format!("{name}/") } else { name.clone() }));
                if is_dir && lvl < depth {
                    walk(&child, lvl + 1, depth, max, skip_key, lines);
                }
            }
        }
        walk(Path::new(&root), 0, depth.min(4), max, &log_key, &mut lines);
        Ok(format!("{root}\n{}", lines.join("\n")))
    }

    pub fn business_archive(&self, id: &str, archived: bool, by: By) -> Result<Value> {
        let b = self.business_clone(id)?;
        if by == By::Agent && archived && (self.company_installed(&b) || b.id == self.company_hq_id()) {
            bail!("経営の仕組みがある事業（全体・戦略を含む）は、AI からは片付けられません。人が画面（🏛 経営 の「事業」のタブの、事業の設定）で行ってください");
        }
        // V10：課のある事業・役のある人がいる事業は、AI からは片付けない・戻さない（片付けると役が外れ、止める・片付けるの決まりをすり抜けるため）
        if by == By::Agent && archived != b.archived && self.org_business_has_org(&b.id) {
            bail!("課・役のある人（部門長・課長・課員など）がいる事業は、AI からは片付けられません・戻せません。人が画面（🏛 経営 の「事業」のタブの、事業の設定）で行ってください");
        }
        {
            let mut d = self.store.data.lock();
            let b = d.businesses.iter_mut().find(|b| b.id == id).ok_or_else(|| anyhow!("事業 {id} がありません"))?;
            b.archived = archived;
        }
        self.store.save();
        self.emit_ui();
        Ok(json!({ "id": id, "archived": archived, "note": "事業は消えません（片付けると、一覧から隠れる）。セッションと会話は残ります" }))
    }
}
