// 端末（ConPTY）の管理。本物の claude CLI を起動する。セッション ID を固定して、あとで --resume で再開できる。
// JS 版（ptys.js）との違い：
//  - 出力は、セッションごとの専用の糸（スレッド）で読む（画面の糸を止めない・多くのセッションを同時に動かしても重くならない）。
//  - 出力の控えは、上限つき（BUF_MAX）。画面の状態は、端末の再現（vt100）でも持つ（確認の画面の検出を、2 つの方法で行う）。
//  - claude.exe は、cmd を通さずに直接起動する（PATH に claude.cmd しか無いときだけ、cmd を通す）。セッションごとに cmd.exe が増えない。
//  - claude と、その子のプロセスは、ジョブ（Job Object）にまとめる。止めるとき・Hub が落ちたときに、まとめて終わる。
use anyhow::{anyhow, bail, Result};
use parking_lot::{Mutex, RwLock};
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

use crate::chatapprove::{self, Line, LineBook, Mark};
use crate::guard::{after_last_clear, alt_screen_after, input_box_visible, last_full_clear, looks_like_permission_prompt, no_prompt_trace, permission_prompt_anywhere, redraws_whole_screen, strip_ansi, switches_screen};
use crate::store::Session;
use crate::util::{now_ms, tail_utf16, transcript_path};

/// 出力の控えの上限（バイト）。超えたら、古い方から捨てる。
const BUF_MAX: usize = 600 * 1024;
/// 消えた確認の文字を「もう見ない」とするまでに、出力と窓の大きさが静かでいる時間（描いている途中・出た直後の確認を、消えたと読まない）
const STALE_QUIET_MS: i64 = 2000;
/// 端末の再現で持つ、さかのぼりの行数（確認の画面の検出・読み取り用。表示用の履歴は、控えから描き直す）
const SCREEN_SCROLLBACK: usize = 200;
/// 端末の再現を作り直したあとに見る、控えの末尾の大きさ（バイト）
const REBUILT_WINDOW: usize = 128 * 1024;
/// 控えの終わりの記録（時刻と、控えの終わりのバイト数）を、いくつまで残すか
const SIGN_MARKS: usize = 256;
/// 別の画面の出入りを数えるとき、前の出力から持ち越す末尾の長さ（並びが、いくつの出力に分かれても数える）
const ESC_TAIL: usize = 64;
/// 端末の再現を触る所の印（試験で、その所で止めるため。配る exe には、止めるしかけが無い）
#[cfg(test)]
pub(crate) const TEST_STOP_FEED: u8 = 1;
#[cfg(test)]
pub(crate) const TEST_STOP_RESIZE: u8 = 2;
pub(crate) const TEST_STOP_READ: u8 = 4;
pub(crate) const TEST_STOP_MODES: u8 = 8;

pub enum PtyEvent {
    /// end：このセッションの出力の、通しのバイト数（画面の描き直しと、あとから届く出力の重なりを見分ける）
    /// gen：起動ごとの番号（止めてから再開すると変わる。通しのバイト数は 0 から数え直す）
    Data { id: String, text: String, end: u64, gen: u64 },
    Exit { id: String, code: i64, ms: i64, gen: u64 },
    /// 人が画面で打って Enter で送った 1 行（承認のつもりの形のときだけ。会話での承認。chatapprove.rs）
    HumanLine { id: String, line: Line, gen: u64 },
    /// 端末の再現を作り直した（count：この起動で何回目か・fresh：作り直したあとの印が、この作り直しで新しく立った）
    ScreenRebuilt { id: String, count: u64, gen: u64, fresh: bool },
    /// 作り直したあと、画面全体が描き直された（印が外れた）
    ScreenRedrawn { id: String, gen: u64 },
}

