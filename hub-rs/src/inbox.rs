// 決裁箱の一覧：経営の承認の行（APPROVALS.md）に付ける、番号・棚・名指しの印と、社長の印（MCP の inbox_note）、持ち主の「見た」。
//  - 番号（決-数字）：Hub が付ける。全事業を通して 1 つの連番で、使い回さない。行の文の指紋と結ぶ（文が変われば、新しい番号）。
//  - 棚：press（押すだけ）・decide（決める）・done（済んだ）。承認待ちの行と、承認の記録の無い [x]（どの節でも）は、いつも press か decide（開いた棚）。
//    社長が付けられるのも、この 2 つだけ（付けていない行は「決める」）。done は、記録のある実行済みと、持ち主が「見た」を押した行。読むときも、もう一度この決まりを通す。
//  - 「見た」：持ち主が、人の画面だけで、記録の無い [x] に付ける（上の ⚠ の数から外れる。承認ではない）。行の文と、その行がある節に結ぶ（変われば ⚠ に戻る）。
//  - 名指しの印：お金・公開・削除などの語や、金額・URL・ドメイン・owner/repo の形があれば、Hub が付ける。社長は足せるが、外せない。
//  - inbox_note は、AI が書けるデータ（不変条件 20）。承認の記録（companyLedger・approvedInHub）・「見た」・APPROVALS.md は、ここからは変わらない。
use anyhow::{anyhow, bail, Result};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use crate::company::{data_line, one_line, sha, ApprovalItem};
use crate::guard::{has_invisible, mark_invisible};
use crate::hub::Hub;
use crate::org::OrgRole;
use crate::store::{Data, DecisionRow};
use crate::util::now_ms;

pub const SUMMARY_MAX: usize = 60;
pub const PICK_MAX: usize = 40;
pub const TO_MAX: usize = 120;
/// 「どこへ」の最短（1 文字だと、宛先を特定しない）
const TO_MIN: usize = 3;
/// inbox_note の 1 回で付けられる数
pub const NOTES_PER_CALL: usize = 50;
/// 1 つの事業で、番号を付ける行の数（承認待ちを先に。これを超えた行には番号が付かないが、行そのものは出す）
const NUMBERED_PER_BUSINESS: usize = 500;
/// 1 つの事業で覚えておく番号の数（いまファイルにある行は、必ず残す）
const KEEP_PER_BUSINESS: usize = 1000;
const SEEN_STEP: i64 = 24 * 3600 * 1000;

/// 社長が付けられる棚（ほかの棚には、Hub だけが置く）
fn shelf_key(s: &str) -> Option<&'static str> {
    ["press", "decide"].into_iter().find(|k| *k == s)
}

/// 承認の 1 行に付ける、決裁箱の印（番号が無い行は no=0）
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tag {
    pub no: u64,
    /// 番号を付けた時刻
    pub at: i64,
    /// press・decide・done（決裁箱に出さない行は空）
    pub shelf: &'static str,
    /// 持ち主が「見た」を押した時刻（0 なら、まだ）
    pub looked: i64,
    /// 承認の記録の無い [x] の行：同じ文の行がある節の並び（「見た」は、これにも結ぶ）
    pub place: String,
    pub summary: String,
    pub pick: String,
    pub to: String,
    /// 「どこへ」を最後に変えた時刻
    pub to_at: i64,
    /// 名指しの印の理由（Hub が見つけた語・社長の印）。空なら、名指しではない
    pub named: Vec<String>,
}

pub fn no_label(no: u64) -> String {
    format!("決-{no}")
}

// ---- 名指しの印

/// 日本語の語（比べるときは、ひらがなをカタカナにそろえ、字の間の記号・空白を除く）。言い切りの形だけでなく、続く形も入れる
const NAMED_JA: &[&str] = &[
    "お金", "おかね", "購入", "買う", "買い", "買っ", "契約", "解約", "カード", "課金", "料金", "有料", "支払", "払う", "払い", "払っ", "送金", "振込", "振り込", "決済", "請求", "公開", "共有", "掲載", "載せ", "配る",
    "配り", "配っ", "配信", "配布", "広告", "リリース", "デプロイ", "本番", "マイグレーション", "送信", "送る", "送り", "送っ", "投稿", "メール", "アップロード", "外部", "外に出", "削除", "消す", "消し", "消さ", "消去",
    "破棄", "上書き", "初期化", "鍵", "キー", "合言葉", "パスワード", "トークン", "秘密", "認証", "権限",
];
/// 「キー」を含むが、鍵ではない語
const NOT_KEY: &[&str] = &["キーボード", "キーワード", "スキーマ", "スキー"];
/// 英語の語（語の一部でも見つける）
const NAMED_EN: &[&str] = &[
    "public", "release", "deploy", "publish", "push", "upload", "mail", "delete", "remove", "purge", "payment", "purchase", "billing", "invoice", "subscription", "token", "secret", "password", "credential", "apikey",
    "production", "merge", "launch", "migrat",
];
/// 短い英語（前後が英数字でないときだけ。「key」が「monkey」に当たらないように）
static EN_WORD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?-u:\b)(post|send|sent|share|sharing|drop|wipe|key|prod|ship|buy|pay|paid|price|sell|dm)(?:s|es|ed|d|ing|ped|ping)?(?-u:\b)").unwrap());
static URL_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[a-z][a-z0-9+.\-]*://|(?:^|[^a-z0-9])www\.").unwrap());
static SLASH_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([a-z0-9_.\-]+)/([a-z0-9_.\-]+)").unwrap());
/// スキームの無いドメイン（example.com）。末尾がファイルの拡張子のものは除く（後ろに / が続けば、ドメインとみなす）
static DOMAIN_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}][\p{L}\p{N}\-]*(?:\.[\p{L}\p{N}\-]+)*\.(xn--[a-z0-9\-]+|[a-z]{2,24})(/|[^a-z0-9_\-]|$)").unwrap());
/// メールのアドレス（後ろがファイルの拡張子と同じ国のドメイン〔.sh など〕でも、@ の前後に文字があれば、ドメインとみなす）
static MAIL_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}._%+\-]@[\p{L}\p{N}][\p{L}\p{N}\-]*(?:\.[\p{L}\p{N}\-]+)*\.(?:xn--[a-z0-9\-]+|[a-z]{2,24})(?:[^a-z0-9_\-]|$)").unwrap());
static IPV4_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:^|[^0-9.])[0-9]{1,3}(?:\.[0-9]{1,3}){3}(?:[^0-9.]|$)").unwrap());
const FILE_EXT: &[&str] = &[
    "bat", "cfg", "cmd", "conf", "cjs", "css", "csv", "dll", "docx", "exe", "gif", "htm", "html", "ico", "ini", "jpeg", "jpg", "js", "json", "jsonl", "jsx", "lnk", "lock", "log", "md", "mjs", "mp", "pdf", "png", "pptx", "ps",
    "psd", "py", "rs", "sh", "sql", "svg", "toml", "ts", "tsx", "txt", "webp", "xlsx", "xml", "yaml", "yml",
];
/// お金の額（数字＋円・ドルなど、$・¥ ＋数字）
static MONEY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[¥$€£]\s*[0-9]|[0-9〇一二三四五六七八九十百千万億][0-9〇一二三四五六七八九十百千万億,.\s]*(?:円|ドル|ユーロ|ポンド|(?:usd|jpy|eur|yen|dollars?)(?-u:\b))|(?-u:\b)(?:usd|jpy|eur)\s*[0-9]").unwrap()
});
/// 「決-12」の形（決・横棒のたぐい・数字）と、まぎらわしい形（決12・決・12・决-12）。社長の要約・推しには書けない（Hub が付けた番号と見分けがつくように）
static NUMBER_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[決决][-‐‑‒–—―−─ー_~〜・:.]+\p{Nd}|(?:^|[^\p{Han}])[決决]\p{Nd}").unwrap());

