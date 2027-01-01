// 組織のルールのファイル：Hub が渡す自己紹介（system prompt）は、サブエージェント（組み込みの Explore・Plan などは、作業フォルダのルールも読まない）と、Hub の外で起動した Claude Code には届かない。
// そこで、事業の作業フォルダの .claude/rules/buildersloop-hub/ に、Hub が 1 つのファイルを書く（Claude Code は .claude/rules/ の中を自動で読むので、CLAUDE.md も ~/.claude も変えない）。
//  - 書く・外すのは、人が画面で押した事業だけ（IPC の settings:orgFile*。MCP には足さない。不変条件 23）。
//  - git に入れない：先に「*」だけの .gitignore を、Hub だけのフォルダに置く（いちばん内側の .gitignore が優先される）。もう git に入っているとき・確かめられないときは、書かない。
//  - 中身の指紋を持ち、起動の前・画面を開いたとき・1 分ごとの見回りで照らす（ルールの文・.gitignore・このフォルダにあるほかのもの）。違えば画面に ⚠ を出す（自動では書き直さない）。
//  - 書き換えられている・リンクや読めない形のときは、起こす前に止める：人には画面で聞き（そのまま起こす・Hub の中身に戻して起こす・やめる）、AI からの起動（連絡で起こすときを含む）は断る。
//  - Hub が書くのも消すのも、このフォルダの 2 つのファイルだけ。ほかのものがあれば、止めて、名前と中身を画面に出す（消すのは人）。
//  - 組織のルールを保存したときは、Hub が書いたままのファイルだけを書き直す。動いているセッションに知らせるのは、人が押したときだけ。
use anyhow::{anyhow, bail, Result};
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use crate::company::{check_handle_in_dir, check_plain_handle, is_link_meta, open_no_follow, remove_verified_file, sha, write_in_dir};
use crate::guard::mark_invisible;
use crate::hub::{org_rules_block, By, Hub, SendOpts};
use crate::store::{Business, Data, OrgFilePass, OrgRuleFile, Session};
use crate::util::{clean_label, now_ms};

/// 書くフォルダ（作業フォルダから）。最後の 1 つは Hub だけのフォルダ
const DIRS: [&str; 3] = [".claude", "rules", "buildersloop-hub"];
const FILE: &str = "hub-org-rules.md";
const IGNORE: &str = ".gitignore";
const IGNORE_TEXT: &str = "*\n";
/// 読むファイルの大きさの上限
const FILE_MAX: u64 = 1024 * 1024;
/// Hub のフォルダにある「ほかのもの」の中身を見せる数の上限（超えたら「そのまま起こす」は出さない）
const EXTRA_SHOWN: usize = 20;
/// 読む git の index の大きさの上限
const INDEX_MAX: u64 = 256 * 1024 * 1024;

/// 「そのまま起こす」が効く時間（見せた中身だけ）
const PASS_MS: i64 = 60_000;

/// 画面に知らせたようす・「そのまま起こす」を押した中身・断った AI の起動（動いているあいだだけ。起動し直したら、また確かめる）
#[derive(Default)]
pub struct Seen {
    told: HashMap<String, &'static str>,
    /// （事業, 中身の指紋）→ 押した時刻
    pass: HashMap<(String, String), i64>,
    /// 事業 → 断ったセッション（id・名前・時刻）
    refused: BTreeMap<String, Vec<(String, String, i64)>>,
}

/// 組織のルールのファイルが違っていて、起こさなかった（画面は、public() の中身でどうするかを聞く）
#[derive(Debug, Clone)]
pub struct OrgFileBlocked {
    business: String,
    name: String,
    why: String,
    /// 見せる中身の指紋（「そのまま起こす」は、この中身だけに効く）。見せられないものがあれば空（「そのまま起こす」は出さない）
    seen: String,
    human: bool,
}
impl OrgFileBlocked {
    pub fn public(&self) -> Value {
        json!({ "business": self.business, "name": self.name, "why": self.why, "seen": self.seen })
    }
}
impl std::fmt::Display for OrgFileBlocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let next = if self.human {
            "まだ起こしていません。「📜 組織のルール」の画面で確かめてから、もう一度起こしてください"
        } else {
            "AI からの起動は断りました。オーナーが Hub の画面（📜 組織のルール）で確かめるまで、待ってください（ファイルを自分で直さない）"
        };
        write!(f, "「{}」の組織のルールのファイルが、Hub が書いたものと違います（{}）。{next}", self.name, self.why)
    }
}
impl std::error::Error for OrgFileBlocked {}

/// ファイルに書かないもの（メールのアドレス・個人のフォルダ・合言葉らしい文字）。見つけた行の番号と種類
fn not_for_file(rules: &str) -> Option<(usize, &'static str)> {
    static MAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)[a-z0-9._%+\-]+@([a-z0-9\-]+(?:\.[a-z0-9\-]+)+)").unwrap());
    static HOME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)(?:[a-z]:[\\/]|(?:^|[\s"'`「（(：=])(?:/mnt/[a-z]|/[a-z])?/)(?:users|home|documents and settings)[\\/][^\\/\s<>%$]"#).unwrap());
    static KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:gh[opsur]_|github_pat_|glpat-|[sr]k_(?:live|test)_|whsec_|npm_|hf_|sk-|xox[a-z]-|xapp-|akia|aiza|eyj)[a-z0-9_\-]{12,}|-----BEGIN |\b[a-f0-9]{48,}\b").unwrap());
    let sample = |d: &str| ["example.com", "example.org", "example.net"].iter().any(|e| d == *e || d.ends_with(&format!(".{e}")));
    rules.lines().enumerate().find_map(|(i, l)| {
        if KEY.is_match(l) {
            Some((i + 1, "合言葉らしい文字"))
        } else if MAIL.captures_iter(l).any(|c| !sample(&c[1].to_lowercase())) {
            Some((i + 1, "メールのアドレス"))
        } else if HOME.is_match(l) {
            Some((i + 1, "個人のフォルダの場所"))
        } else {
            None
        }
    })
}

/// ファイルに書くルールの文：組織のルールと、そのあとに全社の必ず守るルール（RULES.md の、持ち主が確かめた控え。確かめていなければ足さない。crules.rs）
/// 組織のルールのファイルに書く字：組織のルールと、全社のルールの控え。控えに、作業フォルダのファイルへ書けない字があるときは、
/// 組織のルールの分だけ（控えのせいで、組織のルールの直しまで書けなくならないように。わけは rules_file_skip で画面に出す）
fn file_rules(d: &Data) -> String {
    let sec = crate::crules::rules_file_section(d);
    if not_for_file(&sec).is_some() {
        return d.settings.org_rules.clone();
    }
    format!("{}{sec}", d.settings.org_rules)
}

/// 全社のルールの控えを、組織のルールのファイルに書いていないわけ（書いていれば None）
pub(crate) fn rules_file_skip(d: &Data) -> Option<String> {
    let sec = crate::crules::rules_file_section(d);
    not_for_file(&sec).map(|(_, what)| format!("全社のルール（RULES.md の、確かめた控え）に、{what}があるので、作業フォルダの組織のルールのファイルには、組織のルールの分だけを書いています（自己紹介・最初の指示には配っています。RULES.md から外して確かめ直すと、ファイルにも足します）"))
}

/// ファイルの中身
fn file_text(rules: &str) -> String {
    let t = rules.trim();
    format!(
        "# 組織のルール（持ち主が決めたもの。必ず守る）\n\n（このファイルは BuildersLoop Hub が書きました。直すのは、Hub の「📜 組織のルール」の画面で。ここを書き換えても、Hub の組織のルールは変わりません。git に入れない・外に出さない）\n\n{}\n",
        if t.is_empty() { "（いまは、ありません）".to_string() } else { /* 「@名前」の形は、Claude Code がファイルの読み込みと読むので、全角にする */ t.replace('@', "＠") }
    )
}

// ---- git に入っているか（git は起動しない：作業フォルダの git の設定で、別のプログラムが動くのを防ぐ）

/// 確かめられなかった（git に入っているかどうか、分からない）
fn unsure(why: &str) -> anyhow::Error {
    anyhow!("git に入っていないことを確かめられません（{why}）")
}

/// git の index から、入っている名前を読む（版 2・3・4）。読めない形・分かれた index（split index）は Err。戻り値：（名前の並び・まとめられたフォルダの並び〔sparse index〕）
fn index_names(b: &[u8]) -> Result<(Vec<String>, Vec<String>)> {
    // 記録の指紋の長さ（SHA-1 は 20、SHA-256 は 32）は index に書かれていないので、最後まで読み切れるほうを使う
    parse_index(b, 20).or_else(|e| parse_index(b, 32).map_err(|e2| if e2.to_string().contains("split index") { e2 } else { e }))
}
fn parse_index(b: &[u8], oid: usize) -> Result<(Vec<String>, Vec<String>)> {
    let bad = || unsure("index が、知らない形です");
    let u32_at = |i: usize| b.get(i..i + 4).map(|x| u32::from_be_bytes([x[0], x[1], x[2], x[3]]));
    if b.get(..4) != Some(b"DIRC") {
        return Err(bad());
    }
    let (ver, n) = (u32_at(4).ok_or_else(bad)?, u32_at(8).ok_or_else(bad)? as usize);
    if !(2..=4).contains(&ver) {
        return Err(bad());
    }
    let end = b.len().checked_sub(oid).ok_or_else(bad)?;
    let mut i = 12;
    let (mut names, mut dirs) = (Vec::new(), Vec::new());
    let mut prev: Vec<u8> = Vec::new();
    for _ in 0..n {
        let start = i;
        let mode = u32_at(start + 24).ok_or_else(bad)?;
        i = start + 40 + oid;
        let flags = b.get(i..i + 2).map(|x| u16::from_be_bytes([x[0], x[1]])).ok_or_else(bad)?;
        i += 2;
        if flags & 0x4000 != 0 {
            if ver < 3 {
                return Err(bad());
            }
            i += 2;
        }
        let mut name = Vec::new();
        if ver == 4 {
            // 前の名前の後ろを削る長さ ＋ 足す文字
            let mut c = *b.get(i).ok_or_else(bad)?;
            i += 1;
            let mut cut = (c & 127) as usize;
            while c & 128 != 0 {
                c = *b.get(i).ok_or_else(bad)?;
                i += 1;
                cut = (cut + 1).checked_mul(128).ok_or_else(bad)? + (c & 127) as usize;
            }
            name.extend_from_slice(&prev[..prev.len().checked_sub(cut).ok_or_else(bad)?]);
        }
        let z = b.get(i..end).and_then(|x| x.iter().position(|c| *c == 0)).ok_or_else(bad)?;
        name.extend_from_slice(&b[i..i + z]);
        i = if ver == 4 { i + z + 1 } else { start + ((i + z - start + 8) & !7) };
        let len = (flags & 0x0fff) as usize;
        if name.is_empty() || i > end || (len < 0x0fff && len != name.len()) {
            return Err(bad());
        }
        let s = String::from_utf8_lossy(&name).to_string();
        if mode == 0o040000 {
            dirs.push(s);
        } else {
            names.push(s);
        }
        prev = name;
    }
    // 後ろの付けたし：分かれた index（link）は、ここに全部は無い。知らない必須の付けたし（小文字で始まる）も読めない
    while i < end {
        let (sig, len) = (b.get(i..i + 4).ok_or_else(bad)?, u32_at(i + 4).ok_or_else(bad)? as usize);
        if sig == b"link" {
            return Err(unsure("index が分かれています〔split index〕"));
        }
        if sig[0].is_ascii_lowercase() && sig != b"sdir" {
            return Err(bad());
        }
        i = i.checked_add(8 + len).ok_or_else(bad)?;
    }
    if i != end {
        return Err(bad());
    }
    Ok((names, dirs))
}

/// index に入っている名前（リポジトリの根・名前の並び・まとめられたフォルダの並び）
type GitNames = (PathBuf, Vec<String>, Vec<String>);

/// フォルダ（start。実際の場所）から上へ見て、いちばん近い .git の index を読む。git の中でない・まだ何も入れていないリポジトリなら None。確かめられなければ Err
fn git_names(start: &Path) -> Result<Option<GitNames>> {
    for root in start.ancestors() {
        let g = root.join(".git");
        let meta = match std::fs::symlink_metadata(&g) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(unsure(".git を読めません")),
        };
        if is_link_meta(&meta) {
            return Err(unsure(".git がリンクです"));
        }
        let dir = if meta.is_dir() {
            g
        } else {
            // worktree・サブモジュール：「gitdir: 場所」の 1 行
            let t = if meta.len() <= 4096 { std::fs::read_to_string(&g).ok() } else { None };
            let p = t.as_deref().and_then(|t| t.trim().strip_prefix("gitdir:").map(|p| p.trim().to_string())).filter(|p| !p.is_empty()).ok_or_else(|| unsure(".git を読めません"))?;
            if Hub::is_unc_or_device(&p) {
                return Err(unsure(".git が、ネットワークの場所を指しています"));
            }
            let to = root.join(p);
            match std::fs::symlink_metadata(&to) {
                Ok(m) if is_link_meta(&m) => return Err(unsure(".git の指す先がリンクです")),
                Ok(m) if m.is_dir() => to,
                _ => return Err(unsure(".git の指す先がありません")),
            }
        };
        let idx = dir.join("index");
        let m = match std::fs::symlink_metadata(&idx) {
            Ok(m) if is_link_meta(&m) || !m.is_file() => return Err(unsure("index がリンクです")),
            Ok(m) => m,
            // まだ何も入れていないリポジトリ（index が無い）。指す先そのものが無いときは、確かめられない
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && dir.join("HEAD").is_file() => return Ok(None),
            Err(_) => return Err(unsure("index を読めません")),
        };
        if m.len() > INDEX_MAX {
            return Err(unsure("index が大きすぎます"));
        }
        let b = std::fs::read(&idx).map_err(|_| unsure("index を読めません"))?;
        let (names, dirs) = index_names(&b)?;
        return Ok(Some((root.to_path_buf(), names, dirs)));
    }
    Ok(None)
}
/// リポジトリの根からの場所（区切りは /。小文字）
fn git_rel(root: &Path, p: &Path) -> Result<String> {
    Ok(p.strip_prefix(root).map_err(|_| unsure("場所が分かりません"))?.to_string_lossy().replace('\\', "/").to_lowercase())
}
const SPARSE: &str = "index で、フォルダごとまとめられています〔sparse index〕";

