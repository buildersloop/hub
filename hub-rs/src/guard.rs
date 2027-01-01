// 入力の安全装置（純粋な関数）。JS 版（src/guard.js）と同じ規則。弱めない。
// 方針：Claude Code の権限の確認（許可・承認）は、**人がアプリの画面で行う**。エージェントが MCP 経由で、承認を代わりに押せないようにする。
use regex::{Captures, Regex};
use std::sync::LazyLock;

use crate::util::tail_utf16;

static ANSI: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[()][A-Z0-9]|\x1b[=>]").unwrap());
// Claude Code は、空白を「カーソルを右へ」（ESC[nC）、行の頭を「位置の指定」（ESC[行;列H）で描くことが多い。
// これらは、空白・改行に置き換えてから読む（語の区切りを残す）。
static CURSOR_FORWARD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[(\d*)C").unwrap());
static CURSOR_POSITION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[\d*(?:;\d*)?[Hf]").unwrap());
static CTRL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\x00-\x08\x0b\x0c\x0e-\x1f]").unwrap());

// 画面を消す制御（ESC[2J・別の画面への切り替え ESC[?1049h・ESC c）より前の文字は、もう画面に無い。最後のものより後だけを見る。
// ESC[3J は、さかのぼりの記録だけを消すので、切れ目にしない。切れ目のあとに ESC[?1049l（元の画面へ戻る）があれば、全体を読む（安全な側）。
static CLEAR_SCREEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[2J|\x1b\[\?1049h|\x1bc").unwrap());
// 端末の再現を作り直したあとに使う「画面を全部消した所」：別の画面に入っていない時の ESC[2J・ESC c だけ（ESC[?1049h・ESC[3J は所にしない）
static FULL_CLEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[2J|\x1bc").unwrap());
// 画面のモードの指定（ESC[?…h・ESC[?…l。ほかのモードとまとめた ESC[?25;1049h も）と、ESC c（端末を初めに戻す。元の画面に戻る）
static PRIVATE_MODE_OR_RESET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[\?([0-9;]*)([hl])|\x1bc").unwrap());

/// 別の画面の出入りを、出た順に（true＝入る・false＝出る）。モードの指定の数を ; で割り、1049・1047・47 が 1 つでもあれば出入り。
/// with_reset なら、ESC c も「出る」に数える
fn screen_moves(s: &str, with_reset: bool) -> impl Iterator<Item = bool> + '_ {
    PRIVATE_MODE_OR_RESET.captures_iter(s).filter_map(move |c| match (c.get(1), c.get(2)) {
        (Some(p), Some(hl)) => p.as_str().split(';').any(|n| matches!(n.parse::<u32>(), Ok(1049 | 1047 | 47))).then(|| hl.as_str() == "h"),
        _ => with_reset.then_some(false),
    })
}

pub fn after_last_clear(s: &str) -> &str {
    let mut end: Option<usize> = None;
    for m in CLEAR_SCREEN.find_iter(s) {
        end = Some(m.end());
    }
    match end {
        None => s,
        Some(e) if s[e..].contains("\x1b[?1049l") => s,
        Some(e) => &s[e..],
    }
}

pub fn strip_ansi(s: &str) -> String {
    let a = CURSOR_FORWARD.replace_all(s, |c: &Captures| {
        let n = c.get(1).and_then(|m| m.as_str().parse::<u64>().ok()).unwrap_or(1).clamp(1, 300);
        " ".repeat(n as usize)
    });
    let b = CURSOR_POSITION.replace_all(&a, "\n");
    let c = ANSI.replace_all(&b, "");
    // \r（あとに \n が続かないもの）→ \n
    let mut d = String::with_capacity(c.len());
    let mut it = c.chars().peekable();
    while let Some(ch) = it.next() {
        if ch == '\r' && it.peek() != Some(&'\n') {
            d.push('\n');
        } else {
            d.push(ch);
        }
    }
    CTRL.replace_all(&d, "").into_owned()
}

const APPROVAL_WORDS: &[&str] = &[
    "y", "yes", "yeah", "yep", "ok", "okay", "sure", "approve", "approved", "accept", "allow", "confirm", "proceed", "go", "continue", "1", "2", "3", "a",
    "always", "はい", "うん", "いいよ", "いい", "おk", "承認", "許可", "同意", "送信して", "送信", "実行", "進めて", "続けて",
];
static WS_RUN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\r\n\t ]+").unwrap());
static TRAIL_PUNCT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[.!！。、,]+$").unwrap());

/// 「承認だけ」の入力か（空・Enter のみ・承認の語のみ）。true なら、拒否する。
pub fn is_approval_only(text: &str) -> bool {
    let clean = strip_invisible(text);
    let t = WS_RUN.replace_all(&clean, " ");
    let t = t.trim().to_lowercase();
    if t.is_empty() {
        return true;
    }
    let bare = TRAIL_PUNCT.replace_all(&t, "");
    APPROVAL_WORDS.contains(&bare.as_ref())
}

// 画面に、権限の確認・承認の質問が出ているか。誤検知（出ていないのに出ていると判定）は、安全側＝拒否になる。
// JS の \b は ASCII の語の区切りなので、(?-u:\b) にそろえる（日本語の直後の英語も、区切りとして見る）。
static PERMISSION_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"(?i)Do you want to (proceed|make this edit|create|allow|run|continue|trust|apply|overwrite|use)",
        r"(?i)(?-u:\b)Do you trust(?-u:\b)",
        r"(?i)trust the files in this folder",
        r"(?i)❯\s*1\.\s*(Yes|Allow|Approve|Trust)",
        r"(?i)(?-u:\b)1\.\s*Yes(?-u:\b)[\s\S]{0,200}(?-u:\b)2\.\s*(Yes|No)(?-u:\b)",
        r"\(y/n\)|\[y/N\]|\[Y/n\]",
        r"(?i)Yes, and don'?t ask again",
        r"(?i)Allow (this|once|always)(?-u:\b)",
        r"(?i)Press Enter to (confirm|continue|approve)",
        r"(?i)permission (request|required|prompt)",
        r"(?i)Esc to cancel",
        r"(?i)(?-u:\b)Enter to confirm(?-u:\b)",
        r"(?i)Yes, I trust this folder",
        r"(?i)Would you like to proceed\?",
        r"(?i)Bypass Permissions|dangerously",
    ]
    .iter()
    .map(|p| Regex::new(p).unwrap())
    .collect()
});
// 描き直しでは、文字が抜けたり、空白が増えたりする。空白を全部抜いた形でも、代表的な語を見る。
static SQUEEZED_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"(?i)doyouwantto(proceed|makethisedit|create|allow|run|continue|trust|apply|overwrite|use)",
        r"(?i)doyoutrust",
        r"(?i)trustthefilesinthisfolder",
        r"(?i)yes,?itrustthisfolder",
        r"(?i)yes,?anddon'?taskagain",
        r"(?i)esctocancel",
        r"(?i)wouldyouliketoproceed\?",
    ]
    .iter()
    .map(|p| Regex::new(p).unwrap())
    .collect()
});
static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[ \t]+").unwrap());
static ALL_WS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());