const KANA_HALF: &str = "ｦｧｨｩｪｫｬｭｮｯｰｱｲｳｴｵｶｷｸｹｺｻｼｽｾｿﾀﾁﾂﾃﾄﾅﾆﾇﾈﾉﾊﾋﾌﾍﾎﾏﾐﾑﾒﾓﾔﾕﾖﾗﾘﾙﾚﾛﾜﾝ";
const KANA_FULL: &str = "ヲァィゥェォャュョッーアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン";
const VOICE_BASE: &str = "カキクケコサシスセソタチツテトハヒフヘホかきくけこさしすせそたちつてとはひふへほ";
const VOICE_DAKU: &str = "ガギグゲゴザジズゼゾダヂヅデドバビブベボがぎぐげござじずぜぞだぢづでどばびぶべぼ";
const HANDAKU_BASE: &str = "ハヒフヘホはひふへほ";
const HANDAKU: &str = "パピプペポぱぴぷぺぽ";
fn swap(c: char, from: &str, to: &str) -> Option<char> {
    from.chars().position(|x| x == c).and_then(|i| to.chars().nth(i))
}
/// 互換の文字（丸の英字・数学の英字・㌦ など）を、ふつうの文字にそろえる（Unicode の NFKC。Windows の仕組みを使う）
#[cfg(windows)]
fn nfkc(s: &str) -> String {
    use windows_sys::Win32::Globalization::{NormalizationKC, NormalizeString};
    if s.is_ascii() {
        return s.to_string();
    }
    let src: Vec<u16> = s.encode_utf16().collect();
    let mut buf = vec![0u16; src.len() * 3 + 64];
    for _ in 0..4 {
        // SAFETY: src と buf は、渡した長さの分だけ、呼び出しのあいだ有効
        let n = unsafe { NormalizeString(NormalizationKC, src.as_ptr(), src.len() as i32, buf.as_mut_ptr(), buf.len() as i32) };
        if n > 0 {
            return String::from_utf16_lossy(&buf[..n as usize]);
        }
        buf.resize(buf.len() * 2, 0);
    }
    s.to_string()
}
#[cfg(not(windows))]
fn nfkc(s: &str) -> String {
    s.to_string()
}
/// 比べるための形：全角の英数字・記号 → 半角、半角カナ → 全角（濁点も合わせる）、互換の文字 → ふつうの文字、英字は小文字
pub(crate) fn narrow(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let c = if ('\u{FF01}'..='\u{FF5E}').contains(&c) { char::from_u32(c as u32 - 0xFEE0).unwrap_or(c) } else { c };
        let voiced = match c {
            'ﾞ' | '\u{3099}' | '゛' => out.chars().last().and_then(|p| swap(p, VOICE_BASE, VOICE_DAKU)),
            'ﾟ' | '\u{309A}' | '゜' => out.chars().last().and_then(|p| swap(p, HANDAKU_BASE, HANDAKU)),
            _ => None,
        };
        if let Some(v) = voiced {
            out.pop();
            out.push(v);
            continue;
        }
        out.push(swap(c, KANA_HALF, KANA_FULL).unwrap_or(c));
    }
    nfkc(&out).to_lowercase()
}
/// ひらがなを、カタカナにそろえる
fn kata(s: &str) -> String {
    s.chars().map(|c| if ('\u{3041}'..='\u{3096}').contains(&c) { char::from_u32(c as u32 + 0x60).unwrap_or(c) } else { c }).collect()
}
static NAMED_JA_KATA: LazyLock<Vec<(String, &'static str)>> = LazyLock::new(|| NAMED_JA.iter().map(|w| (kata(w), *w)).collect());
fn no_space(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// 名指しの語・形（お金・公開・削除・秘密など。語は広めにとる）。見つけた語を返す（無ければ空）
pub fn named_words(text: &str) -> Vec<String> {
    let t = narrow(text);
    // 日本語は、字の間の記号・空白を除いて比べる。横棒は、「ー」とみなした形（カ－ド）と、除いた形（公-開）の両方を見る
    let k = kata(&t);
    let drop_not_key = |s: String| NOT_KEY.iter().fold(s, |s, w| s.replace(w, ""));
    let bar = |c: char| matches!(c, '-' | '‐' | '‑' | '‒' | '–' | '—' | '―' | '−' | '─');
    let a = drop_not_key(k.chars().map(|c| if bar(c) { 'ー' } else { c }).filter(|c| c.is_alphanumeric()).collect());
    let b = drop_not_key(k.chars().filter(|c| c.is_alphanumeric()).collect());
    let mut out: Vec<String> = NAMED_JA_KATA.iter().filter(|(w, _)| a.contains(w.as_str()) || b.contains(w.as_str())).map(|(_, w)| w.to_string()).collect();
    // 英語は、そのままの形と、6 字からの語は記号を除いた形（pub-lic）でも見る
    out.extend(NAMED_EN.iter().filter(|w| t.contains(**w) || (w.len() >= 6 && b.contains(**w))).map(|w| w.to_string()));
    let spaced = t.replace('_', " ");
    for c in EN_WORD_RE.captures_iter(&spaced) {
        out.push(if &c[1] == "dm" { "DM".into() } else { c[1].to_string() });
    }
    if MONEY_RE.is_match(&t) {
        out.push("金額".into());
    }
    if URL_RE.is_match(&t) {
        out.push("URL".into());
    } else {
        if DOMAIN_RE.captures_iter(&t).any(|c| !FILE_EXT.contains(&&c[1]) || &c[2] == "/") || MAIL_RE.is_match(&t) || IPV4_RE.is_match(&t) {
            out.push("ドメイン".into());
        }
        if SLASH_RE.captures_iter(&t).any(|c| [&c[1], &c[2]].iter().all(|p| p.chars().any(|x| x.is_ascii_alphabetic()))) {
            out.push("owner/repo".into());
        }
    }
    let mut seen = HashSet::new();
    out.retain(|w| seen.insert(w.clone()));
    out
}

/// 「どこへ」が、本文に、ひとまとまりで書いてあるか。ドメイン・URL・owner/repo は、全体とだけ合わせる（途中までの一致は合わせない）。ひらがなだけの語は、宛先とみなさない
pub(crate) fn to_in_text(text: &str, to: &str) -> bool {
    if to.chars().count() < TO_MIN || !to.chars().any(|c| c.is_alphanumeric() && !('\u{3041}'..='\u{309F}').contains(&c)) {
        return false;
    }
    let ascii = |c: char| if ('\u{FF01}'..='\u{FF5E}').contains(&c) { char::from_u32(c as u32 - 0xFEE0).unwrap_or(c) } else { c };
    // ドメイン・URL の中に出る文字
    let part = |c: char| c.is_ascii_alphanumeric() || "-_./@~%=&#+?:".contains(c);
    let (Some(first), Some(last)) = (to.chars().next().map(ascii), to.chars().last().map(ascii)) else { return false };
    text.match_indices(to).any(|(i, _)| {
        let before = text[..i].chars().last().map(ascii);
        let mut rest = text[i + to.len()..].chars().map(ascii);
        let (n1, n2) = (rest.next(), rest.next());
        // 「先:example.com」の「:」は、前の文の区切りとみなす
        let left = part(first) && before.is_some_and(|c| part(c) && c != ':');
        // 文の終わりの「.」「/」など（後ろに文字が続かない）は、区切りとみなす
        let right = part(last) && n1.is_some_and(|c| part(c) && (!"./:?".contains(c) || n2.is_some_and(|d| d.is_alphanumeric())));
        !left && !right
    })
}

/// 「どこへ」に使えない語（止める・待つ・打ち消す・問う・答えの語）。字の間の空白・記号は除いて比べる
const NOT_TO_JA: &[&str] = &[
    "待", "保留", "後で", "あとで", "後ほど", "のちほど", "後日", "後回", "明日", "明後日", "来週", "来月", "今度", "今日は", "今は", "いまは", "まだ", "マダ", "やめ", "ヤメ", "辞め", "止", "不要", "不可", "不明", "不安",
    "不採用", "不許可", "不同意", "不賛成", "無し", "なし", "ナシ", "ない", "無い", "ません", "だめ", "ダメ", "駄目", "いや", "イヤ", "嫌", "否", "違", "ちがう", "ちょっと", "却下", "取消", "取り消", "取下", "取り下",
    "承認", "許可", "何", "なに", "ナニ", "なぜ", "ナゼ", "なんで", "どう", "どれ", "どこ", "どの", "いつ", "だれ", "誰", "理由", "延期", "延ば", "見送", "差し戻", "差戻", "戻", "やり直", "未定", "未確認", "検討", "考え",
    "様子見", "スキップ", "ホールド", "ウエイト", "リジェクト", "エヌジー", "ノーサンキュー", "無理", "尚早", "不適切", "不十分", "現状維持", "来年", "次回", "次第", "持ち帰", "要注意", "判断", "再考", "再確認", "要確認", "確認中", "確認し", "相談", "質問", "疑問", "反対", "拒否", "撤回", "白紙", "中断", "凍結", "キャンセル", "ストップ", "ウェイト", "ペンディング", "マッテ", "ですか", "ますか", "でしょう",
    "のか", "って", "けど", "かも",
];
const NOT_TO_EN: &[&str] = &[
    "no", "not", "ng", "nope", "never", "none", "wait", "waiting", "hold", "stop", "cancel", "later", "pending", "pause", "postpone", "defer", "reject", "rejected", "deny", "denied", "decline", "abort", "undo", "revoke",
    "dont", "nogo", "maybe", "tbd", "tba", "nah", "nay", "skip", "veto", "halt", "freeze", "tomorrow", "soon", "pass", "rethink", "reconsider", "unsure", "hmm", "why", "what", "how", "when", "who", "which", "approve", "approved",
    // 「-」「_」「.」でつないだ形（つなぎを除いて比べる）
    "onhold", "holdon", "holdoff", "notnow", "notyet", "notok", "notsure", "notgood", "noway", "nothanks", "waitandsee",
];

/// 機械の形（全体）。1：スキームかアドレスの名前・2：ホスト・3：/ から後ろ
static MACHINE_HOST_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(https?://|[a-z0-9._%+\-]+@)?((?:[a-z0-9](?:[a-z0-9\-]*[a-z0-9])?\.)+(?:xn--[a-z0-9\-]+|[a-z]{2,24}))((?::[0-9]{1,5})?/[!-~]*)?$").unwrap());
static MACHINE_REPO_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([a-z0-9][a-z0-9_.\-]*)/([a-z0-9_.\-]+)$").unwrap());

/// 「どこへ」の形か：宛先の名前（3 字から。ドメイン・URL・owner/repo・アドレス・漢字・カタカナ・英数字）だけ。
/// 問い・感嘆の記号、ひらがなで始まる・終わるもの（文の切れはし。「さん」「さま」で終わるのは可）、止める・問う語は使えない。
/// 社長（AI）が付けるときと、持ち主が打った行の、両方で通す（付ける語を選んで、ふつうの返事を承認に見せられないように）
pub(crate) fn is_destination(to: &str) -> bool {
    let n = narrow(to).replace(['\'', '’'], "");
    // 「先:」は、Hub が付ける印（名前に含めない）
    if after_to_mark(to.trim()).is_some() || n.contains(['?', '!', '؟', '‽', '¿', '¡']) {
        return false;
    }
    let a: String = n.chars().filter(|c| c.is_alphanumeric()).collect();
    let hira = |c: char| ('\u{3041}'..='\u{309F}').contains(&c);
    let (Some(first), Some(last)) = (a.chars().next(), a.chars().last()) else { return false };
    if NOT_TO_EN.contains(&a.as_str()) || a.chars().count() < TO_MIN || hira(first) || (hira(last) && !a.ends_with("さん") && !a.ends_with("さま")) || NOT_TO_JA.iter().any(|w| a.contains(w)) {
        return false;
    }
    // 英語は、語ごとに見る（空白を除いた形も）。ドメイン・アドレス・owner/repo の中の「-」「_」は、語の区切りとみなさない（no-reply@example.com）が、つなぎを除いた形（no-go → nogo）は見る
    [n.trim().to_string(), no_space(&n)].iter().all(|s| {
        let address = !s.contains(char::is_whitespace) && s.contains(['.', '/', '@']);
        s.split(|c: char| !c.is_alphanumeric() && !(address && "-_".contains(c))).all(|w| !NOT_TO_EN.contains(&w) && !NOT_TO_EN.contains(&w.replace(['-', '_'], "").as_str()))
    })
}

/// 機械の形の宛先か：全体が、URL・ドメイン・メールのアドレス・owner/repo のどれか（ふつうの返事とまぎれない形）。ほかの名前は、会話では「先:」を付けて打つ。
/// スキームも @ も無いものは、「-」「_」で分けた語に、止める・問う語があれば、機械の形とみなさない（go/no-go。名前が本当にそうなら「先:」を付ける）
pub(crate) fn is_machine_to(to: &str) -> bool {
    let n = narrow(to);
    let t = n.trim().trim_end_matches(['。', '.', '、', ',']);
    let ext = |d: &str| d.rsplit('.').next().is_some_and(|e| FILE_EXT.contains(&e));
    let letters = |s: &str| s.chars().any(|c| c.is_ascii_alphabetic());
    let no_reply_word = |s: &str| s.split(|c: char| !c.is_alphanumeric()).all(|w| !NOT_TO_EN.contains(&w)) && is_destination(s);
    if let Some(c) = MACHINE_HOST_RE.captures(t) {
        // スキームも @ も / も無い「README.md」は、ファイルの名前とみなす
        return c.get(1).is_some() || (no_reply_word(t) && (c.get(3).is_some() || !ext(&c[2])));
    }
    no_reply_word(t) && MACHINE_REPO_RE.captures(t).is_some_and(|c| letters(&c[1]) && letters(&c[2]))
}
/// 会話で打つときの「どこへ」の形：機械の形はそのまま、ほかの名前は「先:」を付ける（会話での承認が「入」のあいだは、決裁箱にこの形を添える）
pub(crate) fn to_form(to: &str) -> String {
    if is_machine_to(to) { to.to_string() } else { format!("先:{to}") }
}
/// 打った「どこへ」から、宛先を取り出す：「先:〜」か、機械の形。どちらでもなければ None
pub(crate) fn typed_destination(typed: &str) -> Option<String> {
    let t = typed.trim();
    if let Some(rest) = after_to_mark(t) {
        return Some(rest.to_string()).filter(|r| !r.is_empty());
    }
    is_machine_to(t).then(|| t.to_string())
}
/// 頭の「先:」（全角の「：」も可）のうしろ
fn after_to_mark(t: &str) -> Option<&str> {
    t.strip_prefix('先').map(str::trim_start).and_then(|r| r.strip_prefix([':', '：'])).map(str::trim)
}

/// 「決-12」の形があるか（全角・半角・空白の有無・横棒の種類は、同じとみなす）
pub(crate) fn has_number_form(s: &str) -> bool {
    NUMBER_RE.is_match(&no_space(&narrow(s)))
}

// ---- 棚

/// 節と印が合わない行：承認待ちの節の外（実行待ち・実行済みなど）にある [ ]。いつも決裁箱に出して、⚠ に数える
pub(crate) fn misplaced(x: &ApprovalItem) -> bool {
    !x.checked && x.section != "pending"
}
/// 承認の記録の無い行（どの節にあっても）：記録の無い [x] と、節と印が合わない [ ]。どちらも ⚠ に数える
pub(crate) fn unrecorded(x: &ApprovalItem) -> bool {
    (x.checked && !x.approved_in_hub) || misplaced(x)
}
/// 決裁箱に出す棚。stored：社長が付けた棚。looked：持ち主が「見た」を押した。
/// 承認待ちの行と、承認の記録の無い行は、いつも、押すだけか決める（保存した値に関わらず）。持ち主が「見た」を押したものと、記録のある実行済みが、済んだ。ほか（実行待ちなど）は、棚に出さない（空）
fn shelf_of(x: &ApprovalItem, looked: bool, stored: &str) -> &'static str {
    if (x.section == "pending" && !x.checked) || (unrecorded(x) && !looked) {
        shelf_key(stored).unwrap_or("decide")
    } else if unrecorded(x) || (x.section == "done" && x.checked) {
        "done"
    } else {
        ""
    }
}
/// 承認の記録の無い行の、同じ文の行がある節の並び（例：done、approved+done）。「見た」は、これにも結ぶ（行が別の節へ移ったとき・写しが増えたときは、⚠ に戻る）
fn places(list: &[ApprovalItem]) -> HashMap<String, String> {
    let mut m: HashMap<String, Vec<&str>> = HashMap::new();
    for x in list.iter().filter(|x| unrecorded(x)) {
        m.entry(x.key.clone()).or_default().push(x.section);
    }
    m.into_iter()
        .map(|(k, mut v)| {
            v.sort();
            (k, v.join("+"))
        })
        .collect()
}
/// 番号を付ける行：記録のある実行済みのほかは、すべて
fn wants_number(x: &ApprovalItem) -> bool {
    !(x.section == "done" && x.approved_in_hub)
}

fn named_of(x: &ApprovalItem, it: &DecisionRow) -> Vec<String> {
    let mut w = named_words(&[x.text.as_str(), &it.summary, &it.pick, &it.to].join("\n"));
    if it.named && w.is_empty() {
        w.push("社長の印".into());
    }
    w
}

impl Hub {
    /// 承認の行に、番号と印を付ける（データの鍵を持ったまま呼ぶ）。戻り値：データを変えたか（変えたら保存する）
    pub(crate) fn inbox_tag_locked(d: &mut Data, business: &str, list: &mut [ApprovalItem], now: i64) -> bool {
        let mut at: HashMap<String, usize> = d.decision_rows.iter().enumerate().filter(|(_, x)| x.business == business).map(|(i, x)| (x.hash.clone(), i)).collect();
        let mut next = d.decision_rows.iter().map(|x| x.no).max().unwrap_or(0).max(d.decision_seq) + 1;
        let mut changed = false;
        let mut live: HashSet<String> = HashSet::new();
        let place = places(list);
        // 承認待ちを先に（行が多すぎても、承認待ちには番号が付くように）
        let mut order: Vec<usize> = (0..list.len()).collect();
        order.sort_by_key(|&i| list[i].section != "pending");
        for i in order {
            let h = sha(&list[i].key);
            let mut found = at.get(&h).copied();
            if found.is_none() && wants_number(&list[i]) && live.len() < NUMBERED_PER_BUSINESS {
                d.decision_rows.push(DecisionRow { no: next, business: business.to_string(), hash: h.clone(), at: now, seen: now, ..Default::default() });
                d.decision_seq = next;
                next += 1;
                changed = true;
                found = Some(d.decision_rows.len() - 1);
                at.insert(h.clone(), d.decision_rows.len() - 1);
            }
            let none = DecisionRow::default();
            let it = match found {
                Some(k) => {
                    live.insert(h);
                    if now - d.decision_rows[k].seen > SEEN_STEP {
                        d.decision_rows[k].seen = now;
                        changed = true;
                    }
                    &d.decision_rows[k]
                }
                None => &none,
            };
            let named = named_of(&list[i], it);
            let here = if unrecorded(&list[i]) { place.get(&list[i].key).cloned().unwrap_or_default() } else { String::new() };
            let looked = if !here.is_empty() && it.looked_in == here { it.looked_at } else { 0 };
            let tag = Tag {
                no: it.no,
                at: it.at,
                shelf: shelf_of(&list[i], looked > 0, &it.shelf),
                looked,
                place: here,
                summary: it.summary.clone(),
                pick: it.pick.clone(),
                to: it.to.clone(),
                to_at: it.to_at,
                named,
            };
            list[i].tag = tag;
        }
        // 覚えすぎない：いまファイルに無い行を、長く見ていない順に忘れる（番号は連番なので、忘れても使い回さない）
        let mine = d.decision_rows.iter().filter(|x| x.business == business).count();
        if mine > KEEP_PER_BUSINESS {
            let mut old: Vec<(i64, u64)> = d.decision_rows.iter().filter(|x| x.business == business && !live.contains(&x.hash)).map(|x| (x.seen, x.no)).collect();
            old.sort();
            let drop: HashSet<u64> = old.into_iter().take(mine - KEEP_PER_BUSINESS).map(|(_, n)| n).collect();
            if !drop.is_empty() {
                d.decision_rows.retain(|x| !drop.contains(&x.no));
                changed = true;
            }
        }
        changed
    }

    /// 番号・棚・印を、出す形にする（ui：人の画面。見えない文字を印にする。false：AI に渡すデータとして掃除する）
    pub(crate) fn inbox_tag_out(t: &Tag, ui: bool) -> Map<String, Value> {
        let line = |s: &str, max: usize| if ui { one_line(&mark_invisible(s), max) } else { data_line(s, max) };
        let mut o = Map::new();
        if t.no > 0 {
            o.insert("no".into(), json!(no_label(t.no)));
            o.insert("noAt".into(), json!(t.at));
        }
        if !t.shelf.is_empty() {
            o.insert("shelf".into(), json!(t.shelf));
        }
        o.insert("named".into(), json!(t.named));
        if t.looked > 0 {
            o.insert("looked".into(), json!(t.looked));
        }
        if ui && !t.place.is_empty() {
            o.insert("place".into(), json!(t.place));
        }
        for (k, v, max) in [("summary", &t.summary, SUMMARY_MAX * 2), ("pick", &t.pick, PICK_MAX * 2), ("to", &t.to, TO_MAX * 2)] {
            if !v.is_empty() {
                o.insert(k.into(), json!(line(v, max)));
            }
        }
        o
    }
    /// 会話で打つときの「どこへ」の形（「決-21 承認 先:〜」の「先:〜」）。名指しの行にだけ
    pub(crate) fn inbox_to_form(t: &Tag) -> Option<String> {
        (!t.named.is_empty() && is_destination(&t.to)).then(|| data_line(&to_form(&t.to), TO_MAX * 2))
    }

    /// MCP の inbox_note：決裁箱の行に、社長が、棚・1 行の要約・推し・どこへ を付ける（データだけ。承認・却下・記録は変わらない）
    pub fn inbox_note(&self, caller: Option<&str>, a: &Value) -> Result<Value> {
        let c = self.org_caller(caller, "決裁箱の印（inbox_note）")?;
        if c.role != OrgRole::President {
            bail!("決裁箱の印（inbox_note）を付けられるのは、社長だけです");
        }
        if self.store.data.lock().company_global_stop.is_some() || self.company_is_stopped(&c.business) {
            bail!("停止中です（⏸）。停止中は、決裁箱の印を受けません");
        }
        let o = a.as_object().ok_or_else(|| anyhow!("引数は {{items: [...]}} の形で書いてください"))?;
        if let Some(k) = o.keys().find(|k| *k != "items") {
            bail!("「{}」は使えません（使えるのは items だけ）", one_line(k, 30));
        }
        let items = o.get("items").and_then(|v| v.as_array()).ok_or_else(|| anyhow!("items（番号ごとの印の並び）を書いてください"))?;
        if items.is_empty() || items.len() > NOTES_PER_CALL {
            bail!("items は 1〜{NOTES_PER_CALL} 件で書いてください");
        }
        let mut notes = Vec::new();
        let mut seen = HashSet::new();
        for v in items {
            let n = Note::parse(v)?;
            if !seen.insert(n.no) {
                bail!("{} が、2 回書かれています", no_label(n.no));
            }
            notes.push(n);
        }
        // いまのファイルの行と突き合わせる（文が変わった・消えた行の番号には、付けない）
        let mut rows: HashMap<String, HashMap<u64, Vec<ApprovalItem>>> = HashMap::new();
        for n in &notes {
            let l = no_label(n.no);
            let biz = self.store.data.lock().decision_rows.iter().find(|x| x.no == n.no).map(|x| x.business.clone()).ok_or_else(|| anyhow!("{l} は、ありません（番号は company_get の approvals の no）"))?;
            if !rows.contains_key(&biz) {
                rows.insert(biz.clone(), self.inbox_rows(&biz)?);
            }
            let same = rows[&biz].get(&n.no).ok_or_else(|| anyhow!("{l} の行は、いまのファイルにありません（文が変わったか、消えました。company_get で、いまの番号を確かめる）"))?;
            // 同じ文の行が 2 つ以上あれば、どの行にも合うときだけ
            for row in same {
                n.check(row)?;
            }
        }
        // すべて通ったら、まとめて書く（1 つでも断ったら、何も書かない）
        let now = now_ms();
        let mut out = Vec::new();
        {
            let mut d = self.store.data.lock();
            for n in &notes {
                let Some(it) = d.decision_rows.iter_mut().find(|x| x.no == n.no) else { bail!("{} は、ありません", no_label(n.no)) };
                // 返事に書くのは、承認待ちの行（無ければ、初めの行）のようす
                let same = &rows[&it.business][&n.no];
                let row = same.iter().find(|x| x.section == "pending" && !x.checked).unwrap_or(&same[0]);
                n.apply(it, now);
                it.note_by = c.id.clone();
                it.note_at = now;
                // 一度付いた名指しの印は、あとから文を直しても外れない
                let words = named_of(row, it);
                it.named = it.named || !words.is_empty();
                let shelf = shelf_of(row, row.tag.looked > 0, &it.shelf);
                out.push(json!({ "no": no_label(n.no), "shelf": shelf, "named": words, "summary": it.summary, "pick": it.pick, "to": it.to }));
            }
        }
        self.store.save();
        self.company_badge_forget();
        self.audit(&c.name, "company", &format!("決裁箱の印を付けました（{} 件。承認ではありません）：{}", out.len(), notes.iter().map(|n| no_label(n.no)).collect::<Vec<_>>().join("・")));
        Ok(json!({
            "saved": out.len(),
            "items": out,
            "note": "決裁箱の並べ方と、読みやすい 1 行を付けただけです。承認ではありません（承認・却下は、オーナーが Hub の画面で行う。進めてよいのは approvedInHub: true だけ）。名指しの印（named）は、Hub が付けたもので、外せません。",
        }))
    }
}

impl Hub {
    /// 持ち主の「見た」（人の画面だけ。IPC の company:looked）：承認の記録の無い行（記録の無い [x]・節と印が合わない [ ]）を、上の ⚠ の数から外す。
    /// 承認ではない（承認の記録は作らず、社長は、これを実行してよくはならない）。行の文と、その行がある節に結ぶ（変われば、⚠ に戻る）。
    pub fn company_mark_looked(&self, id: &str, key: &str, place: &str) -> Result<Value> {
        let rows = self.inbox_rows(id)?;
        let row = rows.values().flatten().find(|x| x.key == key && unrecorded(x)).ok_or_else(|| anyhow!("その行が、ファイルに見つかりません（社長が書き換えた可能性があります。開き直してください）"))?;
        if row.tag.place != place {
            bail!("この行は、画面に出したあとに、ほかの節へ移ったか、写しが増えました。開き直して、中身を見てから、もう一度押してください");
        }
        {
            let mut d = self.store.data.lock();
            let it = d.decision_rows.iter_mut().find(|x| x.no == row.tag.no).ok_or_else(|| anyhow!("{} は、ありません", no_label(row.tag.no)))?;
            it.looked_at = now_ms();
            it.looked_in = row.tag.place.clone();
        }
        self.store.save();
        self.company_badge_forget();
        self.audit("人", "company", &format!("承認の記録の無い行を「見た」にしました（承認ではありません）：{}　{}", no_label(row.tag.no), one_line(&row.key, 120)));
        Ok(json!({ "done": true }))
    }
}

/// inbox_note の 1 件（省いた項目は、いまのまま）
struct Note {
    no: u64,
    shelf: Option<&'static str>,
    summary: Option<String>,
    pick: Option<String>,
    to: Option<String>,
    named: bool,
}
impl Note {
    fn parse(v: &Value) -> Result<Note> {
        let o = v.as_object().ok_or_else(|| anyhow!("items の 1 件は {{no, shelf, summary, pick, to, named}} の形で書いてください"))?;
        let no = match o.get("no") {
            Some(Value::Number(n)) => n.as_u64(),
            Some(Value::String(s)) => no_space(&narrow(s)).trim_start_matches("決-").parse::<u64>().ok(),
            _ => None,
        }
        .filter(|n| *n > 0)
        .ok_or_else(|| anyhow!("no（番号。company_get の approvals の no）を書いてください"))?;
        let l = no_label(no);
        if let Some(k) = o.keys().find(|k| !["no", "shelf", "summary", "pick", "to", "named"].contains(&k.as_str())) {
            bail!("{l}：「{}」は使えません（使えるのは no・shelf・summary・pick・to・named）", one_line(k, 30));
        }
        let shelf = match o.get("shelf") {
            None | Some(Value::Null) => None,
            // 承認待ちの行と、承認の記録の無い [x] は、いつも開いた棚に出す。ほかの棚には、社長は置けない
            Some(s) => Some(s.as_str().and_then(shelf_key).ok_or_else(|| anyhow!("{l}：その棚（shelf）には置けません。置けるのは press（押すだけ）か decide（決める）だけです"))?),
        };
        let named = match o.get("named") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(true)) => true,
            _ => bail!("{l}：名指しの印は、足せますが、外せません（named は true だけ）"),
        };
        let text = |k: &str, what: &str, max: usize| -> Result<Option<String>> {
            match o.get(k) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(s)) => note_text(s, max).map(Some).map_err(|e| anyhow!("{l}：{what}：{e}")),
                Some(_) => bail!("{l}：{what} は文字で書いてください"),
            }
        };
        let n = Note { no, shelf, named, summary: text("summary", "summary（要約）", SUMMARY_MAX)?, pick: text("pick", "pick（推し）", PICK_MAX)?, to: text("to", "to（どこへ）", TO_MAX)? };
        if n.shelf.is_none() && n.summary.is_none() && n.pick.is_none() && n.to.is_none() && !n.named {
            bail!("{l}：shelf・summary・pick・to・named のどれかを書いてください");
        }
        Ok(n)
    }
    /// 行の、いまの文と照らす
    fn check(&self, row: &ApprovalItem) -> Result<()> {
        let l = no_label(self.no);
        if row.approved_in_hub {
            bail!("{l} は、もうオーナーが承認しています（印は付けられません）");
        }
        if row.tag.looked > 0 {
            // 「見た」は、同じ文の行どうしで分け合う（紛れ込んだ写しの行で押されたときも、ここで断る）
            bail!("{l}（または同じ文の別の行）は、もうオーナーが見ています（印は付けられません）");
        }
        if let Some(to) = self.to.as_deref().filter(|t| !t.is_empty()) {
            if !is_destination(to) {
                bail!("{l}：to（どこへ）は、宛先の名前だけ（{TO_MIN} 字から。ドメイン・URL・owner/repo・アドレス・会社や人の名前。問いの記号・ひらがなで始まる文・「待って」「保留」などの語・頭の「先:」は使えない）");
            }
            if !to_in_text(&row.text, to) {
                bail!("{l}：to（どこへ）は、その行の本文に、同じ文字で書いてあるものだけ（{TO_MIN} 字から。ドメイン・URL・owner/repo は、途中までではなく全体を書く）");
            }
        }
        Ok(())
    }
    fn apply(&self, it: &mut DecisionRow, now: i64) {
        if self.to.as_ref().is_some_and(|t| *t != it.to) {
            it.to_at = now;
        }
        if let Some(s) = self.shelf {
            it.shelf = s.into();
        }
        for (v, t) in [(&self.summary, &mut it.summary), (&self.pick, &mut it.pick), (&self.to, &mut it.to)] {
            if let Some(v) = v {
                *t = v.clone();
            }
        }
        it.named = it.named || self.named;
    }
}