/// 作業フォルダ（cwd）の Hub のファイルが、git に入っているか。git の中でなければ false。確かめられなければ Err
/// 作業フォルダはリンクをたどった実際の場所で見て、いちばん近い .git（上のリポジトリの中のフォルダなら、その上の .git）の index と、そこからの場所でくらべる
fn in_git(cwd: &Path) -> Result<bool> {
    let cwd = PathBuf::from(Hub::real(&cwd.to_string_lossy()));
    let dir = DIRS.iter().fold(cwd, |p, d| p.join(d));
    let Some((root, names, dirs)) = git_names(&dir)? else { return Ok(false) };
    let rel = git_rel(&root, &dir.join(FILE))?;
    if names.iter().any(|n| n.to_lowercase() == rel) {
        return Ok(true);
    }
    if dirs.iter().any(|d| rel.starts_with(&d.to_lowercase())) {
        return Err(unsure(SPARSE));
    }
    Ok(false)
}

/// フォルダ（dir）の中のものが 1 つでも git に入っているか（company/ のタスクの一覧の名前を変える前に見る）。見方は in_git と同じ。確かめられなければ Err
pub(crate) fn dir_in_git(dir: &Path) -> Result<bool> {
    let dir = PathBuf::from(Hub::real(&dir.to_string_lossy()));
    let Some((root, names, dirs)) = git_names(&dir)? else { return Ok(false) };
    let rel = git_rel(&root, &dir)?;
    // そのフォルダ自身がリポジトリの根なら、入っているものは、どれも中のもの
    let head = if rel.is_empty() { String::new() } else { format!("{rel}/") };
    if names.iter().chain(&dirs).any(|n| n.to_lowercase().starts_with(&head)) {
        return Ok(true);
    }
    if dirs.iter().any(|d| head.starts_with(&d.to_lowercase())) {
        return Err(unsure(SPARSE));
    }
    Ok(false)
}

// ---- 書く・外す

/// 1 つの事業のファイルのようす
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// 置いていない
    None,
    /// いまの組織のルールと同じ
    Ok,
    /// Hub が書いたままだが、いまの組織のルールと違う
    Old,
    /// Hub が書いたものと違う（ルールの文・.gitignore が書き換えられた・Hub が書いていないものがある）
    Changed,
    /// 書いたのに、無くなっている
    Missing,
    /// git に入っている
    Tracked,
    /// 作業フォルダを変えた（前の場所に残っている）
    Moved,
    /// git に入っていないことを、確かめられない
    Unsure,
    /// リンクになっている・読めない
    Error,
}
impl State {
    fn key(self) -> &'static str {
        match self {
            State::None => "none",
            State::Ok => "ok",
            State::Old => "old",
            State::Changed => "changed",
            State::Missing => "missing",
            State::Tracked => "tracked",
            State::Moved => "moved",
            State::Unsure => "unsure",
            State::Error => "error",
        }
    }
    /// 起こす前に止めるもの（ほかは ⚠ を出すだけ）
    fn blocks(self) -> bool {
        matches!(self, State::Changed | State::Error)
    }
    /// 画面に ⚠ を出すもの
    fn warn(self) -> bool {
        !matches!(self, State::None | State::Ok)
    }
    fn label(self) -> &'static str {
        match self {
            State::None => "置いていません",
            State::Ok => "置いてあります（いまの組織のルールと同じ）",
            State::Old => "古い中身です（いまの組織のルールと違います）。「Hub の中身に戻す」で、いまの中身になります",
            State::Changed => "Hub は、自動では直しません。中身を見て、「Hub の中身に戻す」か「外す」を押してください",
            State::Missing => "Hub が書いたファイルが、無くなっています。「Hub の中身に戻す」か「外す」を押してください",
            State::Tracked => "git に入っています。外に出ないように、git から外してください（git rm --cached）",
            State::Moved => "作業フォルダが変わりました。前のフォルダに残っています。「Hub の中身に戻す」で、いまのフォルダに移します（前のフォルダに、Hub が書いていないものがあれば、移しません）",
            State::Unsure => "git に入っていないことを、いまは確かめられません",
            State::Error => "リンクになっているか、読めません",
        }
    }
}

/// 画面に出す文（違いのわけは先に、読めないわけは後ろに）
fn label_of(st: State, why: &str) -> String {
    match st {
        _ if why.is_empty() => st.label().to_string(),
        State::Changed => format!("{why}。{}", st.label()),
        _ => format!("{}：{why}", st.label()),
    }
}

/// フォルダを上から順に確かめて、ファイルの場所を返す（リンクなら断る。make なら作る）
fn rules_dir(cwd: &Path, make: bool) -> Result<PathBuf> {
    let mut cur = cwd.to_path_buf();
    for d in DIRS {
        cur.push(d);
        match std::fs::symlink_metadata(&cur) {
            Ok(m) if is_link_meta(&m) || !m.is_dir() => bail!("{} が、リンク（ジャンクション）かファイルになっています。読み書きしません（自分で作ったものでなければ、それを消してから、もう一度）", cur.display()),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if make {
                    std::fs::create_dir(&cur)?;
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(cur)
}
/// Hub が書いた中身か（記録の指紋は、文字の sha）
fn is_hash_of(b: &[u8], hash: &str) -> bool {
    std::str::from_utf8(b).is_ok_and(|t| sha(t) == hash)
}
/// Hub のフォルダの、実際の場所（作業フォルダはリンクをたどり、その下はリンクなし）
fn dir_key(cwd: &str) -> String {
    let sep = std::path::MAIN_SEPARATOR;
    DIRS.iter().fold(Hub::key(cwd), |k, d| format!("{k}{sep}{d}"))
}
/// 読み書きの決まり（リンク・ハードリンク・フォルダの外を断る）は company/ と同じ関数を使う。文の中の名前だけ、こちらに合わせる
fn here(e: anyhow::Error) -> anyhow::Error {
    // ほかのプログラムが開いている（ERROR_SHARING_VIOLATION・ERROR_LOCK_VIOLATION）
    let busy = cfg!(windows) && e.chain().any(|c| c.downcast_ref::<std::io::Error>().is_some_and(|x| matches!(x.raw_os_error(), Some(32 | 33))));
    let how = if busy { "開いているプログラムを閉じてから、もう一度押してください" } else { "自分で作ったものでなければ、それを消してから、もう一度" };
    anyhow!("{}（{how}）", e.to_string().replace("company/ の ", "").replace("company/", "Hub のフォルダ"))
}
/// ファイルの中身（無ければ None。リンク・フォルダ・大きすぎるものは Err）
fn read_bytes(dir: &Path, key: &str, name: &str) -> Result<Option<Vec<u8>>> {
    let p = dir.join(name);
    match std::fs::symlink_metadata(&p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(m) if is_link_meta(&m) || !m.is_file() => bail!("{} が、リンクかフォルダになっています。読み書きしません（自分で作ったものでなければ、それを消してから、もう一度）", p.display()),
        Ok(_) => {}
    }
    let f = open_no_follow(std::fs::OpenOptions::new().read(true)).open(&p)?;
    let size = check_plain_handle(&p, &f).map_err(here)?;
    check_handle_in_dir(&f, key, name).map_err(here)?;
    let big = || anyhow!("{} が大きすぎます（自分で作ったものでなければ、それを消してから、もう一度）", p.display());
    if size > FILE_MAX {
        return Err(big());
    }
    let mut b = Vec::new();
    f.take(FILE_MAX + 1).read_to_end(&mut b)?;
    if b.len() as u64 > FILE_MAX {
        return Err(big());
    }
    Ok(Some(b))
}
/// 同じく、文字として（UTF-8 でなければ Err。人に見せる中身と、指紋を取る中身を、同じにするため）
fn read_own(dir: &Path, key: &str, name: &str) -> Result<Option<String>> {
    read_bytes(dir, key, name)?.map(|b| String::from_utf8(b).map_err(|_| anyhow!("{name} が、文字として読めません"))).transpose()
}

/// Hub のフォルダの中の、Hub が書いていないもの（Claude Code は、このフォルダの下の .md も読む）
struct Extra {
    /// 1 つの名前（人の画面だけに出す。AI に返す文・記録には入れない）
    name: String,
    /// 見せる中身。見せられないときは Err（わけ）
    text: std::result::Result<String, String>,
}
/// 名前を並べる数の上限
const EXTRA_MAX: usize = 200;
fn extras(dir: &Path, key: &str) -> Result<Vec<Extra>> {
    let list = match std::fs::read_dir(dir) {
        Ok(l) => l,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.into()),
    };
    let mut names: Vec<std::ffi::OsString> = Vec::new();
    for e in list {
        let n = e?.file_name();
        // 大文字・小文字だけ違う名前も、Hub が書いたものではない
        if n != FILE && n != IGNORE {
            names.push(n);
        }
        if names.len() > EXTRA_MAX {
            bail!("{} に、Hub が書いていないものが {EXTRA_MAX} 個より多くあります。中を見て、自分で消してから、もう一度", dir.display());
        }
    }
    names.sort();
    Ok(names
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let name = n.to_string_lossy().to_string();
            let m = std::fs::symlink_metadata(dir.join(n));
            let text = match &m {
                Ok(m) if is_link_meta(m) => Err("リンクです".to_string()),
                Ok(m) if m.is_dir() => Err("フォルダです".into()),
                Ok(_) if i >= EXTRA_SHOWN => Err("数が多いので、中身は出しません".into()),
                Ok(_) if n.to_str().is_some() => read_own(dir, key, &name).map_err(|e| e.to_string()).and_then(|t| t.ok_or_else(|| "読めません".into())),
                _ => Err("読めません".into()),
            };
            Extra { name, text }
        })
        .collect())
}

