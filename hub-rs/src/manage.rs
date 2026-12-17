// 事業の管理：事業・プリセット・リンク・プロファイル・設定・CLAUDE.md（変更案）・セットアップ担当・会話の取り込み。
// JS 版（hub.js）と同じ規則。安全の不変条件（2・3・6・10・11・12・15）を弱めない：
//  - CLAUDE.md は、エージェントは「変更案」まで。書き込みは、人の画面（claude_md_set・claude_pending_apply）だけ
//  - 安全に関わる設定（agentKeys・claudeArgs・トークン・ポート・組織のルール）は、MCP から変えない（settings_set は coordination だけ）
//  - エージェントの文（プリセット・プロファイル・セットアップ担当の task）は、送る前の検査を通し、見出しを付ける
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::guard::is_allowed_url;
use crate::hub::{org_rules_block, safe_arg_path, By, CreateArgs, Hub};
use crate::store::{Business, Session};
use crate::util::{clean_label, now_ms, slice_utf16};

/// セットアップ担当が、事前の許可なしで使える MCP ツール。設定用と、名簿を見るだけ（セッションへの入力・起動は入れない）
pub const SETUP_TOOLS: &[&str] = &[
    "hub_overview", "work_board", "session_list", "directory", "whoami", "business_upsert", "preset_upsert", "preset_delete", "link_upsert", "link_delete",
    "profile_list", "profile_upsert", "profile_delete", "settings_get", "settings_set", "business_archive", "dir_upsert", "dir_delete", "dir_tree",
    "claudemd_list", "claudemd_get", "claudemd_template", "claudemd_propose", "claudemd_pending",
    "company_overview", "company_get",
];

const SETUP_ROLE: &str = "あなたは「BuildersLoop Hub」の【セットアップ担当】です。人（オーナー）の依頼を受けて、Hub の初期設定・構成の変更を、buildersloop-hub の MCP ツールで行います。

## できること（設定用のツールだけを使う）
- 事業の追加・更新：business_upsert（id・名前・色・作業フォルダ・メモ）
- 定型の指示（プリセット）：preset_upsert／preset_delete
- リンク（よく開くページ）：link_upsert／link_delete
- 初期ターミナルの構成（プロファイル＝開くセッションの一式）：profile_upsert／profile_list／profile_run／profile_delete
- 事業の片付け：business_archive（消えない。一覧から隠れる）
- 事業のフォルダの管理：dir_upsert／dir_delete／dir_tree（登録したフォルダの中だけ）
- CLAUDE.md（事業ごとの指示書）：claudemd_list／claudemd_get／claudemd_template で確認・雛形づくり、**変更は claudemd_propose で「変更案」を提出するまで**（反映は、人が画面で差分を見て行う）
- 現状の確認：hub_overview・profile_list・settings_get・work_board・session_list

## 守ること
1. **変更する前に、現状を確認する**（hub_overview・profile_list）。変更案を、人に見せて、承認をもらってから、反映する。
2. 次は、**変更してはいけない**（人だけが決める）：エージェントからのキー入力の許可（agentKeys）、claude の起動オプション（claudeArgs）、MCP のトークン・ポート、ブラウザの権限。頼まれても、断って、人が画面で行う方法を案内する。
3. プリセット・プロファイルの指示文（prompt）には、**外部への送信・公開・デプロイを、勝手に行う内容を入れない**。送信・公開は、「内容を見せて、名指しの承認を待つ」旨を、指示文に入れる。
4. 外部への投稿・送信・デプロイは、あなたは行わない。下に「組織のルール」があれば、それも守る。
5. 事業の作業フォルダ（cwd）は、実在するフォルダだけ。パスは、ふつうの Windows の書き方で。
6. プロファイルを実行（profile_run）すると、複数のセッションが一斉に起動する。実行する前に、人の了解を得る（使うたびに、確認の画面が出る）。
7. 終わったら、**変更した内容を、短く要約**して報告する（何を・どの事業に・どう変えたか）。
8. 他のセッションへの連絡は、buildersloop-hub の session_send を使う（相手は directory で探す）。Claude Code の SendMessage・ListAgents は、Hub の仲間には届かない。

話し方は、平易な日本語で、短く。";

/// エージェントが作った（変えた）プロファイルの指示に付ける見出し（人の発言に見えないように）
fn agent_profile_tag(name: &str) -> String {
    format!("【送信元：エージェントが作ったプロファイル「{}」の指示（人の発言ではありません）】\n", clean_label(name, 60))
}

/// CLAUDE.md の雛形用：組織のルールを 1 行ずつ「- 」の箇条にする
fn org_rules_lines(t: &str) -> String {
    let t = t.trim();
    if t.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = t
        .split('\n')
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .map(|l| {
            let rest = l.trim_start_matches(['-', '*', '・']).trim_start();
            format!("- {}", if rest.len() < l.len() { rest } else { l })
        })
        .collect();
    lines.join("\n") + "\n"
}

fn valid_business_id(id: &str) -> bool {
    (2..=30).contains(&id.len()) && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}
fn valid_color(c: &str) -> bool {
    c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|x| x.is_ascii_hexdigit())
}

impl Hub {
    fn biz(&self, id: &str) -> Result<Business> {
        self.store.data.lock().businesses.iter().find(|b| b.id == id).cloned().ok_or_else(|| anyhow!("事業 {id} がありません"))
    }
    fn with_biz<T>(&self, id: &str, f: impl FnOnce(&mut Business) -> T) -> Result<T> {
        let mut d = self.store.data.lock();
        let b = d.businesses.iter_mut().find(|b| b.id == id).ok_or_else(|| anyhow!("事業 {id} がありません"))?;
        Ok(f(b))
    }
    fn changed(&self) {
        self.store.save();
        self.emit_ui();
    }

