// MCP の接続（GitHub・Slack・Notion など。n8n のように、サービスを選んで、セッションごとにつなぐ）。JS 版（connections.js）と同じ規則：
//  - 接続の定義は hub.json（mcpConnections）。秘密の値（トークン等）は、暗号化して別の場所（mcpSecrets）に置く。画面にも、ログにも、出さない。
//  - セッションを起動するとき、そのセッションで有効な接続だけを、--mcp-config のファイルにまとめて渡す。
//    ファイルには秘密の値を書かない（${変数名} だけ）。値は、そのセッションの環境変数として、起動時に渡す。
//  - 変えられるのは、人だけ（画面の IPC）。エージェント（MCP）からは、読むことも、変えることもできない（不変条件 8）。
// 暗号化：Windows の資格情報（DPAPI）で、この PC・このユーザーだけが復号できる形にする。暗号化できない PC では、秘密の値を保存しない。
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Map, Value};

use crate::hub::Hub;

pub const CATALOG: &str = include_str!("../mcp-catalog.json");
const RESERVED: &[&str] = &["buildersloop-hub"];

fn name_ok(s: &str) -> bool {
    (1..=40).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}
fn env_ok(s: &str) -> bool {
    let mut it = s.chars();
    matches!(it.next(), Some(c) if c.is_ascii_uppercase() || c == '_') && s.len() <= 61 && it.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}
fn header_ok(s: &str) -> bool {
    (1..=60).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}
/// 設定の中の名前（英数字・_・- 以外は - に。前後の - は除く）
fn slug(s: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            out.push(c);
            dash = false;
        } else if !dash {
            out.push('-');
            dash = true;
        }
    }
    let t: String = out.trim_matches('-').chars().take(40).collect();
    if t.is_empty() {
        "server".into()
    } else {
        t
    }
}
/// 秘密の値を渡す環境変数の名前
fn var_of(conn_id: &str, name: &str) -> String {
    let short: String = conn_id.replace('-', "").chars().take(8).collect();
    let n: String = name.to_uppercase().chars().map(|c| if c.is_ascii_uppercase() || c.is_ascii_digit() { c } else { '_' }).collect();
    format!("BLH_{short}_{n}")
}