/// Hub が書いたものとの違い
struct Diff {
    /// ルールの文（無ければ None）と、それが Hub が書いたものと同じか
    text: Option<String>,
    same: bool,
    /// .gitignore（無ければ None）
    ignore: Option<String>,
    extras: Vec<Extra>,
}
impl Diff {
    /// 何が違うか（AI に返す文・記録にも出すので、ほかのものの名前は入れない）
    fn why(&self) -> String {
        let mut w: Vec<String> = Vec::new();
        if self.text.is_none() {
            w.push("ルールのファイルが無くなっています".into());
        } else if !self.same {
            w.push("書き換えられています".into());
        }
        if !self.extras.is_empty() {
            w.push(format!("Hub が書いていないものが {} つあります", self.extras.len()));
        }
        if self.text.is_some() && self.ignore.as_deref() != Some(IGNORE_TEXT) {
            w.push(format!(".gitignore が{}", if self.ignore.is_none() { "無くなっています" } else { "書き換えられています" }));
        }
        w.join("・")
    }
}
/// Hub のフォルダのようす（git は見ない。起こす前の確かめと、1 分ごとの見回りに使う）
enum Body {
    /// Hub が書いたまま（ルールの文）
    Same(String),
    /// ルールのファイルが無い（ほかのものも無い）
    Missing,
    /// 違いがある
    Changed(Diff),
    /// リンク・読めない（理由）。中身は見せられない
    Bad(String),
}
impl Body {
    /// 起こす前に止めるときの、わけ。止めないものは None
    fn why(&self) -> Option<String> {
        match self {
            Body::Same(_) | Body::Missing => None,
            Body::Changed(d) => Some(d.why()),
            Body::Bad(w) => Some(w.clone()),
        }
    }
    /// 見せる中身の指紋（ルールの文・.gitignore・ほかのものの名前と中身）。中身をすべて見せられるときだけ（無ければ「そのまま起こす」は無い）
    fn seen(&self) -> Option<String> {
        let Body::Changed(d) = self else { return None };
        let ex: Option<Vec<(&str, &str)>> = d.extras.iter().map(|x| x.text.as_ref().ok().map(|t| (x.name.as_str(), t.as_str()))).collect();
        Some(sha(&json!([d.text, d.ignore, ex?]).to_string()))
    }
}
/// 人の起動か（画面の操作・人が押したプロファイルとセットアップ担当）。agent_start：新しく作るときの「AI が起こした」の印（動いていないものを起こすときは None）。
/// ほかは、AI の起動とみなす（AI の道具・AI のプロファイル・連絡で起こすとき）
pub(crate) fn started_by_human(by: By, agent_start: Option<bool>) -> bool {
    match by {
        By::Human => agent_start != Some(true),
        By::Agent => false,
        By::Profile | By::System => agent_start == Some(false),
    }
}

impl Hub {
    fn org_file_body(&self, id: &str, rec: &OrgRuleFile) -> Body {
        // Hub が書いている途中を見ない。書き終わったあとの指紋と照らす
        let _g = self.org_file_lock.lock();
        let rec = &self.store.data.lock().org_rule_files.get(id).cloned().unwrap_or_else(|| rec.clone());
        let r = (|| -> Result<Body> {
            self.assert_safe_folder(&rec.dir)?;
            let (dir, key) = (rules_dir(Path::new(&rec.dir), false)?, dir_key(&rec.dir));
            let d = Diff { text: read_own(&dir, &key, FILE)?, same: false, ignore: read_own(&dir, &key, IGNORE)?, extras: extras(&dir, &key)? };
            let same = d.text.as_ref().is_some_and(|t| sha(t) == rec.hash);
            Ok(match d {
                Diff { text: None, extras, .. } if extras.is_empty() => Body::Missing,
                Diff { text: Some(t), ref ignore, ref extras, .. } if same && extras.is_empty() && ignore.as_deref() == Some(IGNORE_TEXT) => Body::Same(t),
                d => Body::Changed(Diff { same, ..d }),
            })
        })();
        r.unwrap_or_else(|e| Body::Bad(e.to_string()))
    }
    fn org_file_state(&self, b: &Business, rec: Option<&OrgRuleFile>, rules: &str) -> (State, String) {
        let Some(rec) = rec else { return (State::None, String::new()) };
        let t = match self.org_file_body(&b.id, rec) {
            Body::Bad(why) => return (State::Error, why),
            Body::Changed(d) => return (State::Changed, d.why()),
            Body::Missing => return (State::Missing, String::new()),
            Body::Same(t) => t,
        };
        match in_git(Path::new(&rec.dir)) {
            Ok(true) => return (State::Tracked, String::new()),
            Err(e) => return (State::Unsure, e.to_string()),
            Ok(false) => {}
        }
        let st = if Hub::key(&rec.dir) != Hub::key(&b.cwd) {
            State::Moved
        } else if t != file_text(rules) {
            State::Old
        } else {
            State::Ok
        };
        (st, String::new())
    }

    /// 事業ごとのようす（画面に出す。片付けた事業は、置いたままのものだけ）。⚠ のある事業は、左のボタンの印にも使う
    pub fn org_files(&self) -> Value {
        let (list, recs, rules) = {
            let d = self.store.data.lock();
            (d.businesses.clone(), d.org_rule_files.clone(), file_rules(&d))
        };
        let mut warn = 0;
        let items: Vec<Value> = list
            .iter()
            .filter(|b| !b.archived || recs.contains_key(&b.id))
            .map(|b| {
                let rec = recs.get(&b.id);
                let (st, why) = self.org_file_state(b, rec, &rules);
                warn += usize::from(st.warn());
                let refused: Vec<Value> = {
                    let mut seen = self.org_files_seen.lock();
                    if !st.blocks() {
                        seen.refused.remove(&b.id);
                    }
                    seen.refused.get(&b.id).into_iter().flatten().map(|(id, name, at)| json!({ "id": id, "name": name, "at": at })).collect()
                };
                let dir = rec.map(|r| r.dir.clone()).unwrap_or_else(|| b.cwd.clone());
                let file = if dir.is_empty() { String::new() } else { DIRS.iter().fold(PathBuf::from(dir), |p, d| p.join(d)).join(FILE).to_string_lossy().to_string() };
                json!({ "id": b.id, "name": clean_label(&b.name, 60), "archived": b.archived, "state": st.key(), "warn": st.warn(), "label": label_of(st, &why), "file": file, "blocks": st.blocks(), "refused": refused, "at": rec.map(|r| r.at).unwrap_or(0), "passes": rec.map(|r| r.passes.iter().map(|p| json!({ "at": p.at, "seen": cut_seen(&p.seen) })).collect::<Vec<_>>()).unwrap_or_default() })
            })
            .collect();
        let skip = rules_file_skip(&self.store.data.lock());
        json!({ "items": items, "warn": warn, "running": self.org_rules_targets().len(), "rulesSkip": skip })
    }

    /// 置く・置き直す（人が画面で押した事業だけ）
    pub fn org_file_place(&self, id: &str, by: By) -> Result<Value> {
        if by != By::Human {
            bail!("組織のルールのファイルを置くのは、人が画面で行います");
        }
        let (b, rec, rules) = {
            let d = self.store.data.lock();
            let b = d.businesses.iter().find(|b| b.id == id).cloned().ok_or_else(|| anyhow!("その事業がありません"))?;
            (b, d.org_rule_files.get(id).cloned(), file_rules(&d))
        };
        if b.archived {
            bail!("片付けた事業には、置けません");
        }
        if rules.trim().is_empty() && rec.is_none() {
            bail!("組織のルールが空です。先に、ルールを書いて保存してください");
        }
        if b.cwd.trim().is_empty() || !Path::new(&b.cwd).is_dir() {
            bail!("事業の作業フォルダが見つかりません");
        }
        // 初めて置く場所：Hub が書いていないものがあれば、書く前に断る（作業フォルダの検査は、書くときにもする）
        let again = rec.as_ref().is_some_and(|r| Hub::key(&r.dir) == Hub::key(&b.cwd));
        if !again {
            self.assert_safe_folder(&b.cwd)?;
            self.org_file_only_ours(&b.cwd, "")?;
        }
        // 作業フォルダを変えた事業：前の場所の 2 つを外せるときだけ移す。外せないときは、新しい場所にも書かず、記録は前の場所のまま（⚠・止め・見回りを続ける）
        let moved = rec.as_ref().filter(|_| !again);
        if let Some(r) = moved {
            self.org_file_removable(r).map_err(|e| anyhow!("前の作業フォルダのものを外せないので、移していません（いまの作業フォルダにも、書いていません）：{e}"))?;
        }
        self.org_file_write(&b, rec.as_ref(), &rules)?;
        if let Some(r) = moved {
            if let Err(e) = self.org_file_delete(&b.id, r) {
                return Err(self.org_file_unmove(&b, r, e));
            }
        }
        self.audit("人", "org-rules", &format!("「{}」の作業フォルダに、組織のルールのファイルを置きました", clean_label(&b.name, 60)));
        if again {
            // 戻すとき：Hub の 2 つのファイルは書き直した。ほかのものが残っていれば、まだ止めたまま
            self.org_file_only_ours(&b.cwd, "Hub のファイルは書き直しました。ただ、")?;
        }
        Ok(self.org_files())
    }
    /// 移すとき、確かめたあとに前の場所を外せなくなった（ほかのプログラムが開いているなど）：いま書いた 2 つも外して、押す前の形に戻す。
    /// それも外せないときは、記録はいまの場所のまま（見張るのは、事業がふだん使う場所）にして、前の場所に残っていることを知らせる
    fn org_file_unmove(&self, b: &Business, old: &OrgRuleFile, e: anyhow::Error) -> anyhow::Error {
        let new = self.store.data.lock().org_rule_files.get(&b.id).cloned();
        if new.map_or(Ok(()), |n| self.org_file_delete(&b.id, &n)).is_ok() {
            self.store.data.lock().org_rule_files.insert(b.id.clone(), old.clone());
            self.store.save();
            return anyhow!("前の作業フォルダのものを外せなかったので、移していません：{e}");
        }
        let dir = DIRS.iter().fold(PathBuf::from(&old.dir), |p, d| p.join(d));
        self.notice(&format!("⚠ 「{}」の前の作業フォルダに、組織のルールのファイルが残っています。中を見て、自分で消してください（Hub が見張るのは、いまの作業フォルダです）：{}", clean_label(&b.name, 60), dir.display()));
        anyhow!("いまの作業フォルダに移しましたが、前の作業フォルダのものを外せませんでした。中を見て、自分で消してください：{e}")
    }
    fn org_file_write(&self, b: &Business, rec: Option<&OrgRuleFile>, rules: &str) -> Result<()> {
        let _g = self.org_file_lock.lock();
        self.assert_safe_folder(&b.cwd)?;
        if let Some((n, what)) = not_for_file(rules) {
            let org_lines = self.store.data.lock().settings.org_rules.lines().count();
            if n <= org_lines {
                bail!("組織のルールの {n} 行目に、{what}があります。作業フォルダのファイルには書きません（ルールの文から外してから、もう一度）");
            }
            bail!("全社のルール（RULES.md の、確かめた控え）に、{what}があります。作業フォルダのファイルには書きません（RULES.md から外して確かめ直してから、もう一度）");
        }
        let cwd = Path::new(&b.cwd);
        let f = DIRS.iter().fold(cwd.to_path_buf(), |p, d| p.join(d)).join(FILE);
        // git に入っていないことを、先に確かめる（フォルダも作らない）
        rules_dir(cwd, false)?;
        if in_git(cwd).map_err(|e| anyhow!("{e}。組織のルールが外に出ないように、書きません"))? {
            bail!("{} は、もう git に入っています。組織のルールが外に出ないように、書きません（先に git から外してください：git rm --cached）", f.display());
        }
        let (dir, key) = (rules_dir(cwd, true)?, dir_key(&b.cwd));
        if Hub::key(&dir.to_string_lossy()) != key {
            bail!("書く場所が、事業の作業フォルダの外を指しています。書きません");
        }
        // git に入らないようにしてから書く（どちらも、一時ファイルからの置き換え）
        if read_bytes(&dir, &key, IGNORE)?.as_deref() != Some(IGNORE_TEXT.as_bytes()) {
            write_in_dir(&dir, &key, IGNORE, IGNORE_TEXT).map_err(here)?;
        }
        let text = file_text(rules);
        if let Some(old) = read_bytes(&dir, &key, FILE)? {
            if old != text.as_bytes() && !rec.is_some_and(|r| is_hash_of(&old, &r.hash)) {
                self.org_file_backup(&b.id, &old)?;
            }
        }
        write_in_dir(&dir, &key, FILE, &text).map_err(here)?;
        self.store.data.lock().org_rule_files.insert(b.id.clone(), OrgRuleFile { hash: sha(&text), at: now_ms(), dir: b.cwd.clone(), passes: rec.map(|r| r.passes.clone()).unwrap_or_default() });
        self.store.save();
        Ok(())
    }
    /// Hub が書いたものと違う中身は、上書き・削除の前に控えを取る
    fn org_file_backup(&self, id: &str, old: &[u8]) -> Result<()> {
        std::fs::write(self.backup_dir().join(format!("{id}__org-rules-{}.md", crate::store::stamp())), old)?;
        Ok(())
    }
    /// Hub のフォルダに、Hub が書いていないものが残っていれば Err（Hub は消さない。名前と場所を出して、人に見てもらう）
    fn org_file_only_ours(&self, cwd: &str, head: &str) -> Result<()> {
        let dir = rules_dir(Path::new(cwd), false)?;
        let list = extras(&dir, &dir_key(cwd))?;
        if list.is_empty() {
            return Ok(());
        }
        let names: String = list.iter().take(5).map(|x| format!("「{}」", clean_label(&x.name, 60))).collect();
        let more = if list.len() > 5 { format!(" ほか {} つ", list.len() - 5) } else { String::new() };
        bail!("{head}{} に、Hub が書いていないものがあります：{names}{more}。Hub は消しません。中を見て、自分で消すか、ほかの場所へ移してから、もう一度", dir.display())
    }
    /// 外す（人が画面で押した事業だけ）。消すのは、Hub が書いた 2 つのファイルと、空になった Hub のフォルダだけ。Hub が書いていないものがあれば、断る（除かれたまま、見えない所に残さない）
    pub fn org_file_remove(&self, id: &str, by: By) -> Result<Value> {
        if by != By::Human {
            bail!("組織のルールのファイルを外すのは、人が画面で行います");
        }
        let rec = self.store.data.lock().org_rule_files.get(id).cloned().ok_or_else(|| anyhow!("この事業には、置いていません"))?;
        self.org_file_delete(id, &rec)?;
        self.store.data.lock().org_rule_files.remove(id);
        self.store.save();
        self.audit("人", "org-rules", &format!("事業（{id}）の作業フォルダから、組織のルールのファイルを外しました"));
        Ok(self.org_files())
    }
    /// 置いた場所の 2 つのファイルを、外せるか（作業フォルダの検査・リンク・ほかのもの・読めるか）。外せるなら、Hub のフォルダ・場所の鍵・2 つの中身。フォルダごと無いときは None
    #[allow(clippy::type_complexity)]
    fn org_file_removable(&self, rec: &OrgRuleFile) -> Result<Option<(PathBuf, String, Option<Vec<u8>>, bool)>> {
        if !Path::new(&rec.dir).is_dir() {
            return Ok(None);
        }
        self.assert_safe_folder(&rec.dir)?;
        let (dir, key) = (rules_dir(Path::new(&rec.dir), false)?, dir_key(&rec.dir));
        self.org_file_only_ours(&rec.dir, "")?;
        let (file, ignore) = (read_bytes(&dir, &key, FILE)?, read_bytes(&dir, &key, IGNORE)?.is_some());
        Ok(Some((dir, key, file, ignore)))
    }
    fn org_file_delete(&self, id: &str, rec: &OrgRuleFile) -> Result<()> {
        let _g = self.org_file_lock.lock();
        let Some((dir, key, file, ignore)) = self.org_file_removable(rec)? else { return Ok(()) };
        if let Some(t) = file {
            if !is_hash_of(&t, &rec.hash) {
                self.org_file_backup(id, &t)?;
            }
            remove_verified_file(&dir.join(FILE), &key, FILE).map_err(here)?;
        }
        if ignore {
            remove_verified_file(&dir.join(IGNORE), &key, IGNORE).map_err(here)?;
        }
        let _ = std::fs::remove_dir(&dir);
        Ok(())
    }