#[cfg(windows)]
mod job {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_BREAKAWAY_OK, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};

    /// 1 つのセッション（claude とその子）をまとめるジョブ。閉じると、中のプロセスは終わる。
    pub struct Job(HANDLE);
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}
    impl Job {
        pub fn for_pid(pid: u32) -> Option<Job> {
            unsafe {
                let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if h.is_null() {
                    return None;
                }
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                // 抜けたいと言うプロセス（CREATE_BREAKAWAY_FROM_JOB）は、抜けてよい（起動の失敗を防ぐ）
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
                SetInformationJobObject(
                    h,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const core::ffi::c_void,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                let p = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
                if p.is_null() {
                    CloseHandle(h);
                    return None;
                }
                let ok = AssignProcessToJobObject(h, p);
                CloseHandle(p);
                if ok == 0 {
                    CloseHandle(h);
                    return None;
                }
                Some(Job(h))
            }
        }
        pub fn terminate(&self) {
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }
    }
    impl Drop for Job {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

/// 作り直しのあとのしるし：Claude Code が、作り直しより後に idle と書いたとき、その時刻より前に控えにあった出力の終わり（sign）。
/// marks は、状態を読む前に記録した（時刻, 控えの終わり）
#[derive(Default)]
struct RebuiltSign {
    rebuilt_ms: i64,
    sign: u64,
    marks: std::collections::VecDeque<(i64, u64)>,
}

pub struct PtyRec {
    writer: Mutex<Box<dyn Write + Send>>,
    /// 人がいま打っている 1 行の帳面（会話での承認。chatapprove.rs）。実際に書いた順に付けるため、writer の鍵を持ったまま変える
    line: Mutex<LineBook>,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    /// 端末の出力の控え（最大 BUF_MAX。画面を開き直したときに描き直す・確認の画面の検出）と、通しのバイト数
    buf: Mutex<(String, u64)>,
    /// 端末の再現（いま見えている画面）
    screen: Mutex<vt100::Parser>,
    /// 出力や画面サイズが変わるたびに増やす番号（確認画面の判定キャッシュ用）
    output_rev: AtomicU64,
    /// 直前の確認画面の判定結果（output_rev が同じ間は再計算を省く）
    prompt_cache: Mutex<Option<(u64, bool)>>,
    /// 出力の控えのうち、確認の画面を探さない所（通しのバイト数。ここまでの確認の文字は、消えたと確かめた。drop_stale_prompt）
    stale_to: AtomicU64,
    /// 端末の再現が途中で壊れ、作り直してから、まだ画面全体が描き直されていない（見えている画面として、当てにならない）
    screen_bad: AtomicBool,
    /// 端末の再現を作り直した回数（この起動で）
    rebuilt: AtomicU64,
    /// 端末が、いま別の画面（ESC[?1049h など）にいるか。起動からの出力で数える（端末の再現を作り直しても、消えない）
    alt_screen: AtomicBool,
    /// 前の出力の末尾（別の画面の出入りの並びが、2 つの出力にまたがったときのため）
    esc_tail: Mutex<String>,
    /// 作り直したことを、出力の外（大きさを変える・画面を読む）から画面に知らせる先（会話の ID と、知らせの列）
    rebuilt_note: Option<(String, Sender<PtyEvent>)>,
    /// 出力を端末の再現に入れ始めた回数と、控えに足し終えた回数（字が無くて控えに足さない回も数える）。
    /// 2 つが違うあいだは、再現に入ったのに控えにまだ無い出力がある
    fed_in: AtomicU64,
    fed_done: AtomicU64,
    /// 作り直しのあとのしるし（作り直した時刻・しるしの所・控えの終わりの記録）。この鍵は、ほかの鍵を持ったまま取ってよい一番内側
    rebuilt_sign: Mutex<RebuiltSign>,
    /// 試験：次に、端末の再現の中で止まる所（TEST_STOP_* の組み合わせ）
    #[cfg(test)]
    test_panic: std::sync::atomic::AtomicU8,
    resized_at: AtomicI64,
    last_output_at: AtomicI64,
    started_at: i64,
    exited: AtomicBool,
    pid: Option<u32>,
    /// Claude Code のセッションか（打鍵のたびに、データの鍵を取らずに分かるように）
    claude: bool,
    /// 起動ごとの番号
    gen: u64,
    /// 打鍵を、届いた順に書く列（セッションごとに 1 本の糸）
    input: Mutex<Option<std::sync::mpsc::Sender<(String, Mark)>>>,
    #[cfg(windows)]
    job: Option<job::Job>,
}

pub struct StartOpts {
    pub cols: u16,
    pub rows: u16,
    pub claude_args: Vec<String>,
    pub extra_env: Vec<(String, String)>,
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct MockPty {
    pub running: std::collections::HashSet<String>,
    pub started: Vec<(String, Vec<String>)>,
    pub writes: Vec<(String, String)>,
    pub snapshot_len: usize,
    pub last_output_at: Option<i64>,
    pub read_text: String,
    pub has_conversation: Option<bool>,
    /// 試験：書き込みを失敗させる（動いているのに、文を書き込めない場合）
    pub fail_writes: bool,
}

pub struct PtyManager {
    map: RwLock<HashMap<String, Arc<PtyRec>>>,
    tx: Sender<PtyEvent>,
    next_gen: std::sync::atomic::AtomicU64,
    /// Claude Code 自身が「答えを待っている」と知らせているか（会話での承認の、Enter の直前に聞く。Hub が入れる）
    asking: Arc<AskingHook>,
    #[cfg(test)]
    pub(crate) mock: Mutex<Option<MockPty>>,
}
type AskingHook = std::sync::OnceLock<Box<dyn Fn(&str) -> bool + Send + Sync>>;

// 親の Claude Code のセッションが持つ環境変数を、子に渡さない（渡すと、子の会話の記録が保存されない）。設定用の変数（CLAUDE_CONFIG_DIR 等）は残す。
pub fn is_session_env(k: &str) -> bool {
    let k = k.to_ascii_uppercase();
    k.starts_with("CLAUDECODE")
        || k.starts_with("CLAUDE_PID")
        || ["CHILD", "SESSION", "MESSAGING", "ENTRYPOINT", "PARENT"].iter().any(|p| k.starts_with(&format!("CLAUDE_CODE_{p}")))
}
/// Hub が秘密の値を渡すための変数（BLH_…）。Hub 自身の環境にあるもの（Hub を、ほかの Hub の会話の中から起動したときなど）は、子に渡さない
pub fn is_hub_secret_env(k: &str) -> bool {
    k.to_ascii_uppercase().starts_with("BLH_")
}
/// 子に渡す環境（Hub の画面の起動の設定〔WEBVIEW2_…〕も渡さない。子が起こすアプリの画面に、Hub の試験の設定が移らないように）
pub fn clean_env() -> Vec<(String, String)> {
    std::env::vars().filter(|(k, _)| keep_for_child(k)).collect()
}
fn keep_for_child(k: &str) -> bool {
    !is_session_env(k) && !is_hub_secret_env(k) && !crate::screenenv::is_screen_env(k)
}
/// 子のプロセスの起動は、作業フォルダの中身に左右されないようにする（コマンドは PATH から探す。PATH の相対の項目は外す）
pub fn child_env(mut env: Vec<(String, String)>) -> Vec<(String, String)> {
    env.retain(|(k, _)| !k.eq_ignore_ascii_case("NoDefaultCurrentDirectoryInExePath"));
    env.push(("NoDefaultCurrentDirectoryInExePath".into(), "1".into()));
    if let Some(pos) = env.iter().position(|(k, _)| k.eq_ignore_ascii_case("PATH")) {
        let v = env[pos].1.clone();
        env.retain(|(k, _)| !k.eq_ignore_ascii_case("PATH"));
        let kept: Vec<&str> = v
            .split(';')
            .filter(|p| {
                let x = p.trim().trim_matches('"');
                is_absolute_path_entry(x)
            })
            .collect();
        env.push(("Path".into(), kept.join(";")));
    }
    env
}
fn is_absolute_path_entry(x: &str) -> bool {
    let b = x.as_bytes();
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/') {
        return true;
    }
    // \\server\share（\\?\ と \\.\ は外す）
    b.len() >= 3 && b[0] == b'\\' && b[1] == b'\\' && b[2] != b'\\' && b[2] != b'?' && b[2] != b'.'
}
/// Windows の道具は、Windows のフォルダの絶対パスで起動する
pub fn sys_tool(rel: &str) -> PathBuf {
    let root = std::env::var("SystemRoot").or_else(|_| std::env::var("windir")).unwrap_or_else(|_| "C:\\Windows".into());
    let p = Path::new(&root).join("System32").join(rel);
    if p.exists() {
        p
    } else {
        PathBuf::from(rel)
    }
}
/// cmd の場所（ComSpec は、絶対パスのときだけ使う）
pub fn win_shell() -> PathBuf {
    match std::env::var("ComSpec") {
        Ok(c) if Path::new(&c).is_absolute() => PathBuf::from(c),
        _ => sys_tool("cmd.exe"),
    }
}

/// cmd が「claude」を探すのと同じ順で探す：PATH の各フォルダで、PATHEXT の順に。見つかったものと、直接起動できるか（.exe／.com）。
pub fn find_command(name: &str, env: &[(String, String)]) -> Option<(PathBuf, bool)> {
    let get = |k: &str| env.iter().find(|(x, _)| x.eq_ignore_ascii_case(k)).map(|(_, v)| v.clone());
    let path = get("PATH").unwrap_or_default();
    let exts = get("PATHEXT").unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".into());
    for dir in path.split(';') {
        let dir = dir.trim().trim_matches('"');
        if !is_absolute_path_entry(dir) {
            continue;
        }
        for ext in exts.split(';') {
            let ext = ext.trim();
            if ext.is_empty() {
                continue;
            }
            let p = Path::new(dir).join(format!("{name}{ext}"));
            if p.is_file() {
                let direct = ext.eq_ignore_ascii_case(".exe") || ext.eq_ignore_ascii_case(".com");
                return Some((p, direct));
            }
        }
    }
    None
}

/// npm が作る起動用のファイル（claude.cmd）が、同じフォルダの中の exe を呼ぶだけなら、その exe の場所を返す。
/// （例：`"%dp0%\node_modules\@anthropic-ai\claude-code\bin\claude.exe" %*`）。cmd を通さずに起動できる。
pub fn resolve_npm_shim(cmd_path: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(cmd_path).ok()?;
    let dir = cmd_path.parent()?;
    for line in text.lines() {
        let l = line.trim();
        let Some(rest) = l.strip_prefix("\"%dp0%\\") else { continue };
        let Some(end) = rest.find('"') else { continue };
        // 閉じの " のあとが %* だけの行だけを使う（node.exe に別のスクリプトを渡す行などは使わない）
        if rest[end + 1..].trim() != "%*" {
            continue;
        }
        let rel = &rest[..end];
        // claude.cmd のフォルダの中だけ（..・絶対パス・ドライブ・変数は使わない）
        let abs = rel.contains(':') || rel.starts_with('\\') || rel.starts_with('/');
        if !rel.to_ascii_lowercase().ends_with(".exe") || rel.contains("..") || rel.contains('%') || abs {
            continue;
        }
        let p = dir.join(rel);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// 起動する claude：PATH の claude（cmd と同じ順で探す）。claude.cmd なら、中の claude.exe を直接起動する（できないときだけ cmd を通す）。
/// 戻り値：(プログラム, 直接起動できるか)
pub fn find_claude(env: &[(String, String)]) -> Option<(PathBuf, bool)> {
    let (p, direct) = find_command("claude", env)?;
    if direct {
        return Some((p, true));
    }
    match resolve_npm_shim(&p) {
        Some(exe) => Some((exe, true)),
        None => Some((p, false)),
    }
}

/// 設定の claudeArgs（JS 版では cmd の行にそのまま並べていた）を、引数に分ける。"…" は 1 つにまとめる。
pub fn split_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut has = false;
    for c in s.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                has = true;
            }
            c if c.is_whitespace() && !quoted => {
                if has {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            c => {
                cur.push(c);
                has = true;
            }
        }
    }
    if has {
        out.push(cur);
    }
    out
}

/// 端末への問い合わせに、端末として答える。
/// ConPTY は、起動の直後にカーソルの位置を問い合わせ（ESC[6n）、答えが来るまで止まる。JS 版は、画面の xterm が答えていたが、
/// Rust 版は、見えていない区画に端末を持たないので、Hub が答える（画面の xterm の自動の答えは、画面の側で捨てて、二重にしない）。
///  - ESC[6n（カーソルの位置）→ ESC[行;列R　　- ESC[c・ESC[0c（端末の種類）→ ESC[?1;2c（xterm.js と同じ）
/// tail：前の読み取りの末尾（問い合わせが、読み取りの切れ目にまたがったとき用）
fn terminal_replies(tail: &mut Vec<u8>, chunk: &[u8], row: u16, col: u16) -> String {
    let mut buf = std::mem::take(tail);
    let tl = buf.len();
    buf.extend_from_slice(chunk);
    let mut out = String::new();
    let mut count = 0usize;
    let mut i = 0;
    while i < buf.len() {
        if buf[i] == 0x1b && buf.get(i + 1) == Some(&b'[') {
            let rest = &buf[i + 2..];
            let (len, reply) = if rest.starts_with(b"6n") {
                (4, Some(format!("\x1b[{};{}R", row + 1, col + 1)))
            } else if rest.starts_with(b"c") {
                (3, Some("\x1b[?1;2c".to_string()))
            } else if rest.starts_with(b"0c") {
                (4, Some("\x1b[?1;2c".to_string()))
            } else {
                (1, None)
            };
            // 新しく読んだ分で終わる問い合わせだけに答える（前の読み取りで答えたものに、二度答えない）。1 回の読み取りで返す答えは 8 個まで
            if let Some(r) = reply {
                if i + len > tl && count < 8 {
                    out.push_str(&r);
                    count += 1;
                }
            }
            i += len;
        } else {
            i += 1;
        }
    }
    let keep = buf.len().saturating_sub(4);
    *tail = buf[keep..].to_vec();
    out
}

/// 出力のバイト列を、文字に直す（文字の途中で切れていたら、残りを次に回す）
fn take_utf8(pending: &mut Vec<u8>) -> String {
    let mut out = String::new();
    loop {
        match std::str::from_utf8(pending) {
            Ok(s) => {
                out.push_str(s);
                pending.clear();
                return out;
            }
            Err(e) => {
                let valid = e.valid_up_to();
                out.push_str(std::str::from_utf8(&pending[..valid]).unwrap_or(""));
                match e.error_len() {
                    Some(len) => {
                        out.push('\u{FFFD}');
                        pending.drain(..valid + len);
                    }
                    None => {
                        pending.drain(..valid);
                        return out;
                    }
                }
            }
        }
    }
}

fn trim_front(buf: &mut String, keep: usize) {
    if buf.len() <= keep {
        return;
    }
    let mut cut = buf.len() - keep;
    while !buf.is_char_boundary(cut) {
        cut += 1;
    }
    buf.drain(..cut);
}

impl PtyManager {
    pub fn new(tx: Sender<PtyEvent>) -> Self {
        Self {
            map: RwLock::new(HashMap::new()),
            tx,
            next_gen: std::sync::atomic::AtomicU64::new(1),
            asking: Arc::default(),
            #[cfg(test)]
            mock: Mutex::new(None),
        }
    }

    pub fn set_asking_hook(&self, f: impl Fn(&str) -> bool + Send + Sync + 'static) {
        let _ = self.asking.set(Box::new(f));
    }

    #[cfg(test)]
    pub(crate) fn enable_mock(&self) {
        *self.mock.lock() = Some(MockPty::default());
    }

    /// 試験：模型の端末から答える（本物の記録を入れたセッションは、模型でなく、その記録を見る）
    #[cfg(test)]
    fn mocked<T>(&self, id: &str, f: impl FnOnce(&MockPty) -> T) -> Option<T> {
        if self.map.read().contains_key(id) {
            return None;
        }
        self.mock.lock().as_ref().map(f)
    }

    fn get(&self, id: &str) -> Option<Arc<PtyRec>> {
        self.map.read().get(id).cloned()
    }

    pub fn has_conversation(sess: &Session) -> bool {
        !sess.cwd.is_empty() && transcript_path(&sess.cwd, &sess.id).exists()
    }

    pub fn is_running(&self, id: &str) -> bool {
        #[cfg(test)]
        if let Some(m) = self.mock.lock().as_ref() {
            return m.running.contains(id);
        }
        self.get(id).map(|r| !r.exited.load(Ordering::SeqCst)).unwrap_or(false)
    }

    /// 起動するコマンド（プログラムと引数）を決める
    fn command_for(sess: &Session, claude_args: &[String], env: &[(String, String)]) -> Result<(PathBuf, Vec<String>)> {
        match sess.kind.as_str() {
            "claude" => {
                let mut args: Vec<String> = Vec::new();
                if Self::has_conversation(sess) {
                    args.extend(["--resume".to_string(), sess.id.clone()]);
                } else {
                    args.extend(["--session-id".to_string(), sess.id.clone()]);
                }
                args.extend(sess.args.iter().cloned());
                for a in claude_args {
                    args.extend(split_args(a));
                }
                match find_claude(env) {
                    Some((exe, true)) => Ok((exe, args)),
                    Some((_, false)) | None => {
                        // claude.cmd など：cmd を通す（JS 版と同じ形の行）
                        let q = |a: &String| {
                            if !a.is_empty() && a.chars().all(|c| c.is_ascii_alphanumeric() || "_-./:\\*@=".contains(c)) {
                                a.clone()
                            } else {
                                format!("\"{}\"", a.replace('"', ""))
                            }
                        };
                        let line = std::iter::once("claude".to_string()).chain(args.iter().map(q)).collect::<Vec<_>>().join(" ");
                        Ok((win_shell(), vec!["/d".into(), "/c".into(), line]))
                    }
                }
            }
            "custom" => {
                let c = sess.command.clone().ok_or_else(|| anyhow!("custom には command が必要です"))?;
                Ok((win_shell(), vec!["/d".into(), "/c".into(), c]))
            }
            _ => Ok((sys_tool("WindowsPowerShell\\v1.0\\powershell.exe"), vec!["-NoLogo".into()])),
        }
    }

    /// 戻り値：新しく起動したら、その起動の番号（gen）。すでに動いていたら None
    pub fn start(&self, sess: &Session, opts: StartOpts) -> Result<Option<u64>> {
        if self.is_running(&sess.id) {
            return Ok(None);
        }
        let cwd = PathBuf::from(&sess.cwd);
        if sess.cwd.is_empty() || !cwd.is_dir() {
            bail!("作業フォルダには、フォルダを指定してください：{}", if sess.cwd.is_empty() { "（なし）" } else { &sess.cwd });
        }
        #[cfg(test)]
        {
            let mut mg = self.mock.lock();
            if let Some(m) = mg.as_mut() {
                let mut flat: Vec<String> = Vec::new();
                if sess.kind == "claude" {
                    let has_conv = m.has_conversation.unwrap_or_else(|| Self::has_conversation(sess));
                    if has_conv {
                        flat.extend(["--resume".to_string(), sess.id.clone()]);
                    } else {
                        flat.extend(["--session-id".to_string(), sess.id.clone()]);
                    }
                    flat.extend(sess.args.iter().cloned());
                    for a in &opts.claude_args {
                        flat.extend(split_args(a));
                    }
                }
                m.started.push((sess.id.clone(), flat));
                m.running.insert(sess.id.clone());
                return Ok(Some(0));
            }
        }
        let mut env = child_env(clean_env());
        env.retain(|(k, _)| !["TERM", "COLORTERM", "BL_HUB_SESSION"].iter().any(|x| k.eq_ignore_ascii_case(x)));
        env.push(("TERM".into(), "xterm-256color".into()));
        env.push(("COLORTERM".into(), "truecolor".into()));
        for (k, v) in opts.extra_env {
            env.retain(|(x, _)| !x.eq_ignore_ascii_case(&k));
            env.push((k, v));
        }
        env.push(("BL_HUB_SESSION".into(), sess.id.clone()));
        let (prog, args) = Self::command_for(sess, &opts.claude_args, &env)?;

        let (cols, rows) = (opts.cols.max(2), opts.rows.max(2));
        let pair = native_pty_system().openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })?;
        let mut cmd = CommandBuilder::new(prog.as_os_str());
        cmd.args(&args);
        cmd.cwd(&cwd);
        cmd.env_clear();
        for (k, v) in &env {
            cmd.env(k, v);
        }
        let mut child = pair.slave.spawn_command(cmd)?;
        drop(pair.slave);
        let reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        let pid = child.process_id();
        let gen = self.next_gen.fetch_add(1, Ordering::SeqCst);
        let rec = Arc::new(PtyRec {
            writer: Mutex::new(writer),
            line: Mutex::default(),
            master: Mutex::new(Some(pair.master)),
            killer: Mutex::new(child.clone_killer()),
            buf: Mutex::new((String::new(), 0)),
            screen: Mutex::new(vt100::Parser::new(rows, cols, SCREEN_SCROLLBACK)),
            output_rev: AtomicU64::new(0),
            prompt_cache: Mutex::new(None),
            stale_to: AtomicU64::new(0),
            screen_bad: AtomicBool::new(false),
            rebuilt: AtomicU64::new(0),
            alt_screen: AtomicBool::new(false),
            esc_tail: Mutex::default(),
            rebuilt_note: Some((sess.id.clone(), self.tx.clone())),
            fed_in: AtomicU64::new(0),
            fed_done: AtomicU64::new(0),
            rebuilt_sign: Mutex::new(RebuiltSign::default()),
            #[cfg(test)]
            test_panic: std::sync::atomic::AtomicU8::new(0),
            resized_at: AtomicI64::new(now_ms()),
            last_output_at: AtomicI64::new(now_ms()),
            started_at: now_ms(),
            exited: AtomicBool::new(false),
            pid,
            claude: sess.kind == "claude",
            gen,
            input: Mutex::new(None),
            #[cfg(windows)]
            job: pid.and_then(job::Job::for_pid),
        });
        self.map.write().insert(sess.id.clone(), rec.clone());

        // 出力を読む糸
        let id = sess.id.clone();
        let tx = self.tx.clone();
        let r2 = rec.clone();
        std::thread::Builder::new().name(format!("pty-read-{}", &id[..id.len().min(8)])).spawn(move || {
            let mut reader = reader;
            let mut chunk = vec![0u8; 64 * 1024];
            let mut pending: Vec<u8> = Vec::new();
            let mut tail: Vec<u8> = Vec::new();
            loop {
                let n = match reader.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                let (rebuilt, bad) = (r2.rebuilt.load(Ordering::SeqCst), r2.screen_bad.load(Ordering::SeqCst));
                // 再現 → 控えの順は変えない。入れ始めと足し終えを数える
                r2.fed_in.fetch_add(1, Ordering::SeqCst);
                let replies = {
                    let (row, col) = Self::feed_screen(&r2, &chunk[..n]);
                    terminal_replies(&mut tail, &chunk[..n], row, col)
                };
                let count = r2.rebuilt.load(Ordering::SeqCst);
                if count != rebuilt {
                    let _ = tx.send(PtyEvent::ScreenRebuilt { id: id.clone(), count, gen, fresh: !bad });
                } else if bad && !r2.screen_bad.load(Ordering::SeqCst) {
                    let _ = tx.send(PtyEvent::ScreenRedrawn { id: id.clone(), gen });
                }
                // 端末への問い合わせ（カーソルの位置・端末の種類）には、Hub が答える（画面に区画が無くても、止まらないように）。入力欄は変わらないので、人の 1 行の帳面には付けない
                if !replies.is_empty() {
                    let mut w = r2.writer.lock();
                    let _ = w.write_all(replies.as_bytes()).and_then(|_| w.flush());
                }
                pending.extend_from_slice(&chunk[..n]);
                let text = take_utf8(&mut pending);
                if text.is_empty() {
                    r2.fed_done.fetch_add(1, Ordering::SeqCst);
                    continue;
                }
                // 控えに足すのと、通しの番号を決めるのは、同じ鍵の中で行う（描き直しの控えと、知らせの順がずれないように）
                let mut b = r2.buf.lock();
                let end = Self::feed_buf(&r2, &mut b, &text);
                r2.fed_done.fetch_add(1, Ordering::SeqCst);
                let _ = tx.send(PtyEvent::Data { id: id.clone(), text, end, gen });
                drop(b);
            }
        })?;

        // 終わりを待つ糸
        let id = sess.id.clone();
        let tx = self.tx.clone();
        let r3 = rec.clone();
        std::thread::Builder::new().name(format!("pty-wait-{}", &id[..id.len().min(8)])).spawn(move || {
            let code = child.wait().map(|s| s.exit_code() as i64).unwrap_or(-1);
            r3.exited.store(true, Ordering::SeqCst);
            // 打鍵の列を閉じる（列の糸が終わり、この記録を手放す。持ち合ったまま残らないように）
            r3.input.lock().take();
            // 疑似端末を閉じる（読む糸に、終わりを知らせる）
            r3.master.lock().take();
            let ms = now_ms() - r3.started_at;
            let _ = tx.send(PtyEvent::Exit { id, code, ms, gen });
        })?;
        Ok(Some(gen))
    }

    /// 出力を、端末の再現に入れる（カーソルの位置を返す）。再現が壊れても、出力の読み取りは止めない：作り直し、
    /// 画面全体が描き直されるまでは「当てにならない」とする（描き直されたと言えるのは redraws_whole_screen の並びだけ）
    fn feed_screen(r: &PtyRec, chunk: &[u8]) -> (u16, u16) {
        r.last_output_at.store(now_ms(), Ordering::SeqCst);
        let text = String::from_utf8_lossy(chunk);
        // 別の画面にいるかは、端末の再現とは別に数える（作り直した再現は、元の画面から始まるため）。またがった並びは、前の末尾と合わせて見る
        let alt = {
            let mut tail = r.esc_tail.lock();
            let joined = format!("{tail}{text}");
            let alt = alt_screen_after(r.alt_screen.load(Ordering::SeqCst), &joined);
            // 持ち越す末尾は、前の末尾といまの出力をつないだ字から作る（3 つ以上に分かれた並びも、つながる）
            let mut cut = joined.len().saturating_sub(ESC_TAIL);
            while !joined.is_char_boundary(cut) {
                cut += 1;
            }
            *tail = joined[cut..].to_string();
            alt
        };
        r.alt_screen.store(alt, Ordering::SeqCst);
        let mut sc = r.screen.lock();
        let fed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            #[cfg(test)]
            Self::test_stop(r, TEST_STOP_FEED);
            sc.process(chunk)
        }));
        if fed.is_err() {
            // 画面への知らせは、出力の糸が、回数の前後を比べて送る
            let (rows, cols) = sc.screen().size();
            Self::rebuild_screen(r, &mut sc, rows, cols);
        } else if r.screen_bad.load(Ordering::SeqCst) && redraws_whole_screen(&text, alt) {
            r.screen_bad.store(false, Ordering::SeqCst);
        }
        r.output_rev.fetch_add(1, Ordering::SeqCst);
        sc.screen().cursor_position()
    }
    /// 端末の再現を rows×cols で作り直して、印を立てる（作り直した回数を数える）。回数と、印がこの作り直しで新しく立ったかを返す。
    /// 別の画面にいるかの数え（alt_screen・esc_tail）は、残す
    fn rebuild_screen(r: &PtyRec, sc: &mut vt100::Parser, rows: u16, cols: u16) -> (u64, bool) {
        *sc = vt100::Parser::new(rows, cols, SCREEN_SCROLLBACK);
        Self::reset_sign(r);
        let fresh = !r.screen_bad.swap(true, Ordering::SeqCst);
        let count = r.rebuilt.fetch_add(1, Ordering::SeqCst) + 1;
        r.output_rev.fetch_add(1, Ordering::SeqCst);
        (count, fresh)
    }

    /// 出力の外で作り直したことを、画面に知らせる（区画の「連絡を止めています」と記録。出力の糸の知らせは、出力のときだけのため）
    fn note_rebuilt(r: &PtyRec, (count, fresh): (u64, bool)) {
        if let Some((id, tx)) = &r.rebuilt_note {
            let _ = tx.send(PtyEvent::ScreenRebuilt { id: id.clone(), count, gen: r.gen, fresh });
        }
    }

    /// 端末の再現を読む。読む途中で止まったら、いまの大きさで作り直して印を立て、画面にも知らせて、None を返す
    fn read_screen<T>(r: &PtyRec, stop: u8, f: impl FnOnce(&vt100::Screen) -> T) -> Option<T> {
        let mut sc = r.screen.lock();
        let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            #[cfg(test)]
            Self::test_stop(r, stop);
            f(sc.screen())
        }));
        #[cfg(not(test))]
        let _ = stop;
        match read {
            Ok(v) => Some(v),
            Err(_) => {
                let (rows, cols) = sc.screen().size();
                let n = Self::rebuild_screen(r, &mut sc, rows, cols);
                drop(sc);
                Self::note_rebuilt(r, n);
                None
            }
        }
    }

    /// 試験：印の所で、端末の再現の中で止まる（1 回だけ）
    #[cfg(test)]
    fn test_stop(r: &PtyRec, at: u8) {
        if r.test_panic.fetch_and(!at, Ordering::SeqCst) & at != 0 {
            panic!("試験：端末の再現の中で止まる");
        }
    }

    /// 出力を、控えに足す（通しのバイト数を返す）
    fn feed_buf(r: &PtyRec, b: &mut (String, u64), text: &str) -> u64 {
        b.0.push_str(text);
        b.1 += text.len() as u64;
        // 毎回切ると重いので、上限の 1.5 倍を超えたら、上限まで切る
        if b.0.len() > BUF_MAX + BUF_MAX / 2 {
            trim_front(&mut b.0, BUF_MAX);
        }
        r.output_rev.fetch_add(1, Ordering::SeqCst);
        b.1
    }

    pub fn write(&self, id: &str, data: &str) -> bool {
        #[cfg(test)]
        {
            let mut mg = self.mock.lock();
            if let Some(m) = mg.as_mut() {
                if !m.running.contains(id) || m.fail_writes {
                    return false;
                }
                m.writes.push((id.to_string(), data.to_string()));
                return true;
            }
        }
        let Some(r) = self.get(id) else { return false };
        if r.exited.load(Ordering::SeqCst) {
            return false;
        }
        let mut w = r.writer.lock();
        // Hub・AI の入力：人の打ちかけの行に混ざったことを、書いた順で帳面に付ける（不変条件 20）
        r.line.lock().other(data);
        w.write_all(data.as_bytes()).and_then(|_| w.flush()).is_ok()
    }

    /// 人の打鍵を書く。書き手の鍵の中で、帳面にも付ける。Enter で終わった 1 行を返す
    fn write_human(r: &PtyRec, data: &str, mark: Mark, asking: bool) -> Option<Line> {
        let mut w = r.writer.lock();
        // 会話での承認は、Claude Code のセッションだけ。確認の画面は、打鍵のたびに見る（控えは使わない。承認の形になりえない行の文字だけは省く）
        let line = if r.claude {
            let look = r.line.lock().needs_look(data, mark);
            // 画面を読む途中で止まったときは、確認が見えているとみなす（止める側）
            // 作り直しの印のあいだは、エージェントの入力を止めるのと同じ見方でも見る（打鍵は断らない。承認の行に数えないだけ）
            let prompt = look
                && (asking
                    || looks_like_permission_prompt(&Self::prompt_text_rec(r))
                    || Self::screen_text_checked(r).map_or(true, |t| looks_like_permission_prompt(&t))
                    || Self::rebuilt_hold_rec(r));
            r.line.lock().human(data, mark, prompt, now_ms())
        } else {
            None
        };
        w.write_all(data.as_bytes()).and_then(|_| w.flush()).ok().and(line)
    }

    /// 人の打鍵を、届いた順に書く（セッションごとの 1 本の糸。書けずに止まっても、ほかのセッションの打鍵を止めない）
    /// mark：画面が付けた打鍵の印（貼り付け・IME の確定など。会話での承認に使う）
    pub fn write_ordered(&self, id: &str, data: String, mark: Mark) -> bool {
        let Some(r) = self.get(id) else { return false };
        if r.exited.load(Ordering::SeqCst) {
            return false;
        }
        let mut q = r.input.lock();
        if q.is_none() {
            let (tx, rx) = std::sync::mpsc::channel::<(String, Mark)>();
            let r2 = r.clone();
            let (id, events, hook) = (id.to_string(), self.tx.clone(), self.asking.clone());
            let _ = std::thread::Builder::new().name("pty-input".into()).spawn(move || {
                for (d, mark) in rx {
                    if r2.exited.load(Ordering::SeqCst) {
                        break;
                    }
                    // 承認のつもりの行を送る Enter のときだけ、Claude Code 自身の状態も見る（書き手の鍵を取る前に）
                    let asking = r2.claude && d == "\r" && r2.line.lock().looks_meant() && hook.get().is_some_and(|f| f(&id));
                    if let Some(line) = Self::write_human(&r2, &d, mark, asking).filter(|l| chatapprove::looks_meant(&l.text)) {
                        let _ = events.send(PtyEvent::HumanLine { id: id.clone(), line, gen: r2.gen });
                    }
                }
            });
            *q = Some(tx);
        }
        q.as_ref().map(|tx| tx.send((data, mark)).is_ok()).unwrap_or(false)
    }

    pub fn resize(&self, id: &str, cols: u16, rows: u16) {
        let Some(r) = self.get(id) else { return };
        if r.exited.load(Ordering::SeqCst) || cols <= 1 || rows <= 1 {
            return;
        }
        if let Some(m) = r.master.lock().as_ref() {
            let _ = m.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
        }
        // 大きさを変える途中で止まったら、新しい大きさで作り直して印を立て、画面に知らせる
        let rebuilt = {
            let mut sc = r.screen.lock();
            let sized = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                #[cfg(test)]
                Self::test_stop(&r, TEST_STOP_RESIZE);
                sc.screen_mut().set_size(rows, cols)
            }));
            r.resized_at.store(now_ms(), Ordering::SeqCst);
            r.output_rev.fetch_add(1, Ordering::SeqCst);
            sized.is_err().then(|| Self::rebuild_screen(&r, &mut sc, rows, cols))
        };
        if let Some(n) = rebuilt {
            Self::note_rebuilt(&r, n);
        }
    }

    /// 端末の出力の控え（画面を開き直したときに描き直す）。末尾 BUF_MAX バイトと、通しのバイト数と、起動の番号。
    /// 控えの末尾に、いまの入力のモード（貼り付けの囲み・マウスの報告など）を付ける（控えが切れて、起動時の設定が入っていないことがあるため。末尾なので、控えの中の古い指定に勝つ）。
    pub fn snapshot(&self, id: &str) -> (String, u64, u64) {
        let Some(r) = self.get(id) else { return (String::new(), 0, 0) };
        let b = r.buf.lock();
        // 読む途中で止まったら、モードの字は空にして、控えは返す（画面を開けなくならないように。作り直して印を立てる）
        let modes = Self::read_screen(&r, TEST_STOP_MODES, |sc| String::from_utf8_lossy(&sc.input_mode_formatted()).to_string()).unwrap_or_default();
        let mut start = b.0.len().saturating_sub(BUF_MAX);
        while !b.0.is_char_boundary(start) {
            start += 1;
        }
        // 控えが切れているときは、次の行の頭から描き直す（行や色の制御の途中から始めない）
        if start > 0 {
            if let Some(i) = b.0[start..].find('\n') {
                start += i + 1;
            }
        }
        (format!("{}{modes}", &b.0[start..]), b.1, r.gen)
    }

    /// Claude Code のセッションとして起動したか
    pub fn is_claude(&self, id: &str) -> bool {
        self.get(id).map(|r| r.claude).unwrap_or(false)
    }

    /// いま動いている（または最後に動いた）起動の番号
    pub fn gen_of(&self, id: &str) -> u64 {
        self.get(id).map(|r| r.gen).unwrap_or(0)
    }

    /// 控えの大きさ（バイト）。「描画が済んだか」の目安。
    pub fn snapshot_len(&self, id: &str) -> usize {
        #[cfg(test)]
        if let Some(m) = self.mock.lock().as_ref() {
            return m.snapshot_len;
        }
        self.get(id).map(|r| r.buf.lock().0.len()).unwrap_or(0)
    }

    fn read_text_rec(r: &PtyRec, max_chars: usize) -> String {
        Self::text_from(r, 0, max_chars)
    }
    /// 確認の画面を探す文字：控えの末尾 2,500 字。ただし、消えたと確かめた所（stale_to）より後だけ
    fn prompt_text_rec(r: &PtyRec) -> String {
        Self::text_from(r, r.stale_to.load(Ordering::SeqCst), 2500)
    }
    /// 控えの、通しのバイト数 from より後の、末尾の文字
    fn text_from(r: &PtyRec, from: u64, max_chars: usize) -> String {
        // 鍵を持つのは、末尾を写すあいだだけ（出力を読む糸を止めない）。確認の検出に使うのは、末尾の数千字なので、末尾 128KB で足りる
        let tail = {
            let b = r.buf.lock();
            let kept_from = b.1.saturating_sub(b.0.len() as u64);
            let mut start = b.0.len().saturating_sub(128 * 1024).max(from.saturating_sub(kept_from) as usize).min(b.0.len());
            while !b.0.is_char_boundary(start) {
                start += 1;
            }
            b.0[start..].to_string()
        };
        tail_utf16(&plain_text(after_last_clear(&tail)), max_chars).to_string()
    }

    /// 端末の再現を作り直したあと（画面全体が描き直されるまで）、エージェントの入力を止めるか。
    /// 最後に画面を全部消した所より後の控えを全部見て（確認の語の見方は、控えの末尾を見るときと同じ）、語があれば止める。
    /// その所が控えの中で決められないとき・控えが再現に追いついていないときも止める。人のキーの入力は断らない
    /// （人の打鍵は、会話での承認の行に数えるかだけを、ここで見る）
    pub fn rebuilt_hold(&self, id: &str) -> bool {
        self.get(id).is_some_and(|r| Self::rebuilt_hold_rec(&r))
    }
    fn rebuilt_hold_rec(r: &PtyRec) -> bool {
        r.screen_bad.load(Ordering::SeqCst) && Self::rebuilt_text(r, None).is_none_or(|t| permission_prompt_anywhere(&t))
    }
    /// 作り直しのあとの止めを、しるしも使って見る（use_sign：しるしを使ってよいか。決めるのは呼ぶ側〔Hub::rebuilt_hold〕）。
    /// しるしを使うときは、しるしの所より前の出力を見ない。ほかの止める形（所が決められない・別の画面・控えの追いつき）は同じ
    pub fn rebuilt_hold_signed(&self, id: &str, use_sign: bool) -> bool {
        self.get(id).is_some_and(|r| {
            let sign = if use_sign { Some(r.rebuilt_sign.lock().sign).filter(|s| *s > 0) } else { None };
            r.screen_bad.load(Ordering::SeqCst) && Self::rebuilt_text(&r, sign).is_none_or(|t| permission_prompt_anywhere(&t))
        })
    }
    /// 作り直した：時刻を控え、しるしを外す
    fn reset_sign(r: &PtyRec) {
        let mut g = r.rebuilt_sign.lock();
        g.rebuilt_ms = now_ms();
        g.sign = 0;
    }
    /// 控えの終わりと、その時刻を記録する（Claude Code の状態を読む前に呼ぶ。しるしの所を決めるのに使う）
    pub fn mark_output(&self, id: &str) {
        let Some(r) = self.get(id) else { return };
        // 時刻は、控えの終わりを読んだあとに取る（その時刻には、そこまでの出力が控えにあった）
        let (end, ms) = {
            let b = r.buf.lock();
            (b.1, now_ms())
        };
        let mut g = r.rebuilt_sign.lock();
        g.marks.push_back((ms, end));
        while g.marks.len() > SIGN_MARKS {
            g.marks.pop_front();
        }
    }
    /// 作り直しの印があれば、作り直した時刻
    pub fn rebuilt_since(&self, id: &str) -> Option<i64> {
        let r = self.get(id)?;
        let g = r.rebuilt_sign.lock();
        r.screen_bad.load(Ordering::SeqCst).then_some(g.rebuilt_ms)
    }
    /// Claude Code が、作り直しより後の時刻 t に idle と書いた：t 以前に記録した控えの終わりを、しるしの所にする
    /// （そこまでの出力は t より前に控えにあり、t には確認が開いていなかった）。t 以前の記録が無ければ、しるしにしない
    pub fn set_rebuilt_sign(&self, id: &str, t: i64) {
        let Some(r) = self.get(id) else { return };
        let mut g = r.rebuilt_sign.lock();
        if !r.screen_bad.load(Ordering::SeqCst) || t <= g.rebuilt_ms {
            return;
        }
        if let Some(pos) = g.marks.iter().filter(|m| m.0 <= t).map(|m| m.1).max() {
            g.sign = g.sign.max(pos);
        }
    }
    /// しるしがあるか
    pub fn has_rebuilt_sign(&self, id: &str) -> bool {
        self.get(id).is_some_and(|r| r.rebuilt_sign.lock().sign > 0)
    }
    /// 出力を再現に入れ始めた回数と、控えに足し終えた回数
    fn fed_counts(r: &PtyRec) -> (u64, u64) {
        (r.fed_in.load(Ordering::SeqCst), r.fed_done.load(Ordering::SeqCst))
    }
    /// 作り直しのあとに見る字：控えの末尾 REBUILT_WINDOW の中で、最後に画面を全部消した所（ESC[2J・ESC c）より後。
    /// その所が無いときは、起動のはじめ（控えが全部残っているとき）か、確かめた所（stale_to）より後。
    /// いま別の画面にいる・所が決められない・所の後に別の画面の出入りがある・控えが再現に追いついていない
    /// （写す前と後の両方で見る）ときは None（決められない）。sign（しるしの所）があれば、そこより前も見ない
    fn rebuilt_text(r: &PtyRec, sign: Option<u64>) -> Option<String> {
        if r.alt_screen.load(Ordering::SeqCst) {
            return None;
        }
        let (raw, known_from, whole, caught, sign_from) = {
            let b = r.buf.lock();
            let fed = Self::fed_counts(r);
            let kept_from = b.1.saturating_sub(b.0.len() as u64);
            let mut start = b.0.len().saturating_sub(REBUILT_WINDOW);
            while !b.0.is_char_boundary(start) {
                start += 1;
            }
            let stale = r.stale_to.load(Ordering::SeqCst);
            let known_from = (stale >= kept_from + start as u64).then(|| {
                let mut from = ((stale - kept_from) as usize).min(b.0.len());
                while !b.0.is_char_boundary(from) {
                    from += 1;
                }
                from - start
            });
            let sign_from = sign.filter(|s| *s >= kept_from + start as u64).map(|s| {
                let mut from = ((s - kept_from) as usize).min(b.0.len());
                while !b.0.is_char_boundary(from) {
                    from += 1;
                }
                from - start
            });
            let raw = b.0[start..].to_string();
            (raw, known_from, kept_from == 0 && start == 0, fed.0 == fed.1 && Self::fed_counts(r) == fed, sign_from)
        };
        if !caught {
            return None;
        }
        let at = match last_full_clear(&raw) {
            Some(c) => c,
            None if whole => 0,
            None => known_from?,
        };
        let at = sign_from.map_or(at, |s| at.max(s));
        let t = &raw[at..];
        (!switches_screen(t)).then(|| plain_text(t))
    }
    /// 作り直しのあとの止めを、人が外す（画面で確かめたとき）：ここまでの出力は確かめたとし、印を外す。外したら Some(true)。
    /// 印があって、再現に入ったのに控えにまだ無い出力があるときは、外さない（None。少し待って、もう一度押してもらう）
    pub fn clear_rebuilt(&self, id: &str) -> Option<bool> {
        let Some(r) = self.get(id) else { return Some(false) };
        let b = r.buf.lock();
        let fed = Self::fed_counts(&r);
        if fed.0 != fed.1 && r.screen_bad.load(Ordering::SeqCst) {
            return None;
        }
        r.stale_to.fetch_max(b.1, Ordering::SeqCst);
        r.output_rev.fetch_add(1, Ordering::SeqCst);
        Some(r.screen_bad.swap(false, Ordering::SeqCst))
    }

    /// いま見えている画面の字。読む途中で止まったら None（作り直して印を立てる）
    fn screen_text_checked(r: &PtyRec) -> Option<String> {
        Self::read_screen(r, TEST_STOP_READ, |sc| sc.contents())
    }
    /// いま見えている画面の字。読めなかったときは空（印が立つので、エージェントの入力は rebuilt_hold で止まる）
    fn screen_text_rec(r: &PtyRec) -> String {
        Self::screen_text_checked(r).unwrap_or_default()
    }

    /// 確認の画面を探す文字（read_text と同じ作り。消えたと確かめた所より後だけ）
    pub fn prompt_text(&self, id: &str) -> String {
        #[cfg(test)]
        if let Some(t) = self.mocked(id, |m| m.read_text.clone()) {
            return tail_utf16(&t, 2500).to_string();
        }
        let Some(r) = self.get(id) else { return String::new() };
        Self::prompt_text_rec(&r)
    }

    /// 控えの文字にだけ、確認の語が残っているとき：確認の画面は消えたと言えるなら、ここまでの文字を「もう見ない」とする（true を返す）。
    /// Claude Code は、確認を消すとき、画面全体でなく行ごとに消す。仕事が終わって出力が止まると、控えの末尾に、消えた確認の文字が残り続ける。
    /// 消えたと言えるのは、次の全部がそろうときだけ（1 つでも欠ければ false。呼ぶ側は、Claude Code 自身の状態が idle なのも確かめる）：
    /// 端末の再現が壊れていない・見えている画面の全体に確認の跡が無い・画面の下の方に入力欄が見えている（確認のあいだは描かれない）・
    /// 出力も窓の大きさも 2 秒変わっていない。
    /// 消すのは、確かめたときまでの文字だけ。あとから出る確認は、必ずその後の出力に描かれるので、見落とさない。
    pub fn drop_stale_prompt(&self, id: &str) -> bool {
        #[cfg(test)]
        if self.mocked(id, |_| ()).is_some() {
            return false;
        }
        let Some(r) = self.get(id) else { return false };
        // 控えの鍵の中で、画面 → 静かさ の順に見る（見ているあいだに届いた出力は、届いた時刻が新しくなるので、false になる）
        let b = r.buf.lock();
        let screen = Self::screen_text_rec(&r);
        if r.screen_bad.load(Ordering::SeqCst) || !no_prompt_trace(&screen) || !input_box_visible(&screen) {
            return false;
        }
        let quiet = now_ms() - r.last_output_at.load(Ordering::SeqCst).max(r.resized_at.load(Ordering::SeqCst));
        if quiet < STALE_QUIET_MS || r.exited.load(Ordering::SeqCst) {
            return false;
        }
        r.stale_to.store(b.1, Ordering::SeqCst);
        r.output_rev.fetch_add(1, Ordering::SeqCst);
        true
    }

    /// 画面の文字（制御を除く）。JS 版の readText と同じ作り：最後に画面を消したあとの出力を、文字に直す。
    pub fn read_text(&self, id: &str, max_chars: usize) -> String {
        #[cfg(test)]
        if let Some(t) = self.mocked(id, |m| tail_utf16(&m.read_text, max_chars).to_string()) {
            return t;
        }
        let Some(r) = self.get(id) else { return String::new() };
        Self::read_text_rec(&r, max_chars)
    }

    /// いま見えている画面（端末の再現）。確認の画面の検出に、read_text と合わせて使う。
    pub fn screen_text(&self, id: &str) -> String {
        #[cfg(test)]
        if let Some(t) = self.mocked(id, |m| m.read_text.clone()) {
            return t;
        }
        let Some(r) = self.get(id) else { return String::new() };
        Self::screen_text_rec(&r)
    }

    /// 確認の画面が見えているか（**見るだけの画面〔オフィス〕用**）：出力や画面サイズが変わっていない間は前回の結果を返す。
    /// 控えは、出力の書き足しと番号の進みの間に古い結果を返しうるので、**入力の安全の検査には使わない**（`Hub::prompt_visible` は毎回見る）。
    pub fn prompt_visible_cached(&self, id: &str) -> bool {
        self.prompt_visible_with(id, looks_like_permission_prompt)
    }

    fn prompt_visible_with<F>(&self, id: &str, check: F) -> bool
    where
        F: Fn(&str) -> bool,
    {
        let Some(r) = self.get(id) else { return false };
        let rev = r.output_rev.load(Ordering::SeqCst);
        if let Some((cached_rev, val)) = *r.prompt_cache.lock() {
            if cached_rev == rev {
                return val;
            }
        }
        let val = check(&Self::prompt_text_rec(&r)) || check(&Self::screen_text_rec(&r));
        if r.output_rev.load(Ordering::SeqCst) == rev {
            *r.prompt_cache.lock() = Some((rev, val));
        }
        val
    }

    /// いまの起動の時刻（動いていなければ None。数字の「動いた時間」に使う）
    pub fn started_at(&self, id: &str) -> Option<i64> {
        #[cfg(test)]
        if let Some(m) = self.mock.lock().as_ref() {
            return m.running.contains(id).then_some(0);
        }
        self.get(id).filter(|r| !r.exited.load(Ordering::SeqCst)).map(|r| r.started_at)
    }

    pub fn last_output_at(&self, id: &str) -> i64 {
        #[cfg(test)]
        if let Some(m) = self.mock.lock().as_ref() {
            return m.last_output_at.unwrap_or_else(now_ms);
        }
        self.get(id).map(|r| r.last_output_at.load(Ordering::SeqCst)).unwrap_or(0)
    }

    pub fn pid(&self, id: &str) -> Option<u32> {
        self.get(id).filter(|r| !r.exited.load(Ordering::SeqCst)).and_then(|r| r.pid)
    }

    /// 止める：ジョブごと終える（claude が起こした子のプロセスも、まとめて）。念のため taskkill /T も行い、最後に、直接止める。
    pub fn stop(&self, id: &str) {
        #[cfg(test)]
        {
            let mut mg = self.mock.lock();
            if let Some(m) = mg.as_mut() {
                m.running.remove(id);
                return;
            }
        }
        let Some(r) = self.get(id) else { return };
        if r.exited.load(Ordering::SeqCst) {
            return;
        }
        #[cfg(windows)]
        if let Some(j) = &r.job {
            j.terminate();
        }
        if let Some(pid) = r.pid {
            let _ = std::process::Command::new(sys_tool("taskkill.exe"))
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .creation_flags_no_window()
                .spawn();
        }
        let r2 = r.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(3));
            if !r2.exited.load(Ordering::SeqCst) {
                let _ = r2.killer.lock().kill();
            }
        });
    }

    pub fn stop_all(&self) {
        let ids: Vec<String> = self.map.read().keys().cloned().collect();
        for id in ids {
            self.stop(&id);
        }
    }

    pub fn forget(&self, id: &str) {
        self.stop(id);
        self.map.write().remove(id);
    }

    /// 動いているセッションと、その pid（メモリの表示用）
    pub fn running_pids(&self) -> Vec<(String, u32)> {
        self.map
            .read()
            .iter()
            .filter(|(_, r)| !r.exited.load(Ordering::SeqCst))
            .filter_map(|(k, r)| r.pid.map(|p| (k.clone(), p)))
            .collect()
    }
}

