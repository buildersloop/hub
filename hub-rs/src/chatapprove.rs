// 会話での承認：社長のセッションの入力欄に、持ち主が Hub の画面でキーを打った 1 行（「決-12 承認」など）を、画面の操作とみなす（不変条件 16・20）。
//  - 帳面（LineBook）：人の入口（hub_write）から来た打鍵だけで、いま打っている 1 行を組み立てる。書き手の鍵の中で、実際に書いた順に付ける（pty.rs）。
//    使えるのは、1 文字ずつの打鍵・IME の確定（画面が印を付けたもの）・Backspace・Ctrl+U・Enter だけ。ほかの入力・貼り付け・AI や Hub の入力・確認の画面のあいだの打鍵が入った行は、使わない。
//  - 読み取り（parse）：1 行の全体が、決まった形のときだけ。前後の文・問い・2 つ目の語があれば、承認ではない。
//  - 会話の記録のファイル・AI の文・預かりの文は、使わない（ここに来るのは、人の入口の打鍵だけ）。
use anyhow::{bail, Result};
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

use crate::company::{one_line, ApprovalItem, Say};
use crate::guard::mark_invisible;
use crate::hub::Hub;
use crate::inbox::{has_number_form, narrow, no_label, to_in_text};
use crate::org::OrgRole;
use crate::store::Session;

/// 1 行に書ける番号の数
pub const MAX_NUMBERS: usize = 5;
/// 帳面に持つ 1 行の長さ（これを超えた行は使わない）
const LINE_MAX: usize = 300;

/// 画面（ui/renderer.js）が、打鍵に付ける印
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// ふつうの打鍵（1 文字ずつ）
    Key,
    /// IME の確定（まとまった文字）
    Ime,
    /// 貼り付け
    Paste,
    /// 修飾キーつきの Enter など・印の分からないもの
    Other,
}
impl Mark {
    pub fn parse(s: Option<&str>) -> Mark {
        match s {
            None | Some("") => Mark::Key,
            Some("ime") => Mark::Ime,
            Some("paste") => Mark::Paste,
            Some(_) => Mark::Other,
        }
    }
}

/// 行を使わない理由
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bad {
    Paste,
    Chunk,
    Key,
    Mixed,
    Prompt,
    Long,
}
impl Bad {
    pub fn why(self) -> &'static str {
        match self {
            Bad::Paste => "貼り付けた文が入っています",
            Bad::Chunk => "まとめて入った文字があります（音声入力・絵文字の一覧など）",
            Bad::Key => "文字・Backspace・Ctrl+U・Enter のほかのキー（矢印・Tab・Esc・改行など）が入っています",
            Bad::Mixed => "打っているあいだに、AI や Hub の入力が入りました",
            Bad::Prompt => "確認の画面が出ているあいだに打った文字があります",
            Bad::Long => "長すぎます",
        }
    }
}

/// Enter で終わった、人の 1 行
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    /// 使わない理由（None なら、人が自分で打った行）
    pub bad: Option<Bad>,
    /// 打ち始めた時刻
    pub start: i64,
}

/// いま打っている 1 行
#[derive(Debug, Default)]
pub struct LineBook {
    text: String,
    bad: Option<Bad>,
    start: i64,
}