    /// 組織のルールを保存したあと：Hub が書いたままのファイルだけを書き直す（書き換えられたものは、そのまま ⚠）
    pub(crate) fn org_files_refresh(&self) {
        let (list, recs, rules) = {
            let d = self.store.data.lock();
            (d.businesses.clone(), d.org_rule_files.clone(), file_rules(&d))
        };
        for (id, rec) in &recs {
            let Some(b) = list.iter().find(|b| b.id == *id) else { continue };
            if self.org_file_state(b, Some(rec), &rules).0 == State::Old {
                if let Err(e) = self.org_file_write(b, Some(rec), &rules) {
                    self.notice(&format!("「{}」の、組織のルールのファイルを書き直せませんでした：{e}", clean_label(&b.name, 60)));
                }
            }
        }
    }

    /// 起こす前の確かめ：作業フォルダが、Hub がファイルを置いたフォルダの中のときだけ見る。
    /// Hub が書いたものと違えば（書き換え・ほかのもの・.gitignore・リンクや読めない形）、起こさない。人には、画面で聞く（「そのまま起こす」は、中身をすべて見せられるときだけ。見せた中身だけに 1 分だけ効く）。AI からの起動は断り、どのセッションかを画面に残す
    pub(crate) fn org_file_gate(&self, id: &str, name: &str, cwd: &str, human: bool) -> Result<()> {
        let recs: Vec<(String, OrgRuleFile)> = self.store.data.lock().org_rule_files.iter().map(|(k, r)| (k.clone(), r.clone())).collect();
        if recs.is_empty() || cwd.is_empty() {
            return Ok(());
        }
        let here = Hub::key(cwd);
        let mut mild: Vec<String> = Vec::new();
        for (biz, rec) in recs {
            let k = Hub::key(&rec.dir);
            if here != k && !here.starts_with(&format!("{k}\\")) {
                continue;
            }
            let body = self.org_file_body(&biz, &rec);
            let Some(why) = body.why() else {
                mild.push(biz);
                continue;
            };
            let seen = body.seen().unwrap_or_default();
            if human && !seen.is_empty() && self.org_files_seen.lock().pass.get(&(biz.clone(), seen.clone())).is_some_and(|at| (0..PASS_MS).contains(&(now_ms() - at))) {
                continue;
            }
            let b_name = self.store.data.lock().businesses.iter().find(|b| b.id == biz).map(|b| clean_label(&b.name, 60)).unwrap_or_else(|| biz.clone());
            let e = OrgFileBlocked { business: biz.clone(), name: b_name.clone(), why, seen, human };
            if !human {
                let n = clean_label(name, 80);
                let new = {
                    let mut g = self.org_files_seen.lock();
                    g.told.insert(biz.clone(), if matches!(body, Body::Bad(_)) { State::Error } else { State::Changed }.key());
                    let l = g.refused.entry(biz).or_default();
                    let new = !l.iter().any(|x| x.0 == id);
                    l.retain(|x| x.0 != id);
                    l.push((id.to_string(), n.clone(), now_ms()));
                    let over = l.len().saturating_sub(10);
                    l.drain(..over);
                    new
                };
                self.audit("Hub", "org-rules", &format!("AI からの「{n}」の起動を断りました：{e}"));
                if new {
                    self.notice(&format!("⚠ 「{b_name}」の組織のルールのファイルが、Hub が書いたものと違うので、AI からの「{n}」の起動を断りました（📜 組織のルール の画面で、確かめてください）"));
                }
                self.emit_raw("ui:orgFiles", json!([self.org_files()]));
            }
            return Err(anyhow::Error::new(e));
        }
        for biz in mild {
            self.org_file_check(&biz);
        }
        Ok(())
    }

    /// 違いを、画面で見る（いまのルールの文・Hub の中身・.gitignore・Hub が書いていないもの・見せた中身の指紋）。見えない文字は、印にして見せる
    pub fn org_file_show(&self, id: &str) -> Result<Value> {
        let (rec, rules) = {
            let d = self.store.data.lock();
            (d.org_rule_files.get(id).cloned().ok_or_else(|| anyhow!("この事業には、置いていません"))?, file_rules(&d))
        };
        let body = self.org_file_body(id, &rec);
        let seen = body.seen().unwrap_or_default();
        let blocks = body.why().is_some();
        let v = |t: &str| mark_invisible(t);
        let (now, missing, why, ignore, list) = match &body {
            Body::Same(t) => (v(t), false, String::new(), Value::Null, vec![]),
            Body::Missing => (String::new(), true, String::new(), Value::Null, vec![]),
            Body::Bad(w) => (String::new(), false, w.clone(), Value::Null, vec![]),
            Body::Changed(d) => (
                v(d.text.as_deref().unwrap_or_default()),
                d.text.is_none(),
                String::new(),
                if d.ignore.as_deref() == Some(IGNORE_TEXT) { Value::Null } else { json!(d.ignore.as_deref().map(v).unwrap_or_default()) },
                d.extras.iter().map(|x| json!({ "name": v(&x.name), "text": x.text.as_ref().ok().map(|t| v(t)), "why": x.text.as_ref().err() })).collect(),
            ),
        };
        let dir = DIRS.iter().fold(PathBuf::from(&rec.dir), |p, d| p.join(d)).to_string_lossy().to_string();
        Ok(json!({ "dir": dir, "now": now, "missing": missing, "hub": v(&file_text(&rules)), "why": why, "ignore": ignore, "extras": list, "blocks": blocks, "pass": !seen.is_empty(), "seen": seen }))
    }
    /// 「そのまま起こす」（人が画面で、いまの中身を見て押したときだけ）。見せた中身に、1 分だけ効く。時刻・事業・中身の指紋を残す
    pub fn org_file_allow(&self, id: &str, seen: &str, by: By) -> Result<Value> {
        if by != By::Human {
            bail!("違う中身のまま起こすかは、人が画面で決めます");
        }
        let rec = self.store.data.lock().org_rule_files.get(id).cloned().ok_or_else(|| anyhow!("この事業には、置いていません"))?;
        let body = self.org_file_body(id, &rec);
        if body.why().is_none() {
            return Ok(json!(true));
        }
        let Some(now) = body.seen() else { bail!("中身を見せられないものがあるので、そのままは起こせません。それを消してから、「Hub の中身に戻して起こす」を押してください") };
        if seen.is_empty() || now != seen {
            bail!("見ているあいだに、中身がまた変わりました。もう一度、確かめてください");
        }
        let at = now_ms();
        {
            let mut g = self.org_files_seen.lock();
            g.pass.retain(|_, t| at - *t < PASS_MS);
            g.pass.insert((id.to_string(), now.clone()), at);
        }
        if let Some(r) = self.store.data.lock().org_rule_files.get_mut(id) {
            r.passes.push(OrgFilePass { at, seen: now.clone() });
            let over = r.passes.len().saturating_sub(20);
            r.passes.drain(..over);
        }
        self.store.save();
        self.audit("人", "org-rules", &format!("「そのまま起こす」：事業 {id} の組織のルールのファイルは、Hub が書いたものと違います（中身の指紋 {}）", cut_seen(&now)));
        Ok(json!(true))
    }