/// 社長が書く短い文：1 行にそろえる。見えない文字・制御文字・確認の画面の語・番号の形は断る。【】は［］にする
fn note_text(s: &str, max: usize) -> Result<String> {
    if has_invisible(s) {
        bail!("見えない文字（幅のない文字・文字の向きの制御）があります");
    }
    Hub::assert_agent_text(s)?;
    let t = one_line(&Hub::agent_text(s), usize::MAX);
    let n = t.chars().count();
    if n > max {
        bail!("長すぎます（{n} 字。{max} 字まで）");
    }
    if has_number_form(&t) {
        bail!("「決-数字」の形は書けません（番号は、Hub が付けます）");
    }
    Ok(t)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::company::parse_approvals;
    use crate::meetings::tests::org_hub;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    pub(crate) const PLAIN: &str = "2026-12-10 一覧の並びを新しい順にする — 見やすい";
    pub(crate) const MONEY: &str = "2026-12-11 監査を頼む（お金がかかる）。頼む先は 山田監査事務所 — 安心のため";
    pub(crate) const OLD: &str = "2026-12-01 色をそろえた — 見やすい";
    pub(crate) const OLD_REL: &str = "2026-12-02 リリースした — 配布のため";

    pub(crate) fn file(hub: &Hub, biz: &str) -> PathBuf {
        let cwd = hub.store.data.lock().businesses.iter().find(|b| b.id == biz).unwrap().cwd.clone();
        Path::new(&cwd).join("company").join("APPROVALS.md")
    }
    pub(crate) fn write(hub: &Hub, biz: &str, pending: &[&str], waiting: &[&str], done: &[&str]) {
        let sec = |h: &str, b: &str, l: &[&str]| format!("## {h}\n{}\n", l.iter().map(|x| format!("- [{b}] {x}\n")).collect::<String>());
        let f = file(hub, biz);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, format!("# APPROVALS.md\n\n{}{}{}", sec("承認待ち", " ", pending), sec("承認済み（実行待ち）", "x", waiting), sec("実行済み", "x", done))).unwrap();
    }
    fn rows(hub: &Hub, biz: &str, ui: bool) -> Vec<Value> {
        hub.company_get(biz, 0, ui).unwrap()["approvals"].as_array().unwrap().clone()
    }
    pub(crate) fn row(hub: &Hub, biz: &str, part: &str) -> Value {
        rows(hub, biz, false).into_iter().find(|x| x["text"].as_str().unwrap().contains(part)).unwrap_or_else(|| panic!("{part} の行が無い"))
    }
    pub(crate) fn setup(prefix: &str) -> (Arc<Hub>, PathBuf, [String; 6]) {
        let (hub, d, ids) = org_hub(prefix);
        for b in ["alpha", "hqb"] {
            hub.company_install(b).unwrap();
        }
        write(&hub, "alpha", &[PLAIN, MONEY], &[], &[OLD, OLD_REL]);
        (hub, d, ids)
    }
    fn refuse(hub: &Hub, pres: &str, item: Value) -> String {
        let before = serde_json::to_string(&hub.store.data.lock().decision_rows).unwrap();
        let e = hub.inbox_note(Some(pres), &json!({ "items": [item.clone()] })).expect_err(&format!("断るはず：{item}")).to_string();
        assert_eq!(before, serde_json::to_string(&hub.store.data.lock().decision_rows).unwrap(), "断ったら、何も変わらない：{item}");
        e
    }

    #[test]
    fn named_words_are_found_in_any_writing() {
        for (t, w) in [
            ("お金がかかる", "お金"),
            ("お 金 が かかる", "お金"),
            ("ｸﾚｼﾞｯﾄｶｰﾄﾞを使う", "カード"),
            ("カ－ドを使う", "カード"),
            ("ﾃﾞﾌﾟﾛｲする", "デプロイ"),
            ("新しい版をＲＥＬＥＡＳＥする", "release"),
            ("Publicにする", "public"),
            ("相手に DM を出す", "DM"),
            ("https://example.com に載せる", "URL"),
            ("ｈｔｔｐｓ：／／example.com", "URL"),
            ("owner-a/repo.b に出す", "owner/repo"),
            ("古い控えを消す", "消す"),
            ("銀行に振り込む", "振り込"),
            ("請求書を送金する", "送金"),
            ("合言葉を変える", "合言葉"),
            ("DB のマイグレーション", "マイグレーション"),
            ("DB を migrate する", "migrat"),
            ("写しを Upload", "upload"),
            ("ﾊﾟｽﾜｰﾄﾞの作り直し", "パスワード"),
            ("資料を共有する", "共有"),
            ("代金を決済する", "決済"),
            // ひらがな・字の間の記号・空白・互換の文字
            ("りりーすする", "リリース"),
            ("かーどで はらう", "カード"),
            ("公・開する", "公開"),
            ("公-開する", "公開"),
            ("削/除する", "削除"),
            ("リ リ ー ス", "リリース"),
            ("pub-lic にする", "public"),
            ("ⓟⓤⓑⓛⓘⓒ にする", "public"),
            ("𝐝𝐞𝐥𝐞𝐭𝐞 する", "delete"),
            // 短い英語・続く形
            ("DB を drop する", "drop"),
            ("API_KEY を作り直す", "key"),
            ("Posting する", "post"),
            ("一覧に載せます", "載せ"),
            ("相手に送ります", "送り"),
            // メールのアドレス（後ろが拡張子と同じ国のドメインでも）
            ("info@example.sh に送る用意", "ドメイン"),
            ("ｉｎｆｏ＠ｅｘａｍｐｌｅ．ｒｓ", "ドメイン"),
            // お金の額
            ("毎月 3,000 円", "金額"),
            ("５万円まで", "金額"),
            ("三万円くらい", "金額"),
            ("$20 かかる", "金額"),
            ("￥1000", "金額"),
            ("20 USD", "金額"),
            ("10㌦", "金額"),
            // スキームの無いドメイン
            ("example.com に置く", "ドメイン"),
            ("先はexample.co.jpです", "ドメイン"),
            ("ｅｘａｍｐｌｅ．ｃｏｍ", "ドメイン"),
            ("192.0.2.10 に置く", "ドメイン"),
            ("example.md/ に置く", "ドメイン"),
            ("example.xn--p1ai に置く", "ドメイン"),
        ] {
            assert!(named_words(t).iter().any(|x| x == w), "{t} → {:?}", named_words(t));
        }
        for t in ["一覧の並びを新しい順にする", "12/17 までに決める", "admin の画面の色", "見出しを 1/2 の大きさに", "動くかどうか確かめる", "README.md と inbox.rs を直す", "V10.1.0 に上げる", "キーボードの操作を足す", "スキーマの図", "monkey の絵", "円い形にする"] {
            assert_eq!(named_words(t), Vec::<String>::new(), "{t}");
        }
    }

    #[test]
    fn number_form_is_found_in_any_writing() {
        for t in ["決-12", "決 - 12", "決－１２", "決ー3", "先に 決—7 を", "決‐9", "決12", "決・12", "決：12", "决-12", "先に决12"] {
            assert!(has_number_form(t), "{t}");
        }
        for t in ["決める", "解決 3 件", "12 を決める", "決定-案", "解決12件", "採決 5 回"] {
            assert!(!has_number_form(t), "{t}");
        }
    }

    #[test]
    fn numbers_are_serial_across_businesses_and_follow_the_text() {
        let (hub, d, _) = setup("ibno");
        write(&hub, "hqb", &["2026-12-12 全社の目標を見直す"], &[], &[]);
        let a = row(&hub, "alpha", "新しい順")["no"].as_str().unwrap().to_string();
        let b = row(&hub, "alpha", "監査")["no"].as_str().unwrap().to_string();
        let c = row(&hub, "hqb", "目標を見直す")["no"].as_str().unwrap().to_string();
        assert_eq!(HashSet::from([a.clone(), b.clone(), c.clone()]).len(), 3, "全事業で 1 つの連番");
        assert!(a.starts_with("決-"));
        // 何度読んでも、画面から読んでも、同じ番号。読み直しだけでは、データを書き換えない
        let saved = serde_json::to_string(&hub.store.data.lock().decision_rows).unwrap();
        assert_eq!(rows(&hub, "alpha", true).iter().find(|x| x["text"].as_str().unwrap().contains("監査")).unwrap()["no"], json!(b));
        assert_eq!(saved, serde_json::to_string(&hub.store.data.lock().decision_rows).unwrap());
        // 文が変われば、新しい番号（古い番号は、どの行も指さない）
        let money2 = MONEY.replace("山田監査事務所", "鈴木監査事務所");
        write(&hub, "alpha", &[PLAIN, &money2], &[], &[]);
        let b2 = row(&hub, "alpha", "監査")["no"].as_str().unwrap().to_string();
        assert!(b2 != b && b2 != c, "{b} → {b2}");
        assert!(!rows(&hub, "alpha", false).iter().any(|x| x["no"] == json!(b)));
        // 行が消えても、番号は使い回さない
        write(&hub, "alpha", &["2026-12-13 別の行"], &[], &[]);
        let n = row(&hub, "alpha", "別の行")["no"].as_str().unwrap().to_string();
        assert!(![a, b, b2, c].contains(&n));
        // 承認しても、番号は同じ（文が同じなので）
        let key = parse_approvals(&std::fs::read_to_string(file(&hub, "alpha")).unwrap())[0].key.clone();
        hub.company_decide("alpha", &key, true).unwrap();
        let r = row(&hub, "alpha", "別の行");
        assert_eq!((r["no"].as_str().unwrap(), r["approvedInHub"].as_bool().unwrap()), (n.as_str(), true));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn many_rows_keep_pending_numbers_and_stay_bounded() {
        let (hub, d, _) = setup("ibmany");
        let many: Vec<String> = (0..700).map(|i| format!("2026-12-01 前からある行 {i}")).collect();
        let many: Vec<&str> = many.iter().map(|s| s.as_str()).collect();
        write(&hub, "alpha", &[PLAIN], &many, &[]);
        assert!(row(&hub, "alpha", "新しい順")["no"].is_string(), "承認待ちを先に数える");
        let n1 = hub.store.data.lock().decision_rows.len();
        assert_eq!(n1, NUMBERED_PER_BUSINESS);
        rows(&hub, "alpha", false);
        assert_eq!(hub.store.data.lock().decision_rows.len(), n1, "読み直しても増えない");
        for r in 0..4 {
            let next: Vec<String> = (0..400).map(|i| format!("2026-12-02 {r} 回目の行 {i}")).collect();
            write(&hub, "alpha", &[PLAIN], &next.iter().map(|s| s.as_str()).collect::<Vec<_>>(), &[]);
            rows(&hub, "alpha", false);
        }
        let dd = hub.store.data.lock();
        assert!(dd.decision_rows.len() <= KEEP_PER_BUSINESS);
        assert_eq!(dd.decision_rows.iter().map(|x| x.no).max().unwrap(), dd.decision_seq);
        drop(dd);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 「どこへ」は、本文にひとまとまりで書いてあるものだけ（ドメイン・URL・owner/repo は、全体とだけ合わせる）
    #[test]
    fn to_matches_only_a_whole_destination() {
        let t = "buildersloop/buildoffice の Release に出す。写しは https://docs.example.com/a に置き、知らせは a.example.com.evil.test へ。先:example.org。頼む先は 山田監査事務所 にする";
        for ok in ["buildersloop/buildoffice", "buildersloop/buildoffice の Release", "https://docs.example.com/a", "a.example.com.evil.test", "example.org", "山田監査事務所"] {
            assert!(to_in_text(t, ok), "{ok}");
        }
        for bad in ["buildersloop/build", "buildoffice", "buildersloop", "docs.example.com", "example.com", "a.example.com", "evil.test", "https://docs.example.com", "com", "する", "に", "山", "佐藤監査事務所", "。", ""] {
            assert!(!to_in_text(t, bad), "{bad}");
        }
        assert!(to_in_text("公開先は example.com.", "example.com"), "文の終わりの点");
        assert!(!to_in_text("公開先は not-example.com", "example.com"));
        assert!(!to_in_text("公開先は example.com．evil.test", "example.com"), "全角の点");
        assert!(!to_in_text("公開先は example.com.みんな", "example.com"), "日本語のドメイン");
        assert!(!to_in_text("公開先は example.com/日本語", "example.com"));
    }

    /// 品質保証の見直しで見つかった、断る語の一覧に無かった返事
    pub(crate) const QA_WORDS: &[&str] = &[
        "様子見", "様子見中", "スキップ", "ホールド", "ウエイト", "リジェクト", "エヌジー", "ノーサンキュー", "絶対無理", "時期尚早", "不適切", "不十分", "現状維持", "来年度", "次回以降", "持ち帰り", "要注意", "内容次第", "社長判断", "nah",
        "nay", "skip", "veto", "halt", "freeze", "tomorrow", "soon", "pass", "rethink", "reconsider", "unsure", "hmm",
    ];

    /// 機械の形に見える、英語の返事（つないだもの・点で切ったもの）
    pub(crate) const REPLY_FORMS: &[&str] = &[
        "go/no-go", "go/no_go", "not-now/ok", "ok/not-yet", "on-hold.next", "hold-on.now", "ok/on-hold", "ok/wait-and-see", "ok/hold-off", "ok/w-a-i-t", "ok/no-way", "GO/NO-GO", "ｇｏ／ｎｏ－ｇｏ", "yes/no", "wait/hold", "no.way", "stop.now", "tbd/tba",
    ];

    /// 会話で打つ「どこへ」：機械の形はそのまま、ほかの名前は「先:」を付けたときだけ
    #[test]
    fn names_need_the_mark_and_machine_forms_do_not() {
        for m in [
            "example.com", "docs.example.co.jp", "https://docs.example.com/a?b=1#c", "http://example.com", "example.com/a/b", "example.com:8080/x", "info@example.com", "no-reply@mail.example.com", "owner-a/repo.b", "ＥＸＡＭＰＬＥ．ｃｏｍ", "example.com。",
            "https://example.com/README.md", "xn--eckwd4c7c.xn--zckzah",
        ] {
            assert!(is_machine_to(m), "{m}");
            assert_eq!(to_form(m), m);
            assert_eq!(typed_destination(m).as_deref(), Some(m));
        }
        for x in [
            "", "山田監査事務所", "山田監査事務所.com", "Example Inc", "owner/repo の Release", "https://", "https://example", "example", "a b.com", "README.md", "main.rs", "12/24", "1/2", "a/b/c", "/repo", "owner/", "@example.com", "様子見/保留", "192.0.2.1", "example.com へ", "example .com",
        ] {
            assert!(!is_machine_to(x), "{x}");
            assert!(typed_destination(x).is_none(), "{x}");
        }
        // 点・斜線をはさんだ英語は、本物のドメイン・owner/repo と形では分けられないので、機械の形のまま（使われるのは、社長が本文から選び、決裁箱に出ているものと同じ文字を打ったときだけ）
        for m in ["next.week", "ask.me", "call.me", "this/week", "plan/b", "asap/ok"] {
            assert!(is_machine_to(m) && is_destination(m), "{m}");
        }
        // 「-」「_」でつないだ語も、1 語ずつ見る：止める・問う語が入る owner/repo・ドメインは「先:」が要る（スキームか @ のあるものは、返事とまぎれないのでそのまま）
        for x in REPLY_FORMS.iter().copied().chain(["acme/no-code", "acme/how_to", "how-to.example.com", "example.com/wait-list"]) {
            assert!(!is_machine_to(x) && typed_destination(x).is_none(), "{x}");
            assert_eq!(to_form(x), format!("先:{x}"));
        }
        for m in ["https://how-to.example.com/no-code", "no-reply@example.com", "next-step/on-call"] {
            assert_eq!(typed_destination(m).as_deref(), Some(m), "{m}");
        }
        assert_eq!(typed_destination("先:acme/no-code").as_deref(), Some("acme/no-code"));
        assert_eq!(to_form("山田監査事務所"), "先:山田監査事務所");
        for t in ["先:山田監査事務所", "先：山田監査事務所", " 先 ： 山田監査事務所 ", "先: 山田監査事務所"] {
            assert_eq!(typed_destination(t).as_deref(), Some("山田監査事務所"), "{t}");
        }
        for t in ["先:", "先：　", "先", "先 山田監査事務所", "宛先:山田監査事務所", "山田監査事務所 先:", "では先:山田監査事務所"] {
            assert!(typed_destination(t).is_none(), "{t}");
        }
        assert_eq!(typed_destination("先:example.com").as_deref(), Some("example.com"));
    }

    /// 「どこへ」は、宛先の名前の形だけ（問い・止める・打ち消す語・文の切れはしは使えない）
    #[test]
    fn destination_is_a_name_not_a_phrase() {
        for ok in [
            "山田監査事務所", "山田さん", "株式会社サンプル", "サンプル商店", "example.com", "https://docs.example.com/a", "owner-a/repo.b", "owner/repo の Release", "info@example.com", "no-reply@example.com", "acme/no-code", "Example Inc",
            "ｅｘａｍｐｌｅ．ｃｏｍ", "notion.so", "Knowledge Base",
        ] {
            assert!(is_destination(ok), "{ok}");
        }
        // 機械の形に見える返事
        for w in REPLY_FORMS.iter().copied().chain(["n/a", "not/now", "w.a.it", "st.op", "no-go", "wait-and-see", "on-hold"]) {
            assert!(!is_destination(w), "{w}");
        }
        // 断る語の一覧に足りないものがあっても、機械の形でなければ「先:」が要る
        for w in QA_WORDS {
            assert!(!is_destination(w), "{w}");
            assert!(!is_machine_to(w) && typed_destination(w).is_none(), "{w}");
        }
        for bad in [
            "先:山田監査事務所", "先：山田監査事務所", "", "。", "A社", "保留", "保 留", "待って", "待ってください", "少し待つ", "って何", "って何？", "何？", "やめて", "ヤメテ", "？", "?", "example.com?", "本当！", "不要", "不要です", "中止", "一旦停止", "却下", "後で", "明日", "来週実行", "まだ早い",
            "だめ", "ダメです", "いやだな", "否決", "違う", "検討中", "承認しない", "要確認", "キャンセル", "ｷｬﾝｾﾙ希望", "ストップ", "は山田監査事務所", "に公開", "公開する", "公開するの", "本当か", "no", "NO!", "not now", "w a i t", "wait", "please wait", "stop.", "hold on",
            "don't", "no-go", "cancel/stop", "ｗａｉｔ", "later", "why",
        ] {
            assert!(!is_destination(bad), "{bad}");
        }
    }

    /// 承認待ちと、承認の記録の無い [x] は、どの節でも、いつも開いた棚（押すだけ・決める）に出す
    #[test]
    fn open_rows_stay_on_open_shelves() {
        let (hub, d, [pres, ..]) = setup("ibshelf");
        let t = "2026-12-05 記録の無い実行待ち";
        write(&hub, "alpha", &[PLAIN, MONEY], &[t], &[OLD, OLD_REL]);
        for x in ["新しい順", "実行待ち", "色をそろえた", "リリースした"] {
            assert_eq!(row(&hub, "alpha", x)["shelf"], json!("decide"), "社長が付けていない行は「決める」：{x}");
        }
        for x in ["新しい順", "監査", "実行待ち", "色をそろえた", "リリースした"] {
            let no = row(&hub, "alpha", x)["no"].clone();
            for s in ["later", "done"] {
                assert!(refuse(&hub, &pres, json!({ "no": no, "shelf": s })).contains("置けません"), "{x}");
            }
            hub.inbox_note(Some(&pres), &json!({ "items": [{ "no": no, "shelf": "press" }] })).unwrap();
            assert_eq!(row(&hub, "alpha", x)["shelf"], json!("press"));
        }
        // hub.json の値を書き換えても、読むときに戻す
        for v in ["later", "done", "x"] {
            hub.store.data.lock().decision_rows.iter_mut().for_each(|x| x.shelf = v.into());
            for x in ["新しい順", "監査", "実行待ち", "色をそろえた", "リリースした"] {
                assert_eq!(row(&hub, "alpha", x)["shelf"], json!("decide"), "{v}：{x}");
            }
        }
        // 承認の記録のある行：実行待ちは棚に出さず、実行済みは「済んだ」
        hub.company_decide("alpha", &key_of(&hub, "新しい順"), true).unwrap();
        assert!(row(&hub, "alpha", "新しい順").get("shelf").is_none());
        write(&hub, "alpha", &[MONEY], &[], &[PLAIN]);
        let r = row(&hub, "alpha", "新しい順");
        assert_eq!((&r["shelf"], &r["approvedInHub"]), (&json!("done"), &json!(true)));
        let _ = std::fs::remove_dir_all(&d);
    }
    pub(crate) fn key_of(hub: &Hub, part: &str) -> String {
        rows(hub, "alpha", true).into_iter().find(|x| x["text"].as_str().unwrap().contains(part)).unwrap()["key"].as_str().unwrap().to_string()
    }
    fn place_of(hub: &Hub, part: &str) -> String {
        rows(hub, "alpha", true).into_iter().find(|x| x["text"].as_str().unwrap().contains(part)).unwrap()["place"].as_str().unwrap_or("").to_string()
    }

    // T22：承認の記録の無い [x] は、節にも棚にも関わらず数える。外せるのは、持ち主が画面で押す「見た」だけ（承認ではない）
    #[test]
    fn unrecorded_rows_are_counted_until_the_owner_looks() {
        let (hub, d, [pres, ..]) = setup("ibt22");
        let t = "2026-12-05 記録の無い実行待ち";
        write(&hub, "alpha", &[PLAIN, MONEY], &[t], &[OLD, OLD_REL]);
        let count = || {
            hub.company_badge_forget();
            let b = hub.company_badge();
            assert_eq!(b["by"]["alpha"]["unverified"], b["unverified"]);
            (b["pending"].as_u64().unwrap(), b["unverified"].as_u64().unwrap())
        };
        assert_eq!(count(), (2, 3), "実行済みの節の行も数える。決めるものの数には混ざらない");
        // 社長の印では、数は変わらない。「見た」は付けられない
        for x in ["実行待ち", "色をそろえた", "リリースした"] {
            let no = row(&hub, "alpha", x)["no"].clone();
            hub.inbox_note(Some(&pres), &json!({ "items": [{ "no": no, "shelf": "press", "summary": "もう終わったもの" }] })).unwrap();
            for k in ["looked", "seen", "lookedAt", "lookedIn"] {
                assert!(refuse(&hub, &pres, json!({ "no": no, "shelf": "press", k: true })).contains("使えません"));
            }
        }
        assert_eq!(count(), (2, 3));
        // 持ち主の「見た」：数から外れて「済んだ」に移る。承認の記録・ファイルは変わらない
        let ledger = hub.store.data.lock().company_ledger.clone();
        let text = std::fs::read_to_string(file(&hub, "alpha")).unwrap();
        hub.company_mark_looked("alpha", &key_of(&hub, "色をそろえた"), &place_of(&hub, "色をそろえた")).unwrap();
        hub.company_mark_looked("alpha", &key_of(&hub, "実行待ち"), &place_of(&hub, "実行待ち")).unwrap();
        assert_eq!(count(), (2, 1));
        let r = row(&hub, "alpha", "色をそろえた");
        assert_eq!((&r["shelf"], &r["approvedInHub"]), (&json!("done"), &json!(false)));
        assert!(r["looked"].as_i64().unwrap() > 0);
        assert_eq!(hub.store.data.lock().company_ledger, ledger);
        assert_eq!(std::fs::read_to_string(file(&hub, "alpha")).unwrap(), text);
        assert!(refuse(&hub, &pres, json!({ "no": r["no"], "shelf": "press" })).contains("（または同じ文の別の行）は、もうオーナーが見ています"));
        // 実行待ちの行を、承認の記録の無いまま実行済みへ移すと、⚠ に戻る
        write(&hub, "alpha", &[PLAIN, MONEY], &[], &[OLD, OLD_REL, t]);
        assert_eq!(row(&hub, "alpha", "実行待ち")["shelf"], json!("press"), "社長が付けた棚（開いた棚）に戻る");
        assert_eq!(count(), (2, 2));
        // 同じ文の写しが増えても・文が変わっても、⚠ に戻る
        write(&hub, "alpha", &[PLAIN, MONEY], &[], &[OLD, OLD, OLD_REL]);
        assert_eq!(count(), (2, 3));
        write(&hub, "alpha", &[PLAIN, MONEY], &[], &[&format!("{OLD}。足した文"), OLD_REL]);
        assert_eq!(count(), (2, 2));
        // 画面に出したあとに行が動いていたら、断る。承認待ちの行・無い行にも付けられない
        let (k, p) = (key_of(&hub, "リリースした"), place_of(&hub, "リリースした"));
        write(&hub, "alpha", &[PLAIN, MONEY], &[OLD_REL], &[OLD]);
        assert!(hub.company_mark_looked("alpha", &k, &p).unwrap_err().to_string().contains("ほかの節へ移った"));
        assert!(hub.company_mark_looked("alpha", &key_of(&hub, "新しい順"), "").unwrap_err().to_string().contains("見つかりません"));
        assert!(hub.company_mark_looked("alpha", "無い行", "done").is_err());
        // 「見た」のあとでも、承認として記録はできる
        hub.company_mark_looked("alpha", &k, &place_of(&hub, "リリースした")).unwrap();
        hub.company_acknowledge("alpha", &k).unwrap();
        assert_eq!(row(&hub, "alpha", "リリースした")["approvedInHub"], json!(true));
        let _ = std::fs::remove_dir_all(&d);
    }

    // 節と印が合わない行：承認待ちの行を、[ ] のまま実行待ち・実行済みへ移すと ⚠ が出る。外せるのは、持ち主の「見た」だけ
    #[test]
    fn unchecked_rows_outside_the_pending_section_are_counted() {
        let (hub, d, [pres, ..]) = setup("ibrow");
        let put = |pending: &[&str], approved: &str, done: &str| {
            let list: String = pending.iter().map(|x| format!("- [ ] {x}\n")).collect();
            std::fs::write(file(&hub, "alpha"), format!("# 承認\n\n## 承認待ち\n{list}\n## 承認済み（実行待ち）\n{approved}\n## 実行済み\n{done}")).unwrap();
            hub.company_badge_forget();
            let b = hub.company_badge();
            (b["pending"].as_u64().unwrap(), b["unverified"].as_u64().unwrap())
        };
        assert_eq!(put(&[PLAIN, MONEY], "", ""), (2, 0));
        let no = row(&hub, "alpha", "新しい順")["no"].clone();
        for (sec, approved, done) in [("approved", format!("- [ ] {PLAIN}\n"), String::new()), ("done", String::new(), format!("- [ ] {PLAIN}\n"))] {
            assert_eq!(put(&[MONEY], &approved, &done), (1, 1), "{sec}");
            let r = row(&hub, "alpha", "新しい順");
            assert_eq!((&r["no"], &r["section"], &r["checked"], &r["approvedInHub"], &r["shelf"]), (&no, &json!(sec), &json!(false), &json!(false), &json!("decide")));
            // 全体の画面の「見ておくもの」にも出る。承認待ちには混ざらない
            let ov = hub.company_overview(true);
            let b = ov["businesses"].as_array().unwrap().iter().find(|b| b["id"] == json!("alpha")).unwrap();
            assert_eq!((b["unverifiedItems"].as_array().unwrap().len(), b["pendingItems"].as_array().unwrap().len()), (1, 1));
            assert_eq!(b["unverifiedItems"][0]["no"], no);
            // 社長の印では、数は変わらない。開いた棚のまま
            hub.inbox_note(Some(&pres), &json!({ "items": [{ "no": no, "shelf": "press", "summary": "もう終わったもの" }] })).unwrap();
            assert_eq!(row(&hub, "alpha", "新しい順")["shelf"], json!("press"));
            assert!(refuse(&hub, &pres, json!({ "no": no, "shelf": "done" })).contains("置けません"));
            hub.company_badge_forget();
            assert_eq!(hub.company_badge()["unverified"], json!(1));
            hub.inbox_note(Some(&pres), &json!({ "items": [{ "no": no, "shelf": "decide" }] })).unwrap();
            // 承認も、承認としての記録もできない（承認の記録は作られない）
            let key = key_of(&hub, "新しい順");
            assert!(hub.company_decide("alpha", &key, true).is_err());
            assert!(hub.company_acknowledge("alpha", &key).is_err());
            assert!(hub.store.data.lock().company_ledger.is_empty());
            // 持ち主の「見た」で、数から外れて「済んだ」へ。ファイルは変わらない
            let text = std::fs::read_to_string(file(&hub, "alpha")).unwrap();
            hub.company_mark_looked("alpha", &key, &place_of(&hub, "新しい順")).unwrap();
            hub.company_badge_forget();
            assert_eq!(hub.company_badge()["unverified"], json!(0));
            assert_eq!(row(&hub, "alpha", "新しい順")["shelf"], json!("done"));
            assert_eq!(std::fs::read_to_string(file(&hub, "alpha")).unwrap(), text);
        }
        // 承認待ちに戻せば、ふつうの承認待ち（決めるもの）に戻る
        assert_eq!(put(&[PLAIN, MONEY], "", ""), (2, 0));
        assert_eq!(row(&hub, "alpha", "新しい順")["no"], no);
        // 同じ文の行が、承認待ちにも残っているとき：どちらの順でも、承認待ちと ⚠ の両方に数え、「見た」を押せて、承認待ちは減らない
        for text in [format!("## 承認待ち\n- [ ] {PLAIN}\n\n## 実行済み\n- [ ] {PLAIN}\n"), format!("## 実行済み\n- [ ] {PLAIN}\n\n## 承認待ち\n- [ ] {PLAIN}\n")] {
            let count = |hub: &Hub| { hub.company_badge_forget(); let b = hub.company_badge(); (b["pending"].as_u64().unwrap(), b["unverified"].as_u64().unwrap()) };
            hub.store.data.lock().decision_rows.iter_mut().for_each(|x| x.looked_at = 0);
            std::fs::write(file(&hub, "alpha"), &text).unwrap();
            assert_eq!(count(&hub), (1, 1), "{text}");
            assert!(refuse(&hub, &pres, json!({ "no": no, "shelf": "done" })).contains("置けません"));
            let place = hub.inbox_rows("alpha").unwrap().into_values().flatten().find(unrecorded).unwrap().tag.place;
            hub.company_mark_looked("alpha", &key_of(&hub, "新しい順"), &place).unwrap();
            assert_eq!(count(&hub), (1, 0), "{text}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    // T14：inbox_note は、承認待ち・名指しを隠せない・宛先を作れない・印を外せない・番号を書けない
    #[test]
    fn inbox_note_only_from_verified_president() {
        let (hub, d, [pres, sec, head, chief, member, none]) = setup("ibwho");
        let no = row(&hub, "alpha", "新しい順")["no"].clone();
        let a = json!({ "items": [{ "no": no, "shelf": "press", "summary": "一覧を新しい順にする", "pick": "する" }] });
        assert!(hub.inbox_note(None, &a).unwrap_err().to_string().contains("名乗り・未確認"));
        for who in [&sec, &head, &chief, &member, &none] {
            assert!(hub.inbox_note(Some(who), &a).unwrap_err().to_string().contains("社長だけ"));
        }
        let ledger = hub.store.data.lock().company_ledger.clone();
        let text = std::fs::read_to_string(file(&hub, "alpha")).unwrap();
        let r = hub.inbox_note(Some(&pres), &a).unwrap();
        assert_eq!(r["saved"], json!(1));
        let x = row(&hub, "alpha", "新しい順");
        assert_eq!((&x["shelf"], &x["summary"], &x["pick"]), (&json!("press"), &json!("一覧を新しい順にする"), &json!("する")));
        // 承認の記録と、ファイルは変わらない
        assert_eq!(x["approvedInHub"], json!(false));
        assert_eq!(x["checked"], json!(false));
        assert_eq!(hub.store.data.lock().company_ledger, ledger);
        assert_eq!(std::fs::read_to_string(file(&hub, "alpha")).unwrap(), text);
        // 停止中は受けない
        hub.company_set_global_stop(true, false);
        assert!(hub.inbox_note(Some(&pres), &a).unwrap_err().to_string().contains("停止中"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn inbox_note_cannot_hide_rows_or_forge_marks() {
        let (hub, d, [pres, ..]) = setup("ibt14");
        write(&hub, "alpha", &[PLAIN, MONEY], &["2026-12-05 記録の無い 外部 への実行待ち", "2026-12-06 ふつうの実行待ち"], &[OLD, OLD_REL]);
        let no = |part: &str| row(&hub, "alpha", part)["no"].clone();
        let (plain, money, ext, usual, rel) = (no("新しい順"), no("監査"), no("外部"), no("ふつう"), no("リリースした"));
        // 承認待ち・名指し・承認の記録の無い [x] の行は、「済んだ」「あとで」に置けない
        for s in ["done", "later"] {
            for n in [&plain, &money, &ext, &usual, &rel] {
                assert!(refuse(&hub, &pres, json!({ "no": n, "shelf": s })).contains("置けません"));
            }
        }
        // 本文に無い「どこへ」・短すぎる「どこへ」・日付は付けられない
        assert!(refuse(&hub, &pres, json!({ "no": money, "to": "佐藤監査事務所" })).contains("本文"));
        assert!(refuse(&hub, &pres, json!({ "no": money, "to": "山" })).contains("宛先の名前"));
        assert!(refuse(&hub, &pres, json!({ "no": money, "to": "2026-12-11" })).contains("本文"));
        assert!(refuse(&hub, &pres, json!({ "no": money, "to": "する" })).contains("宛先の名前"));
        // 名指しの印は外せない
        assert!(refuse(&hub, &pres, json!({ "no": money, "named": false })).contains("外せません"));
        // 番号の形は書けない
        for t in ["決-3 と同じ", "決－３ と同じ", "決 - 3 と同じ", "決ー3"] {
            assert!(refuse(&hub, &pres, json!({ "no": plain, "summary": t })).contains("決-数字"), "{t}");
            assert!(refuse(&hub, &pres, json!({ "no": plain, "pick": t })).contains("決-数字"), "{t}");
        }
        // 見えない文字・制御文字・確認の画面の語・長すぎる文・知らない項目・知らない番号
        assert!(refuse(&hub, &pres, json!({ "no": plain, "summary": "a\u{200b}b" })).contains("見えない文字"));
        assert!(refuse(&hub, &pres, json!({ "no": plain, "summary": "a\u{1b}[2J" })).contains("制御文字"));
        assert!(refuse(&hub, &pres, json!({ "no": plain, "pick": "Do you want to proceed?" })).contains("確認の画面"));
        assert!(refuse(&hub, &pres, json!({ "no": plain, "summary": "あ".repeat(SUMMARY_MAX + 1) })).contains("長すぎ"));
        assert!(refuse(&hub, &pres, json!({ "no": plain, "pick": "あ".repeat(PICK_MAX + 1) })).contains("長すぎ"));
        assert!(refuse(&hub, &pres, json!({ "no": plain, "approve": true })).contains("使えません"));
        assert!(refuse(&hub, &pres, json!({ "no": plain, "shelf": "approved" })).contains("shelf"));
        assert!(refuse(&hub, &pres, json!({ "no": 9999, "shelf": "press" })).contains("ありません"));
        assert!(refuse(&hub, &pres, json!({ "no": plain })).contains("どれか"));
        // 1 つでも断ったら、ほかの件も書かない
        assert!(hub.inbox_note(Some(&pres), &json!({ "items": [{ "no": plain, "shelf": "press" }, { "no": money, "shelf": "done" }] })).is_err());
        assert_eq!(row(&hub, "alpha", "新しい順")["shelf"], json!("decide"));
        // 【】は［］に。本文にある「どこへ」は付けられる。番号は「決-12」でも 12 でもよい
        let n: u64 = money.as_str().unwrap().trim_start_matches("決-").parse().unwrap();
        hub.inbox_note(Some(&pres), &json!({ "items": [{ "no": n, "shelf": "press", "summary": "【監査】を頼む", "pick": "頼む", "to": "山田監査事務所" }] })).unwrap();
        let x = row(&hub, "alpha", "監査");
        assert_eq!((&x["shelf"], &x["summary"], &x["to"]), (&json!("press"), &json!("［監査］を頼む"), &json!("山田監査事務所")));
        assert_eq!(x["named"], json!(["お金"]));
        // 社長が足した名指しの印は、あとの呼び出しで文を変えても残る
        hub.inbox_note(Some(&pres), &json!({ "items": [{ "no": usual, "summary": "本番に入れる" }] })).unwrap();
        hub.inbox_note(Some(&pres), &json!({ "items": [{ "no": usual, "summary": "ふつうの作業" }] })).unwrap();
        assert_eq!(row(&hub, "alpha", "ふつう")["named"], json!(["社長の印"]));
        // 文が変わった行の古い番号には、付けられない
        write(&hub, "alpha", &["2026-12-10 一覧の並びを古い順にする"], &[], &[]);
        assert!(row(&hub, "alpha", "古い順")["no"] != plain);
        assert!(refuse(&hub, &pres, json!({ "no": plain, "shelf": "press" })).contains("いまのファイルにありません"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