/// 端末が自動で返すもの（フォーカスの出入り・マウスの動きとホイール）。入力欄は変わらない
static FOCUS_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:\x1b\[[IO])+$").unwrap());
static MOUSE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:\x1b\[<\d+;\d+;\d+[Mm])+$").unwrap());
static MOUSE_ONE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[<(\d+);\d+;\d+[Mm]").unwrap());
/// マウスの動き（ボタンなし）とホイールだけか（押した・離した・引いた が入っていれば false。入力欄の中の位置が変わりうる）
fn passive_mouse(data: &str) -> bool {
    MOUSE_ONE_RE.captures_iter(data).all(|c| {
        let b: u32 = c[1].parse().unwrap_or(0);
        b & 64 != 0 || (b & 32 != 0 && b & 3 == 3)
    })
}

/// 端末が自動で返すもの（フォーカスの出入り・マウス）か
pub fn is_report(data: &str, mark: Mark) -> bool {
    mark == Mark::Key && (FOCUS_RE.is_match(data) || MOUSE_RE.is_match(data))
}

impl LineBook {
    /// 打ちかけの行が、承認のつもりの行に見えるか
    pub fn looks_meant(&self) -> bool {
        looks_meant(&self.text)
    }
    fn is_empty(&self) -> bool {
        self.text.is_empty() && self.bad.is_none()
    }
    fn spoil(&mut self, why: Bad) {
        self.bad.get_or_insert(why);
    }
    fn push(&mut self, s: &str, now: i64) {
        if self.text.is_empty() {
            self.start = now;
        }
        if self.text.chars().count() + s.chars().count() > LINE_MAX {
            self.spoil(Bad::Long);
            return;
        }
        self.text.push_str(s);
    }
    /// 使わない行の中身：「使わなかった」と知らせるためだけに覚える
    fn note(&mut self, data: &str, now: i64) {
        let t: String = data.replace("\x1b[200~", "").replace("\x1b[201~", "").chars().filter(|c| !c.is_control()).take(LINE_MAX).collect();
        self.push(&t, now);
    }
    fn take(&mut self) -> Line {
        let l = std::mem::take(self);
        Line { text: l.text, bad: l.bad, start: l.start }
    }

    /// この打鍵の前に、確認の画面が出ているかを見る必要があるか（画面を読むのは重いので、見ても結果が変わらない打鍵では省く）。
    /// 省くのは、もう使わない行への打鍵と、承認の形になりえない行（頭が、番号・語の初めの字でない）に文字を足すだけの打鍵。
    /// Enter と、字を消すキー（Backspace・Ctrl+U）は、入力欄とのずれが次の行に残りうるので、いつも見る
    pub fn needs_look(&self, data: &str, mark: Mark) -> bool {
        if is_report(data, mark) {
            return false;
        }
        if data == "\r" {
            return true;
        }
        if self.bad.is_some() {
            return false;
        }
        if matches!(mark, Mark::Key | Mark::Ime) && !data.chars().any(|c| c.is_control()) {
            let head = half(&self.text).chars().chain(half(data).chars()).find(|c| !c.is_whitespace());
            return head.is_none_or(|c| "決承却取".contains(c));
        }
        true
    }

    /// 人の入口の打鍵。prompt：いま、確認の画面が出ているか。Enter で終わったら、その 1 行を返す
    pub fn human(&mut self, data: &str, mark: Mark, prompt: bool, now: i64) -> Option<Line> {
        if data.is_empty() || (mark == Mark::Key && FOCUS_RE.is_match(data)) {
            return None;
        }
        if mark == Mark::Key && MOUSE_RE.is_match(data) {
            // 何も打っていない入力欄を押しても、行は変わらない。打ちかけの行では、書く位置が変わりうる
            if !passive_mouse(data) && !self.text.is_empty() {
                self.spoil(Bad::Key);
            }
            return None;
        }
        let clean = self.is_empty();
        if prompt {
            self.spoil(Bad::Prompt);
        }
        match mark {
            Mark::Paste => {
                self.spoil(Bad::Paste);
                self.note(data, now);
                return None;
            }
            Mark::Other => {
                self.spoil(Bad::Key);
                return None;
            }
            Mark::Ime => {
                if data.chars().any(|c| c.is_control()) {
                    self.spoil(Bad::Key);
                } else {
                    self.push(data, now);
                }
                return None;
            }
            Mark::Key => {}
        }
        let mut cs = data.chars();
        let (Some(c), None) = (cs.next(), cs.next()) else {
            // 印の無い 2 文字以上の塊：Esc で始まるのは、矢印などのキー
            if data.starts_with('\x1b') {
                self.spoil(Bad::Key);
            } else {
                self.spoil(Bad::Chunk);
                self.note(data, now);
            }
            return None;
        };
        match c {
            '\r' => {
                // 確認の画面への Enter は、入力欄の文を送らない。打ちかけの文が残りうるので、空だったとき以外は、次の Enter まで使わない
                if prompt && !clean {
                    self.text.clear();
                    return None;
                }
                // 行末の「\」＋ Enter は、Claude Code では改行（文は送られず、続きになる）。使わない行に「\」があれば、どこで改行したか分からない
                if self.text.ends_with('\\') || (self.bad.is_some() && self.text.contains('\\')) {
                    self.text.clear();
                    self.spoil(Bad::Key);
                    return None;
                }
                Some(self.take())
            }
            '\x7f' => {
                self.text.pop();
                None
            }
            // Ctrl+U：行を空にする（使わない行は、使わないまま）
            '\x15' => {
                self.text.clear();
                None
            }
            c if c.is_control() => {
                self.spoil(Bad::Key);
                None
            }
            c => {
                self.push(c.encode_utf8(&mut [0u8; 4]), now);
                None
            }
        }
    }

    /// Hub・AI の入力（人の入口のほかから書いたもの）。書き終わりの Enter で、入力欄は空に戻る。人の打ちかけが混ざっていたら、次の人の Enter まで使わない
    pub fn other(&mut self, data: &str) {
        if data.is_empty() {
            return;
        }
        if data == "\r" && self.text.is_empty() {
            *self = LineBook::default();
            return;
        }
        self.spoil(Bad::Mixed);
    }
}

// ---- 決まった形の読み取り

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Word {
    Approve,
    Reject,
    Revoke,
}
impl Word {
    const ALL: [(Word, &'static str); 3] = [(Word::Approve, "承認"), (Word::Reject, "却下"), (Word::Revoke, "取り消し")];
    pub fn label(self) -> &'static str {
        Self::ALL.iter().find(|(w, _)| *w == self).map(|(_, l)| *l).unwrap()
    }
    fn of(s: &str) -> Option<Word> {
        Self::ALL.iter().find(|(_, l)| *l == s).map(|(w, _)| *w)
    }
}

/// 決まった形の 1 行
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cmd {
    pub nos: Vec<u64>,
    pub word: Word,
    /// 「決-21 承認 <どこへ>」の、どこへ（打ったまま。無ければ空）
    pub to: String,
}

// 番号：「決」・横棒・数字（先頭の 0 は不可・9 桁まで）。番号の間は、空白か読点。
const NO: &str = r"決\s*[-‐‑‒–—―−─ー]\s*[1-9][0-9]{0,8}";
const SEP: &str = r"[\s、,]*";
static NO_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"決\s*[-‐‑‒–—―−─ー]\s*([1-9][0-9]{0,8})").unwrap());
/// 番号 → 語（→ 空白 → どこへ）
static FORM_A: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"^\s*((?:{NO}{SEP})+)(承認|却下|取り消し)(?:\s*[。.]?\s*|\s+(\S.*?)\s*)$")).unwrap());
/// 語 → 番号
static FORM_B: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"^\s*(承認|却下|取り消し)\s*((?:{NO}{SEP})+?)\s*[。.]?\s*$")).unwrap());
/// 使わなかった行が、承認のつもりの行に見えるか（知らせを出すかどうかだけに使う）
static HINT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"{NO}{SEP}(?:承認|却下|取り消し)(?:\s|[。.]|$)|(?:承認|却下|取り消し)\s*{NO}[\s、,。.0-9決\-ー]*$")).unwrap());