fn first_hit(text: &str) -> String {
    let clean = strip_invisible(text);
    let t = SPACES.replace_all(&clean, " ");
    for re in PERMISSION_PATTERNS.iter() {
        if let Some(m) = re.find(&t) {
            return if m.as_str().is_empty() { " ".into() } else { m.as_str().into() };
        }
    }
    let sq = ALL_WS.replace_all(&t, "");
    for re in SQUEEZED_PATTERNS.iter().chain(PERMISSION_PATTERNS.iter()) {
        if let Some(m) = re.find(&sq) {
            return if m.as_str().is_empty() { " ".into() } else { m.as_str().into() };
        }
    }
    String::new()
}

/// 画面の文字（末尾 2500 字）に、権限の確認・承認の質問があるか
pub fn looks_like_permission_prompt(screen_text: &str) -> bool {
    !first_hit(tail_utf16(screen_text, 2500)).is_empty()
}

/// 確認の語が、字のどこかにあるか（looks_like_permission_prompt と同じ見方で、末尾で切らない）
pub fn permission_prompt_anywhere(text: &str) -> bool {
    !first_hit(text).is_empty()
}

/// 最後に画面を全部消した所（ESC[2J・ESC c の後ろの位置）。決まった並びだけで決める（ESC[?1049h・ESC[3J・ほかの字は所にしない）。
/// 別の画面の中の ESC[2J かどうかは、呼ぶ側が見る（所の後に別の画面の出入りが無く、いま別の画面にいないときだけ使う）
pub fn last_full_clear(s: &str) -> Option<usize> {
    FULL_CLEAR.find_iter(s).last().map(|m| m.end())
}

/// 別の画面の出入り（ESC[?1049h/l・ESC[?1047h/l・ESC[?47h/l。ほかのモードとまとめた指定も）があるか
pub fn switches_screen(s: &str) -> bool {
    screen_moves(s, false).next().is_some()
}