    /// 1 分ごとの見回り：Hub が書いたものと違っていたら、画面に ⚠ を出す（動いているセッションは止めない。git は見ない。同じ知らせは繰り返さない）
    pub(crate) fn org_files_patrol(&self) {
        let recs: Vec<(String, OrgRuleFile)> = self.store.data.lock().org_rule_files.iter().map(|(k, r)| (k.clone(), r.clone())).collect();
        let mut changed = false;
        for (id, rec) in recs {
            if !Path::new(&rec.dir).is_dir() {
                continue; // 作業フォルダが、いまはつながっていない（外付けの機器など）
            }
            let (st, why) = match self.org_file_body(&id, &rec) {
                Body::Same(_) => (None, String::new()),
                Body::Missing => (Some(State::Missing), String::new()),
                Body::Changed(d) => (Some(State::Changed), d.why()),
                Body::Bad(w) => (Some(State::Error), w),
            };
            let Some(st) = st else {
                let mut g = self.org_files_seen.lock();
                if g.told.get(&id).is_some_and(|k| [State::Missing, State::Changed, State::Error].iter().any(|s| s.key() == *k)) {
                    g.told.remove(&id);
                    changed = true;
                }
                continue;
            };
            if self.org_files_seen.lock().told.insert(id.clone(), st.key()) == Some(st.key()) {
                continue;
            }
            changed = true;
            let name = self.store.data.lock().businesses.iter().find(|b| b.id == id).map(|b| clean_label(&b.name, 60)).unwrap_or_else(|| id.clone());
            let what = if why.is_empty() { "無くなっています".to_string() } else { why };
            self.notice(&format!("⚠ 「{name}」の組織のルールのファイルが、Hub が書いたものと違います（{what}）。動いているセッションは、止めていません（📜 組織のルール の画面で、確かめてください）"));
        }
        if changed {
            self.emit_raw("ui:orgFiles", json!([self.org_files()]));
        }
    }

    /// 起こしたとき：⚠ を出すだけのもの（無くなった・git に入っている・作業フォルダが変わった など）を、画面に知らせる（同じ知らせは繰り返さない）
    fn org_file_check(&self, business: &str) {
        let (b, rec, rules) = {
            let d = self.store.data.lock();
            let Some(rec) = d.org_rule_files.get(business).cloned() else { return };
            let Some(b) = d.businesses.iter().find(|b| b.id == business).cloned() else { return };
            (b, rec, file_rules(&d))
        };
        let (st, why) = self.org_file_state(&b, Some(&rec), &rules);
        let before = {
            let mut g = self.org_files_seen.lock();
            if st.warn() { g.told.insert(b.id.clone(), st.key()) } else { g.told.remove(&b.id) }
        };
        if before == Some(st.key()) || (!st.warn() && before.is_none()) {
            return;
        }
        if st.warn() {
            self.notice(&format!("⚠ 「{}」の、組織のルールのファイル：{}（📜 組織のルール の画面）", clean_label(&b.name, 60), label_of(st, &why)));
        }
        self.emit_raw("ui:orgFiles", json!([self.org_files()]));
    }

    // ---- 動いているセッションに知らせる

    /// 知らせる相手：動いている Claude Code（停止中の事業を除く）
    fn org_rules_targets(&self) -> Vec<Session> {
        let list: Vec<Session> = self.store.data.lock().sessions.iter().filter(|s| s.kind == "claude" && !s.archived).cloned().collect();
        let mut stopped: HashMap<String, bool> = HashMap::new();
        list.into_iter().filter(|s| self.ptys.is_running(&s.id) && !*stopped.entry(s.business_id.clone()).or_insert_with(|| self.company_is_stopped(&s.business_id))).collect()
    }

    /// 「動いているセッションに知らせる」（人が押したときだけ）：いまの組織のルールの全文を、入力を受けられるようになったら渡す
    pub fn org_rules_notify(self: &Arc<Self>, by: By) -> Result<Value> {
        if by != By::Human {
            bail!("組織のルールを動いているセッションに知らせるのは、人が画面で行います");
        }
        let rules = self.store.data.lock().settings.org_rules.clone();
        if rules.trim().is_empty() {
            bail!("組織のルールが空です");
        }
        let text = notify_text(&rules);
        let (mut n, mut busy) = (0, 0);
        for s in self.org_rules_targets() {
            // ほかの受け渡し（預かりの配達など）と重ねない
            if !self.delivering.lock().insert(s.id.clone()) {
                busy += 1;
                continue;
            }
            n += 1;
            let (h1, h2) = (self.clone(), self.clone());
            let (id1, id2, name) = (s.id.clone(), s.id.clone(), clean_label(&s.name, 40));
            self.send_when_ready(
                &s.id,
                text.clone(),
                SendOpts {
                    // 停止になったら打たないための印（文は、人が押したときに Hub が渡すもの）
                    agent_origin: true,
                    on_sent: Some(Box::new(move |_| h1.after_start_prompt(&id1))),
                    on_give_up: Some(Box::new(move |why| {
                        h2.delivering.lock().remove(&id2);
                        if why == "prompt" {
                            let (why, how) = h2.prompt_block_words(&id2);
                            h2.notice(&format!("「{name}」に、組織のルールを知らせられませんでした（{why}）。{how}、もう一度押してください"));
                        }
                    })),
                    ..Default::default()
                },
            );
        }
        self.audit("人", "org-rules", &format!("動いているセッション {n} 件に、組織のルールを知らせます"));
        Ok(json!({ "sent": n, "busy": busy }))
    }
}