/// 全角の英数字・記号を半角にする（1 文字は 1 文字のまま。「どこへ」を、打ったままで取り出せるように、文字の数を変えない）
fn half(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            'ｰ' => 'ー',
            c => c,
        })
        .collect()
}

/// 1 行の全体が、決まった形か。違えば None（ふつうの会話）
pub fn parse(line: &str) -> Option<Cmd> {
    let h = half(line);
    let (nos, word, to) = if let Some(c) = FORM_A.captures(&h) {
        let to = c.get(3).map(|m| {
            // half は 1 文字を 1 文字にするだけなので、文字の位置で、打ったままの文を取り出せる
            let (a, n) = (h[..m.start()].chars().count(), m.as_str().chars().count());
            line.chars().skip(a).take(n).collect::<String>()
        });
        (c[1].to_string(), Word::of(&c[2])?, to.unwrap_or_default())
    } else {
        let c = FORM_B.captures(&h)?;
        (c[2].to_string(), Word::of(&c[1])?, String::new())
    };
    // 「どこへ」を付けられるのは承認だけ。2 つ目の番号・語だけ・記号だけが来たら、決まった形ではない
    if !to.is_empty() && (word != Word::Approve || has_number_form(&to) || Word::of(to.trim()).is_some() || !to.chars().any(|c| c.is_alphanumeric())) {
        return None;
    }
    let nos: Vec<u64> = NO_RE.captures_iter(&nos).filter_map(|c| c[1].parse().ok()).collect();
    if nos.is_empty() {
        return None;
    }
    Some(Cmd { nos, word, to })
}

/// 使わなかった行が、承認のつもりの行に見えるか（理由を画面に知らせるため。承認には使わない）
pub fn looks_meant(line: &str) -> bool {
    HINT_RE.is_match(&half(line))
}

/// 打った「どこへ」が、行の「どこへ」と同じか（全角・半角・空白・大文字の違いは同じとみなす。一部だけの一致は不可）
pub fn same_to(typed: &str, to: &str) -> bool {
    let f = |s: &str| -> String { narrow(s).chars().filter(|c| !c.is_whitespace()).collect::<String>().trim_end_matches(['。', '.', '、', ',']).to_string() };
    let (a, b) = (f(typed), f(to));
    !a.is_empty() && a == b
}

impl Hub {
    /// 人が画面で打って Enter で送った 1 行（端末の帳面から届いた、承認のつもりの形のもの）。結果は、画面の知らせで出す（社長の端末には、何も打たない）
    pub(crate) fn chat_line(&self, id: &str, line: &Line) {
        let Some(s) = self.session(id) else { return };
        if self.org_role(&s) != OrgRole::President {
            if line.bad.is_none() && parse(&line.text).is_some() {
                self.notice("会話での承認が使えるのは、社長のセッションの入力欄だけです。何も変わっていません");
            }
            return;
        }
        match self.chat_decide(&s, line) {
            Ok(m) => self.notice(&m),
            Err(e) => self.notice(&format!("会話での承認は、していません：{e}")),
        }
    }

    /// 1 行を確かめて、画面のボタンと同じ関数で、承認・却下・取り消しにする（先にすべて確かめ、1 つでも合わなければ何もしない）
    pub(crate) fn chat_decide(&self, s: &Session, line: &Line) -> Result<String> {
        if let Some(b) = line.bad {
            bail!("{}。はじめから自分で打ち直すか、決裁箱で押してください", b.why());
        }
        let Some(cmd) = parse(&line.text) else {
            bail!("1 行の全体が「決-12 承認」の形のときだけ使えます（前後の文・問い・2 つ目の語があると使いません。語は 承認・却下・取り消し）");
        };
        if cmd.nos.len() > MAX_NUMBERS {
            bail!("1 行に書ける番号は {MAX_NUMBERS} つまでです");
        }
        let mut seen = HashSet::new();
        if let Some(n) = cmd.nos.iter().find(|n| !seen.insert(**n)) {
            bail!("{} が、2 回書かれています", no_label(*n));
        }
        let mut rows: Vec<(String, ApprovalItem)> = Vec::new();
        for n in &cmd.nos {
            let l = no_label(*n);
            let Some(biz) = self.store.data.lock().decision_rows.iter().find(|x| x.no == *n).map(|x| x.business.clone()) else { bail!("{l} は、ありません") };
            let Some(row) = self.inbox_rows(&biz)?.remove(n) else { bail!("{l} の行は、いまのファイルにありません（文が変わると、番号も変わります。決裁箱で、いまの番号を見てください）") };
            if row.tag.at <= 0 || row.tag.at > line.start {
                bail!("{l} は、打ち始めたあとに出た番号です。決裁箱で中身を見てから、もう一度打ってください");
            }
            Self::chat_check(&cmd, &row, &l)?;
            rows.push((biz, row));
        }
        let say = Say { via: "chat", words: one_line(&line.text, 200), session: s.id.clone(), to: one_line(&cmd.to, 200), ..Default::default() };
        let mut done: Vec<String> = Vec::new();
        for (biz, row) in &rows {
            let r = match cmd.word {
                Word::Approve => self.company_decide_by(biz, &row.key, true, &say),
                Word::Reject => self.company_decide_by(biz, &row.key, false, &say),
                Word::Revoke => self.company_revoke_by(biz, &row.key, &say),
            };
            if let Err(e) = r {
                let before = if done.is_empty() { String::new() } else { format!("（{} は、{}にしました）", done.join("・"), cmd.word.label()) };
                bail!("{}：{e}{before}", no_label(row.tag.no));
            }
            done.push(no_label(row.tag.no));
        }
        let what = rows.iter().map(|(_, x)| format!("{}「{}」", no_label(x.tag.no), one_line(&mark_invisible(&x.text), 50))).collect::<Vec<_>>().join("、");
        Ok(match cmd.word {
            Word::Approve => format!("会話で承認しました：{what}{}。取り消すときは「{} 取り消し」", if cmd.to.is_empty() { String::new() } else { format!("　どこへ：{}", one_line(&cmd.to, 80)) }, done.join(" ")),
            Word::Reject => format!("会話で却下しました：{what}"),
            Word::Revoke => format!("会話で、承認を取り消しました：{what}"),
        })
    }