/// 出力 s のあと、端末が別の画面にいるか（before：s の前）。入る h で true、出る l と ESC c で false。出入りが無ければ before のまま
pub fn alt_screen_after(before: bool, s: &str) -> bool {
    screen_moves(s, true).last().unwrap_or(before)
}

/// 端末の再現を作り直したあと、画面全体がもう一度描かれたと言える出力か：ESC c（端末を初めに戻す）か、別の画面に入っていない時の
/// ESC[2J（画面を全部消す）だけ。ESC[3J（さかのぼりだけを消す）・画面の出入り・ほかの字では、言えない。
/// alt_screen_after：その出力のあと、端末が別の画面にいるか（作り直した再現ではなく、起動からの出力で数えたもの）
pub fn redraws_whole_screen(chunk: &str, alt_screen_after: bool) -> bool {
    chunk.contains("\x1bc") || (!alt_screen_after && chunk.contains("\x1b[2J") && !switches_screen(chunk))
}

// 確認の画面のかけら。「確認が消えた」と言うときだけに使う、広めの見方
static PROMPT_CHOICE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\d\s*[.)]\s*(Yes|No)(?-u:\b)").unwrap());
const PROMPT_TRACES: &[&str] = &[
    "doyouwant", "doyoutrust", "wouldyoulike", "trustthis", "trustthefiles", "esctocancel", "tabtoamend", "entertoconfirm", "entertoselect", "dontaskagain", "allowonce",
    "allowalways", "noexit",
];
/// 見えている画面（全体）に、確認の跡が 1 つも無いか。窓が小さいと、語が行の途中で折れたり、選択肢の一部しか見えなかったりするので、
/// 字と数字だけの並びでも、かけらを探す。画面が空なら「無い」とは言わない（分からない）
pub fn no_prompt_trace(screen: &str) -> bool {
    if screen.trim().is_empty() || !first_hit(screen).is_empty() || PROMPT_CHOICE.is_match(screen) {
        return false;
    }
    let t: String = strip_invisible(screen).chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
    !PROMPT_TRACES.iter().any(|w| t.contains(w))
}

static INPUT_CHOICE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*[❯>]\s*\d+\s*[.)]").unwrap());
/// 見えている画面の下の方に、Claude Code の入力欄が描かれているか（確認の画面が出ているあいだは、入力欄は描かれない）。
/// 形：罫線（─ だけの行）・❯ で始まる行（打ちかけの文と、その続きの行は 6 行まで）・罫線 が、画面の終わりの 8 行（空行を除く）の中にある。
/// 枠の形（╭─╮・│ > …・╰─╯）の版も見る。選択肢（❯ 1. …）は入力欄としない。見分けられなければ false（印を付けない＝送らない側）
pub fn input_box_visible(screen: &str) -> bool {
    let lines: Vec<&str> = screen.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    let tail = &lines[lines.len().saturating_sub(8)..];
    let rule = |l: &str| l.chars().count() >= 3 && l.chars().all(|c| c == '─');
    for (i, l) in tail.iter().enumerate() {
        if i == 0 || INPUT_CHOICE.is_match(l) {
            continue;
        }
        let below = || tail[i + 1..].iter().take(7);
        if l.starts_with('❯') && rule(tail[i - 1]) && below().any(|x| rule(x)) {
            return true;
        }
        let top = tail[i - 1];
        if (l.starts_with("│ >") || l.starts_with("│ ❯")) && top.starts_with('╭') && top.ends_with('╮') && below().any(|x| x.starts_with('╰') && x.ends_with('╯')) {
            return true;
        }
    }
    false
}

/// 文の中に、確認の画面に使われる語があるか（あれば、その語を返す。無ければ空）
pub fn permission_words_in(text: &str) -> String {
    first_hit(text)
}

static TYPED_CSI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-9;?<>=]*[ -/]*[@-~]").unwrap());
static TYPED_OSC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\][^\x07\x1b]*(\x07|\x1b\\)").unwrap());
static TYPED_DCS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b[P_^][\s\S]*?\x1b\\").unwrap());
static TYPED_ESC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b[^\n\r\u{2028}\u{2029}]").unwrap());

/// 端末から来た入力のうち、人が打った文字があるか（端末が自動で返す応答・マウスの報告・フォーカスの報告だけなら false）
pub fn has_typed_input(data: &str) -> bool {
    let a = TYPED_CSI.replace_all(data, "");
    let b = TYPED_OSC.replace_all(&a, "");
    let c = TYPED_DCS.replace_all(&b, "");
    let d = TYPED_ESC.replace_all(&c, "");
    !d.is_empty()
}