// ---- 暗号化（DPAPI）
const PREFIX: &str = "dpapi1:";
#[cfg(windows)]
fn dpapi(data: &[u8], protect: bool) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};
    let entropy = b"buildersloop-hub-connections";
    unsafe {
        let inb = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let ent = CRYPT_INTEGER_BLOB { cbData: entropy.len() as u32, pbData: entropy.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        let ok = if protect {
            CryptProtectData(&inb, std::ptr::null(), &ent, std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        } else {
            CryptUnprotectData(&inb, std::ptr::null_mut(), &ent, std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        };
        if ok == 0 || out.pbData.is_null() {
            return None;
        }
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData as _);
        Some(v)
    }
}
#[cfg(not(windows))]
fn dpapi(_data: &[u8], _protect: bool) -> Option<Vec<u8>> {
    None
}
pub fn can_encrypt() -> bool {
    dpapi(b"x", true).is_some()
}
fn encrypt(t: &str) -> Option<String> {
    use base64::Engine;
    dpapi(t.as_bytes(), true).map(|v| format!("{PREFIX}{}", base64::engine::general_purpose::STANDARD.encode(v)))
}
fn decrypt(s: &str) -> Option<String> {
    use base64::Engine;
    let b = base64::engine::general_purpose::STANDARD.decode(s.strip_prefix(PREFIX)?).ok()?;
    String::from_utf8(dpapi(&b, false)?).ok()
}

/// 起動用：--mcp-config に書く内容（秘密の値は ${変数名} だけ）と、端末に渡す環境変数と、復号できなかった秘密の値
pub struct Built {
    pub servers: Map<String, Value>,
    pub env: Vec<(String, String)>,
    pub errors: Vec<(String, String)>,
}

impl Hub {
    fn conns(&self) -> Vec<Value> {
        self.store.data.lock().extra.get("mcpConnections").and_then(|v| v.as_array()).cloned().unwrap_or_default()
    }
    fn secrets(&self) -> Map<String, Value> {
        self.store.data.lock().extra.get("mcpSecrets").and_then(|v| v.as_object()).cloned().unwrap_or_default()
    }
    /// 画面に出す形：秘密の値は含めない。どの秘密が、設定済みかだけ
    fn public_conn(c: &Value, secrets: &Map<String, Value>) -> Value {
        let set: Vec<String> = c["id"].as_str().and_then(|id| secrets.get(id)).and_then(|v| v.as_object()).map(|o| o.keys().cloned().collect()).unwrap_or_default();
        let names: Vec<String> = c["secretNames"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        let ok = names.iter().all(|n| set.contains(n));
        json!({ "id": c["id"], "name": c["name"], "catalogId": c.get("catalogId").cloned().unwrap_or(Value::Null), "type": c["type"], "url": c.get("url").cloned().unwrap_or(json!("")),
            "command": c.get("command").cloned().unwrap_or(json!("")), "args": c.get("args").cloned().unwrap_or(json!([])), "plainEnv": c.get("plainEnv").cloned().unwrap_or(json!({})),
            "secretNames": names, "secretSet": set, "ok": ok })
    }
    pub fn conn_catalog(&self) -> Value {
        serde_json::from_str(CATALOG).unwrap_or(json!([]))
    }
    pub fn conn_list(&self) -> Value {
        let s = self.secrets();
        json!(self.conns().iter().map(|c| Self::public_conn(c, &s)).collect::<Vec<_>>())
    }
    /// 追加・更新（人の画面だけ）。secrets は { 名前: 値 }。空の値は「変えない」
    pub fn conn_upsert(&self, i: &Map<String, Value>) -> Result<Value> {
        let name = i.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        if !name_ok(&name) {
            bail!("名前は、英数字・-・_・. の 1〜40 文字にしてください");
        }
        if RESERVED.contains(&name.as_str()) {
            bail!("「{name}」は、Hub 自身の名前です。別の名前にしてください");
        }
        let ty = i.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if !["http", "stdio"].contains(&ty) {
            bail!("type は http か stdio");
        }
        let raw_id = i.get("id").and_then(|v| v.as_str()).filter(|x| !x.is_empty()).map(String::from).unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        // 接続の id は UUID の形だけ（小文字・ハイフンつきにそろえる。秘密の値を渡す変数の名前に {…} 等が入らないように）
        let id = uuid::Uuid::parse_str(&raw_id)
            .map_err(|_| anyhow!("接続の id が正しくありません"))?
            .hyphenated()
            .to_string();
        let mut c = json!({ "id": id, "name": name, "catalogId": i.get("catalogId").and_then(|v| v.as_str()).map(|s| s.chars().take(40).collect::<String>()), "type": ty, "secretNames": [], "plainEnv": {} });
        if self.conns().iter().any(|x| x["name"] == json!(name) && x["id"] != json!(id)) {
            bail!("「{name}」は、すでにあります");
        }
        let mut secret_names: Vec<String> = Vec::new();
        let given: Vec<String> = i.get("secretNames").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        if ty == "http" {
            let u = url::Url::parse(i.get("url").and_then(|v| v.as_str()).unwrap_or("")).map_err(|_| anyhow!("URL が正しくありません"))?;
            if u.scheme() != "http" && u.scheme() != "https" {
                bail!("URL は http／https のみ");
            }
            c["url"] = json!(u.to_string());
            for n in given {
                if !header_ok(&n) {
                    bail!("ヘッダー名が正しくありません：{n}");
                }
                secret_names.push(n);
            }
        } else {
            let cmd = i.get("command").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            if cmd.is_empty() || cmd.contains('\r') || cmd.contains('\n') || cmd.chars().count() > 200 {
                bail!("コマンドが正しくありません");
            }
            c["command"] = json!(cmd);
            let args: Vec<String> = i
                .get("args")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().map(|x| x.as_str().map(String::from).unwrap_or_else(|| x.to_string())).filter(|a| a.chars().count() <= 500 && !a.contains('\r') && !a.contains('\n')).take(30).collect())
                .unwrap_or_default();
            c["args"] = json!(args);
            for n in given {
                if !env_ok(&n) {
                    bail!("環境変数名が正しくありません：{n}（大文字・数字・_）");
                }
                secret_names.push(n);
            }
            let mut plain = Map::new();
            if let Some(o) = i.get("plainEnv").and_then(|v| v.as_object()) {
                for (k, v) in o {
                    if !env_ok(k) {
                        bail!("環境変数名が正しくありません：{k}");
                    }
                    let val = v.as_str().map(String::from).unwrap_or_else(|| v.to_string());
                    plain.insert(k.clone(), json!(val.chars().take(500).collect::<String>()));
                }
            }
            c["plainEnv"] = Value::Object(plain);
        }
        secret_names.dedup();
        let mut uniq: Vec<String> = Vec::new();
        for n in secret_names {
            if !uniq.contains(&n) {
                uniq.push(n);
            }
        }
        c["secretNames"] = json!(uniq);
        let wanted: Vec<(String, String)> = i
            .get("secrets")
            .and_then(|v| v.as_object())
            .map(|o| o.iter().filter_map(|(k, v)| v.as_str().filter(|x| !x.is_empty()).map(|x| (k.clone(), x.to_string()))).filter(|(k, _)| uniq.contains(k)).collect())
            .unwrap_or_default();
        if !wanted.is_empty() && !can_encrypt() {
            bail!("この PC では、秘密の値を暗号化できません。保存を中止しました");
        }
        let mut enc: Vec<(String, String)> = Vec::new();
        for (k, v) in wanted {
            enc.push((k, encrypt(&v).ok_or_else(|| anyhow!("秘密の値を暗号化できません"))?));
        }
        {
            let mut d = self.store.data.lock();
            let list = d.extra.entry("mcpConnections").or_insert_with(|| json!([]));
            if !list.is_array() {
                *list = json!([]);
            }
            let arr = list.as_array_mut().unwrap();
            match arr.iter().position(|x| x["id"] == json!(id)) {
                Some(p) => arr[p] = c.clone(),
                None => arr.push(c.clone()),
            }
            let secrets = d.extra.entry("mcpSecrets").or_insert_with(|| json!({}));
            if !secrets.is_object() {
                *secrets = json!({});
            }
            let so = secrets.as_object_mut().unwrap();
            let mut mine = so.get(&id).and_then(|v| v.as_object()).cloned().unwrap_or_default();
            for (k, v) in enc {
                mine.insert(k, json!(v));
            }
            mine.retain(|k, _| uniq.contains(k)); // 使わなくなった秘密は、消す
            if mine.is_empty() {
                so.remove(&id);
            } else {
                so.insert(id.clone(), Value::Object(mine));
            }
        }
        self.store.save();
        Ok(Self::public_conn(&c, &self.secrets()))
    }
    pub fn conn_remove(&self, id: &str) -> Result<()> {
        {
            let mut d = self.store.data.lock();
            let arr = d.extra.get_mut("mcpConnections").and_then(|v| v.as_array_mut()).ok_or_else(|| anyhow!("接続がありません"))?;
            let n = arr.len();
            arr.retain(|c| c["id"] != json!(id));
            if arr.len() == n {
                bail!("接続がありません");
            }
            if let Some(s) = d.extra.get_mut("mcpSecrets").and_then(|v| v.as_object_mut()) {
                s.remove(id);
            }
            for s in d.sessions.iter_mut() {
                if let Some(Value::Array(a)) = s.extra.get_mut("mcp") {
                    a.retain(|x| x.as_str() != Some(id));
                }
            }
        }
        self.store.save();
        self.emit_ui();
        Ok(())
    }
    /// そのセッションで有効な接続（いまある接続だけ）
    pub fn conn_session_ids(&self, session_id: &str) -> Vec<String> {
        let conns = self.conns();
        let d = self.store.data.lock();
        d.sessions
            .iter()
            .find(|s| s.id == session_id)
            .and_then(|s| s.extra.get("mcp"))
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).filter(|id| conns.iter().any(|c| c["id"] == json!(id))).collect())
            .unwrap_or_default()
    }
    pub fn conn_set_session(&self, session_id: &str, ids: &[String]) -> Result<Value> {
        let conns = self.conns();
        let mut uniq: Vec<String> = Vec::new();
        for id in ids {
            if conns.iter().any(|c| c["id"] == json!(id)) && !uniq.contains(id) {
                uniq.push(id.clone());
            }
        }
        {
            let mut d = self.store.data.lock();
            let s = d.sessions.iter_mut().find(|s| s.id == session_id).ok_or_else(|| anyhow!("セッションがありません"))?;
            s.extra.insert("mcp".into(), json!(uniq));
        }
        self.store.save();
        if let Some(v) = self.session_public(session_id) {
            self.emit_raw("session:update", json!([v]));
        }
        Ok(json!(uniq))
    }
    /// 起動用の組み立て。復号できない秘密の値（別の版・別の PC で保存したもの）は、渡さずに errors に入れる（起動は止めない）
    pub fn conn_build(&self, session_id: &str) -> Built {
        let mut out = Built { servers: Map::new(), env: Vec::new(), errors: Vec::new() };
        let conns = self.conns();
        let secrets = self.secrets();
        let mut used: Vec<String> = RESERVED.iter().map(|s| s.to_string()).collect();
        for id in self.conn_session_ids(session_id) {
            let Some(c) = conns.iter().find(|c| c["id"] == json!(id)) else { continue };
            let cname = c["name"].as_str().unwrap_or("");
            let mut key = slug(cname);
            let mut n = 2;
            while used.contains(&key) {
                key = format!("{}-{n}", slug(cname));
                n += 1;
            }
            used.push(key.clone());
            let sec = secrets.get(&id).and_then(|v| v.as_object()).cloned().unwrap_or_default();
            let names: Vec<String> = c["secretNames"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
            let mut open = |name: &str| -> Option<(String, String)> {
                let enc = sec.get(name)?.as_str()?;
                match decrypt(enc) {
                    Some(v) => Some((var_of(&id, name), v)),
                    None => {
                        out.errors.push((cname.to_string(), name.to_string()));
                        None
                    }
                }
            };
            if c["type"] == json!("http") {
                let mut headers = Map::new();
                for h in &names {
                    if let Some((var, val)) = open(h) {
                        headers.insert(h.clone(), json!(format!("${{{var}}}")));
                        out.env.push((var, val));
                    }
                }
                let mut srv = json!({ "type": "http", "url": c["url"] });
                if !headers.is_empty() {
                    srv["headers"] = Value::Object(headers);
                }
                out.servers.insert(key, srv);
            } else {
                let mut e = c.get("plainEnv").and_then(|v| v.as_object()).cloned().unwrap_or_default();
                for nm in &names {
                    if let Some((var, val)) = open(nm) {
                        e.insert(nm.clone(), json!(format!("${{{var}}}")));
                        out.env.push((var, val));
                    }
                }
                let mut srv = json!({ "type": "stdio", "command": c["command"], "args": c.get("args").cloned().unwrap_or(json!([])) });
                if !e.is_empty() {
                    srv["env"] = Value::Object(e);
                }
                out.servers.insert(key, srv);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_slugs() {
        assert!(name_ok("github"));
        assert!(!name_ok("my conn"));
        assert!(env_ok("GITHUB_TOKEN"));
        assert!(!env_ok("github_token"));
        assert!(!env_ok("1ABC"));
        assert!(header_ok("Authorization"));
        assert!(!header_ok("X Auth"));
        assert_eq!(slug("my server!!"), "my-server");
        assert_eq!(slug("---"), "server");
        assert_eq!(var_of("12345678-aaaa", "api-key"), "BLH_12345678_API_KEY");
    }

    #[test]
    fn secrets_roundtrip_with_dpapi() {
        if !can_encrypt() {
            return;
        }
        let e = encrypt("秘密の値 123").unwrap();
        assert!(e.starts_with(PREFIX));
        assert!(!e.contains("秘密"));
        assert_eq!(decrypt(&e).as_deref(), Some("秘密の値 123"));
        assert_eq!(decrypt("dpapi1:AAAA"), None);
        assert_eq!(decrypt("v10-electron-value"), None);
    }

    fn test_hub() -> std::sync::Arc<Hub> {
        let d = std::env::temp_dir().join(format!("blh-conn-{}", crate::util::random_hex(4)));
        std::fs::create_dir_all(&d).unwrap();
        let (store, _) = crate::store::Store::open(d.join("hub.json"), Some(d.clone())).unwrap();
        let (hub, _rx) = Hub::new(store, Box::new(|_, _| {}));
        hub
    }

    #[test]
    fn secrets_never_leave_except_as_env_of_the_session() {
        if !can_encrypt() {
            return;
        }
        let hub = test_hub();
        let secret = "test-secret-NOT-REAL-123";
        let mut i = Map::new();
        i.insert("name".into(), json!("github"));
        i.insert("type".into(), json!("stdio"));
        i.insert("command".into(), json!("cmd"));
        i.insert("args".into(), json!(["/c", "npx", "-y", "x"]));
        i.insert("secretNames".into(), json!(["GITHUB_TOKEN"]));
        i.insert("secrets".into(), json!({ "GITHUB_TOKEN": secret }));
        let c = hub.conn_upsert(&i).unwrap();
        // 画面に返す形・一覧・保存したデータに、値は出ない（暗号化した形だけ）
        assert!(!c.to_string().contains(secret));
        assert!(!hub.conn_list().to_string().contains(secret));
        assert_eq!(c["secretSet"], json!(["GITHUB_TOKEN"]));
        hub.store.save_now().unwrap();
        assert!(!std::fs::read_to_string(&hub.store.file).unwrap().contains(secret));
        // 起動用：設定ファイルに書く中身には ${変数名} だけ、値は環境変数だけ
        let sid = hub.store.data.lock().sessions.first().map(|s| s.id.clone());
        if let Some(sid) = sid {
            hub.conn_set_session(&sid, &[c["id"].as_str().unwrap().to_string()]).unwrap();
            let b = hub.conn_build(&sid);
            assert!(!Value::Object(b.servers.clone()).to_string().contains(secret));
            assert!(b.env.iter().any(|(_, v)| v == secret));
        }
        // 名前の決まり：Hub 自身の名前は使えない
        let mut bad = i.clone();
        bad.insert("name".into(), json!("buildersloop-hub"));
        assert!(hub.conn_upsert(&bad).is_err());
    }

    #[test]
    fn mcp_never_touches_connections() {
        // 不変条件 8：MCP のツールから、接続の読み取りも変更もさせない
        let src = include_str!("mcp.rs");
        let code: String = src.split("#[cfg(test)]").next().unwrap_or(src).to_string();
        assert!(!code.contains("conn_"), "mcp.rs から接続の関数を呼ばない");
        assert!(!code.contains("mcpSecrets") && !code.contains("mcpConnections"));
    }

    #[test]
    fn catalog_is_valid() {
        let v: Value = serde_json::from_str(CATALOG).unwrap();
        assert_eq!(v.as_array().unwrap().len(), 7);
    }

    #[test]
    fn conn_id_is_normalized_to_hyphenated_uuid() {
        let hub = test_hub();
        let mut i = Map::new();
        i.insert("id".into(), json!("{12345678-1234-1234-1234-123456789ABC}"));
        i.insert("name".into(), json!("sample"));
        i.insert("type".into(), json!("http"));
        i.insert("url".into(), json!("https://example.com/mcp"));
        let c = hub.conn_upsert(&i).unwrap();
        assert_eq!(c["id"], json!("12345678-1234-1234-1234-123456789abc"));
        assert_eq!(hub.conn_list()[0]["id"], json!("12345678-1234-1234-1234-123456789abc"));
    }
}