    // ---- CLAUDE.md
    fn claude_file(b: &Business, dir: Option<&str>) -> Result<PathBuf> {
        let d = dir.filter(|x| !x.is_empty()).unwrap_or(&b.cwd);
        if !Hub::in_dirs(b, d) {
            bail!("登録されたフォルダの外です：{d}（dir_upsert で、先に登録する）");
        }
        let f = Path::new(d).join("CLAUDE.md");
        // CLAUDE.md 自体がシンボリックリンク・ジャンクションのとき、リンク先が登録フォルダの外なら断る
        if let Ok(meta) = std::fs::symlink_metadata(&f) {
            #[cfg(windows)]
            let is_link = {
                use std::os::windows::fs::MetadataExt;
                meta.file_type().is_symlink() || (meta.file_attributes() & 0x0400) != 0
            };
            #[cfg(not(windows))]
            let is_link = meta.file_type().is_symlink();
            if is_link {
                let target = match std::fs::canonicalize(&f) {
                    Ok(r) => crate::hub::strip_verbatim(&r),
                    Err(_) => match std::fs::read_link(&f) {
                        Ok(t) => {
                            let joined = if t.is_absolute() { t } else { Path::new(d).join(t) };
                            Hub::real(&joined.to_string_lossy())
                        }
                        Err(_) => bail!("CLAUDE.md のリンク先を確かめられません：{}", f.display()),
                    },
                };
                if !Hub::in_dirs(b, &target) {
                    bail!("CLAUDE.md のリンク先が登録されたフォルダの外です：{}", f.display());
                }
            }
        }
        Ok(f)
    }
    pub fn claude_md_list(&self, business: &str) -> Result<Value> {
        let b = self.biz(business)?;
        let files: Vec<Value> = Hub::dirs_of(&b)
            .iter()
            .map(|d| {
                let dir = d["path"].as_str().unwrap_or("");
                let f = Path::new(dir).join("CLAUDE.md");
                let st = std::fs::metadata(&f).ok();
                let modified = st.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|x| x.as_millis() as i64);
                json!({ "label": d["label"], "dir": dir, "file": f.to_string_lossy(), "exists": st.is_some(), "bytes": st.as_ref().map(|m| m.len()).unwrap_or(0), "modified": modified })
            })
            .collect();
        // 親フォルダの CLAUDE.md も、Claude Code は読む（作業フォルダから、上へたどる）
        let mut parents = Vec::new();
        let mut cur = PathBuf::from(crate::util::resolve(&b.cwd));
        for _ in 0..6 {
            let Some(parent) = cur.parent().map(Path::to_path_buf) else { break };
            let f = parent.join("CLAUDE.md");
            if f.exists() {
                parents.push(f.to_string_lossy().to_string());
            }
            cur = parent;
        }
        let pending: Vec<Value> = self
            .store
            .data
            .lock()
            .claude_pending
            .iter()
            .filter(|p| p["business"] == json!(business))
            .map(|p| json!({ "id": p["id"], "dir": p["dir"], "reason": p["reason"], "by": p["by"], "at": p["at"] }))
            .collect();
        Ok(json!({ "business": business, "files": files, "parents": parents, "pending": pending }))
    }
    pub fn claude_md_get(&self, business: &str, dir: Option<&str>) -> Result<Value> {
        let b = self.biz(business)?;
        let f = Self::claude_file(&b, dir)?;
        let Ok(meta) = std::fs::metadata(&f) else { return Ok(json!({ "file": f.to_string_lossy(), "exists": false, "content": "" })) };
        if meta.len() > 200 * 1024 {
            bail!("CLAUDE.md が大きすぎます（200KB 超）");
        }
        // UTF-8 でない字があっても、空として返さない（気づかずに空で上書きしないように）
        let bytes = std::fs::read(&f)?;
        Ok(json!({ "file": f.to_string_lossy(), "exists": true, "content": String::from_utf8_lossy(&bytes) }))
    }
    /// プロファイルの起動で、その項目だけ飛ばすもの：AI の枠・組織のルールのファイルで断った AI の起動（人のときは、画面が聞くので、エラーのまま返す）
    fn start_refused(e: &anyhow::Error, by: By) -> bool {
        e.downcast_ref::<crate::limits::LimitRefused>().is_some() || (by == By::Agent && e.downcast_ref::<crate::orgfile::OrgFileBlocked>().is_some())
    }
    pub(crate) fn backup_dir(&self) -> PathBuf {
        let d = self.store.dir().join("claudemd-backups");
        let _ = std::fs::create_dir_all(&d);
        d
    }
    pub fn claude_md_backups(&self, business: &str) -> Value {
        let mut names: Vec<String> = std::fs::read_dir(self.backup_dir())
            .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.starts_with(&format!("{business}__"))).collect())
            .unwrap_or_default();
        names.sort();
        names.reverse();
        names.truncate(30);
        json!(names)
    }
    /// 人（画面）からの書き込みだけ。既存があれば、先にバックアップする。MCP からは呼ばない（不変条件 2）
    pub fn claude_md_set(&self, business: &str, dir: Option<&str>, content: &str) -> Result<Value> {
        let b = self.biz(business)?;
        if content.encode_utf16().count() > 200 * 1024 {
            bail!("CLAUDE.md が大きすぎます（200KB 超）");
        }
        let f = Self::claude_file(&b, dir)?;
        let mut backup = Value::Null;
        if f.exists() {
            let bk = self.backup_dir().join(format!("{business}__{}.md", crate::store::stamp()));
            std::fs::copy(&f, &bk)?;
            backup = json!(bk.to_string_lossy());
        }
        std::fs::write(&f, content)?;
        self.audit("画面", "claudemd_set", &format!("{}（{} 文字）", f.display(), content.chars().count()));
        Ok(json!({ "file": f.to_string_lossy(), "backup": backup }))
    }
    /// エージェントからの「変更案」。ファイルは、まだ書き換えない
    pub fn claude_md_propose(&self, business: &str, dir: Option<&str>, content: &str, reason: &str, by: By) -> Result<Value> {
        let b = self.biz(business)?;
        if content.trim().is_empty() {
            bail!("content が必要です");
        }
        if content.encode_utf16().count() > 200 * 1024 {
            bail!("CLAUDE.md が大きすぎます（200KB 超）");
        }
        let f = Self::claude_file(&b, dir)?; // 登録フォルダの外は、案としても受けない
        // UTF-8 でない字があっても、空として扱わない
        let cur = std::fs::read(&f).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let id = uuid::Uuid::new_v4().to_string();
        let by_s = if by == By::Human { "human" } else { "agent" };
        let rec = json!({ "id": id, "business": business, "dir": f.parent().map(|p| p.to_string_lossy().to_string()), "file": f.to_string_lossy(), "content": content, "reason": slice_utf16(reason, 300), "by": by_s, "at": now_ms() });
        {
            let mut d = self.store.data.lock();
            d.claude_pending.push(rec);
            let n = d.claude_pending.len();
            if n > 30 {
                d.claude_pending.drain(..n - 30);
            }
        }
        self.changed();
        Ok(json!({ "id": id, "file": f.to_string_lossy(), "willCreate": cur.is_empty(), "linesBefore": if cur.is_empty() { 0 } else { cur.split('\n').count() }, "linesAfter": content.split('\n').count(), "note": "変更案を提出しました。反映は、人が画面（🏛 経営 の決裁箱）で、差分を見て行います" }))
    }
    pub fn claude_pending_list(&self, business: Option<&str>) -> Value {
        let d = self.store.data.lock();
        json!(d
            .claude_pending
            .iter()
            .filter(|p| business.map(|b| p["business"] == json!(b)).unwrap_or(true))
            .map(|p| json!({ "id": p["id"], "business": p["business"], "file": p["file"], "reason": p["reason"], "by": p["by"], "at": p["at"], "bytes": p["content"].as_str().map(|c| c.chars().count()).unwrap_or(0) }))
            .collect::<Vec<_>>())
    }
    pub fn claude_pending_get(&self, id: &str) -> Result<Value> {
        let p = self.store.data.lock().claude_pending.iter().find(|x| x["id"] == json!(id)).cloned().ok_or_else(|| anyhow!("変更案が見つかりません"))?;
        // UTF-8 でない字があっても、空として扱わない
        let cur = p["file"].as_str().and_then(|f| std::fs::read(f).ok()).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let content = p["content"].as_str().unwrap_or("").to_string();
        let mut v = p;
        // 画面の差分は、見えない文字を見える印（⟦?⟧）にした形で出す（見た目と中身が違う案を、気づかずに反映しないように）。反映するのは、保存した中身そのもの
        v["invisible"] = json!(crate::guard::has_invisible(&content));
        v["contentShown"] = json!(crate::guard::mark_invisible(&content));
        v["currentShown"] = json!(crate::guard::mark_invisible(&cur));
        v["current"] = json!(cur);
        // ファイルの場所も、印にした形で出す（登録フォルダは、AI も MCP の dir_upsert で足せる）
        let file = v["file"].as_str().unwrap_or("").to_string();
        v["fileShown"] = json!(crate::guard::mark_invisible(&file));
        v["fileInvisible"] = json!(crate::guard::has_invisible(&file));
        Ok(v)
    }
    /// 決裁箱（人の画面だけ）：全事業の CLAUDE.md の変更案の一覧。理由は AI が書いた文なので、見えない文字を印にして渡す
    pub fn claude_pending_list_ui(&self) -> Value {
        let d = self.store.data.lock();
        json!(d
            .claude_pending
            .iter()
            .map(|p| {
                let biz = p["business"].as_str().unwrap_or("");
                let b = d.businesses.iter().find(|b| b.id == biz);
                let content = p["content"].as_str().unwrap_or("");
                let file = p["file"].as_str().unwrap_or("");
                json!({
                    "id": p["id"],
                    "business": biz,
                    "businessName": b.map(|b| clean_label(&b.name, 40)).unwrap_or_else(|| clean_label(biz, 40)),
                    "archived": b.map(|b| b.archived).unwrap_or(true),
                    // ファイルの場所も、見えない文字を印にして出す（登録フォルダは、AI も MCP の dir_upsert で足せる）
                    "file": crate::guard::mark_invisible(file),
                    "fileInvisible": crate::guard::has_invisible(file),
                    "reason": crate::guard::mark_invisible(p["reason"].as_str().unwrap_or("")),
                    "by": p["by"],
                    "at": p["at"],
                    "lines": content.split('\n').count(),
                    "invisible": crate::guard::has_invisible(content),
                })
            })
            .collect::<Vec<_>>())
    }
    /// 人（画面）のみ
    pub fn claude_pending_apply(&self, id: &str) -> Result<Value> {
        let p = self.store.data.lock().claude_pending.iter().find(|x| x["id"] == json!(id)).cloned().ok_or_else(|| anyhow!("変更案が見つかりません"))?;
        let r = self.claude_md_set(p["business"].as_str().unwrap_or(""), p["dir"].as_str(), p["content"].as_str().unwrap_or(""))?;
        self.store.data.lock().claude_pending.retain(|x| x["id"] != json!(id));
        self.changed();
        Ok(r)
    }
    pub fn claude_pending_reject(&self, id: &str) -> Value {
        self.store.data.lock().claude_pending.retain(|x| x["id"] != json!(id));
        self.changed();
        json!(true)
    }
    /// 雛形：事業の情報（フォルダ・メモ）と、共通のルールから作る（ファイルは書かない）
    pub fn claude_md_template(&self, business: &str) -> Result<String> {
        let b = self.biz(business)?;
        let dirs = Hub::dirs_of(&b).iter().map(|d| format!("- {}：`{}`", d["label"].as_str().unwrap_or(""), d["path"].as_str().unwrap_or(""))).collect::<Vec<_>>().join("\n");
        let org = self.store.data.lock().settings.org_rules.clone();
        let note = if b.note.is_empty() { String::new() } else { format!("\n## 事業メモ\n{}\n", b.note) };
        Ok(format!(
            "# {}\n\n## この事業について\n（目的・いまの状況を、ここに書く）\n\n## フォルダ\n{dirs}\n\n## 守るルール\n{}- 外部への投稿・送信・公開・デプロイは、内容を見せて、人の名指しの承認を得てから行う。承認なしに行わない。\n- 破壊的な操作（削除・上書き・強制プッシュなど）の前には、対象を確認して、人に伝える。\n- 平易な日本語で、短く。本文は、チャットに書く。\n{note}\n## 作業の流れ・テスト\n（この事業の、作業の手順・テストの方法を、ここに書く）\n",
            b.name,
            org_rules_lines(&org)
        ))
    }

    // ---- 事業・プリセット・リンク
    pub fn business_upsert(&self, id: &str, name: Option<&str>, color: Option<&str>, cwd: Option<&str>, note: Option<&str>, by: By) -> Result<Value> {
        if !valid_business_id(id) {
            bail!("id は、半角の英小文字・数字・_・- で 2〜30 文字");
        }
        if let Some(c) = cwd.filter(|c| !c.is_empty()) {
            let m = std::fs::metadata(c).map_err(|_| anyhow!("作業フォルダが見つかりません：{c}"))?;
            if !m.is_dir() {
                bail!("作業フォルダには、フォルダを指定してください");
            }
            self.assert_safe_folder(c)?;
        }
        if let Some(c) = color.filter(|c| !c.is_empty()) {
            if !valid_color(c) {
                bail!("color は #rrggbb");
            }
        }
        let existing = self.store.data.lock().businesses.iter().find(|b| b.id == id).cloned();
        if by == By::Agent {
            if let Some(n) = name {
                Hub::assert_not_reserved(n, "")?;
            }
            if let (Some(ref b), Some(c)) = (&existing, cwd.filter(|c| !c.is_empty())) {
                if Hub::key(c) != Hub::key(&b.cwd) {
                    self.assert_not_stopped(&b.id, "作業フォルダの変更")?;
                    if self.company_installed(b) || b.id == self.company_hq_id() {
                        bail!("経営の仕組みがある事業（全体・戦略を含む）の作業フォルダは、AI からは変えられません。人が画面（🏛 経営 の「事業」のタブの、事業の設定）で変えてください");
                    }
                }
            }
            if let Some(c) = cwd.filter(|c| !c.is_empty()) {
                self.assert_folder_not_stopped(c, "作業フォルダの指定", true)?;
            }
        }
        if existing.is_none() {
            let name = name.map(|n| clean_label(n, 40)).filter(|n| !n.is_empty()).ok_or_else(|| anyhow!("新しい事業には、name が必要です"))?;
            let eff_cwd = match cwd.filter(|c| !c.is_empty()) {
                Some(c) => c.to_string(),
                None => {
                    let def = self.store.data.lock().businesses.first().map(|b| b.cwd.clone()).unwrap_or_default();
                    if by == By::Agent {
                        if def.is_empty() {
                            bail!("作業フォルダ（cwd）を指定してください");
                        }
                        self.assert_safe_folder(&def)?;
                        self.assert_folder_not_stopped(&def, "作業フォルダの指定", true)?;
                    }
                    def
                }
            };
            let mut d = self.store.data.lock();
            let mut extra = serde_json::Map::new();
            extra.insert("by".into(), json!(if by == By::Human { "human" } else { "agent" }));
            d.businesses.push(Business {
                id: id.to_string(),
                name,
                color: color.filter(|c| !c.is_empty()).unwrap_or("#9cdcfe").to_string(),
                cwd: eff_cwd,
                dirs: vec![],
                archived: false,
                note: note.map(|n| slice_utf16(n, 4000)).unwrap_or_default(),
                links: vec![],
                presets: vec![],
                dept_launch: Default::default(),
                extra,
            });
        } else {
            self.with_biz(id, |b| {
                if let Some(n) = name.map(|n| clean_label(n, 40)).filter(|n| !n.is_empty()) {
                    b.name = n;
                }
                if let Some(c) = color.filter(|c| !c.is_empty()) {
                    b.color = c.to_string();
                }
                if let Some(c) = cwd.filter(|c| !c.is_empty()) {
                    b.cwd = c.to_string();
                }
                if let Some(n) = note {
                    b.note = slice_utf16(n, 4000);
                }
            })?;
        }
        self.changed();
        Ok(serde_json::to_value(self.biz(id)?)?)
    }
    pub fn preset_upsert(&self, business: &str, name: &str, prompt: &str, by: By) -> Result<Value> {
        self.biz(business)?;
        if name.is_empty() || prompt.is_empty() {
            bail!("name と prompt が必要です");
        }
        if prompt.encode_utf16().count() > 3000 {
            bail!("prompt は 3000 文字まで");
        }
        if by != By::Human {
            Hub::assert_agent_text(prompt)?; // エージェントが作るプリセット（人がボタンで送る）にも、同じ検査
        }
        let by_s = if by == By::Human { "human" } else { "agent" };
        let body = if by == By::Human { prompt.to_string() } else { Hub::agent_text(prompt) };
        // 探すときも、保存する名前（60 文字まで）で比べる（長い名前で登録し直すと、増えるため）
        let key = slice_utf16(name, 60);
        let names = self.with_biz(business, |b| {
            match b.presets.iter_mut().find(|p| p["name"] == json!(key)) {
                Some(p) => {
                    p["prompt"] = json!(body);
                    p["by"] = json!(by_s);
                }
                None => b.presets.push(json!({ "name": key, "prompt": body, "by": by_s })),
            }
            b.presets.iter().map(|p| p["name"].clone()).collect::<Vec<_>>()
        })?;
        self.changed();
        Ok(json!({ "business": business, "presets": names }))
    }
    pub fn preset_delete(&self, business: &str, name: &str) -> Result<Value> {
        let key = slice_utf16(name, 60);
        let n = self.with_biz(business, |b| {
            let n = b.presets.len();
            b.presets.retain(|p| p["name"] != json!(key));
            n - b.presets.len()
        })?;
        self.changed();
        Ok(json!({ "removed": n }))
    }
    pub fn link_upsert(&self, business: &str, name: &str, url: &str) -> Result<Value> {
        self.biz(business)?;
        if !is_allowed_url(url) || url == "about:blank" {
            bail!("http／https の URL のみ");
        }
        // 探すときも、保存する名前（40 文字まで）で比べる
        let key = slice_utf16(name, 40);
        let names = self.with_biz(business, |b| {
            match b.links.iter_mut().find(|l| l["name"] == json!(key)) {
                Some(l) => l["url"] = json!(url),
                None => b.links.push(json!({ "name": key, "url": url })),
            }
            b.links.iter().map(|l| l["name"].clone()).collect::<Vec<_>>()
        })?;
        self.changed();
        Ok(json!({ "business": business, "links": names }))
    }
    pub fn link_delete(&self, business: &str, name: &str) -> Result<Value> {
        let key = slice_utf16(name, 40);
        let n = self.with_biz(business, |b| {
            let n = b.links.len();
            b.links.retain(|l| l["name"] != json!(key));
            n - b.links.len()
        })?;
        self.changed();
        Ok(json!({ "removed": n }))
    }

    // ---- プロファイル＝「初期ターミナルの構成」：開くセッションの一式
    pub fn profile_upsert(&self, name: &str, description: Option<&str>, sessions: &[Value], by: By) -> Result<Value> {
        if name.is_empty() {
            bail!("name が必要です");
        }
        if sessions.is_empty() {
            bail!("sessions が必要です");
        }
        let mut items = Vec::new();
        for s in sessions {
            let biz = s["business"].as_str().unwrap_or("");
            let b = self.biz(biz)?;
            let prompt = s["prompt"].as_str().filter(|p| !p.is_empty());
            let nm = clean_label(s["name"].as_str().unwrap_or(""), 80);
            let final_name = if nm.is_empty() { clean_label(&b.name, 40) } else { nm };
            if by != By::Human {
                if let Some(p) = prompt {
                    Hub::assert_agent_text(p)?;
                }
                Hub::assert_not_reserved(&final_name, "")?;
            }
            let kind = s["kind"].as_str().unwrap_or("claude");
            if !["claude", "shell"].contains(&kind) {
                bail!("profile の kind は claude／shell");
            }
            let mut it = json!({ "business": biz, "name": final_name, "kind": kind });
            if let Some(p) = prompt {
                let body = if by == By::Human { p.to_string() } else { Hub::agent_text(p) };
                it["prompt"] = json!(slice_utf16(&body, 3000));
            }
            items.push(it);
        }
        let by_s = if by == By::Human { "human" } else { "agent" };
        // 探すときも、保存する名前（60 文字まで）で比べる
        let key = slice_utf16(name, 60);
        let out = {
            let mut d = self.store.data.lock();
            // 人が作ったプロファイルは、エージェントは変えられない（変えると、人のものとしての守り〔名前・見出し〕が外れるため。確かめと書き込みは同じ鍵の中）
            if by != By::Human && Self::profile_is_human(&d, &key) {
                bail!("プロファイル「{}」は、人が作ったものです。エージェントは変えられません（別の名前で作ってください）", clean_label(&key, 60));
            }
            match d.profiles.iter_mut().find(|p| p["name"] == json!(key)) {
                Some(p) => {
                    if let Some(desc) = description.filter(|x| !x.is_empty()) {
                        p["description"] = json!(desc);
                    }
                    p["sessions"] = json!(items);
                    p["by"] = json!(by_s);
                    p.clone()
                }
                None => {
                    let p = json!({ "name": key, "description": slice_utf16(description.unwrap_or(""), 200), "sessions": items, "by": by_s });
                    d.profiles.push(p.clone());
                    p
                }
            }
        };
        self.changed();
        Ok(out)
    }
    fn profile_is_human(d: &crate::store::Data, key: &str) -> bool {
        d.profiles.iter().any(|p| p["name"] == json!(key) && p.get("by").and_then(|x| x.as_str()) == Some("human"))
    }

    pub fn profile_delete(&self, name: &str, by: By) -> Result<Value> {
        let key = slice_utf16(name, 60);
        let n = {
            let mut d = self.store.data.lock();
            if by != By::Human && Self::profile_is_human(&d, &key) {
                bail!("プロファイル「{}」は、人が作ったものです。エージェントは消せません", clean_label(&key, 60));
            }
            let n = d.profiles.len();
            d.profiles.retain(|p| p["name"] != json!(key));
            n - d.profiles.len()
        };
        self.changed();
        Ok(json!({ "removed": n }))
    }
    /// 実行：動いている同名は、そのまま。停止中の同名は、続きから再開。なければ、新しく作る。
    /// by=Agent（MCP の profile_run）のときは、シェルを開かない・シェルやコマンドのセッションを再開しない（人が画面で行う）
    pub fn profile_run(self: &Arc<Self>, name: &str, by: By) -> Result<Value> {
        self.profile_run_v(name, by, None, false)
    }
    /// from・from_verified：MCP の呼び出し元（Hub が確かめた送り主）。全体・戦略部門・秘書なら、依頼を送れる事業（hqTargets）の外の分は飛ばす（#62）
    pub fn profile_run_v(self: &Arc<Self>, name: &str, by: By, from: Option<&str>, from_verified: bool) -> Result<Value> {
        let key = slice_utf16(name, 60);
        let p = self.store.data.lock().profiles.iter().find(|x| x["name"] == json!(key)).cloned().ok_or_else(|| anyhow!("プロファイル {name} がありません"))?;
        let human_made = p["by"] == json!("human");
        let mut res = Vec::new();
        for it in p["sessions"].as_array().cloned().unwrap_or_default() {
            let it_name = it["name"].as_str().unwrap_or("").to_string();
            let it_biz = it["business"].as_str().unwrap_or("").to_string();
            let it_kind = it["kind"].as_str().unwrap_or("claude").to_string();
            if by == By::Agent && it_kind != "claude" {
                res.push(json!({ "name": it_name, "action": "飛ばした（シェルは、人が画面で開く）" }));
                continue;
            }
            if by == By::Agent && self.company_is_stopped(&it_biz) {
                res.push(json!({ "name": it_name, "action": "飛ばした（停止中の事業）" }));
                continue;
            }
            if by == By::Agent {
                if let Ok(b) = self.biz(&it_biz) {
                    if self.stopped_folder_of(&b.cwd, false).is_some() {
                        res.push(json!({ "name": it_name, "action": "飛ばした（停止中の事業のフォルダ）" }));
                        continue;
                    }
                }
                if let Err(e) = self.assert_hq_target(from, from_verified, &it_biz, "プロファイルの起動") {
                    res.push(json!({ "name": it_name, "action": format!("飛ばした（{e}）") }));
                    continue;
                }
            }
            // 名前は、掃除したもの同士で比べる
            let ex: Option<Session> = self.store.data.lock().sessions.iter().find(|s| !s.archived && s.business_id == it_biz && clean_label(&s.name, 80) == clean_label(&it_name, 80)).cloned();
            if let Some(ex) = ex {
                if self.ptys.is_running(&ex.id) {
                    res.push(json!({ "name": it_name, "action": "動作中（そのまま）", "id": ex.id }));
                    continue;
                }
                if by == By::Agent && self.stopped_for(&ex) {
                    res.push(json!({ "name": it_name, "action": "飛ばした（停止中の事業のフォルダ）", "id": ex.id }));
                    continue;
                }
                if by == By::Agent && (crate::company::is_human_dept(self.dept_of(&ex)) || crate::company::is_human_dept(&ex.dept)) {
                    res.push(json!({ "name": it_name, "action": "飛ばした（社長・全体・戦略部門・秘書は、人が画面で起動する）", "id": ex.id }));
                    continue;
                }
                if by == By::Agent && ex.kind != "claude" {
                    res.push(json!({ "name": it_name, "action": "飛ばした（シェル・コマンドのセッションは、人が画面で再開する）", "id": ex.id }));
                    continue;
                }
                // V10：役のある相手は、直属の上（確かめた呼び出し元）だけが起こせる（session_resume と同じ決まり）
                if by == By::Agent {
                    if let Err(e) = self.org_assert_agent_may_start(&ex, from, from_verified) {
                        res.push(json!({ "name": it_name, "action": format!("飛ばした（{e}）"), "id": ex.id }));
                        continue;
                    }
                }
                // AI の枠（#62）：枠に達していれば、飛ばす（起動の直前に、start_session でも数え直す）
                if by == By::Agent {
                    if let Some(why) = self.agent_limit_reason(&ex.id, &ex.business_id) {
                        res.push(json!({ "name": it_name, "action": format!("飛ばした（{why}）"), "id": ex.id }));
                        continue;
                    }
                }
                // 上で確かめたあとに、別の起動が入って枠に達したときは、その項目だけ飛ばす（プロファイル全体をエラーにしない）
                match self.start_session_as(&ex.id, if by == By::Agent { By::Agent } else { By::Human }, from, from_verified) {
                    Ok(_) => res.push(json!({ "name": it_name, "action": "続きから再開", "id": ex.id })),
                    Err(e) if Self::start_refused(&e, by) => res.push(json!({ "name": it_name, "action": format!("飛ばした（{e}）"), "id": ex.id })),
                    Err(e) => return Err(e),
                }
                continue;
            }
            // AI が作ったプロファイル（人が作ったものは、人が付けた名前なので確かめない）では、名前を、ほかのセッション（すべての事業・片付けたもの）の名前・役割と重ねない（名前で宛てた連絡を横取りさせない）。
            // 登録したあとに名前が重なることもあるので、動かすときに確かめる
            if !human_made {
                if let Err(e) = Hub::assert_agent_label_free(&self.store.data.lock(), Some(&clean_label(&it_name, 80)), None, None) {
                    res.push(json!({ "name": it_name, "action": format!("飛ばした（{e}）") }));
                    continue;
                }
            }
            // AI の枠（#62）：枠に達していれば、作らずに飛ばす（作るときに、create_session でも数え直す）
            if by == By::Agent && it_kind == "claude" {
                if let Some(why) = self.agent_limit_reason("", &it_biz) {
                    res.push(json!({ "name": it_name, "action": format!("飛ばした（{why}）") }));
                    continue;
                }
            }
            // エージェントが作った（変えた）プロファイルの指示は、人の発言に見えないように、見出しを付ける
            let made = self.create_session(
                CreateArgs {
                    business_id: it_biz,
                    name: Some(it_name.clone()),
                    kind: Some(it_kind),
                    prompt: it["prompt"].as_str().map(String::from),
                    prompt_tag: if human_made { String::new() } else { agent_profile_tag(p["name"].as_str().unwrap_or(&key)) },
                    agent_prompt: by == By::Agent,
                    agent_start: by == By::Agent,
                    ..Default::default()
                },
                By::Profile,
            );
            match made {
                Ok(s) => res.push(json!({ "name": it_name, "action": "新規に起動", "id": s["id"] })),
                // 上で確かめたあとに、別の起動が入って枠に達した：その項目だけ飛ばす（セッションは作られていない）
                Err(e) if Self::start_refused(&e, by) => res.push(json!({ "name": it_name, "action": format!("飛ばした（{e}）") })),
                Err(e) => return Err(e),
            }
        }
        Ok(json!({ "profile": name, "sessions": res }))
    }

    // ---- 設定（MCP からは、安全に関わらないものだけ）
    pub fn settings_get(&self) -> Value {
        let d = self.store.data.lock();
        let s = &d.settings;
        json!({ "coordination": s.coordination != Some(false), "agentKeys": s.agent_keys != Some(false), "mcpPort": s.mcp_port, "orgRules": s.org_rules,
            "note": "agentKeys・claudeArgs・トークン・ポート・組織のルール（orgRules）は、人が画面（または hub.json）で変える（MCP からは変えられない）" })
    }
    pub fn settings_set(&self, patch: &serde_json::Map<String, Value>) -> Result<Value> {
        let bad: Vec<&String> = patch.keys().filter(|k| k.as_str() != "coordination").collect();
        if !bad.is_empty() {
            bail!("MCP からは変えられない設定です：{}（人が行います）", bad.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("、"));
        }
        if let Some(v) = patch.get("coordination") {
            self.store.data.lock().settings.coordination = Some(v.as_bool().unwrap_or(false));
        }
        self.store.save();
        Ok(self.settings_get())
    }

    // ---- セットアップ担当：初期設定を行う Claude Code を起動する（設定用のツールだけを、事前に許可）
    pub fn start_setup_agent(self: &Arc<Self>, task: Option<&str>, from: Option<&str>, by: By) -> Result<Value> {
        self.start_setup_agent_v(task, from, false, by)
    }

    /// from_verified：from を、Hub がセッションごとの合言葉で確かめた（MCP の呼び出し元）
    pub fn start_setup_agent_v(self: &Arc<Self>, task: Option<&str>, from: Option<&str>, from_verified: bool, by: By) -> Result<Value> {
        let file = self.store.dir().join("setup-agent-role.md");
        let org = self.store.data.lock().settings.org_rules.clone();
        let role = format!("{SETUP_ROLE}{}", org_rules_block(&org));
        std::fs::write(&file, &role)?;
        let fs = file.to_string_lossy().to_string();
        let task = task.filter(|t| !t.is_empty());
        let mut first = match task {
            Some(t) => if by == By::Agent { Hub::agent_text(t) } else { t.to_string() },
            None => "まず hub_overview と profile_list で現状を確認して、いまの構成を短く説明して。そのあと、何を設定したいか、私に聞いて。".to_string(),
        };
        // パスに日本語・空白などがあると、引数で渡せない。そのときは、役割を最初の指示の頭に入れる
        let safe = safe_arg_path(&fs);
        if !safe {
            first = format!("{role}\n\n---\n\n{first}");
        }
        if let (Some(t), By::Agent) = (task, by) {
            Hub::assert_agent_text(t)?;
            first = format!("{}{first}", self.sender_tag_v(from, from_verified)); // 見出しは、いちばん先頭に
        }
        let biz = {
            let d = self.store.data.lock();
            let cur = d.ui.get("currentBusiness").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if d.businesses.iter().any(|b| b.id == cur) {
                cur
            } else {
                d.businesses.first().map(|b| b.id.clone()).unwrap_or_default()
            }
        };
        if by == By::Agent {
            self.assert_not_stopped(&biz, "セットアップ担当の起動")?;
            if let Ok(b) = self.biz(&biz) {
                self.assert_folder_not_stopped(&b.cwd, "セットアップ担当の起動", false)?;
            }
            // 全体・戦略部門・秘書（確かめた送り主）が、依頼を送れない事業に、指示つきのセットアップ担当を起こすこと（#62）
            self.assert_hq_target(from, from_verified, &biz, "セットアップ担当の起動")?;
        }
        let mut args: Vec<String> = Vec::new();
        if safe {
            args.extend(["--append-system-prompt-file".to_string(), fs]);
        }
        args.push("--allowedTools".into());
        args.extend(SETUP_TOOLS.iter().map(|t| format!("mcp__buildersloop-hub__{t}")));
        self.create_session(
            CreateArgs {
                business_id: biz,
                name: Some("セットアップ担当".into()),
                kind: Some("claude".into()),
                prompt: Some(first),
                no_preamble: true,
                agent_prompt: by == By::Agent,
                agent_start: by == By::Agent, // AI の枠（#62）を、作る前に確かめる
                args: Some(args),
                ..Default::default()
            },
            By::System,
        )
    }

    // ---- 既存の Claude Code の会話を、Hub のセッションとして取り込む（起動はしない）
    pub fn adopt_session(&self, business: &str, claude_session_id: &str, name: Option<&str>, cwd: Option<&str>, note: Option<&str>, by: By) -> Result<Value> {
        let is_uuid = claude_session_id.len() == 36 && claude_session_id.chars().enumerate().all(|(i, c)| if [8, 13, 18, 23].contains(&i) { c == '-' } else { c.is_ascii_hexdigit() });
        if !is_uuid {
            bail!("claudeSessionId は、UUID（会話の ID）");
        }
        let b = self.biz(business)?;
        let dir = cwd.filter(|c| !c.is_empty()).unwrap_or(&b.cwd).to_string();
        if by == By::Agent {
            self.assert_not_stopped(business, "会話の取り込み")?;
            self.assert_safe_folder(&dir)?;
            if !Hub::in_dirs(&b, &dir) {
                bail!("登録されたフォルダの外です：{dir}（dir_upsert で、先に登録する）");
            }
            self.assert_folder_not_stopped(&dir, "会話の取り込み", false)?;
            Hub::assert_not_reserved(name.unwrap_or(""), "")?;
            let nm80 = name.map(|n| clean_label(n, 80));
            Hub::assert_agent_label_free(&self.store.data.lock(), nm80.as_deref(), None, Some(claude_session_id))?;
        }
        let existing = self.store.data.lock().sessions.iter().find(|s| s.id == claude_session_id).cloned();
        if let Some(ex) = existing {
            if by == By::Agent {
                self.assert_session_not_stopped(&ex, "会話の取り込み")?;
                if ex.archived && (crate::company::is_human_dept(&ex.dept) || crate::company::is_human_dept(self.dept_of(&ex))) {
                    bail!("片付けた社長・全体・戦略部門・秘書のセッションは、エージェントからは戻せません。人が画面で行ってください");
                }
                // V10：片付けた部門長・課長・課員も、AI からは戻さない（部門長の指定・課長の印が残っているので、戻すと役が効く）
                self.org_assert_agent_may_unarchive(&ex)?;
            }
            let conflict_note = {
                let mut d = self.store.data.lock();
                let note = if d.sessions.iter().find(|s| s.id == claude_session_id).map(|s| s.archived).unwrap_or(false) {
                    Hub::fix_dept_conflict_locked(&mut d, claude_session_id)
                } else {
                    None
                };
                if let Some(s) = d.sessions.iter_mut().find(|s| s.id == claude_session_id) {
                    s.archived = false;
                }
                crate::hub::push_open_pub(&mut d.ui, claude_session_id);
                note
            };
            if let Some(m) = conflict_note {
                self.audit("Hub", "company", &m);
            }
            self.changed();
            return Ok(self.session_public(claude_session_id).unwrap_or(Value::Null));
        }
        let cwd_norm = crate::util::resolve(&dir);
        if !crate::util::transcript_path(&cwd_norm, claude_session_id).exists() {
            bail!("会話の記録が見つかりません（作業フォルダ {cwd_norm} の、{claude_session_id}.jsonl）。会話を開始したフォルダを、cwd に指定してください");
        }
        let nm = clean_label(name.unwrap_or(""), 80);
        let sess = Session {
            id: claude_session_id.to_string(),
            business_id: business.to_string(),
            kind: "claude".into(),
            name: if nm.is_empty() { "取り込んだ会話".into() } else { nm },
            cwd: cwd_norm,
            command: None,
            args: vec![],
            role: None,
            dept: String::new(),
            dept_by: String::new(),
            unit: String::new(),
            launch: None,
            note: slice_utf16(note.unwrap_or(""), 2000),
            archived: false,
            adopted: Some(true),
            created_at: now_ms(),
            last_active_at: now_ms(),
            inbox: None,
            last_exit: None,
            extra: serde_json::Map::new(),
        };
        {
            let mut d = self.store.data.lock();
            d.sessions.push(sess);
            crate::hub::push_open_pub(&mut d.ui, claude_session_id);
        }
        self.changed();
        Ok(self.session_public(claude_session_id).unwrap_or(Value::Null))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_rules() {
        assert!(valid_business_id("hub"));
        assert!(valid_business_id("my-biz_2"));
        assert!(!valid_business_id("a"));
        assert!(!valid_business_id("Hub"));
        assert!(!valid_business_id("日本"));
        assert!(valid_color("#a1B2c3"));
        assert!(!valid_color("red"));
        assert_eq!(org_rules_lines("・一つ目\n- 二つ目\n三つ目"), "- 一つ目\n- 二つ目\n- 三つ目\n");
        assert_eq!(org_rules_lines("  "), "");
        // セットアップ担当の事前の許可に、セッションを起動・入力するツールを入れない（不変条件 15）
        for t in ["profile_run", "session_send", "session_create", "session_key", "session_resume", "setup_agent_start"] {
            assert!(!SETUP_TOOLS.contains(&t), "{t}");
        }
    }
}