/// 窓を出さずに起動する（taskkill など）
trait NoWindow {
    fn creation_flags_no_window(&mut self) -> &mut Self;
}
impl NoWindow for std::process::Command {
    fn creation_flags_no_window(&mut self) -> &mut Self {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            self.creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        }
        #[cfg(not(windows))]
        {
            self
        }
    }
}

/// 控えの字を、読む字に直す：制御を除き、行の末の空白を落とし、3 つ以上続く改行を 2 つに詰める
fn plain_text(raw: &str) -> String {
    let t = strip_ansi(raw);
    let joined = t.split('\n').map(|l| l.trim_end()).collect::<Vec<_>>().join("\n");
    let mut squeezed = String::with_capacity(joined.len());
    let mut nl = 0;
    for c in joined.chars() {
        if c == '\n' {
            nl += 1;
            if nl <= 2 {
                squeezed.push(c);
            }
        } else {
            nl = 0;
            squeezed.push(c);
        }
    }
    squeezed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_env_is_removed() {
        for k in ["CLAUDECODE", "CLAUDE_PID", "CLAUDE_CODE_CHILD_SESSION", "CLAUDE_CODE_SESSION_ID", "CLAUDE_CODE_ENTRYPOINT", "CLAUDE_CODE_PARENT_X"] {
            assert!(is_session_env(k), "{k}");
        }
        // 大文字・小文字を区別せずに除く（Windows の決まり）
        for k in ["claudecode", "Claude_Pid", "claude_code_session_id", "CLAUDE_CODE_child_session"] {
            assert!(is_session_env(k), "{k}");
        }
        for k in ["BLH_TOKEN", "blh_token", "Blh_Secret"] {
            assert!(is_hub_secret_env(k), "{k}");
        }
        for k in ["CLAUDE_CONFIG_DIR", "claude_config_dir", "PATH", "CLAUDE_CODE_USE_BEDROCK"] {
            assert!(!is_session_env(k), "{k}");
            assert!(keep_for_child(k), "{k}");
        }
        for k in ["WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", "webview2_user_data_folder", "CLAUDECODE", "BLH_TOKEN"] {
            assert!(!keep_for_child(k), "{k}");
        }
        let env = child_env(vec![("nodefaultcurrentdirectoryinexepath".into(), "0".into())]);
        let hits: Vec<_> = env.iter().filter(|(k, _)| k.eq_ignore_ascii_case("NoDefaultCurrentDirectoryInExePath")).collect();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].1, "1");
    }

    #[test]
    fn child_env_drops_relative_path_entries() {
        let env = child_env(vec![("PATH".into(), "C:\\bin;.;relative\\x;\\\\srv\\share;\\\\?\\C:\\dev;\"D:\\q\"".into())]);
        let p = env.iter().find(|(k, _)| k == "Path").unwrap().1.clone();
        assert_eq!(p, "C:\\bin;\\\\srv\\share;\"D:\\q\"");
        assert!(env.iter().any(|(k, v)| k == "NoDefaultCurrentDirectoryInExePath" && v == "1"));
    }

    #[test]
    fn utf8_split_across_reads() {
        let bytes = "あいう".as_bytes();
        let mut p = bytes[..4].to_vec();
        assert_eq!(take_utf8(&mut p), "あ");
        assert_eq!(p.len(), 1);
        p.extend_from_slice(&bytes[4..]);
        assert_eq!(take_utf8(&mut p), "いう");
        let mut bad = vec![b'a', 0xff, b'b'];
        assert_eq!(take_utf8(&mut bad), "a\u{FFFD}b");
    }

    #[test]
    fn args_are_split_like_a_command_line() {
        assert_eq!(split_args("--model opus"), vec!["--model", "opus"]);
        assert_eq!(split_args("--allowedTools \"Bash(git:*) Read\""), vec!["--allowedTools", "Bash(git:*) Read"]);
        assert_eq!(split_args("  "), Vec::<String>::new());
    }

    /// 本物の ConPTY で、コマンドを動かして、出力を読めるか（手元で：cargo test spawn_real -- --ignored --nocapture）
    #[test]
    #[ignore]
    fn spawn_real() {
        let (tx, rx) = std::sync::mpsc::channel();
        let m = PtyManager::new(tx);
        let sess: Session = serde_json::from_value(serde_json::json!({
            "id": "11111111-2222-4333-8444-555555555555", "kind": "custom", "cwd": std::env::temp_dir().to_string_lossy(),
            "command": "echo hi-from-cmd && powershell -NoLogo -NoProfile -Command \"Write-Host ps-ok\""
        })).unwrap();
        m.start(&sess, StartOpts { cols: 100, rows: 30, claude_args: vec![], extra_env: vec![] }).unwrap();
        let t0 = std::time::Instant::now();
        while t0.elapsed() < std::time::Duration::from_secs(15) {
            if let Ok(PtyEvent::Exit { code, .. }) = rx.recv_timeout(std::time::Duration::from_millis(200)) {
                eprintln!("exit {code}");
                break;
            }
        }
        let (text, end, _) = m.snapshot(&sess.id);
        eprintln!("--- {end} bytes ---
{}
--- screen ---
{}", strip_ansi(&text), m.screen_text(&sess.id));
        assert!(text.contains("hi-from-cmd"));
        assert!(text.contains("ps-ok"));
    }

    #[test]
    fn answers_terminal_queries_once() {
        let mut tail = Vec::new();
        assert_eq!(terminal_replies(&mut tail, b"\x1b[6n", 0, 0), "\x1b[1;1R");
        assert_eq!(terminal_replies(&mut tail, b"abc", 2, 4), "");
        // 切れ目にまたがる
        assert_eq!(terminal_replies(&mut tail, b"x\x1b[", 0, 0), "");
        assert_eq!(terminal_replies(&mut tail, b"6n", 4, 9), "\x1b[5;10R");
        assert_eq!(terminal_replies(&mut tail, b"\x1b[c\x1b[0c\x1b[31m", 0, 0), "\x1b[?1;2c\x1b[?1;2c");
        // 1 回の読み取りで返す答えは 8 個まで
        let mut tail2 = Vec::new();
        let many = "\x1b[6n".repeat(12);
        assert_eq!(terminal_replies(&mut tail2, many.as_bytes(), 0, 0), "\x1b[1;1R".repeat(8));
    }

    #[test]
    fn npm_shim_is_resolved_to_the_exe() {
        let d = std::env::temp_dir().join(format!("blh-shim-{}", crate::util::random_hex(4)));
        let bin = d.join("node_modules").join("@x").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("claude.exe"), b"").unwrap();
        std::fs::write(d.join("claude.cmd"), "@ECHO off\r\nGOTO start\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\"%dp0%\\node_modules\\@x\\bin\\claude.exe\"   %*\r\n").unwrap();
        assert_eq!(resolve_npm_shim(&d.join("claude.cmd")), Some(bin.join("claude.exe")));
        // フォルダの外を指すものは使わない
        std::fs::write(d.join("evil.cmd"), "\"%dp0%\\..\\x.exe\" %*\r\n").unwrap();
        assert_eq!(resolve_npm_shim(&d.join("evil.cmd")), None);
        // node.exe に別のスクリプトを渡す行は使わない（閉じの " のあとが %* だけの行だけ）
        std::fs::write(d.join("node.exe"), b"").unwrap();
        std::fs::write(d.join("node-shim.cmd"), "\"%dp0%\\node.exe\" \"%dp0%\\cli.js\" %*\r\n").unwrap();
        assert_eq!(resolve_npm_shim(&d.join("node-shim.cmd")), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn start_rejects_file_as_cwd() {
        let d = std::env::temp_dir().join(format!("blh-pty-cwd-{}", crate::util::random_hex(4)));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("file.txt");
        std::fs::write(&f, "x").unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let m = PtyManager::new(tx);
        let sess: Session = serde_json::from_value(serde_json::json!({
            "id": "11111111-2222-4333-8444-555555555555",
            "kind": "shell",
            "cwd": f.to_string_lossy()
        }))
        .unwrap();
        assert!(m.start(&sess, StartOpts { cols: 80, rows: 24, claude_args: vec![], extra_env: vec![] }).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn trim_keeps_char_boundaries() {
        let mut s = "ああああ".to_string();
        trim_front(&mut s, 5);
        assert_eq!(s, "あ");
    }

    #[derive(Debug)]
    struct DummyKiller;
    impl ChildKiller for DummyKiller {
        fn kill(&mut self) -> std::io::Result<()> {
            Ok(())
        }
        fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
            Box::new(DummyKiller)
        }
    }

    impl PtyManager {
        /// 試験：出力の控えと端末の再現を本当に持つセッションを入れる
        pub(crate) fn test_screen(&self, id: &str, rows: u16, cols: u16) {
            let mut rec = make_test_rec(1, "");
            *rec.screen.lock() = vt100::Parser::new(rows, cols, SCREEN_SCROLLBACK);
            Arc::get_mut(&mut rec).unwrap().rebuilt_note = Some((id.to_string(), self.tx.clone()));
            self.map.write().insert(id.into(), rec);
        }
        /// 試験：起動し直したことにする（別の起動の回の記録に替える。画面の大きさは同じ）
        pub(crate) fn test_new_gen(&self, id: &str) {
            let old = self.get(id).unwrap();
            let (rows, cols) = old.screen.lock().screen().size();
            let mut rec = make_test_rec(old.gen + 1, "");
            *rec.screen.lock() = vt100::Parser::new(rows, cols, SCREEN_SCROLLBACK);
            Arc::get_mut(&mut rec).unwrap().rebuilt_note = Some((id.to_string(), self.tx.clone()));
            self.map.write().insert(id.into(), rec);
        }
        /// 試験：次に、印の所（TEST_STOP_*）で、端末の再現の中で止まるようにする
        pub(crate) fn test_stop_next(&self, id: &str, at: u8) {
            self.get(id).unwrap().test_panic.fetch_or(at, Ordering::SeqCst);
        }
        /// 試験：端末の再現の大きさ（行・桁）
        pub(crate) fn test_screen_size(&self, id: &str) -> (u16, u16) {
            self.get(id).unwrap().screen.lock().screen().size()
        }
        /// 試験：出力が ago ミリ秒前に届いたことにする
        pub(crate) fn test_output(&self, id: &str, out: &str, ago: i64) {
            self.test_output_screen_only(id, out, ago);
            self.test_output_buf_only(id, out);
        }
        /// 試験：出力を再現にだけ入れる（出力を読む糸の、入れ始めから控えに足し終えるまでのあいだ）
        pub(crate) fn test_output_screen_only(&self, id: &str, out: &str, ago: i64) {
            let r = self.get(id).unwrap();
            r.fed_in.fetch_add(1, Ordering::SeqCst);
            Self::feed_screen(&r, out.as_bytes());
            r.last_output_at.store(now_ms() - ago, Ordering::SeqCst);
        }
        /// 試験：再現に入れた出力を、控えに足す
        pub(crate) fn test_output_buf_only(&self, id: &str, out: &str) {
            let r = self.get(id).unwrap();
            let mut b = r.buf.lock();
            Self::feed_buf(&r, &mut b, out);
            r.fed_done.fetch_add(1, Ordering::SeqCst);
        }
        /// 試験：端末の再現が壊れて、作り直したことにする
        pub(crate) fn test_break_screen(&self, id: &str) {
            let r = self.get(id).unwrap();
            let (rows, cols) = r.screen.lock().screen().size();
            *r.screen.lock() = vt100::Parser::new(rows, cols, SCREEN_SCROLLBACK);
            Self::reset_sign(&r);
            r.screen_bad.store(true, Ordering::SeqCst);
            r.rebuilt.fetch_add(1, Ordering::SeqCst);
        }
        /// 試験：次の出力を入れるとき、端末の再現の中で止まるようにする
        pub(crate) fn test_panic_next(&self, id: &str) {
            self.test_stop_next(id, TEST_STOP_FEED);
        }
        /// 試験：作り直したあとの印と、作り直した回数
        pub(crate) fn test_rebuilt(&self, id: &str) -> (bool, u64) {
            let r = self.get(id).unwrap();
            (r.screen_bad.load(Ordering::SeqCst), r.rebuilt.load(Ordering::SeqCst))
        }
        pub(crate) fn test_resized(&self, id: &str, ago: i64) {
            self.get(id).unwrap().resized_at.store(now_ms() - ago, Ordering::SeqCst);
        }
    }

    fn make_test_rec(gen: u64, initial: &str) -> Arc<PtyRec> {
        let mut parser = vt100::Parser::new(24, 80, 0);
        parser.process(initial.as_bytes());
        Arc::new(PtyRec {
            writer: Mutex::new(Box::new(std::io::sink())),
            line: Mutex::default(),
            master: Mutex::new(None),
            killer: Mutex::new(Box::new(DummyKiller)),
            buf: Mutex::new((initial.to_string(), initial.len() as u64)),
            screen: Mutex::new(parser),
            output_rev: AtomicU64::new(0),
            prompt_cache: Mutex::new(None),
            stale_to: AtomicU64::new(0),
            screen_bad: AtomicBool::new(false),
            rebuilt: AtomicU64::new(0),
            alt_screen: AtomicBool::new(false),
            esc_tail: Mutex::default(),
            rebuilt_note: None,
            fed_in: AtomicU64::new(0),
            fed_done: AtomicU64::new(0),
            rebuilt_sign: Mutex::new(RebuiltSign::default()),
            #[cfg(test)]
            test_panic: std::sync::atomic::AtomicU8::new(0),
            resized_at: AtomicI64::new(0),
            last_output_at: AtomicI64::new(0),
            started_at: 0,
            exited: AtomicBool::new(false),
            pid: None,
            claude: true,
            gen,
            input: Mutex::new(None),
            #[cfg(windows)]
            job: None,
        })
    }

    #[test]
    fn rebuilding_outside_the_output_is_told_to_the_screen() {
        // 大きさを変える・画面の字を読む・モードを読む途中で止まったときも、作り直しを画面に知らせる（出力の糸の知らせは、出力のときだけ）
        let (tx, rx) = std::sync::mpsc::channel();
        let m = PtyManager::new(tx);
        m.test_screen("s1", 24, 80);
        m.test_output("s1", "hello\r\n", 9000);
        let next = || match rx.recv_timeout(std::time::Duration::from_millis(400)) {
            Ok(PtyEvent::ScreenRebuilt { id, count, gen, fresh }) => Some((id, count, gen, fresh)),
            _ => None,
        };
        m.test_stop_next("s1", TEST_STOP_RESIZE);
        m.resize("s1", 100, 30);
        assert_eq!(next(), Some(("s1".to_string(), 1, 1, true)));
        assert_eq!(m.test_screen_size("s1"), (30, 100), "新しい大きさで作り直す");
        m.test_stop_next("s1", TEST_STOP_READ);
        assert_eq!(m.screen_text("s1"), "");
        assert_eq!(next(), Some(("s1".to_string(), 2, 1, false)), "印が立ったままの作り直し");
        m.test_stop_next("s1", TEST_STOP_MODES);
        assert_eq!(m.snapshot("s1").0, "hello\r\n", "モードの字は空にして、控えは返す");
        assert_eq!(next(), Some(("s1".to_string(), 3, 1, false)));
        assert_eq!(m.test_rebuilt("s1"), (true, 3));
        // 止まらなければ、知らせない
        m.resize("s1", 90, 28);
        let _ = m.screen_text("s1");
        assert!(next().is_none());
        assert_eq!(m.test_screen_size("s1"), (28, 90));
    }

    #[test]
    fn human_keys_count_as_at_a_prompt_when_the_screen_cannot_be_read() {
        // 人の打鍵のときに画面を読む途中で止まったら、確認が見えているとみなす（止める側。会話での承認の行に数えない）
        let (m, next) = human_lines("", true, false);
        type_keys(&m, "決-12 承認\r");
        assert_eq!(next().expect("行").bad, None, "止まらなければ、人が打った行");
        let (m, next) = human_lines("", true, false);
        m.test_stop_next("s1", TEST_STOP_READ);
        type_keys(&m, "決-12 承認\r");
        assert_eq!(next().expect("行").bad, Some(chatapprove::Bad::Prompt));
        assert_eq!(m.test_rebuilt("s1"), (true, 1));
    }

    #[test]
    fn human_approval_lines_look_at_the_whole_output_while_the_screen_mark_is_up() {
        // 作り直しの印のあいだは、控えの末尾より前（最後に全部消した所より後）に確認の語があれば、人の承認の行に数えない
        let out = format!("\x1b[2J Do you want to create memo.txt?\r\n \u{276f} 1. Yes\r\n   2. No\r\n{}", "done line\r\n".repeat(600));
        let (m, next) = human_lines(&out, true, false);
        type_keys(&m, "決-12 承認\r");
        assert_eq!(next().expect("行").bad, None, "印が無ければ、いつもの見方（控えの末尾と画面）");
        let (m, next) = human_lines(&out, true, false);
        m.test_break_screen("s1");
        assert!(!looks_like_permission_prompt(&m.prompt_text("s1")) && !looks_like_permission_prompt(&m.screen_text("s1")));
        type_keys(&m, "決-12 承認\r");
        assert_eq!(next().expect("行").bad, Some(chatapprove::Bad::Prompt));
        // 人の打鍵そのものは断らない
        assert!(m.write_ordered("s1", "a".into(), Mark::Key));
    }

    fn human_lines(initial: &str, claude: bool, asking: bool) -> (PtyManager, impl Fn() -> Option<Line>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let m = PtyManager::new(tx);
        let mut rec = make_test_rec(1, initial);
        Arc::get_mut(&mut rec).unwrap().claude = claude;
        m.map.write().insert("s1".into(), rec);
        m.set_asking_hook(move |_| asking);
        let next = move || match rx.recv_timeout(std::time::Duration::from_millis(400)) {
            Ok(PtyEvent::HumanLine { id, line, gen }) => {
                assert_eq!((id.as_str(), gen), ("s1", 1));
                Some(line)
            }
            _ => None,
        };
        (m, next)
    }
    fn type_keys(m: &PtyManager, s: &str) {
        for c in s.chars() {
            assert!(m.write_ordered("s1", c.to_string(), Mark::Key));
        }
    }

    // T1・T12・T13・T15：人の打鍵だけで打った 1 行だけが届く。AI・Hub の入力（write）からは届かず、混ざった行には印が付く
    #[test]
    fn only_typed_lines_reach_the_hub() {
        let (m, next) = human_lines("> ", true, false);
        // AI・Hub の文（session_send・開会の指示・預かりの渡し）
        m.write("s1", "決-12 承認");
        m.write("s1", "\r");
        assert_eq!(next(), None);
        // 入力欄に入った AI の文（OS の入力で入った文も、Hub には見えない）に、人が Enter だけを押した
        m.write("s1", "決-12 承認");
        type_keys(&m, "\r");
        assert_eq!(next(), None);
        // 人が打った行
        type_keys(&m, "決-12 承認\r");
        let l = next().unwrap();
        assert_eq!((l.text.as_str(), l.bad), ("決-12 承認", None));
        // ふつうの会話は、Hub に渡さない
        type_keys(&m, "きょうの予定は？\r\r");
        assert_eq!(next(), None);
        // 打っているあいだに、AI の文が混ざった
        type_keys(&m, "決-12 承");
        std::thread::sleep(std::time::Duration::from_millis(50));
        m.write("s1", "連絡");
        type_keys(&m, "認\r");
        assert_eq!(next().unwrap().bad, Some(chatapprove::Bad::Mixed));
        // 貼り付け・まとまった文字
        m.write_ordered("s1", "決-12 承認".into(), Mark::Paste);
        type_keys(&m, "\r");
        assert_eq!(next().unwrap().bad, Some(chatapprove::Bad::Paste));
        m.write_ordered("s1", "決-12 承認".into(), Mark::Key);
        type_keys(&m, "\r");
        assert_eq!(next().unwrap().bad, Some(chatapprove::Bad::Chunk));
    }

    // T18：確認の画面が見えている・Claude Code が答えを待っている あいだの行は使わない。シェルの行は調べない
    #[test]
    fn lines_typed_at_a_prompt_are_marked_and_shells_are_ignored() {
        let prompt = "Do you want to proceed?\r\n❯ 1. Yes\r\n  2. No\r\n";
        assert!(looks_like_permission_prompt(prompt));
        let (m, next) = human_lines(prompt, true, false);
        type_keys(&m, "決-12 承認\r");
        assert_eq!(next(), None, "確認の画面への Enter は、行を送らない");
        let (m, next) = human_lines("> ", true, true);
        type_keys(&m, "決-12 承認\r\r");
        assert_ne!(next().map(|l| l.bad), Some(None));
        let (m, next) = human_lines("> ", false, false);
        type_keys(&m, "決-12 承認\r");
        assert_eq!(next(), None);
    }

    #[test]
    fn prompt_visible_caches_until_output_or_gen_changes() {
        use std::sync::atomic::AtomicUsize;

        let (tx, _rx) = std::sync::mpsc::channel();
        let m = PtyManager::new(tx);
        let rec = make_test_rec(1, "作業中...\n");
        m.map.write().insert("s1".into(), rec.clone());

        let calls = AtomicUsize::new(0);
        let check = |s: &str| {
            calls.fetch_add(1, Ordering::SeqCst);
            looks_like_permission_prompt(s)
        };

        // 出力が変わらない間はキャッシュが効き、再計算しない
        assert!(!m.prompt_visible_with("s1", check));
        let first_calls = calls.load(Ordering::SeqCst);
        assert!(first_calls >= 1);
        assert!(!m.prompt_visible_with("s1", check));
        assert_eq!(calls.load(Ordering::SeqCst), first_calls);

        // 確認画面が出力されたら再計算して true を返す
        {
            let msg = "Do you want to proceed? (y/n)\n";
            let mut sc = rec.screen.lock();
            sc.process(msg.as_bytes());
            rec.output_rev.fetch_add(1, Ordering::SeqCst);
            let mut b = rec.buf.lock();
            b.0.push_str(msg);
            b.1 += msg.len() as u64;
            rec.output_rev.fetch_add(1, Ordering::SeqCst);
        }
        assert!(m.prompt_visible_with("s1", check));
        let second_calls = calls.load(Ordering::SeqCst);
        assert!(second_calls > first_calls);
        assert!(m.prompt_visible_with("s1", check));
        assert_eq!(calls.load(Ordering::SeqCst), second_calls);

        // リサイズ時はキャッシュが失効して再計算される
        m.resize("s1", 100, 30);
        assert!(m.prompt_visible_with("s1", check));
        let third_calls = calls.load(Ordering::SeqCst);
        assert!(third_calls > second_calls);

        // 再起動（新しい世代）ではキャッシュが引き継がれない
        m.map.write().insert("s1".into(), make_test_rec(2, "再起動しました\n"));
        assert!(!m.prompt_visible_with("s1", check));
        assert!(calls.load(Ordering::SeqCst) > third_calls);
    }
}