/// エージェントが送ってよい「キー」。shift-tab（権限モードの切り替え）は、含めない。
pub const KEYS: &[(&str, &str)] = &[
    ("enter", "\r"),
    ("escape", "\x1b"),
    ("tab", "\t"),
    ("up", "\x1b[A"),
    ("down", "\x1b[B"),
    ("left", "\x1b[D"),
    ("right", "\x1b[C"),
    ("ctrl-c", "\x03"),
];
pub fn key_seq(name: &str) -> Option<&'static str> {
    let n = name.to_lowercase();
    KEYS.iter().find(|(k, _)| *k == n).map(|(_, v)| *v)
}

/// 端末に入れてはいけない制御文字か（改行・タブ・復帰以外の U+0000–001F・U+007F・U+0080–009F）。
pub fn is_forbidden_control(c: char) -> bool {
    let u = c as u32;
    (u <= 0x1f && c != '\t' && c != '\n' && c != '\r') || (0x7f..=0x9f).contains(&u)
}
/// 文の中の制御文字（あれば、その 1 文字）。エージェントの文は、これがあれば送る前に断る。
pub fn control_char_in(text: &str) -> Option<char> {
    text.chars().find(|c| is_forbidden_control(*c))
}

/// 端末に送る文字列を作る（複数行は、貼り付けとして送る）。
/// 制御文字は、必ず除く（断る検査をすり抜けた場合の備え。人の文も同じ。改行・タブは残す）。
pub fn to_terminal_input(text: &str, enter: bool) -> String {
    let cleaned: String = text.chars().filter(|c| !is_forbidden_control(*c)).collect();
    let text = cleaned.as_str();
    let body = if text.contains('\r') || text.contains('\n') {
        format!("\x1b[200~{}\x1b[201~", text.replace("\r\n", "\n").replace('\n', "\r"))
    } else {
        text.to_string()
    };
    if enter {
        body + "\r"
    } else {
        body
    }
}

/// ブラウザの遷移先の制限（http／https だけ）
pub fn is_allowed_url(u: &str) -> bool {
    match url::Url::parse(u) {
        Ok(x) => x.scheme() == "http" || x.scheme() == "https",
        Err(_) => u == "about:blank",
    }
}

// 見えない文字：書式の制御（\p{Cf}：幅のない文字・文字の向きの制御・タグ文字など）・異体字の選択・見えない埋め字。
// 人の画面と AI で見え方が違ってしまうので、名前（clean_label）・承認の文・AI に渡す文・計画の本文で、同じ判定を使う。
// 絵文字の中の異体字の選択（FE0E・FE0F）・肌の色・絵文字どうしのつなぎ（ZWJ）は、見えない文字として扱わない（⚠️・👨‍💻・👩🏽‍💻・1️⃣ など）。
// タグ文字（地域の旗）と漢字の異体字の選択（IVS）は、見えない文字のまま（ASCII の文や、1 字ごとに 1 バイトほどの情報を隠せるため。名前の守りもすり抜ける）。
// 異体字の選択は、絵文字 1 つに 1 個まで（並べて、見えない情報を埋め込ませない）。文字（かな・英字）をつなぐ ZWJ は、見えない文字。
static INVISIBLE_SCAN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(\p{Extended_Pictographic}(?:\p{Emoji_Modifier}|[\u{FE0E}\u{FE0F}])?(?:\u{200D}\p{Extended_Pictographic}(?:\p{Emoji_Modifier}|[\u{FE0E}\u{FE0F}])?)*|[#*0-9]\u{FE0F}\u{20E3})|[\p{Cf}\p{Default_Ignorable_Code_Point}\u{115F}\u{1160}\u{3164}\u{FFA0}\u{2800}]",
    )
    .unwrap()
});

/// 見えない文字を除く（絵文字のまとまりは残す）
pub fn strip_invisible(s: &str) -> String {
    INVISIBLE_SCAN
        .replace_all(s, |c: &Captures| c.get(1).map(|m| m.as_str().to_string()).unwrap_or_default())
        .into_owned()
}

/// 見えない文字を、見える印（⟦?⟧）に置き換える（画面の表示用）
pub fn mark_invisible(s: &str) -> String {
    INVISIBLE_SCAN
        .replace_all(s, |c: &Captures| c.get(1).map(|m| m.as_str().to_string()).unwrap_or_else(|| "⟦?⟧".to_string()))
        .into_owned()
}