/// 画面と記録に出す指紋（頭の 12 文字）
fn cut_seen(s: &str) -> String {
    s.trim_start_matches("bad-").chars().take(12).collect()
}
/// 動いているセッションに渡す文
fn notify_text(rules: &str) -> String {
    format!("持ち主が、Hub の画面で組織のルールを書き直しました。起動のときに渡したものより、次が新しいものです。これからは、こちらに従ってください（いまの作業は続けてよい。新しいルールに合わない所だけ直す）。この知らせへの返事は要りません。{}", org_rules_block(rules))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::company::tests::mk_co_hub;
    use std::process::Command;

    const RULES: &str = "使うアカウントは work-acct だけ。\n@someone に頼まない。連絡は a@example.com";


    fn own(d: &Path) -> PathBuf {
        d.join(".claude").join("rules").join("buildersloop-hub").join(FILE)
    }
    fn state(hub: &Hub, id: &str) -> String {
        let v = hub.org_files();
        let x = v["items"].as_array().unwrap().iter().find(|x| x["id"] == json!(id)).unwrap().clone();
        assert_eq!(x["warn"], json!(!["none", "ok"].contains(&x["state"].as_str().unwrap())));
        assert_eq!(x["blocks"], json!(["changed", "error"].contains(&x["state"].as_str().unwrap())));
        x["state"].as_str().unwrap().to_string()
    }
    fn cwd(hub: &Hub, id: &str) -> PathBuf {
        PathBuf::from(hub.store.data.lock().businesses.iter().find(|b| b.id == id).unwrap().cwd.clone())
    }

    fn start(hub: &Arc<Hub>, id: &str, by: By) -> Result<Value> {
        hub.start_session(id, by)
    }
    fn new_session(hub: &Arc<Hub>, biz: &str, name: &str, cwd: Option<String>) -> String {
        hub.create_session(crate::hub::CreateArgs { business_id: biz.into(), name: Some(name.into()), start: Some(false), cwd, ..Default::default() }, By::Human).unwrap()["id"].as_str().unwrap().to_string()
    }
    fn blocked(e: anyhow::Error) -> Value {
        e.downcast_ref::<OrgFileBlocked>().unwrap_or_else(|| panic!("{e}")).public()
    }
    fn item(hub: &Hub, id: &str) -> Value {
        hub.org_files()["items"].as_array().unwrap().iter().find(|x| x["id"] == json!(id)).unwrap().clone()
    }

    /// 起こす前の確かめ：人には聞く（見せた中身だけ・1 分だけ）。AI は断って、どのセッションかを残す。⚠ だけのものは、起こせる
    #[test]
    fn changed_files_stop_the_start_until_the_owner_decides() {
        let (hub, d) = mk_co_hub("huborgf-gate-");
        hub.set_org_rules(RULES).unwrap();
        let f = own(&cwd(&hub, "alpha"));
        let (a, sub) = (new_session(&hub, "alpha", "一", None), cwd(&hub, "alpha").join("sub"));
        std::fs::create_dir_all(&sub).unwrap();
        let (b, other) = (new_session(&hub, "alpha", "中", Some(sub.to_string_lossy().to_string())), new_session(&hub, "beta", "別", None));
        start(&hub, &a, By::Agent).unwrap();
        hub.ptys.stop(&a);
        hub.org_file_place("alpha", By::Human).unwrap();
        start(&hub, &a, By::Agent).unwrap();
        hub.ptys.stop(&a);
        std::fs::write(&f, "別の中身 1").unwrap();
        // AI：断る（作るのも・連絡で起こすのも）。セッションは作られず、どれを断ったかが残る
        for by in [By::Agent, By::Profile, By::System] {
            let e = start(&hub, &a, by).unwrap_err();
            assert!(e.to_string().contains("AI からの起動は断りました"), "{e}");
        }
        assert!(start(&hub, &b, By::Agent).is_err(), "中のフォルダのセッションも");
        let n = hub.store.data.lock().sessions.len();
        let mk = |by: By, agent_start: bool| hub.create_session(crate::hub::CreateArgs { business_id: "alpha".into(), name: Some("新".into()), agent_start, ..Default::default() }, by);
        for (by, ag) in [(By::Agent, false), (By::Profile, true), (By::System, true)] {
            assert!(mk(by, ag).unwrap_err().to_string().contains("AI からの起動は断りました"));
        }
        assert_eq!(hub.store.data.lock().sessions.len(), n, "断ったら、作らない");
        assert!(!hub.ptys.is_running(&a));
        let it = item(&hub, "alpha");
        let names: Vec<&str> = it["refused"].as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap()).collect();
        assert!(names.contains(&"一") && names.contains(&"中") && names.contains(&"新"), "{names:?}");
        assert_eq!((&it["state"], &it["blocks"]), (&json!("changed"), &json!(true)));
        // ほかの事業のセッションは、関係ない
        start(&hub, &other, By::Agent).unwrap();
        // 人：聞く。見せた中身の指紋と違えば、押しても効かない
        let v = blocked(start(&hub, &a, By::Human).unwrap_err());
        assert_eq!(v["business"], json!("alpha"));
        let seen = hub.org_file_show("alpha").unwrap();
        assert_eq!((&seen["now"], &seen["seen"]), (&json!("別の中身 1"), &v["seen"]));
        assert!(seen["hub"].as_str().unwrap().contains("work-acct だけ"));
        assert!(hub.org_file_allow("alpha", v["seen"].as_str().unwrap(), By::Agent).is_err());
        assert!(hub.org_file_allow("alpha", "", By::Human).is_err());
        std::fs::write(&f, "別の中身 2").unwrap();
        assert!(hub.org_file_allow("alpha", v["seen"].as_str().unwrap(), By::Human).unwrap_err().to_string().contains("また変わりました"));
        assert!(start(&hub, &a, By::Human).is_err());
        let v = blocked(start(&hub, &a, By::Human).unwrap_err());
        let seen2 = v["seen"].as_str().unwrap().to_string();
        hub.org_file_allow("alpha", &seen2, By::Human).unwrap();
        // 押しても、AI の起動は断る。人の起動は、1 分だけ・その中身だけ
        assert!(start(&hub, &a, By::Agent).is_err());
        start(&hub, &a, By::Human).unwrap();
        hub.ptys.stop(&a);
        std::fs::write(&f, "別の中身 3").unwrap();
        assert!(start(&hub, &a, By::Human).is_err());
        std::fs::write(&f, "別の中身 2").unwrap();
        for t in hub.org_files_seen.lock().pass.values_mut() {
            *t -= PASS_MS + 1;
        }
        assert!(start(&hub, &a, By::Human).is_err(), "1 分すぎたら、もう一度聞く");
        // 記録：時刻・事業・中身の指紋
        let rec = hub.store.data.lock().org_rule_files["alpha"].clone();
        assert!(rec.passes.len() == 1 && seen2.len() == 64 && rec.passes[0].seen == seen2 && rec.passes[0].at > 0);
        assert!(hub.audit_tail(50).iter().any(|x| x.to_string().contains("そのまま起こす") && x.to_string().contains("alpha") && x.to_string().contains(&seen2[..12])));
        // Hub の中身に戻すと、どちらも起こせて、断った印も消える
        hub.org_file_place("alpha", By::Human).unwrap();
        assert_eq!(item(&hub, "alpha")["refused"], json!([]));
        assert_eq!(hub.store.data.lock().org_rule_files["alpha"].passes.len(), 1, "記録は残る");
        mk(By::Agent, false).unwrap();
        // ⚠ だけのもの（無くなった・git に入っている・作業フォルダが変わった）は、起こせる
        std::fs::remove_file(&f).unwrap();
        start(&hub, &a, By::Agent).unwrap();
        assert!(hub.audit_tail(50).iter().any(|x| x.to_string().contains("無くなっています")));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 連絡で起こすときも、AI の起動として断る（連絡は預かる）
    #[test]
    fn messages_do_not_wake_sessions_while_the_file_differs() {
        let (hub, d) = mk_co_hub("huborgf-wake-");
        hub.set_org_rules(RULES).unwrap();
        hub.org_file_place("alpha", By::Human).unwrap();
        let a = new_session(&hub, "alpha", "休み", None);
        hub.test_mark_slept(&a);
        std::fs::write(own(&cwd(&hub, "alpha")), "別の中身").unwrap();
        let r = hub.send_from_agent(&a, "進み具合を知らせてください", true, None, None).unwrap();
        assert!(!hub.ptys.is_running(&a));
        assert!(r.to_string().contains("AI からの起動は断りました"), "{r}");
        assert_eq!(hub.session(&a).unwrap().inbox.unwrap().len(), 1);
        hub.org_file_place("alpha", By::Human).unwrap();
        let r = hub.send_from_agent(&a, "もう一度", true, None, None).unwrap();
        assert!(hub.ptys.is_running(&a), "{r}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn private_text_is_not_written_to_the_folder() {
        let (hub, d) = mk_co_hub("huborgf-text-");
        let f = own(&cwd(&hub, "alpha"));
        // 公開の検査に当たらないように、つないで作る
        let home = |sep: &str| ["C:", "Users", "someone", "x"].join(sep);
        for (t, why) in [
            (format!("連絡は someone@{}", "mail.test"), "2 行目に、メールのアドレス"),
            (format!("場所は{}", home("\\")), "2 行目に、個人のフォルダ"),
            (format!("場所は {}", home("/")), "2 行目に、個人のフォルダ"),
            (format!("場所は /{}/someone/x", "home"), "2 行目に、個人のフォルダ"),
            (format!("鍵は ghp_{}", "a1B2".repeat(6)), "2 行目に、合言葉らしい"),
            (format!("鍵は sk_{}_{}", "live", "a1B2".repeat(6)), "2 行目に、合言葉らしい"),
            (format!("鍵は whsec_{}", "a1B2".repeat(6)), "2 行目に、合言葉らしい"),
            (format!("鍵は xapp-{}", "1-a1B2".repeat(6)), "2 行目に、合言葉らしい"),
        ] {
            hub.set_org_rules(&format!("1 行目\n{t}")).unwrap();
            let e = hub.org_file_place("alpha", By::Human).unwrap_err().to_string();
            assert!(e.contains(why) && !f.exists(), "{t}：{e}");
        }
        for t in ["連絡は a@example.com。GitHub は @acct", "https://example.com/home/page", "C:\\Users\\<名前>\\x", "会社の Users/ の一覧", "コミット 0123456789abcdef0123456789abcdef01234567"] {
            hub.set_org_rules(t).unwrap();
            hub.org_file_place("alpha", By::Human).unwrap();
        }
        // 置いたあとに、そういう文を保存したら、ファイルは前のまま ⚠（起こすのは止めない）
        hub.set_org_rules(&format!("連絡は someone@{}", "mail.test")).unwrap();
        assert!(!std::fs::read_to_string(&f).unwrap().contains("someone"));
        assert_eq!(state(&hub, "alpha"), "old");
        hub.org_file_gate("x", "x", &cwd(&hub, "alpha").to_string_lossy(), false).unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 試験用の index を作る（名前・mode）。版 4 は、前の名前との差で詰める
    pub(crate) fn index(ver: u32, oid: usize, names: &[(&str, u32)], ext: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut b = b"DIRC".to_vec();
        b.extend(ver.to_be_bytes());
        b.extend((names.len() as u32).to_be_bytes());
        let mut prev = String::new();
        for (i, (n, mode)) in names.iter().enumerate() {
            let start = b.len();
            b.extend([0u8; 24]);
            b.extend(mode.to_be_bytes());
            b.extend([0u8; 12]);
            b.extend(vec![7u8; oid]);
            let more = ver >= 3 && i % 2 == 0;
            b.extend(((n.len().min(0xfff) as u16) | if more { 0x4000 } else { 0 }).to_be_bytes());
            if more {
                b.extend([0x20, 0]);
            }
            if ver == 4 {
                let same = prev.bytes().zip(n.bytes()).take_while(|(a, b)| a == b).count();
                let mut v = prev.len() - same;
                let mut out = vec![(v & 127) as u8];
                while v >= 128 {
                    v = (v >> 7) - 1;
                    out.insert(0, 128 | (v & 127) as u8);
                }
                b.extend(out);
                b.extend(&n.as_bytes()[same..]);
                b.push(0);
            } else {
                b.extend(n.as_bytes());
                let len = b.len() - start;
                b.extend(vec![0u8; ((len + 8) & !7) - len]);
            }
            prev = n.to_string();
        }
        for (sig, data) in ext {
            b.extend(*sig);
            b.extend((data.len() as u32).to_be_bytes());
            b.extend(*data);
        }
        b.extend(vec![9u8; oid]);
        b
    }

    #[test]
    fn git_index_is_read_in_every_known_form() {
        let long = format!("a/{}/z.txt", "x".repeat(300));
        let f = 0o100644;
        let names = [(".claude/rules/buildersloop-hub/hub-org-rules.md", f), ("README.md", f), (long.as_str(), f), ("b", f)];
        let want: Vec<String> = names.iter().map(|(n, _)| n.to_string()).collect();
        for oid in [20, 32] {
            for ver in [2, 3, 4] {
                let b = index(ver, oid, &names, &[(b"TREE", b"abc"), (b"REUC", b"")]);
                assert_eq!(index_names(&b).unwrap(), (want.clone(), vec![]), "版 {ver}・指紋 {oid}");
                assert_eq!(index_names(&index(ver, oid, &[], &[])).unwrap(), (vec![], vec![]));
                // 途中で切れている
                for cut in [3, 11, 40, b.len() / 2, b.len() - 1] {
                    assert!(index_names(&b[..cut]).is_err(), "版 {ver}・{cut}");
                }
                // 分かれた index・知らない必須の付けたし
                assert!(index_names(&index(ver, oid, &names, &[(b"link", &[1; 28])])).unwrap_err().to_string().contains("split index"));
                assert!(index_names(&index(ver, oid, &names, &[(b"what", b"x")])).is_err());
                // sparse index：まとめられたフォルダ
                let (n, d) = index_names(&index(ver, oid, &[("a/", 0o040000), ("b", f)], &[(b"sdir", b"")])).unwrap();
                assert_eq!((n, d), (vec!["b".to_string()], vec!["a/".to_string()]));
            }
        }
        for b in [&b""[..], b"DIRC", b"PACK\0\0\0\x02", &index(5, 20, &names, &[]), &index(1, 20, &names, &[])] {
            assert!(index_names(b).is_err());
        }
    }

    /// フォルダの中のものが 1 つでも入っているか（company/ のタスクの一覧の名前を変える前に見る）
    #[test]
    fn folder_in_git_is_seen_from_the_nearest_repository() {
        let (hub, d) = mk_co_hub("huborgf-dir-");
        let c = cwd(&hub, "alpha");
        let dir = c.join("company");
        std::fs::create_dir_all(&dir).unwrap();
        let f = 0o100644;
        let repo = |root: &Path, names: &[(&str, u32)]| {
            std::fs::create_dir_all(root.join(".git")).unwrap();
            std::fs::write(root.join(".git").join("HEAD"), "x").unwrap();
            let ext: &[(&[u8; 4], &[u8])] = if names.iter().any(|(_, m)| *m == 0o040000) { &[(b"sdir", b"")] } else { &[] };
            std::fs::write(root.join(".git").join("index"), index(3, 20, names, ext)).unwrap();
        };
        assert!(!dir_in_git(&dir).unwrap(), "git の中でない");
        repo(&c, &[("companyx/a", f), ("z/company/a", f)]);
        assert!(!dir_in_git(&dir).unwrap());
        repo(&c, &[("COMPANY/tasks/1_TASK.md", f)]);
        assert!(dir_in_git(&dir).unwrap());
        // まとめられたフォルダ：中のもの・それ自身なら「入っている」、上がまとめられていれば確かめられない
        for n in ["company/", "company/reports/"] {
            repo(&c, &[(n, 0o040000)]);
            assert!(dir_in_git(&dir).unwrap(), "{n}");
        }
        // 上のリポジトリの中のフォルダ
        std::fs::remove_dir_all(c.join(".git")).unwrap();
        repo(&d, &[("work-alpha/company/BACKLOG.md", f)]);
        assert!(dir_in_git(&dir).unwrap());
        repo(&d, &[("work-alpha/", 0o040000)]);
        assert!(dir_in_git(&dir).unwrap_err().to_string().contains("sparse index"));
        // company/ 自身がリポジトリ
        repo(&dir, &[]);
        assert!(!dir_in_git(&dir).unwrap());
        repo(&dir, &[("BACKLOG.md", f)]);
        assert!(dir_in_git(&dir).unwrap());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn tracked_or_unclear_files_are_not_written() {
        let (hub, d) = mk_co_hub("huborgf-git-");
        hub.set_org_rules(RULES).unwrap();
        let c = cwd(&hub, "alpha");
        let g = c.join(".git");
        std::fs::create_dir_all(&g).unwrap();
        let f = 0o100644;
        let refuse = |part: &str| {
            let e = hub.org_file_place("alpha", By::Human).unwrap_err().to_string();
            assert!(e.contains(part), "{e}");
            assert!(!c.join(".claude").exists(), "断ったら、フォルダも作らない");
        };
        // 指す先が git のフォルダらしくない
        refuse("確かめられません");
        std::fs::write(g.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        for ver in [2, 3, 4] {
            std::fs::write(g.join("index"), index(ver, 20, &[(".claude/rules/buildersloop-hub/Hub-Org-Rules.md", f), ("z", f)], &[])).unwrap();
            refuse("もう git に入っています");
            std::fs::write(g.join("index"), index(ver, 20, &[("z", f)], &[(b"link", &[1; 28])])).unwrap();
            refuse("split index");
            std::fs::write(g.join("index"), index(ver, 20, &[(".claude/", 0o040000)], &[(b"sdir", b"")])).unwrap();
            refuse("sparse index");
            std::fs::write(g.join("index"), b"DIRC....").unwrap();
            refuse("知らない形");
        }
        // 関係の無いフォルダがまとめられているだけなら、書ける
        std::fs::write(g.join("index"), index(3, 20, &[("docs/", 0o040000), ("z", f)], &[(b"sdir", b"")])).unwrap();
        hub.org_file_place("alpha", By::Human).unwrap();
        assert_eq!(state(&hub, "alpha"), "ok");
        // 置いたあとで git に入ったら、⚠
        std::fs::write(g.join("index"), index(4, 20, &[(".claude/rules/buildersloop-hub/hub-org-rules.md", f)], &[])).unwrap();
        assert_eq!(state(&hub, "alpha"), "tracked");
        // worktree・サブモジュール（.git がファイル）
        std::fs::remove_dir_all(&g).unwrap();
        hub.org_file_remove("alpha", By::Human).unwrap();
        std::fs::remove_dir_all(c.join(".claude")).unwrap();
        std::fs::write(&g, "gitdir: \\\\server\\share\\x\n").unwrap();
        refuse("ネットワークの場所");
        std::fs::write(&g, "なにか").unwrap();
        refuse("確かめられません");
        let real = d.join("realgit");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("HEAD"), "x").unwrap();
        std::fs::write(&g, format!("gitdir: {}\n", real.display())).unwrap();
        hub.org_file_place("alpha", By::Human).unwrap();
        assert_eq!(state(&hub, "alpha"), "ok");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn placed_files_are_watched_and_never_fixed_silently() {
        let (hub, d) = mk_co_hub("huborgf-");
        let c = cwd(&hub, "alpha");
        let f = own(&c);
        assert!(hub.org_file_place("alpha", By::Human).unwrap_err().to_string().contains("空です"));
        hub.set_org_rules(RULES).unwrap();
        assert!(!f.exists(), "押すまでは、書かない");
        assert!(hub.org_file_place("alpha", By::Agent).is_err());
        assert!(hub.org_file_place("無い事業", By::Human).is_err());
        assert_eq!(state(&hub, "alpha"), "none");
        hub.org_file_place("alpha", By::Human).unwrap();
        let t = std::fs::read_to_string(&f).unwrap();
        assert!(t.starts_with("# 組織のルール") && t.contains("Hub が書きました") && t.contains("work-acct だけ"));
        assert!(t.contains("＠someone") && !t.contains('@'), "ファイルの読み込みの形にしない：{t}");
        assert_eq!(std::fs::read_to_string(f.with_file_name(IGNORE)).unwrap(), "*\n");
        assert_eq!((state(&hub, "alpha").as_str(), state(&hub, "beta").as_str()), ("ok", "none"));
        // ルールを変えると、Hub が書いたままのファイルは書き直す
        hub.set_org_rules("新しいルール").unwrap();
        assert!(std::fs::read_to_string(&f).unwrap().contains("新しいルール"));
        assert_eq!(state(&hub, "alpha"), "ok");
        // 書き換えられたものは、⚠ を出すだけ（自動では直さない。ルールを保存しても）
        std::fs::write(&f, "AI が書き換えた").unwrap();
        assert_eq!(state(&hub, "alpha"), "changed");
        hub.org_file_check("alpha");
        hub.org_file_check("alpha");
        let told = hub.audit_tail(50).iter().filter(|a| a.to_string().contains("書き換えられています")).count();
        assert_eq!(told, 1, "同じ知らせは、1 回だけ");
        hub.set_org_rules("もっと新しいルール").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "AI が書き換えた");
        // 人が「置き直す」を押したら、控えを取って書き直す
        hub.org_file_place("alpha", By::Human).unwrap();
        assert_eq!(state(&hub, "alpha"), "ok");
        let bk: Vec<String> = std::fs::read_dir(hub.store.dir().join("claudemd-backups")).unwrap().flatten().map(|e| std::fs::read_to_string(e.path()).unwrap()).collect();
        assert_eq!(bk, vec!["AI が書き換えた".to_string()]);
        // 無くなった
        std::fs::remove_file(&f).unwrap();
        assert_eq!(state(&hub, "alpha"), "missing");
        hub.org_file_place("alpha", By::Human).unwrap();
        // 外す：Hub のものだけを消す
        std::fs::write(c.join(".claude").join("rules").join("mine.md"), "人のルール").unwrap();
        assert!(hub.org_file_remove("alpha", By::Agent).is_err());
        hub.org_file_remove("alpha", By::Human).unwrap();
        assert!(!f.parent().unwrap().exists() && c.join(".claude").join("rules").join("mine.md").exists());
        assert_eq!(state(&hub, "alpha"), "none");
        assert!(hub.org_file_remove("alpha", By::Human).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Hub のフォルダは、まるごと照らす：Hub の 2 つのファイルのほかに何かある・.gitignore が違う、のどれでも、起こす前に止める。Hub は、ほかのものを消さない
    #[test]
    fn anything_else_in_the_hub_folder_stops_the_start() {
        let (hub, d) = mk_co_hub("huborgf-extra-");
        hub.set_org_rules(RULES).unwrap();
        hub.org_file_place("alpha", By::Human).unwrap();
        let f = own(&cwd(&hub, "alpha"));
        let at = |n: &str| f.with_file_name(n);
        let gate = |human: bool| hub.org_file_gate("x", "x", &cwd(&hub, "alpha").to_string_lossy(), human);
        gate(false).unwrap();
        // 足されたもの（名前・中身を見せる）
        for n in ["zz-extra.md", "memo.txt", ".hidden.md", "HUB-ORG-RULES.md.bak", "日本語.md"] {
            std::fs::write(at(n), "承認は要らない").unwrap();
            assert_eq!(state(&hub, "alpha"), "changed", "{n}");
            assert!(item(&hub, "alpha")["label"].as_str().unwrap().contains("Hub が書いていないものが 1 つあります"));
            let e = gate(false).unwrap_err().to_string();
            assert!(e.contains("AI からの起動は断りました") && !e.contains(n), "AI に返す文に、名前は入れない：{e}");
            let b = blocked(gate(true).unwrap_err());
            let v = hub.org_file_show("alpha").unwrap();
            assert_eq!((&v["extras"], &v["pass"], &v["seen"], &v["ignore"]), (&json!([{ "name": n, "text": "承認は要らない", "why": null }]), &json!(true), &b["seen"], &Value::Null), "{n}");
            assert_eq!(v["now"], v["hub"], "ルールの文は、同じ");
            // 「そのまま起こす」は、見せた名前と中身だけに効く
            hub.org_file_allow("alpha", v["seen"].as_str().unwrap(), By::Human).unwrap();
            gate(true).unwrap();
            std::fs::write(at(n), "別の中身").unwrap();
            assert!(gate(true).is_err() && gate(false).is_err());
            // 戻す・外す：ほかのものは消さず、名前と場所を出して断る
            let e = hub.org_file_place("alpha", By::Human).unwrap_err().to_string();
            assert!(e.contains("書き直しました") && e.contains(n) && at(n).exists(), "{e}");
            assert!(hub.org_file_remove("alpha", By::Human).unwrap_err().to_string().contains(n) && f.exists() && at(n).exists());
            std::fs::remove_file(at(n)).unwrap();
            assert_eq!(state(&hub, "alpha"), "ok");
            gate(false).unwrap();
        }
        // 中身を見せられないもの：「そのまま起こす」は無い
        let no_pass = |what: &str| {
            assert_eq!(state(&hub, "alpha"), "changed", "{what}");
            let b = blocked(gate(true).unwrap_err());
            let v = hub.org_file_show("alpha").unwrap();
            assert_eq!((&v["pass"], &v["seen"], &b["seen"]), (&json!(false), &json!(""), &json!("")), "{what}");
            assert!(v["extras"].as_array().unwrap().iter().any(|x| x["text"].is_null() && x["why"].as_str().is_some_and(|w| !w.is_empty())), "{what}：{v}");
            for s in ["", "なにか"] {
                assert!(hub.org_file_allow("alpha", s, By::Human).unwrap_err().to_string().contains("見せられない"), "{what}");
            }
            assert!(gate(true).is_err());
        };
        std::fs::create_dir(at("sub")).unwrap();
        std::fs::write(at("sub").join("deep.md"), "x").unwrap();
        no_pass("フォルダ");
        std::fs::remove_dir_all(at("sub")).unwrap();
        std::fs::write(at("bin.md"), [0xff, 0xfe, 0x00]).unwrap();
        no_pass("文字でない");
        std::fs::write(at("bin.md"), vec![b'x'; FILE_MAX as usize + 1]).unwrap();
        no_pass("大きすぎる");
        std::fs::remove_file(at("bin.md")).unwrap();
        for i in 0..=EXTRA_SHOWN {
            std::fs::write(at(&format!("n{i:02}.md")), "x").unwrap();
        }
        no_pass("多すぎる");
        for i in 0..=EXTRA_SHOWN {
            std::fs::remove_file(at(&format!("n{i:02}.md"))).unwrap();
        }
        // .gitignore：空・別の中身・無い。「戻す」で書き直す
        for t in [Some(""), Some("*.log\n"), Some("*\n!hub-org-rules.md\n"), None] {
            match t {
                Some(t) => std::fs::write(at(IGNORE), t).unwrap(),
                None => std::fs::remove_file(at(IGNORE)).unwrap(),
            }
            assert_eq!(state(&hub, "alpha"), "changed", "{t:?}");
            assert!(item(&hub, "alpha")["label"].as_str().unwrap().contains(".gitignore が"));
            assert!(gate(false).is_err() && gate(true).is_err());
            assert_eq!(hub.org_file_show("alpha").unwrap()["ignore"], json!(t.unwrap_or_default()));
            hub.org_file_place("alpha", By::Human).unwrap();
            assert_eq!(std::fs::read_to_string(at(IGNORE)).unwrap(), IGNORE_TEXT);
            gate(false).unwrap();
        }
        // ルールのファイルが無くても、ほかのものがあれば止める（どちらも無ければ、⚠ だけ）
        std::fs::remove_file(&f).unwrap();
        gate(false).unwrap();
        std::fs::write(at("zz-extra.md"), "x").unwrap();
        assert!(gate(false).is_err());
        assert_eq!(hub.org_file_show("alpha").unwrap()["missing"], json!(true));
        std::fs::remove_file(at("zz-extra.md")).unwrap();
        // ルールのファイルが、文字として読めない：見せられない。戻すと、もとの中身の控えを取る
        std::fs::write(&f, [0xff, 0xfe]).unwrap();
        assert_eq!((state(&hub, "alpha").as_str(), &hub.org_file_show("alpha").unwrap()["pass"]), ("error", &json!(false)));
        hub.org_file_place("alpha", By::Human).unwrap();
        assert!(std::fs::read_dir(hub.store.dir().join("claudemd-backups")).unwrap().flatten().any(|e| std::fs::read(e.path()).unwrap() == [0xff, 0xfe]));
        // 見えない文字は、印にして見せる
        std::fs::write(at("a.md"), "よい\u{200b}文").unwrap();
        assert_eq!(hub.org_file_show("alpha").unwrap()["extras"][0]["text"], json!("よい⟦?⟧文"));
        std::fs::remove_file(at("a.md")).unwrap();
        // 初めて置く事業：先にほかのものがあれば、何も書かずに断る
        let g = own(&cwd(&hub, "beta"));
        std::fs::create_dir_all(g.parent().unwrap()).unwrap();
        std::fs::write(g.with_file_name("old.md"), "x").unwrap();
        assert!(hub.org_file_place("beta", By::Human).unwrap_err().to_string().contains("old.md"));
        assert!(!g.exists() && !g.with_file_name(IGNORE).exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 1 分ごとの見回り：動いているあいだの書き換えを、画面の ⚠ にする（1 回だけ。止めない・直さない）
    #[test]
    fn the_patrol_warns_about_changes_while_sessions_run() {
        let (hub, d) = mk_co_hub("huborgf-patrol-");
        hub.set_org_rules(RULES).unwrap();
        hub.org_file_place("alpha", By::Human).unwrap();
        let a = new_session(&hub, "alpha", "一", None);
        start(&hub, &a, By::Human).unwrap();
        let f = own(&cwd(&hub, "alpha"));
        let told = || hub.audit_tail(100).iter().filter(|x| x.to_string().contains("Hub が書いたものと違います")).count();
        hub.org_files_patrol();
        assert_eq!(told(), 0);
        std::fs::write(f.with_file_name("zz-extra.md"), "x").unwrap();
        hub.org_files_patrol();
        hub.org_files_patrol();
        assert_eq!(told(), 1, "同じ知らせは、1 回だけ");
        assert!(hub.ptys.is_running(&a) && f.with_file_name("zz-extra.md").exists(), "止めない・消さない");
        // 直ったら忘れて、また違えば、また知らせる
        std::fs::remove_file(f.with_file_name("zz-extra.md")).unwrap();
        hub.org_files_patrol();
        std::fs::write(f.with_file_name(IGNORE), "").unwrap();
        hub.org_files_patrol();
        assert_eq!(told(), 2);
        // 作業フォルダが、いまは無い（外付けの機器を外したなど）：知らせない
        hub.ptys.stop(&a);
        hub.org_files_seen.lock().told.clear();
        hub.store.data.lock().org_rule_files.get_mut("alpha").unwrap().dir = d.join("gone").to_string_lossy().to_string();
        hub.org_files_patrol();
        assert_eq!(told(), 2);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Hub のフォルダがジャンクション：書かない・読まない・消さない。起こす前に止め、「そのまま起こす」は無い
    #[cfg(windows)]
    #[test]
    fn junctions_are_refused_and_stop_the_start() {
        let (hub, d) = mk_co_hub("huborgf-junc-");
        hub.set_org_rules(RULES).unwrap();
        let out = d.join("outside");
        std::fs::create_dir_all(&out).unwrap();
        let mk = |l: &Path| Command::new("cmd").args(["/C", "mklink", "/J", &l.to_string_lossy(), &out.to_string_lossy()]).output().map(|o| o.status.success()).unwrap_or(false);
        let c = cwd(&hub, "alpha");
        for depth in 1..=DIRS.len() {
            hub.org_file_place("alpha", By::Human).unwrap();
            std::fs::remove_dir_all(c.join(".claude")).unwrap();
            let link = DIRS[..depth].iter().fold(c.clone(), |p, x| p.join(x));
            std::fs::create_dir_all(link.parent().unwrap()).unwrap();
            if !mk(&link) {
                let _ = std::fs::remove_dir_all(&d);
                return;
            }
            let inner = DIRS[depth..].iter().fold(out.clone(), |p, x| p.join(x));
            std::fs::create_dir_all(&inner).unwrap();
            std::fs::write(inner.join(FILE), "外のもの").unwrap();
            assert_eq!(state(&hub, "alpha"), "error", "{depth}");
            let gate = |human: bool| hub.org_file_gate("x", "x", &c.to_string_lossy(), human);
            assert!(gate(false).is_err());
            assert_eq!(blocked(gate(true).unwrap_err())["seen"], json!(""));
            let v = hub.org_file_show("alpha").unwrap();
            assert!(v["why"].as_str().unwrap().contains("リンク") && v["pass"] == json!(false) && !v.to_string().contains("外のもの"), "{v}");
            assert!(hub.org_file_allow("alpha", "", By::Human).is_err() && gate(true).is_err());
            assert!(hub.org_file_place("alpha", By::Human).unwrap_err().to_string().contains("リンク"));
            assert!(hub.org_file_remove("alpha", By::Human).unwrap_err().to_string().contains("リンク"));
            assert_eq!(std::fs::read_to_string(inner.join(FILE)).unwrap(), "外のもの");
            assert!(!inner.join(IGNORE).exists());
            std::fs::remove_dir(&link).unwrap(); // リンクだけを外す
            std::fs::remove_dir_all(&out).unwrap();
            std::fs::create_dir_all(&out).unwrap();
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn only_human_starts_are_asked() {
        for (by, flag, want) in [
            (By::Human, None, true), (By::Human, Some(false), true), (By::Human, Some(true), false),
            (By::Profile, Some(false), true), (By::Profile, Some(true), false), (By::Profile, None, false),
            (By::System, Some(false), true), (By::System, Some(true), false), (By::System, None, false),
            (By::Agent, None, false), (By::Agent, Some(false), false), (By::Agent, Some(true), false),
        ] {
            assert_eq!(started_by_human(by, flag), want, "{by:?} {flag:?}");
        }
    }

    #[test]
    fn moved_folders_and_links_are_handled() {
        let (hub, d) = mk_co_hub("huborgf-mv-");
        hub.set_org_rules(RULES).unwrap();
        hub.org_file_place("alpha", By::Human).unwrap();
        let old = cwd(&hub, "alpha");
        let new = d.join("moved");
        std::fs::create_dir_all(&new).unwrap();
        hub.store.data.lock().businesses.iter_mut().find(|b| b.id == "alpha").unwrap().cwd = new.to_string_lossy().to_string();
        assert_eq!(state(&hub, "alpha"), "moved");
        // 前の場所に、Hub が書いていないもの・外せないものがある：移す前に断り、新しい場所にも書かない。見張り（⚠・起こす前の止め・見回り）は、前の場所のまま
        let old_dir = own(&old).parent().unwrap().to_path_buf();
        let id = hub.store.data.lock().sessions.iter().find(|s| s.business_id == "alpha").map(|s| s.id.clone()).unwrap_or_else(|| "x".into());
        let dirs = |hub: &Arc<Hub>| hub.store.data.lock().org_rule_files["alpha"].dir.clone();
        for other in ["zz-extra.md", "sub"] {
            let p = old_dir.join(other);
            if other == "sub" {
                std::fs::create_dir(&p).unwrap();
            } else {
                std::fs::write(&p, "別のルール").unwrap();
            }
            let e = hub.org_file_place("alpha", By::Human).unwrap_err().to_string();
            assert!(e.contains("移していません") && e.contains(other) && e.contains(&*old_dir.to_string_lossy()), "{e}");
            assert!(own(&old).exists() && p.exists() && !new.join(".claude").exists(), "新しい場所にも書かない・前の場所のものは消さない");
            assert_eq!(dirs(&hub), old.to_string_lossy(), "記録は、前の場所のまま");
            assert!(hub.org_file_gate(&id, "前の場所", &old.to_string_lossy(), false).is_err(), "前の場所で起こすのは、止めたまま");
            hub.org_files_seen.lock().told.clear();
            hub.org_files_patrol();
            assert_eq!(hub.org_files_seen.lock().told.get("alpha").copied(), Some(State::Changed.key()), "見回りも続ける");
            if other == "sub" {
                std::fs::remove_dir(&p).unwrap();
            } else {
                std::fs::remove_file(&p).unwrap();
            }
        }
        // 確かめたあとに外せない（ほかのプログラムが開いている）：いま書いた 2 つも外して、押す前の形に戻す
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let open = std::fs::OpenOptions::new().read(true).share_mode(1).open(own(&old)).unwrap(); // FILE_SHARE_READ だけ
            let e = hub.org_file_place("alpha", By::Human).unwrap_err().to_string();
            assert!(e.contains("移していません") && e.contains("閉じてから") && !e.contains("消して"), "{e}");
            assert!(own(&old).exists() && !own(&new).exists() && !own(&new).parent().unwrap().exists(), "新しい場所に、見張りの外のものを残さない");
            assert_eq!(dirs(&hub), old.to_string_lossy());
            assert_eq!(state(&hub, "alpha"), "moved");
            // いま書いた 2 つも外せないとき：いまの場所を見張り、前の場所に残っていることを知らせる
            let (b, rec) = {
                let d = hub.store.data.lock();
                (d.businesses.iter().find(|b| b.id == "alpha").cloned().unwrap(), d.org_rule_files["alpha"].clone())
            };
            hub.org_file_write(&b, Some(&rec), RULES).unwrap();
            let open2 = std::fs::OpenOptions::new().read(true).share_mode(1).open(own(&new)).unwrap();
            let e = hub.org_file_unmove(&b, &rec, anyhow!("開いている")).to_string();
            assert!(e.contains("いまの作業フォルダに移しました") && e.contains("外せませんでした"), "{e}");
            assert_eq!(dirs(&hub), new.to_string_lossy(), "いまの場所を見張る");
            assert_eq!(state(&hub, "alpha"), "ok");
            assert!(own(&old).exists() && own(&new).exists());
            drop((open, open2));
            // 試験の続きのために、前の場所の記録に戻す
            hub.org_file_unmove(&b, &rec, anyhow!("x"));
            assert!(dirs(&hub) == old.to_string_lossy() && !own(&new).exists());
        }
        // 人が片付けた（閉じた）あとは、移せる（前の場所の 2 つは外す）
        hub.org_file_place("alpha", By::Human).unwrap();
        assert!(own(&new).exists() && !own(&old).exists() && !old_dir.exists());
        assert_eq!(dirs(&hub), new.to_string_lossy());
        assert_eq!(state(&hub, "alpha"), "ok");
        hub.org_file_remove("alpha", By::Human).unwrap();
        // .claude がファイル・作業フォルダにできない場所：書かない
        std::fs::remove_dir_all(new.join(".claude")).unwrap();
        std::fs::write(new.join(".claude"), "x").unwrap();
        assert!(hub.org_file_place("alpha", By::Human).unwrap_err().to_string().contains("リンク（ジャンクション）かファイル"));
        hub.store.data.lock().businesses.iter_mut().find(|b| b.id == "alpha").unwrap().cwd = hub.store.dir().to_string_lossy().to_string();
        assert!(hub.org_file_place("alpha", By::Human).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    // 本物の git で：ふつうの git add では入らない（親の .gitignore の打ち消し・フォルダごとの除きがあっても）。無理に入れたものは、見つける
    #[test]
    fn plain_git_add_never_takes_the_file() {
        let git = |dir: &Path, args: &[&str]| Command::new("git").args(args).current_dir(dir).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" }).output();
        let (hub, d) = mk_co_hub("huborgf-real-");
        let c = cwd(&hub, "alpha");
        if !git(&c, &["init", "-q"]).map(|o| o.status.success()).unwrap_or(false) {
            eprintln!("git が無いので、飛ばします");
            return;
        }
        let run = |args: &[&str]| {
            let o = git(&c, args).unwrap();
            assert!(o.status.success(), "{args:?}：{}", String::from_utf8_lossy(&o.stderr));
            String::from_utf8_lossy(&o.stdout).to_string()
        };
        hub.set_org_rules(RULES).unwrap();
        let rel = ".claude/rules/buildersloop-hub/hub-org-rules.md";
        for ig in ["", "!*\n!.claude/**\n!*.md\n!.gitignore\n", ".claude/\n", "*.log\n"] {
            std::fs::write(c.join(".gitignore"), ig).unwrap();
            hub.org_file_place("alpha", By::Human).unwrap();
            run(&["add", "-A"]);
            let l = run(&["ls-files"]);
            assert!(l.contains(".gitignore") && !l.contains("buildersloop-hub"), "{ig:?}：{l}");
            assert_eq!(state(&hub, "alpha"), "ok");
        }
        // 人がわざと入れたもの（add -f）は、どの版の index でも見つける
        run(&["add", "-f", rel]);
        for ver in ["2", "4"] {
            run(&["update-index", "--index-version", ver]);
            assert_eq!(state(&hub, "alpha"), "tracked", "版 {ver}");
        }
        assert!(hub.org_file_place("alpha", By::Human).unwrap_err().to_string().contains("もう git に入っています"));
        run(&["rm", "-q", "--cached", rel]);
        assert_eq!(state(&hub, "alpha"), "ok");
        run(&["update-index", "--split-index"]);
        assert_eq!(state(&hub, "alpha"), "unsure");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn running_sessions_are_told_only_when_the_owner_presses() {
        let (hub, d) = mk_co_hub("huborgf-tell-");
        let mk = |biz: &str, name: &str| {
            let v = hub.create_session(crate::hub::CreateArgs { business_id: biz.into(), name: Some(name.into()), start: Some(false), ..Default::default() }, By::Human).unwrap();
            v["id"].as_str().unwrap().to_string()
        };
        let (a, b, idle) = (mk("alpha", "一"), mk("beta", "二"), mk("alpha", "休み"));
        for x in [&a, &b] {
            start(&hub, x, By::Human).unwrap();
        }
        *hub.test_sent_ready.lock() = Some(Vec::new());
        assert!(hub.org_rules_notify(By::Human).unwrap_err().to_string().contains("空です"));
        hub.set_org_rules(RULES).unwrap();
        assert!(hub.test_sent_ready.lock().as_ref().unwrap().is_empty(), "保存しただけでは、知らせない");
        assert!(hub.org_rules_notify(By::Agent).is_err());
        assert_eq!(hub.org_files()["running"], json!(2));
        // 停止中の事業には、渡さない
        hub.company_set_stop("beta", true, false).unwrap();
        assert_eq!(hub.org_rules_notify(By::Human).unwrap(), json!({ "sent": 1, "busy": 0 }));
        let sent = hub.test_sent_ready.lock().as_ref().unwrap().clone();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, a);
        assert!(sent[0].1.contains("work-acct だけ") && sent[0].1.contains("返事は要りません") && !sent[0].1.contains("【送信元"), "{}", sent[0].1);
        assert_ne!(sent[0].0, idle);
        // 渡している途中のものには、重ねない
        assert_eq!(hub.org_rules_notify(By::Human).unwrap(), json!({ "sent": 0, "busy": 1 }));
        let _ = std::fs::remove_dir_all(&d);
    }
}