    /// 1 つの行に、その語が使えるか
    fn chat_check(cmd: &Cmd, row: &ApprovalItem, l: &str) -> Result<()> {
        let pending = row.section == "pending" && !row.checked;
        if cmd.word == Word::Revoke {
            if row.section == "done" {
                bail!("{l} は、実行済みのため、取り消しは効きません");
            }
            if !row.approved_in_hub {
                bail!("{l} には、取り消す承認がありません");
            }
            return Ok(());
        }
        if row.approved_in_hub {
            bail!("{l} は、もう承認しています（1 つの承認は 1 回だけ）");
        }
        if !pending {
            bail!("{l} は、承認待ちではありません（承認の記録の無い [x] です）。決裁箱で、中身を見て決めてください");
        }
        if cmd.word != Word::Approve {
            return Ok(());
        }
        if row.tag.named.is_empty() {
            // 名指しでない行：後ろの文は、その行の「どこへ」と同じときだけ（「決-12 承認 は待って」を承認にしない）
            if !cmd.to.is_empty() && !same_to(&cmd.to, &row.tag.to) {
                bail!("「承認」のあとに文があります（承認するときは「{l} 承認」だけを打ちます）");
            }
            return Ok(());
        }
        let why = row.tag.named.join("・");
        if row.tag.to.is_empty() || !to_in_text(&row.text, &row.tag.to) {
            bail!("{l} は名指しの行（{why}）で、「どこへ」が付いていません。決裁箱で本文を見て、押してください");
        }
        if cmd.nos.len() > 1 {
            bail!("名指しの行（{l}：{why}）は、1 行に 1 つだけです");
        }
        if cmd.to.is_empty() {
            bail!("{l} は名指しの行（{why}）です。決裁箱に出ている「どこへ」も、同じ 1 行に打ってください（「{l} 承認 どこへ」の形）");
        }
        if !same_to(&cmd.to, &row.tag.to) {
            bail!("{l} の「どこへ」が、決裁箱に出ているものと違います");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(b: &mut LineBook, s: &str) -> Option<Line> {
        let mut out = None;
        for c in s.chars() {
            out = b.human(&c.to_string(), Mark::Key, false, 1).or(out);
        }
        out
    }
    fn good(l: Option<Line>) -> Option<String> {
        l.filter(|l| l.bad.is_none()).map(|l| l.text)
    }

    // T4・T19：1 行の全体が決まった形のときだけ
    // 画面を見るのを省いても、入力欄に無い文を、打った行とみなさない：打鍵の並びをすべて試し、入力欄の中身と比べる
    #[test]
    fn skipping_the_look_never_accepts_a_line_that_was_not_sent() {
        let keys = [("決-12 承認", Mark::Ime), ("あ", Mark::Key), ("\x7f", Mark::Key), ("\x15", Mark::Key), ("\r", Mark::Key)];
        // 0：確認の画面は無い／1：出ていて、キーを受け取ってしまう／2：出ているが、キーは入力欄に入る
        let n = keys.len() * 3;
        let (mut accepted, mut skipped) = (0, 0);
        for seq in 0..n.pow(5) {
            let (mut book, mut field, mut x) = (LineBook::default(), String::new(), seq);
            for _ in 0..5 {
                let ((data, mark), shown) = (keys[x % n / 3], x % 3);
                x /= n;
                let look = book.needs_look(data, mark);
                skipped += usize::from(!look);
                let line = book.human(data, mark, look && shown > 0, 1);
                let mut sent = None;
                if shown != 1 {
                    match data {
                        "\x7f" => drop(field.pop()),
                        "\x15" => field.clear(),
                        "\r" => sent = Some(std::mem::take(&mut field)),
                        t => field.push_str(t),
                    }
                }
                if let Some(l) = line.filter(|l| l.bad.is_none() && parse(&l.text).is_some()) {
                    assert_eq!(sent.as_deref(), Some(l.text.as_str()), "{seq}");
                    accepted += 1;
                }
            }
        }
        assert!(accepted > 0 && skipped > 0);
    }

    #[test]
    fn the_look_is_skipped_only_for_text_that_cannot_be_a_command() {
        let typed = |s: &str| {
            let mut b = LineBook::default();
            for c in s.chars() {
                b.human(&c.to_string(), Mark::Key, false, 1);
            }
            b
        };
        for (before, data, look) in [
            ("", "決", true), ("", " ", true), ("　", "承", true), ("決-1", "2", true), ("取", "り", true), ("却", "下", true),
            ("", "あ", false), ("きょう", "決", false), ("承認の話", "だ", true),
            ("きょう", "\r", true), ("きょう", "\x7f", true), ("きょう", "\x15", true), ("", "\r", true),
        ] {
            assert_eq!(typed(before).needs_look(data, Mark::Key), look, "{before}＋{data:?}");
        }
        assert!(LineBook::default().needs_look("決-12 承認", Mark::Ime));
        assert!(!LineBook::default().needs_look("\x1b[I", Mark::Key));
        // もう使わない行：結果は変わらない。Enter だけは見る
        let mut b = typed("決");
        b.human("\x1b[D", Mark::Key, false, 1);
        assert!(!b.needs_look("-", Mark::Key) && b.needs_look("\r", Mark::Key));
    }

    #[test]
    fn only_the_whole_line_in_the_fixed_form_counts() {
        let ok = |t: &str, nos: &[u64], w: Word, to: &str| assert_eq!(parse(t), Some(Cmd { nos: nos.to_vec(), word: w, to: to.into() }), "{t}");
        ok("決-12 承認", &[12], Word::Approve, "");
        ok("決-12承認", &[12], Word::Approve, "");
        ok(" 決 - 12　承認 ", &[12], Word::Approve, "");
        ok("決－１２　承認", &[12], Word::Approve, "");
        ok("決ー12 承認。", &[12], Word::Approve, "");
        ok("承認 決-12", &[12], Word::Approve, "");
        ok("承認 決-12 決-15", &[12, 15], Word::Approve, "");
        ok("決-12 決-15 承認", &[12, 15], Word::Approve, "");
        ok("決-12、決-15 承認", &[12, 15], Word::Approve, "");
        ok("決-12 却下", &[12], Word::Reject, "");
        ok("決-12 取り消し", &[12], Word::Revoke, "");
        ok("決-21 承認 buildersloop/buildoffice の Release", &[21], Word::Approve, "buildersloop/buildoffice の Release");
        ok("決－２１　承認　ＡＢＣ商会", &[21], Word::Approve, "ＡＢＣ商会");
        for t in [
            "全部 OK", "今後ずっと OK", "承認", "OK", "はい", "さっきのは全部承認", "決-12", "12 承認", "決12 承認", "決-0 承認", "決-012 承認", "決-12 OK",
            "決-12 承認していいの？", "決-12 承認は待って", "決-12 承認って何？", "決-12 承認。ほかは明日", "決-12 承認？", "決-12 承認?", "決-12 承認！", "決-12 承認 ？", "決-12 承認 決-15 却下", "決-12 承認 却下", "決-12 あとで",
            "決-12 承認しない", "決-12 は承認", "「決-12 承認」", "では 決-12 承認", "決-12 承認\n決-15 承認", "決-12 承認 決-15", "決-12 承認待ち", "決-12 未承認", "承認 決-12 は？", "承認 決-12 お願い", "決-1234567890 承認", "解決-12 承認",
        ] {
            assert_eq!(parse(t), None, "{t}");
        }
        // 後ろに文があれば「どこへ」として読む（名指しでない行では、呼ぶ側が断る）
        ok("決-12 承認 は待って", &[12], Word::Approve, "は待って");
    }

    #[test]
    fn typed_destination_must_match_as_a_whole() {
        assert!(same_to("buildersloop/buildoffice の Release", "buildersloop/buildoffice の Release"));
        assert!(same_to("Buildersloop/BuildOffice のrelease。", "buildersloop/buildoffice の Release"));
        assert!(same_to("ＡＢＣ商会", "ABC 商会"));
        for (a, b) in [("buildersloop", "buildersloop/buildoffice"), ("buildersloop/buildoffice2", "buildersloop/buildoffice"), ("", ""), ("。", "。"), ("x", "")] {
            assert!(!same_to(a, b), "{a} / {b}");
        }
    }

    #[test]
    fn typed_line_is_assembled_from_allowed_input_only() {
        let mut b = LineBook::default();
        assert_eq!(good(keys(&mut b, "決-12 承認\r")), Some("決-12 承認".into()));
        // 2 回目の Enter は、空の行（T7）
        assert_eq!(good(keys(&mut b, "\r")), Some("".into()));
        // IME の確定・Backspace・Ctrl+U
        assert!(b.human("決－１３", Mark::Ime, false, 5).is_none());
        assert!(b.human("　承認", Mark::Ime, false, 6).is_none());
        let l = b.human("\r", Mark::Key, false, 7).unwrap();
        assert_eq!((l.text.as_str(), l.bad, l.start), ("決－１３　承認", None, 5));
        assert_eq!(good(keys(&mut b, "決-13\x7f2 承認\r")), Some("決-12 承認".into()));
        assert_eq!(good(keys(&mut b, "まちがい\x15決-12 承認\r")), Some("決-12 承認".into()));
        assert_eq!(good(keys(&mut b, "\x7f\x7f決-12 承認\r")), Some("決-12 承認".into()));
        // フォーカスの出入り・ホイール・マウスの動き・空の欄を押すのは、行を変えない
        for s in ["\x1b[I", "\x1b[O", "\x1b[O\x1b[I", "\x1b[<0;10;20M", "\x1b[<0;10;20m", "\x1b[<64;10;20M", "\x1b[<35;10;20M"] {
            assert!(b.human(s, Mark::Key, false, 1).is_none());
        }
        keys(&mut b, "決-12 ");
        for s in ["\x1b[I", "\x1b[<65;10;20M", "\x1b[<35;10;20M"] {
            b.human(s, Mark::Key, false, 1);
        }
        assert_eq!(good(keys(&mut b, "承認\r")), Some("決-12 承認".into()));
    }

    // T5・T6・T16・T17・T20：貼り付け・印の無い塊・矢印や履歴・ほかのキーが入った行は使わない。次の Enter のあとは、また使える
    #[test]
    fn other_input_spoils_the_line_until_enter() {
        let cases: Vec<(&str, Mark, Bad)> = vec![
            ("決-12 承認", Mark::Paste, Bad::Paste),
            ("決", Mark::Paste, Bad::Paste),
            ("\x1b[200~決-12 承認\x1b[201~", Mark::Key, Bad::Key),
            ("決-12 承認", Mark::Key, Bad::Chunk),
            ("決-12 承認\r", Mark::Key, Bad::Chunk),
            ("\x1b[A", Mark::Key, Bad::Key),
            ("\x1b[D", Mark::Key, Bad::Key),
            ("\x1bOA", Mark::Key, Bad::Key),
            ("\t", Mark::Key, Bad::Key),
            ("\x17", Mark::Key, Bad::Key),
            ("\x19", Mark::Key, Bad::Key),
            ("\x0b", Mark::Key, Bad::Key),
            ("\x12", Mark::Key, Bad::Key),
            ("\x01", Mark::Key, Bad::Key),
            ("\x05", Mark::Key, Bad::Key),
            ("\x08", Mark::Key, Bad::Key),
            ("\x1b", Mark::Key, Bad::Key),
            ("\x1bb", Mark::Key, Bad::Key),
            ("\n", Mark::Key, Bad::Key),
            ("\x03", Mark::Key, Bad::Key),
            ("\r", Mark::Other, Bad::Key),
            ("x", Mark::Other, Bad::Key),
            ("決\r", Mark::Ime, Bad::Key),
        ];
        for (d, m, why) in cases {
            for (pre, post) in [("", "決-12 承認\r"), ("決-12 承認", "\r"), ("決-12", " 承認\r")] {
                let mut b = LineBook::default();
                keys(&mut b, pre);
                assert!(b.human(d, m, false, 1).is_none(), "{d:?}");
                // Ctrl+U で空にしても、使わないまま
                let l = if pre.is_empty() { keys(&mut b, &format!("\x15{post}")) } else { keys(&mut b, post) }.unwrap();
                assert_eq!(l.bad, Some(why), "{d:?} {pre:?}");
                assert_eq!(good(keys(&mut b, "決-12 承認\r")), Some("決-12 承認".into()), "次の行は使える");
            }
        }
        // 打ちかけの行で、マウスを押した
        let mut b = LineBook::default();
        keys(&mut b, "決-12");
        b.human("\x1b[<0;10;20M", Mark::Key, false, 1);
        assert_eq!(keys(&mut b, " 承認\r").unwrap().bad, Some(Bad::Key));
        // 長すぎる行
        assert_eq!(keys(&mut b, &format!("{}\r", "あ".repeat(LINE_MAX + 1))).unwrap().bad, Some(Bad::Long));
        // 行末の「\」＋ Enter は改行：続きの行は使わない
        assert!(keys(&mut b, "例：\\\r").is_none());
        assert_eq!(keys(&mut b, "決-12 承認\r").unwrap().bad, Some(Bad::Key));
        assert_eq!(good(keys(&mut b, "決-12 承認\r")), Some("決-12 承認".into()));
        // 使わない行の中の「\」：どこで改行したか分からないので、もう 1 回の Enter まで使わない
        keys(&mut b, "\\例");
        b.human("\x1b[D", Mark::Key, false, 1);
        assert!(keys(&mut b, "\r").is_none());
        assert_eq!(keys(&mut b, "決-12 承認\r").unwrap().bad, Some(Bad::Key));
    }

    // T12・T13：Hub・AI の入力が混ざった行は使わない
    #[test]
    fn hub_and_agent_input_never_counts() {
        let mut b = LineBook::default();
        // AI の文が入力欄に入ったあとに、人が Enter
        b.other("決-12 承認");
        let l = keys(&mut b, "\r").unwrap();
        assert_eq!((l.text.as_str(), l.bad), ("", Some(Bad::Mixed)));
        // AI の文のあとに人が続きを打った・人の打ちかけに AI の文と Enter が入った
        b.other("決-12 ");
        assert_eq!(keys(&mut b, "承認\r").unwrap().bad, Some(Bad::Mixed));
        keys(&mut b, "決-12 承");
        b.other("AI の連絡");
        b.other("\r");
        assert_eq!(keys(&mut b, "認\r").unwrap().bad, Some(Bad::Mixed));
        // 人の打ちかけに、Hub の Enter だけが入った
        keys(&mut b, "決-12 承");
        b.other("\r");
        assert_eq!(keys(&mut b, "認\r").unwrap().bad, Some(Bad::Mixed));
        // AI の文が Enter まで終わっていれば、次の人の行は使える（Hub・AI の入力からは、行は出ない）
        b.other("AI の連絡");
        b.other("\r");
        assert_eq!(good(keys(&mut b, "決-12 承認\r")), Some("決-12 承認".into()));
        // Enter を付けずに入れた文・Esc は、次の Enter まで残る
        for d in ["下書き", "\x1b", "\x03"] {
            b.other(d);
            assert_eq!(keys(&mut b, "決-12 承認\r").unwrap().bad, Some(Bad::Mixed), "{d:?}");
        }
    }

    // T18：確認の画面が出ているあいだの打鍵
    #[test]
    fn keys_typed_while_a_prompt_is_shown_never_count() {
        let mut b = LineBook::default();
        let typed = |b: &mut LineBook, s: &str, prompt: bool| s.chars().fold(None, |o, c| b.human(&c.to_string(), Mark::Key, prompt, 1).or(o));
        assert_eq!(typed(&mut b, "決-12 承認\r", true), None, "打ちかけがあるあいだの、確認の画面への Enter");
        assert_eq!(typed(&mut b, "決-12 承認\r", false).unwrap().bad, Some(Bad::Prompt));
        assert_eq!(good(typed(&mut b, "決-12 承認\r", false)), Some("決-12 承認".into()));
        // 途中で確認の画面が出た・消えた
        typed(&mut b, "決-", false);
        typed(&mut b, "1", true);
        assert_eq!(typed(&mut b, "2 承認\r", false).unwrap().bad, Some(Bad::Prompt));
        // 空の入力欄で、確認の画面に Enter だけで答えた：次の行は使える
        assert_eq!(typed(&mut b, "\r", true).unwrap().bad, Some(Bad::Prompt));
        assert_eq!(good(typed(&mut b, "決-12 承認\r", false)), Some("決-12 承認".into()));
    }

    #[test]
    fn hint_is_shown_only_for_lines_meant_as_approval() {
        for t in ["決-12 承認", "1決-12 承認", "承認 決-12", "決-12 決-15 承認", "決-21 承認 example.com"] {
            assert!(looks_meant(t), "{t}");
        }
        for t in ["", "こんにちは", "決-12 は何？", "決-12 承認していいの？", "承認"] {
            assert!(!looks_meant(t), "{t}");
        }
    }

    // ---- Hub の側（番号と行を確かめて、画面のボタンと同じ関数で決める）
    use crate::inbox::tests::{file, key_of, row, setup, write, MONEY, OLD, PLAIN};
    use serde_json::json;

    fn said(hub: &Hub, id: &str, text: &str) -> Result<String> {
        hub.chat_decide(&hub.session(id).unwrap(), &Line { text: text.into(), bad: None, start: crate::util::now_ms() })
    }
    fn no(hub: &Hub, part: &str) -> String {
        row(hub, "alpha", part)["no"].as_str().unwrap().to_string()
    }
    fn approved(hub: &Hub, part: &str) -> bool {
        row(hub, "alpha", part)["approvedInHub"] == json!(true)
    }
    fn ledger(hub: &Hub) -> usize {
        hub.store.data.lock().company_ledger.len()
    }

    // T4・T7・T11・T19：決まった形の 1 行で承認し、1 回だけ効き、使われる前なら取り消せる
    #[test]
    fn typed_line_approves_once_and_can_be_revoked_before_use() {
        let (hub, d, [pres, ..]) = setup("cha");
        let n = no(&hub, "新しい順");
        for t in ["全部 OK", "今後ずっと OK", "承認", &format!("{n} 承認していいの？"), &format!("{n} 承認は待って"), &format!("{n} 承認 は待って"), &format!("{n} 承認。ほかは明日"), "決-999 承認"] {
            hub.chat_line(&pres, &Line { text: t.to_string(), bad: None, start: crate::util::now_ms() });
            assert!(!approved(&hub, "新しい順"), "{t}");
        }
        assert_eq!(ledger(&hub), 0);
        let m = said(&hub, &pres, &format!("{n}　承認")).unwrap();
        assert!(m.contains(&n) && m.contains("新しい順"), "{m}");
        let r = row(&hub, "alpha", "新しい順");
        assert_eq!((&r["approvedInHub"], &r["section"], &r["approval"]["by"], &r["approval"]["words"]), (&json!(true), &json!("approved"), &json!("chat"), &json!(format!("{n} 承認"))));
        {
            let dd = hub.store.data.lock();
            let e = dd.company_ledger.last().unwrap();
            assert_eq!((e.action.as_str(), e.via.as_str(), e.session.as_str(), e.words.as_str()), ("approved", "chat", pres.as_str(), format!("{n} 承認").as_str()));
        }
        // 2 回目は、何も増えない
        assert!(said(&hub, &pres, &format!("{n} 承認")).unwrap_err().to_string().contains("もう承認しています"));
        assert_eq!(ledger(&hub), 1);
        // 取り消し：承認待ちに戻る。もう一度承認できる
        said(&hub, &pres, &format!("{n} 取り消し")).unwrap();
        let r = row(&hub, "alpha", "新しい順");
        assert_eq!((&r["approvedInHub"], &r["section"], &r["checked"], &r["no"]), (&json!(false), &json!("pending"), &json!(false), &json!(n)));
        // 前の版（"revoked" を知らない）に戻しても、取り消しが効いたまま
        assert_eq!(hub.store.data.lock().company_ledger.iter().map(|e| e.action.clone()).collect::<Vec<_>>(), ["approved", "rejected", "revoked"]);
        assert!(said(&hub, &pres, &format!("{n} 取り消し")).is_err());
        said(&hub, &pres, &format!("{n} 承認")).unwrap();
        // 実行済みへ移ったあとは、取り消せない
        write(&hub, "alpha", &[MONEY], &[], &[PLAIN, OLD]);
        assert!(approved(&hub, "新しい順"));
        let key = key_of(&hub, "新しい順");
        assert!(hub.company_revoke("alpha", &key).unwrap_err().to_string().contains("実行済み"));
        assert!(said(&hub, &pres, &format!("{n} 取り消し")).unwrap_err().to_string().contains("実行済み"));
        assert!(approved(&hub, "新しい順"));
        let _ = std::fs::remove_dir_all(&d);
    }

    // T8・T9：番号が出る前に打った行・文が変わった行の古い番号・社長でないセッションの行は使わない
    #[test]
    fn line_must_come_after_the_number_and_from_the_president() {
        let (hub, d, [pres, sec, head, chief, member, none]) = setup("chb");
        let n = no(&hub, "新しい順");
        for id in [&sec, &head, &chief, &member, &none] {
            hub.chat_line(id, &Line { text: format!("{n} 承認"), bad: None, start: crate::util::now_ms() });
            assert!(!approved(&hub, "新しい順"));
        }
        let at = hub.store.data.lock().decision_rows.iter().map(|x| x.at).max().unwrap();
        let early = hub.chat_decide(&hub.session(&pres).unwrap(), &Line { text: format!("{n} 承認"), bad: None, start: at - 1 });
        assert!(early.unwrap_err().to_string().contains("打ち始めたあとに出た番号"));
        for bad in [Bad::Paste, Bad::Chunk, Bad::Key, Bad::Mixed, Bad::Prompt, Bad::Long] {
            hub.chat_line(&pres, &Line { text: format!("{n} 承認"), bad: Some(bad), start: crate::util::now_ms() });
        }
        assert!(!approved(&hub, "新しい順"));
        let changed = format!("{PLAIN}。足した文");
        write(&hub, "alpha", &[&changed, MONEY], &[], &[]);
        assert!(said(&hub, &pres, &format!("{n} 承認")).unwrap_err().to_string().contains("いまのファイルにありません"));
        assert_ne!(no(&hub, "新しい順"), n);
        assert!(!approved(&hub, "新しい順"));
        assert_eq!(ledger(&hub), 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    // T10：名指しの行は「どこへ」も。付いていない行・違う語・ほかの番号とまとめた行は使わない
    #[test]
    fn named_rows_need_the_destination_typed_in_the_same_line() {
        let (hub, d, [pres, ..]) = setup("chc");
        let (n, plain) = (no(&hub, "監査"), no(&hub, "新しい順"));
        assert!(said(&hub, &pres, &format!("{n} 承認 山田監査事務所")).unwrap_err().to_string().contains("付いていません"));
        hub.inbox_note(Some(&pres), &json!({ "items": [{ "no": n, "to": "山田監査事務所" }] })).unwrap();
        for (t, why) in [(format!("{n} 承認"), "名指しの行"), (format!("{n} 承認 山田"), "違います"), (format!("{n} 承認 佐藤監査事務所"), "違います"), (format!("{plain} {n} 承認"), "1 行に 1 つ"), (format!("{n} {plain} 承認 山田監査事務所"), "1 行に 1 つ")] {
            assert!(said(&hub, &pres, &t).unwrap_err().to_string().contains(why), "{t}");
        }
        assert_eq!(ledger(&hub), 0, "1 つでも合わなければ、どれも承認しない");
        said(&hub, &pres, &format!("{n} 承認 山田 監査事務所")).unwrap();
        let r = row(&hub, "alpha", "監査");
        assert_eq!((&r["approvedInHub"], &r["approval"]["to"]), (&json!(true), &json!("山田 監査事務所")));
        assert!(r["approval"]["named"].as_array().unwrap().contains(&json!("お金")));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn several_numbers_and_reject() {
        let (hub, d, [pres, ..]) = setup("chd");
        let t: Vec<String> = (0..7).map(|i| format!("2026-12-1{i} 案その{i}を試す")).collect();
        write(&hub, "alpha", &t.iter().map(|s| s.as_str()).collect::<Vec<_>>(), &[], &[]);
        let ns: Vec<String> = (0..7).map(|i| no(&hub, &format!("案その{i}"))).collect();
        assert!(said(&hub, &pres, &format!("{} 承認", ns[..6].join(" "))).unwrap_err().to_string().contains("5 つまで"));
        assert!(said(&hub, &pres, &format!("{0} {0} 承認", ns[0])).unwrap_err().to_string().contains("2 回"));
        said(&hub, &pres, &format!("{} 承認", ns[..5].join(" "))).unwrap();
        assert_eq!(ledger(&hub), 5);
        // 1 つでも合わなければ、何もしない
        assert!(said(&hub, &pres, &format!("{} {} 承認", ns[5], ns[0])).is_err());
        assert_eq!(ledger(&hub), 5);
        // 却下：行が消える
        said(&hub, &pres, &format!("{} 却下", ns[6])).unwrap();
        assert!(!std::fs::read_to_string(file(&hub, "alpha")).unwrap().contains("案その6"));
        // 承認の記録の無い [x] には、使えない
        write(&hub, "alpha", &[], &[], &[OLD]);
        let x = no(&hub, "色をそろえた");
        for w in ["承認", "却下", "取り消し"] {
            assert!(said(&hub, &pres, &format!("{x} {w}")).is_err(), "{w}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    // T1・T2・T13：AI の連絡・会話の記録のファイル・Hub が打つ文からは、承認されない（1 行は、人の入口の帳面からしか届かない）
    #[test]
    fn messages_and_transcripts_never_approve() {
        let (hub, d, [pres, _, head, ..]) = setup("che");
        let n = no(&hub, "新しい順");
        hub.ptys.mock.lock().as_mut().unwrap().running.insert(pres.clone());
        let text = format!("{n} 承認");
        for from in [&head, &pres] {
            let _ = hub.send_from_agent_v(&pres, &text, true, None, Some(from.as_str()), true);
        }
        assert!(hub.type_and_submit(&pres, &text, true, None));
        std::thread::sleep(std::time::Duration::from_millis(900));
        let f = d.join("transcript.jsonl");
        hub.test_transcripts.lock().insert(pres.clone(), f.clone());
        std::fs::write(&f, format!("{}\n", json!({ "type": "user", "message": { "role": "user", "content": text }, "timestamp": "2026-12-18T00:00:00Z" }))).unwrap();
        let _ = hub.company_get("alpha", 5, true);
        hub.company_badge_forget();
        hub.company_badge();
        assert!(!approved(&hub, "新しい順"));
        assert_eq!(ledger(&hub), 0);
        let _ = std::fs::remove_dir_all(&d);
    }
}