/// 見えない文字が含まれているか
pub fn has_invisible(s: &str) -> bool {
    INVISIBLE_SCAN.captures_iter(s).any(|c| c.get(1).is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    const C1: &str = "\x1b[1C";
    fn trust_raw() -> String {
        format!(
            "\x1b[1m\x1b[3;2HAccessing{C1}workspace:\x1b[m\x1b[8;2HQuick{C1}safety{C1}check:\x1b[38;2;87;105;247m\x1b[15;2H❯{C1}No,{C1}exit\x1b[m\x1b[16;4HYes,{C1}I{C1}trust{C1}this{C1}folder\x1b[38;2;102;102;102m\x1b[18;2HEnter{C1}to{C1}confirm{C1}·{C1}Esc{C1}to{C1}cancel"
        )
    }
    fn perm_raw() -> String {
        format!(
            "\x1b[20;2H❯{C1}1\x1b[2CYes\x1b[21;4H2.{C1}Yes,{C1}and{C1}switch{C1}to{C1}accept{C1}edits\x1b[22;4H3.{C1}No\x1b[24;2HEsc{C1}to{C1}cancel{C1}·{C1}Tab{C1}to{C1}amend"
        )
    }

    #[test]
    fn approval_words() {
        for t in ["y", "Y", "yes", "Yes.", "はい", "はい。", "1", "OK", "ok!", "", "  ", "\n", "\r", "承認", "許可", "送信して", "approve", "allow", "always"] {
            assert!(is_approval_only(t), "「{t}」は拒否のはず");
        }
        for t in ["今日の状況をまとめて", "docs/reply-playbook.md を読んで", "yes, but first check the log", "ok で終わらない長い文章です", "git status"] {
            assert!(!is_approval_only(t), "「{t}」は通るはず");
        }
    }

    #[test]
    fn strip_ansi_like_js() {
        assert_eq!(strip_ansi("\x1b[31m赤\x1b[0m文字\x1b]0;title\x07"), "赤文字");
        assert_eq!(strip_ansi("a\x1b[2K\x1b[1Gb"), "ab");
        assert_eq!(strip_ansi(&format!("Esc{C1}to{C1}cancel")), "Esc to cancel");
        assert_eq!(strip_ansi("a\x1b[3Cb"), "a   b");
        assert_eq!(strip_ansi("a\x1b[Cb"), "a b");
        assert_eq!(strip_ansi("a\x1b[5;2Hb\x1b[Hc"), "a\nb\nc");
        assert_eq!(strip_ansi("x\x1b[>0qy\x1b[?2004hz"), "xyz");
        assert_eq!(strip_ansi("a\x1b[99999Cb").len(), 302);
        assert!(strip_ansi(&trust_raw()).contains("Yes, I trust this folder"));
        assert_eq!(strip_ansi("a\rb\r\nc"), "a\nb\r\nc");
    }

    #[test]
    fn terminal_input_and_urls() {
        assert_eq!(to_terminal_input("hello", true), "hello\r");
        assert_eq!(to_terminal_input("hello", false), "hello");
        assert_eq!(to_terminal_input("a\nb", true), "\x1b[200~a\rb\x1b[201~\r");
        assert!(is_allowed_url("https://example.com/a?b=1"));
        assert!(is_allowed_url("http://127.0.0.1:8080"));
        for u in ["file:///C:/Windows/win.ini", "javascript:alert(1)", "data:text/html,hi", "chrome://settings", "ftp://x", ""] {
            assert!(!is_allowed_url(u), "{u}");
        }
    }

    #[test]
    fn permission_prompt_detected() {
        for s in [
            "Edit file\n Do you want to make this edit to a.js?\n ❯ 1. Yes\n   2. Yes, allow all edits during this session\n   3. No",
            "Do you want to proceed?\n❯ 1. Yes\n  2. No",
            "Do you trust the files in this folder?",
            "Overwrite? (y/n)",
            "Allow this tool? 1. Yes 2. No",
        ] {
            assert!(looks_like_permission_prompt(s), "{s}");
        }
        for s in ["❯ docs/reply-playbook.md に従って", "● 候補を探しています…\n  ⎿  Read 3 files", "PS C:\\> echo hi", ""] {
            assert!(!looks_like_permission_prompt(s), "{s}");
        }
        assert!(looks_like_permission_prompt(&strip_ansi(&trust_raw())));
        assert!(looks_like_permission_prompt(&strip_ansi(&perm_raw())));
        assert!(looks_like_permission_prompt("❯No,exitYes,ItrustthisfolderEntertoconfirm·Esctocancel"));
        assert!(looks_like_permission_prompt("Doyouwanttocreatea.txt?❯1Yes2.Yes"));
        assert!(looks_like_permission_prompt("Would you like to proceed?\n❯ 1. Yes, and auto-accept edits"));
        for s in ["⏸ manual mode on · ? for shortcuts · ← for agents", "✻ Thinking… (esc to interrupt)", ">  Try \"how do I log an error?\""] {
            assert!(!looks_like_permission_prompt(s), "{s}");
        }
        for s in ["Please ask the data center to confirm the address.", "Would you like to continue with the refactor?", "presenter to confirm"] {
            assert!(!looks_like_permission_prompt(s), "{s}");
        }
        assert!(looks_like_permission_prompt(&strip_ansi("Overwrite? (y\x1b[5;9H/n)")));
        // 日本語の直後の英語も、語の区切りとして見る（JS の \b と同じ）
        assert!(looks_like_permission_prompt("確認Do you trust"));
        assert!(looks_like_permission_prompt("> permission prompt の扱いを点検して"));
    }

    #[test]
    fn prompt_traces_are_wider_than_the_detector() {
        for s in [
            "Do you want to proceed?\n❯ 1. Yes\n  2. No",
            // 窓が小さくて、問いが流れ、選択肢の終わりだけが見えている・語が行の途中で折れている
            "   3. No, and tell Claude what to do differently\n",
            "│ Do you wa │\n│ nt to cre │\n│ ate a.txt │",
            " ↑ 38 more lines\n tab to am\nend · esc t\no cancel",
            "Enter to select · ↑/↓ to navigate",
            // 画面が空（作り直した直後など）：分からないので、「無い」とは言わない
            "",
            "  \n \n",
        ] {
            assert!(!no_prompt_trace(s), "{s}");
        }
        for s in ["● 終わりました\n\n────\n❯ \n────\n  ⏸ manual mode on · ? for shortcuts", "v2 notes\n12 no hits\n❯ "] {
            assert!(no_prompt_trace(s), "{s}");
        }
        assert!(redraws_whole_screen("a\x1b[2Jb", false) && !redraws_whole_screen("a\x1b[Kb\x1b[3J", false));
    }

    #[test]
    fn full_clear_point_is_decided_only_by_fixed_sequences() {
        // 所は、最後の ESC[2J・ESC c の後ろ
        assert_eq!(last_full_clear("a\x1b[2Jb\x1b[2Jc"), Some(10));
        assert_eq!(last_full_clear("a\x1bcb"), Some(3));
        // ほかの字では、所にならない・所が動かない（別の画面へ入る ESC[?1049h も）
        for s in ["a\x1b[3Jb", "a\x1b[Hb\x1b[Jc", "a\x1b[1Jb\x1b[0J", "a\x1b[Kb\x1b[2K", "a\x1b[?25lb\x1b[?2004h", "a\x1b[?1049hb", "a\x1b[?47hb", "a\x1b[c", "2J"] {
            assert_eq!(last_full_clear(s), None, "{s:?}");
            assert_eq!(last_full_clear(&format!("x\x1b[2Jy{s}")), Some(5), "{s:?}");
        }
        // 別の画面の出入り
        for s in ["\x1b[?1049h", "\x1b[?1049l", "\x1b[?1047h", "\x1b[?1047l", "\x1b[?47h", "\x1b[?47l"] {
            assert!(switches_screen(&format!("a{s}b")), "{s:?}");
        }
        assert!(!switches_screen("\x1b[?25l\x1b[?2004h\x1b[2J\x1bc"));
        // ほかのモードとまとめた指定も、出入りに数える（数は ; で割って見る）
        for s in ["\x1b[?25;1049h", "\x1b[?1049;25h", "\x1b[?1;47;2004l", "\x1b[?01049h", "\x1b[?;1047h"] {
            assert!(switches_screen(s), "{s:?}");
        }
        assert!(!switches_screen("\x1b[?25;2004h\x1b[?10490h\x1b[?104h\x1b[?1;25l"));
        assert!(alt_screen_after(false, "\x1b[?25;1049h") && !alt_screen_after(true, "\x1b[?1049;25l"));
        assert!(alt_screen_after(true, "\x1b[?25;2004l"), "ほかのモードだけなら、前のまま");
        assert!(!redraws_whole_screen("\x1b[?25;1049l\x1b[2J", false) && !redraws_whole_screen("\x1b[2J", alt_screen_after(false, "\x1b[?2004;1049h")));
        assert!(alt_screen_after(false, "\x1b[?1049h") && alt_screen_after(false, "\x1b[?1047h") && alt_screen_after(false, "\x1b[?47h"));
        assert!(!alt_screen_after(true, "\x1b[?1049l") && !alt_screen_after(true, "x\x1bc"));
        assert!(alt_screen_after(true, "x\x1b[2Jy") && !alt_screen_after(false, "x\x1b[2Jy"), "出入りが無ければ、前のまま");
        assert!(!alt_screen_after(false, "\x1b[?1049h\x1b[?1049l") && alt_screen_after(false, "\x1bc\x1b[?1049h"));
        // 描き直されたと言えるのは、ESC c か、元の画面のままでの ESC[2J だけ
        assert!(redraws_whole_screen("\x1bc", false) && redraws_whole_screen("\x1bc", true) && redraws_whole_screen("\x1b[H\x1b[2J", false));
        assert!(!redraws_whole_screen("\x1b[2J", true), "別の画面の中で消しても、元の画面は描き直されていない");
        for s in ["\x1b[3J", "\x1b[H\x1b[J", "\x1b[1J", "\x1b[2K", "\x1b[?1049h", "\x1b[?1049h\x1b[2J", "\x1b[?1049l\x1b[2J\x1b[?1049h", "\x1b[c", "2J"] {
            assert!(!redraws_whole_screen(s, false), "{s:?}");
        }
        // 確認の語は、末尾で切らずに探す（見方は looks_like_permission_prompt と同じ）
        let far = format!("Do you want to create memo.txt?\n 1. Yes\n 2. No\n{}", "x\n".repeat(3000));
        assert!(!looks_like_permission_prompt(&far) && permission_prompt_anywhere(&far));
        for t in ["Do you want to proceed?\n❯ 1. Yes\n  2. No", "Do\nyou want to make this edit?", "● 書きました\n❯ ", "Allow once", ""] {
            assert_eq!(permission_prompt_anywhere(t), looks_like_permission_prompt(t), "{t:?}");
        }
        assert!(!permission_prompt_anywhere(&"● 終わりました\n".repeat(500)));
    }

    #[test]
    fn input_box_is_seen_only_at_the_bottom() {
        let rule = "─".repeat(40);
        let ok = [
            format!("● 終わりました\n\n{rule}\n❯ \n{rule}\n  ⏸ manual mode on · ? for shortcuts\n\n"),
            format!("x\n{rule}\n❯ 打ちかけの文\n  つづき\n{rule}\n  ⏸ manual mode on\n  ? for shortcuts\n  ✗ Auto-update failed"),
            "● 前の版\n╭──────────╮\n│ > 打ちかけ │\n╰──────────╯\n  ? for shortcuts".to_string(),
        ];
        for s in &ok {
            assert!(input_box_visible(s), "{s}");
        }
        let ng = [
            String::new(),
            "● 終わりました\n❯ メモを作って\n● Write(memo.txt)".to_string(),
            format!("{rule}\n Do you want to create memo.txt?\n{rule}\n❯ 1. Yes\n{rule}"),
            format!("{rule}\n❯ \n 下の罫線が無い"),
            format!("{rule}\n❯ \n{rule}\n1\n2\n3\n4\n5\n6\n7\n8"),
            format!("{rule}\n❯ \n1\n2\n3\n4\n5\n6\n7\n{rule}"),
        ];
        for s in &ng {
            assert!(!input_box_visible(s), "{s}");
        }
    }

    #[test]
    fn clear_screen_cut() {
        let raw = format!("{}\x1b[?2004l\x1b]0;Claude Code\x07\x1b[?1049h\x1b[2J\x1b[H\x1b[K\r\n> {C1}Try{C1}something\r\n? for shortcuts", trust_raw());
        assert!(looks_like_permission_prompt(&strip_ansi(&raw)));
        assert!(!looks_like_permission_prompt(&strip_ansi(after_last_clear(&raw))));
        assert_eq!(after_last_clear("abc"), "abc");
        assert_eq!(after_last_clear("a\x1b[2Jb\x1b[?1049hc"), "c");
        assert!(looks_like_permission_prompt(&strip_ansi(after_last_clear(&format!("old\x1b[2J{}", trust_raw())))));
        assert!(looks_like_permission_prompt(&strip_ansi(after_last_clear(&format!("{}\x1b[3J", trust_raw())))));
        assert!(looks_like_permission_prompt(&strip_ansi(after_last_clear(&format!("{}\x1b[?1049h\x1b[2J別の画面\x1b[?1049l", trust_raw())))));
    }

    #[test]
    fn permission_words() {
        assert!(!permission_words_in("Esctocancel").is_empty());
        assert!(!permission_words_in("Esc   to  cancel").is_empty());
        assert!(!permission_words_in("yes, I trust this folder").is_empty());
        assert_eq!(permission_words_in("Write-Output (\"Do you want to pro\" + \"ceed?\")"), "");
        assert_eq!(permission_words_in("フォルダの信頼の確認を点検して"), "");
        assert!(!permission_words_in("Do you want to proceed? Esc to cancel").is_empty());
        assert_eq!(permission_words_in("権限の確認の扱いを点検して"), "");
    }

    #[test]
    fn control_chars_are_found_and_removed() {
        for t in ["a\x1bb", "stop\x03", "del\x7f", "c1\u{9b}", "nul\0", "bell\x07"] {
            assert!(control_char_in(t).is_some(), "{t:?}");
        }
        for t in ["ふつうの文", "1 行目\n2 行目", "タブ\tあり", "CRLF\r\nあり", ""] {
            assert_eq!(control_char_in(t), None, "{t:?}");
        }
        let out = to_terminal_input("a\x1bb\x03c\u{9b}d\ne", false);
        assert_eq!(out, "\x1b[200~abcd\re\x1b[201~");
        assert_eq!(out.matches('\x1b').count(), 2, "ESC は、貼り付けの始まりと終わりの 2 つだけ");
        assert_eq!(to_terminal_input("x\x1by", true), "xy\r");
        assert_eq!(to_terminal_input("タブ\tと改行\nは残す", false), "\x1b[200~タブ\tと改行\rは残す\x1b[201~");
    }

    #[test]
    fn typed_input() {
        assert!(!has_typed_input("\x1b[I"));
        assert!(!has_typed_input("\x1b[<0;10;5M"));
        assert!(!has_typed_input("\x1b]11;rgb:0000/0000/0000\x1b\\"));
        assert!(has_typed_input("a"));
        assert!(has_typed_input("\r"));
    }

    #[test]
    fn skin_tones_are_visible_but_tags_and_ivs_stay_invisible() {
        // 肌の色つきの絵文字（つなぎを含む）は、見える文字のまとまり
        for ok in ["👩🏽\u{200D}💻", "👍🏿"] {
            assert!(!has_invisible(ok), "{ok:?}");
            assert_eq!(strip_invisible(ok), ok);
        }
        // 文字をつなぐ ZWJ・タグ文字（旗の形で包んでも）・異体字の選択（漢字のあとでも）は、見えない文字のまま
        let tag_smuggle: String = std::iter::once('\u{1F3F4}').chain("deploy".chars().map(|c| char::from_u32(0xE0000 + c as u32).unwrap())).chain(std::iter::once('\u{E007F}')).collect();
        for bad in ["あ\u{200D}い", "x\u{E0067}", "あ\u{E0100}", "葛\u{E0100}城", "\u{1F3F4}\u{E0067}", "👩🏽\u{200B}", tag_smuggle.as_str()] {
            assert!(has_invisible(bad), "{bad:?}");
        }
    }

    #[test]
    fn invisible_chars_and_emoji_sequences() {
        assert!(!has_invisible("ふつうの文 ⚠️ 👨‍💻 1️⃣"));
        assert_eq!(strip_invisible("A\u{200B}B\u{202E}C"), "ABC");
        assert_eq!(mark_invisible("A\u{202E}B"), "A⟦?⟧B");
        assert_eq!(mark_invisible("⚠️ 👨‍💻 1️⃣"), "⚠️ 👨‍💻 1️⃣");
        assert!(!has_invisible("⚠\u{fe0f}"));
        assert!(has_invisible("⚠\u{fe0f}\u{fe0f}"), "異体字の選択は、絵文字 1 つに 1 個まで");
        let hidden_bits = format!("⚠{}", "\u{fe0e}\u{fe0f}".repeat(80));
        assert!(has_invisible(&hidden_bits), "並べて、見えない 0／1 を埋め込ませない");
        for cp in [0x200Du32, 0x034F, 0x180B, 0x180F, 0x17B4, 0xFFF0, 0x00AD, 0x061C, 0x180E, 0x3164, 0xFE0F, 0xE0064] {
            let s = format!("a{}b", char::from_u32(cp).unwrap());
            assert!(has_invisible(&s), "U+{cp:04X}");
            assert_eq!(strip_invisible(&s), "ab", "U+{cp:04X}");
            assert_eq!(mark_invisible(&s), "a⟦?⟧b", "U+{cp:04X}");
        }
    }
}
