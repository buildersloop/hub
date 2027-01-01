// 会話での承認：社長のセッションの入力欄に、持ち主が Hub の画面でキーを打った 1 行（「決-12 承認」など）を、画面の操作とみなす（不変条件 16・20）。
//  - 帳面（LineBook）：人の入口（hub_write）から来た打鍵だけで、いま打っている 1 行を組み立てる。書き手の鍵の中で、実際に書いた順に付ける（pty.rs）。
//    使えるのは、1 文字ずつの打鍵・IME の確定（画面が印を付けたもの）・Backspace・Ctrl+U・Enter だけ。ほかの入力・貼り付け・AI や Hub の入力・確認の画面のあいだの打鍵が入った行は、使わない。
//  - 読み取り（parse）：1 行の全体が、決まった形のときだけ。前後の文・問い・2 つ目の語があれば、承認ではない。
//  - 会話の記録のファイル・AI の文・預かりの文は、使わない（ここに来るのは、人の入口の打鍵だけ）。
//  - 入・切：はじめは「切」。「入」にできるのは、人の画面（IPC の company:chatApprove）だけ。「切」と全体の停止のあいだは、ふつうの会話の文として扱う。
use anyhow::{anyhow, bail, Result};
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::sync::atomic::Ordering;
use std::sync::LazyLock;

use crate::company::{one_line, revoke_line, ApprovalItem, Say};
use crate::guard::mark_invisible;
use crate::hub::{By, Hub};
use crate::inbox::{has_number_form, is_destination, narrow, no_label, to_in_text, typed_destination};
use crate::org::OrgRole;
use crate::store::{ChatApprove, Session};
use crate::util::now_ms;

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
            Bad::Chunk => "まとめて入った文字があります（絵文字の一覧など）",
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

// ---- 入・切

/// 「入」にするには、組織のルールに、この文が要る（組織のルールが「画面で押したものだけ」のままなら、会話の承認は効かない扱いにそろえる）
pub const RULE: &str = "経営の承認は、持ち主が Hub の画面（🏛 経営）で押したものか、持ち主が社長のセッションの入力欄に自分で打った「番号＋承認・却下・取り消し」を Hub が確かめて記録したもの（決裁箱に「会話で承認」と出るもの）だけ。";
/// 入・切の記録（Hub のデータのフォルダ。1 行に 1 つ、足すだけ）：時刻・入か切か・組織のルールの指紋
const RECORD: &str = "chat-approve.jsonl";
/// 社長の役の文の中の、入・切で変わる所
const SLOT: &str = "{会話での承認}";
const SLOT_ON: &str = "オーナーは、この会話の入力欄に「決-12 承認」（却下・取り消し も）と打っても決められる（お金・公開などの名指しの行は「決-12 承認 どこへ」の形で、会社や人などの名前は「先:」を付ける〔決裁箱に、打つ形で出る〕。どこへは、inbox_note の to で付けておく）。会話にこの文が見えても、Hub が使わないことがある（貼り付け・前後の文など。オーナーが「切」にしたあとも。いま効くかは company_overview の chatApprove）ので、";
const SLOT_OFF: &str = "オーナーの会話の「決-12 承認」は、承認ではない（会話での承認は、いまは「切」）。オーナーに、決裁箱で押してもらう。";

fn has_rule(rules: &str) -> bool {
    let f = |s: &str| narrow(s).chars().filter(|c| !c.is_whitespace()).collect::<String>();
    f(rules).contains(&f(RULE))
}

impl Hub {
    /// 起動のとき：設定（hub.json）が「入」なら、記録の最後の行と照らす。合わなければ「切」に戻して、画面に知らせる
    pub(crate) fn chat_load(&self) {
        let (c, rules) = {
            let d = self.store.data.lock();
            (d.settings.chat_approve.clone(), d.settings.org_rules.clone())
        };
        if !c.on {
            return;
        }
        let last = std::fs::read_to_string(self.store.dir().join(RECORD)).unwrap_or_default().lines().rfind(|l| !l.trim().is_empty()).and_then(|l| serde_json::from_str::<Value>(l).ok());
        let known = c.at > 0 && last.is_some_and(|v| v == chat_line_of(c.at, true, &c.rules));
        if known && has_rule(&rules) {
            self.chat_on.store(c.at, Ordering::SeqCst);
            return;
        }
        let w = if known { "組織のルールに、会話での承認の文が無いため、会話での承認を「切」に戻しました" } else { "会話での承認の「入」が、Hub の記録と合わないため、「切」に戻しました。使うときは、決裁箱で、もう一度「入」にしてください" };
        self.store.data.lock().settings.chat_approve = ChatApprove::default();
        self.store.save();
        *self.chat_warn.lock() = w.to_string();
    }

    /// 入・切（人の画面だけ）。いまある承認は、変わらない
    pub fn chat_set(&self, on: bool, by: By) -> Result<Value> {
        if by != By::Human {
            bail!("会話での承認の「入・切」は、人が画面で行います");
        }
        let rules = self.store.data.lock().settings.org_rules.clone();
        if on && !has_rule(&rules) {
            bail!("組織のルールに、会話での承認の文がありません。先に「📜 組織のルール」に次の文を入れてください：{RULE}");
        }
        let (now, print) = (now_ms(), crate::company::sha(&rules));
        if !on {
            self.chat_on.store(0, Ordering::SeqCst);
        }
        // 記録を残せなければ、「入」にしない（「切」は、残せなくても効く）
        let wrote = self.chat_record(now, on, &print);
        if on {
            wrote.as_ref().map_err(|e| anyhow!("記録を残せないため、「入」にできません：{e}"))?;
        }
        self.store.data.lock().settings.chat_approve = if on { ChatApprove { on, at: now, rules: print.clone() } } else { ChatApprove::default() };
        self.store.save();
        if on {
            self.chat_on.store(now, Ordering::SeqCst);
        }
        self.chat_warn.lock().clear();
        self.audit("人", "company", &format!("会話での承認を「{}」にしました（組織のルールの指紋 {}）", if on { "入" } else { "切" }, &print[..12]));
        wrote.map_err(|e| anyhow!("「切」にしましたが、記録を残せませんでした：{e}"))?;
        Ok(self.chat_info())
    }
    fn chat_record(&self, at: i64, on: bool, print: &str) -> Result<()> {
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(self.store.dir().join(RECORD))?;
        // 前の行が途中で切れていても、つながらないように、改行から始める
        f.write_all(format!("\n{}\n", chat_line_of(at, on, print)).as_bytes())?;
        f.sync_all()?;
        Ok(())
    }
    /// 組織のルールを保存したあと：会話での承認の文が無くなっていたら、「切」にする
    pub(crate) fn chat_after_rules(&self) {
        let rules = self.store.data.lock().settings.org_rules.clone();
        if self.chat_on.load(Ordering::SeqCst) > 0 && !has_rule(&rules) {
            let _ = self.chat_set(false, By::Human);
            self.notice("組織のルールから会話での承認の文が無くなったため、会話での承認を「切」にしました");
        }
    }

    /// 会話での承認が効かないわけ（効くなら None）
    pub(crate) fn chat_off(&self) -> Option<&'static str> {
        if self.chat_on.load(Ordering::SeqCst) == 0 {
            return Some("会話での承認は「切」です。決裁箱で押してください");
        }
        self.store.data.lock().company_global_stop.is_some().then_some("全体の停止中は、会話での承認は効きません。決裁箱で押してください")
    }
    /// 画面に出す、入・切のようす
    pub(crate) fn chat_info(&self) -> Value {
        let at = self.chat_on.load(Ordering::SeqCst);
        let ready = has_rule(&self.store.data.lock().settings.org_rules);
        json!({ "on": at > 0, "at": at, "ready": ready, "rule": RULE, "warn": self.chat_warn.lock().clone() })
    }
    /// 社長の役の文に、いまの入・切を入れる
    pub(crate) fn chat_rules(&self, rules: &str) -> String {
        rules.replace(SLOT, if self.chat_on.load(Ordering::SeqCst) > 0 { SLOT_ON } else { SLOT_OFF })
    }
}
fn chat_line_of(at: i64, on: bool, print: &str) -> Value {
    json!({ "t": at, "on": on, "rules": print })
}

impl Hub {
    /// 人が画面で打って Enter で送った 1 行（端末の帳面から届いた、承認のつもりの形のもの）。結果は、画面の知らせで出す（社長の端末には、何も打たない）
    pub(crate) fn chat_line(&self, id: &str, line: &Line) {
        let Some(s) = self.session(id) else { return };
        // 「切」・全体の停止中：ふつうの会話の文。決まった形の 1 行なら、画面にだけ知らせる
        if let Some(w) = self.chat_off() {
            if self.org_role(&s) == OrgRole::President && parse(&line.text).is_some() {
                self.notice(&format!("{w}。何も変わっていません"));
            }
            return;
        }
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
        if let Some(w) = self.chat_off() {
            bail!("{w}");
        }
        if let Some(b) = line.bad {
            bail!("{}。もう一度はじめから自分で打てば使えます（決裁箱で押すこともできます）", b.why());
        }
        if line.start < self.chat_on.load(Ordering::SeqCst) {
            bail!("会話での承認を「入」にする前に、打ち始めた行です。もう一度打ってください");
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
        // 先に、すべての行を、画面のボタンと同じ検査まで通す（書くのは、そのあと。1 つでも合わなければ、何もしない）
        let _g = self.company_decide_lock.lock();
        let mut rows: Vec<(String, ApprovalItem)> = Vec::new();
        let mut files: HashMap<String, String> = HashMap::new();
        for n in &cmd.nos {
            let l = no_label(*n);
            let Some(biz) = self.store.data.lock().decision_rows.iter().find(|x| x.no == *n).map(|x| x.business.clone()) else { bail!("{l} は、ありません") };
            let Some(mut same) = self.inbox_rows(&biz)?.remove(n) else { bail!("{l} の行は、いまのファイルにありません（文が変わると、番号も変わります。決裁箱で、いまの番号を見てください）") };
            if same.len() > 1 {
                if cmd.word == Word::Revoke {
                    // 取り消せたと思い込まないように、まだであることと、すぐ次にすることを先に書く
                    bail!("{l} は、まだ取り消していません。決裁箱の「取り消す」を、いま押してください（同じ文の行が {} つあり、会話では決められません）", same.len());
                }
                bail!("{l} と同じ文の行が、{} つあります。会話では決められません。決裁箱で見てください", same.len());
            }
            let row = same.remove(0);
            if row.tag.at <= 0 || row.tag.at > line.start {
                bail!("{l} は、打ち始めたあとに出た番号です。決裁箱で中身を見てから、もう一度打ってください");
            }
            Self::chat_check(&cmd, &row, &l, line.start)?;
            let b = self.company_biz(&biz)?;
            let cur = match files.remove(&biz) {
                Some(t) => t,
                None => self.company_approvals_file(&b)?,
            };
            let next = match cmd.word {
                Word::Revoke => self.company_revoke_check(&b, &cur, &row.key).and_then(|_| if cmd.nos.len() > 1 { revoke_line(&cur, &row.key) } else { Ok(cur) }),
                w => self.company_decide_check(&b, &cur, &row.key, w == Word::Approve),
            };
            files.insert(biz.clone(), next.map_err(|e| anyhow!("{l}：{e}"))?);
            rows.push((biz, row));
        }
        let say = Say { via: "chat", words: one_line(&line.text, 200), session: s.id.clone(), to: one_line(&typed_destination(&cmd.to).unwrap_or_default(), 200), ..Default::default() };
        let mut done: Vec<String> = Vec::new();
        for (biz, row) in &rows {
            let r = match cmd.word {
                Word::Approve => self.company_decide_locked(biz, &row.key, true, &say),
                Word::Reject => self.company_decide_locked(biz, &row.key, false, &say),
                Word::Revoke => self.company_revoke_locked(biz, &row.key, &say),
            };
            if let Err(e) = r {
                let before = if done.is_empty() { String::new() } else { format!("（{} は、{}にしました）", done.join("・"), cmd.word.label()) };
                bail!("{}：{e}{before}", no_label(row.tag.no));
            }
            done.push(no_label(row.tag.no));
        }
        let what = rows.iter().map(|(_, x)| format!("{}「{}」", no_label(x.tag.no), one_line(&mark_invisible(&x.text), 50))).collect::<Vec<_>>().join("、");
        Ok(match cmd.word {
            Word::Approve => format!("会話で承認しました：{what}{}。取り消すときは「{} 取り消し」", if cmd.to.is_empty() { String::new() } else { format!("　どこへ：{}", one_line(&say.to, 80)) }, done.join(" ")),
            Word::Reject => format!("会話で却下しました：{what}"),
            Word::Revoke => format!("会話で、承認を取り消しました：{what}"),
        })
    }

    /// 1 つの行に、その語が使えるか（start：打ち始めた時刻）
    fn chat_check(cmd: &Cmd, row: &ApprovalItem, l: &str, start: i64) -> Result<()> {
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
            bail!("{l} は、承認待ちではありません（承認の記録の無い行です）。決裁箱で、中身を見て決めてください");
        }
        if cmd.word != Word::Approve {
            return Ok(());
        }
        if row.tag.named.is_empty() {
            // 名指しでない行：「決-12 承認」だけ。後ろに何か書いてあれば、どんな文でも使わない
            if !cmd.to.is_empty() {
                bail!("「承認」のあとに文があります（承認するときは「{l} 承認」だけを打ちます）");
            }
            return Ok(());
        }
        let why = row.tag.named.join("・");
        if row.tag.to.is_empty() || !to_in_text(&row.text, &row.tag.to) || !is_destination(&row.tag.to) {
            bail!("{l} は名指しの行（{why}）で、「どこへ」が付いていません。決裁箱で本文を見て、押してください");
        }
        if cmd.nos.len() > 1 {
            bail!("名指しの行（{l}：{why}）は、1 行に 1 つだけです");
        }
        if cmd.to.is_empty() {
            bail!("{l} は名指しの行（{why}）です。決裁箱に出ている「どこへ」も、同じ 1 行に打ってください（「{l} 承認 先:どこへ」の形。ドメイン・URL・アドレス・owner/repo は「先:」なし）");
        }
        // 機械の形（ドメイン・URL・アドレス・owner/repo）か、「先:」を付けた名前だけ（ふつうの返事が、宛先とみなされないように）
        let Some(to) = typed_destination(&cmd.to) else {
            bail!("「承認」のあとの文が、「どこへ」の形ではありません（{l} は名指しの行です。会社や人などの名前は「先:」を付けて、決裁箱に出ているとおりに打ちます）");
        };
        if !is_destination(&to) {
            bail!("「承認」のあとの文が、宛先の名前ではありません（{l} は名指しの行です。決裁箱に出ている「どこへ」だけを打ちます）");
        }
        if !same_to(&to, &row.tag.to) {
            bail!("{l} の「どこへ」が、決裁箱に出ているものと違います");
        }
        if row.tag.to_at > start {
            bail!("{l} の「どこへ」が、打ち始めたあとに変わりました。決裁箱で見直してから、もう一度打ってください");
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
    use crate::inbox::tests::{file, key_of, row, setup as setup_off, write, MONEY, OLD, PLAIN};
    use serde_json::json;

    fn said(hub: &Hub, id: &str, text: &str) -> Result<String> {
        hub.chat_decide(&hub.session(id).unwrap(), &Line { text: text.into(), bad: None, start: crate::util::now_ms() })
    }
    /// 会話での承認を「入」にした Hub（組織のルールに、その文がある）
    fn setup(prefix: &str) -> (std::sync::Arc<Hub>, std::path::PathBuf, [String; 6]) {
        let x = setup_off(prefix);
        x.0.set_org_rules(&format!("使うアカウントは 1 つだけ。\n{RULE}")).unwrap();
        x.0.chat_set(true, By::Human).unwrap();
        x
    }
    /// 1 行を送って、画面に出た知らせ
    fn told(hub: &Hub, id: &str, text: &str) -> String {
        let n = hub.audit_tail(1000).len();
        hub.chat_line(id, &Line { text: text.into(), bad: None, start: now_ms() });
        hub.audit_tail(1000)[n..].iter().filter(|e| e["tool"] == json!("notice")).map(|e| e["summary"].as_str().unwrap().to_string()).collect::<Vec<_>>().join("｜")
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
        for (t, why) in [(format!("{n} 承認"), "名指しの行"), (format!("{n} 承認 山田監査事務所"), "どこへ」の形"), (format!("{n} 承認 山田"), "どこへ」の形"), (format!("{n} 承認 先:"), "どこへ」の形"), (format!("{n} 承認 先:山田"), "宛先の名前"), (format!("{n} 承認 先:山田監査"), "違います"), (format!("{n} 承認 先:佐藤監査事務所"), "違います"), (format!("{n} 承認 example.com"), "違います"), (format!("{plain} {n} 承認"), "1 行に 1 つ"), (format!("{n} {plain} 承認 山田監査事務所"), "1 行に 1 つ")] {
            assert!(said(&hub, &pres, &t).unwrap_err().to_string().contains(why), "{t}");
        }
        assert_eq!(ledger(&hub), 0, "1 つでも合わなければ、どれも承認しない");
        assert_eq!(row(&hub, "alpha", "監査")["toForm"], json!("先:山田監査事務所"), "「入」のときは、打つ形を添える");
        // 効かないあいだ（「切」・全体の停止中）は、打つ形を出さない
        hub.company_set_global_stop(true, false);
        assert!(row(&hub, "alpha", "監査").get("toForm").is_none());
        hub.company_set_global_stop(false, false);
        hub.chat_set(false, By::Human).unwrap();
        let r = row(&hub, "alpha", "監査");
        assert!(r.get("toForm").is_none() && r["to"] == json!("山田監査事務所"));
        hub.chat_set(true, By::Human).unwrap();
        assert!(row(&hub, "alpha", "新しい順").get("toForm").is_none());
        said(&hub, &pres, &format!("{n} 承認 先：山田 監査事務所")).unwrap();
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

    // T19：「承認」のあとの文は、社長（AI）が「どこへ」に何を付けても、承認にならない（宛先の名前の形だけ。名指しでない行では、宛先でも使わない）
    #[test]
    fn words_after_approval_never_count_whatever_the_president_sets() {
        let (hub, d, [pres, ..]) = setup("chf");
        let words: Vec<&str> = ["保留", "待って", "って何", "って何？", "やめて", "？", "何？", "NG", "wait", "w a i t", "no", "本当？", "本当に公開するの", "保 留 中", "中止して", "ＳＴＯＰ", "不要です", "明日まで", "承認しない", "検討中"].into_iter().chain(crate::inbox::tests::QA_WORDS.iter().copied()).chain(crate::inbox::tests::REPLY_FORMS.iter().copied()).collect();
        let body = words.join("／");
        let (p, m) = (format!("2026-12-13 並べ方の案／{body}／山田監査事務所 に見せる"), format!("2026-12-14 監査にお金を払う／{body}／山田監査事務所"));
        write(&hub, "alpha", &[&p, &m], &[], &[]);
        let (p, m) = (no(&hub, "並べ方の案"), no(&hub, "監査にお金"));
        assert!(row(&hub, "alpha", "監査にお金")["named"].as_array().unwrap().contains(&json!("お金")));
        for w in words {
            for n in [&p, &m] {
                // 社長は、付けられない
                assert!(hub.inbox_note(Some(&pres), &json!({ "items": [{ "no": n, "to": w }] })).is_err(), "{n} {w}");
                // データに入っていても（前の版・手で書いたもの）、使わない
                for x in hub.store.data.lock().decision_rows.iter_mut() {
                    x.to = w.into();
                }
                for t in [format!("{n} 承認 {w}"), format!("{n} 承認　{w}"), format!("{n} 承認 {w}。"), format!("{n} 承認 {}", w.replace(' ', "")), format!("{n} 承認 先:{w}")] {
                    assert!(said(&hub, &pres, &t).is_err(), "{t}");
                    hub.chat_line(&pres, &Line { text: t, bad: None, start: now_ms() });
                }
            }
        }
        assert_eq!(ledger(&hub), 0);
        // 宛先の名前を付けた、名指しでない行：後ろに宛先を打っても使わない（「決-N 承認」だけ）
        for n in [&p, &m] {
            hub.inbox_note(Some(&pres), &json!({ "items": [{ "no": n, "to": "山田監査事務所" }] })).unwrap();
        }
        if row(&hub, "alpha", "並べ方の案")["named"] == json!([]) {
            assert!(said(&hub, &pres, &format!("{p} 承認 山田監査事務所")).unwrap_err().to_string().contains("だけを打ちます"));
            said(&hub, &pres, &format!("{p} 承認")).unwrap();
        }
        // 断る語の一覧に無い返事が「どこへ」に付いていても、「先:」を付けずに打った文は使わない
        for x in hub.store.data.lock().decision_rows.iter_mut() {
            x.to = "山田監査事務所".into();
        }
        assert!(said(&hub, &pres, &format!("{m} 承認 山田監査事務所")).unwrap_err().to_string().contains("どこへ」の形"));
        assert!(!approved(&hub, "監査にお金"));
        said(&hub, &pres, &format!("{m} 承認 先:山田監査事務所")).unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    // 社長（AI）が「どこへ」を、持ち主が打つ前・打っているあいだ・打ったあとに書き換える
    #[test]
    fn destination_changed_around_typing_never_approves_another_one() {
        let (hub, d, [pres, ..]) = setup("chg");
        write(&hub, "alpha", &["2026-12-14 監査にお金を払う。山田監査事務所 か 鈴木監査事務所"], &[], &[]);
        let n = no(&hub, "監査に");
        let to = |t: &str| hub.inbox_note(Some(&pres), &json!({ "items": [{ "no": n, "to": t }] }));
        let line = |t: &str, start: i64| hub.chat_decide(&hub.session(&pres).unwrap(), &Line { text: format!("{n} 承認 先:{t}"), bad: None, start });
        let tick = || std::thread::sleep(std::time::Duration::from_millis(5));
        to("山田監査事務所").unwrap();
        // 打つ前に変わった：画面で見たほう（前の宛先）を打っても、合わない
        to("鈴木監査事務所").unwrap();
        tick();
        assert!(line("山田監査事務所", now_ms()).unwrap_err().to_string().contains("違います"));
        // 打っているあいだに変わった：いまの「どこへ」と同じ文でも、使わない
        let start = now_ms();
        tick();
        to("山田監査事務所").unwrap();
        assert!(line("山田監査事務所", start).unwrap_err().to_string().contains("打ち始めたあとに変わりました"));
        // 同じ「どこへ」を付け直しただけなら、変わったことにしない
        tick();
        let start = now_ms();
        tick();
        to("山田監査事務所").unwrap();
        assert_eq!(ledger(&hub), 0);
        line("山田監査事務所", start).unwrap();
        // 打ったあと：付け直せない。記録は、打ったまま
        assert!(to("鈴木監査事務所").unwrap_err().to_string().contains("もうオーナーが承認"));
        hub.store.data.lock().decision_rows.iter_mut().for_each(|x| x.to = "鈴木監査事務所".into());
        let r = row(&hub, "alpha", "監査に");
        assert_eq!((&r["approvedInHub"], &r["approval"]["to"]), (&json!(true), &json!("山田監査事務所")));
        let _ = std::fs::remove_dir_all(&d);
    }

    // 番号を並べた行：画面のボタンの検査（重ね・流用・写し・見えない文字）で 1 つでも断られるなら、どれも変わらない
    #[test]
    fn several_numbers_change_nothing_when_one_is_refused() {
        let (hub, d, [pres, ..]) = setup("chh");
        let (a, b) = ("2026-12-10 一つ目を試す", "2026-12-10 二つ目を試す");
        let same = |pending: &[&str], waiting: &[&str], done: &[&str], why: &str, w: &str| {
            write(&hub, "alpha", pending, waiting, done);
            let before = std::fs::read_to_string(file(&hub, "alpha")).unwrap();
            let (x, y) = (no(&hub, "一つ目"), no(&hub, "二つ目"));
            let n = ledger(&hub);
            for t in [format!("{x} {y} {w}"), format!("{y} {x} {w}")] {
                let e = said(&hub, &pres, &t).unwrap_err().to_string();
                assert!(e.contains(why), "{t}：{e}");
            }
            assert_eq!(ledger(&hub), n, "{why}");
            assert_eq!(std::fs::read_to_string(file(&hub, "alpha")).unwrap(), before, "{why}");
        };
        // 同じ文の行が、ほかの節にもある（承認も却下も、会話ではしない）
        same(&[a, b], &[], &[b], "同じ文の行が", "承認");
        same(&[a, b], &[], &[b], "同じ文の行が", "却下");
        // 見えない文字
        let hidden = format!("{b}\u{200b}見えない");
        same(&[a, &hidden], &[], &[], "見えない文字", "承認");
        // 使い終わった承認の流用・使われずに残っている承認の重ね
        write(&hub, "alpha", &[b], &[], &[]);
        said(&hub, &pres, &format!("{} 承認", no(&hub, "二つ目"))).unwrap();
        same(&[a, b], &[], &[], "承認", "承認");
        // 取り消し：承認の無い行が混ざれば、どれも取り消さない
        write(&hub, "alpha", &[a], &[b], &[]);
        assert!(approved(&hub, "二つ目"));
        same(&[a], &[b], &[], "取り消す承認がありません", "取り消し");
        assert!(approved(&hub, "二つ目"));
        // 取り消し：同じ文の行があれば、まだ取り消していないことと、すぐ次にすることを先に書く（もう 1 つの番号は取り消せる行でも、どれも変わらない）
        same(&[a], &[b], &[a], "まだ取り消していません。決裁箱の「取り消す」を、いま押してください", "取り消し");
        assert!(approved(&hub, "二つ目"));
        write(&hub, "alpha", &[a], &[b], &[]);
        // 合っていれば、まとめて効く
        said(&hub, &pres, &format!("{} 承認", no(&hub, "一つ目"))).unwrap();
        let n = ledger(&hub);
        said(&hub, &pres, &format!("{} {} 取り消し", no(&hub, "一つ目"), no(&hub, "二つ目"))).unwrap();
        assert_eq!(ledger(&hub), n + 4);
        assert!(!approved(&hub, "一つ目") && !approved(&hub, "二つ目"));
        said(&hub, &pres, &format!("{} {} 承認", no(&hub, "一つ目"), no(&hub, "二つ目"))).unwrap();
        assert!(approved(&hub, "一つ目") && approved(&hub, "二つ目"));
        let _ = std::fs::remove_dir_all(&d);
    }

    // 入・切：はじめは「切」。組織のルールに文があるときだけ、人の画面だけが「入」にできる
    #[test]
    fn chat_approval_is_off_until_the_owner_turns_it_on() {
        let (hub, d, [pres, _, _, chief, ..]) = setup_off("chs");
        let n = no(&hub, "新しい順");
        let line = format!("{n} 承認");
        let file_of = |hub: &Hub| hub.store.dir().join(RECORD);
        // 切：ふつうの会話の文。画面にだけ知らせ、記録も、社長への文も無い
        assert_eq!(hub.company_overview(false)["chatApprove"], json!(false));
        assert!(hub.company_overview(false).get("chatApproveInfo").is_none());
        hub.ptys.mock.lock().as_mut().unwrap().running.insert(pres.clone());
        let t = told(&hub, &pres, &line);
        assert!(t.contains("「切」です") && t.contains("決裁箱で押してください"), "{t}");
        assert_eq!(told(&hub, &pres, "今日の予定は？"), "");
        assert_eq!(told(&hub, &chief, &line), "");
        assert!(said(&hub, &pres, &line).is_err());
        assert!(hub.ptys.mock.lock().as_ref().unwrap().writes.is_empty(), "社長の端末には打たない");
        assert!(!approved(&hub, "新しい順") && ledger(&hub) == 0);
        // 組織のルールに文が無ければ、「入」にできない。AI からは、どちらもできない
        assert!(hub.chat_set(true, By::Human).unwrap_err().to_string().contains("組織のルール"));
        assert!(!file_of(&hub).exists());
        hub.set_org_rules(&format!("一つ目の決まり。\n{}\n別の決まり。", RULE.replace("」を Hub が", "」を\nHub が"))).unwrap();
        assert!(hub.chat_set(true, By::Agent).is_err() && hub.chat_set(false, By::Agent).is_err());
        assert!(!said(&hub, &pres, &line).is_ok(), "文を入れただけでは「切」のまま");
        // 入にする前の承認は、変わらない
        let money = key_of(&hub, "監査");
        hub.company_decide("alpha", &money, true).unwrap();
        let before = now_ms() - 1;
        let v = hub.chat_set(true, By::Human).unwrap();
        assert_eq!((&v["on"], &v["ready"], &v["rule"]), (&json!(true), &json!(true), &json!(RULE)));
        assert_eq!((ledger(&hub), approved(&hub, "監査"), hub.company_overview(false)["chatApprove"].clone()), (1, true, json!(true)));
        // 記録：時刻・入・組織のルールの指紋
        let rec = std::fs::read_to_string(file_of(&hub)).unwrap();
        let last: Value = serde_json::from_str(rec.lines().last().unwrap()).unwrap();
        assert_eq!((&last["on"], &last["t"], &last["rules"]), (&json!(true), &v["at"], &json!(crate::company::sha(&hub.store.data.lock().settings.org_rules))));
        assert!(hub.audit_tail(50).iter().any(|e| e["summary"].as_str().unwrap().contains("会話での承認を「入」にしました")));
        // 入にする前に打ち始めた行は、使わない
        let early = hub.chat_decide(&hub.session(&pres).unwrap(), &Line { text: line.clone(), bad: None, start: before });
        assert!(early.unwrap_err().to_string().contains("「入」にする前"));
        // 全体の停止のあいだは、効かない
        hub.company_set_global_stop(true, false);
        assert!(told(&hub, &pres, &line).contains("全体の停止中"));
        assert!(said(&hub, &pres, &line).is_err() && !approved(&hub, "新しい順"));
        assert_eq!(hub.company_overview(true)["chatApprove"], json!(false));
        hub.company_set_global_stop(false, false);
        said(&hub, &pres, &line).unwrap();
        // 切に戻す：取り消しの行も効かない。いまある承認は、変わらない
        hub.chat_set(false, By::Human).unwrap();
        assert!(said(&hub, &pres, &format!("{n} 取り消し")).is_err() && approved(&hub, "新しい順"));
        assert_eq!(std::fs::read_to_string(file_of(&hub)).unwrap().lines().filter(|l| !l.is_empty()).count(), 2);
        // 組織のルールから文が無くなったら、切に戻る
        hub.chat_set(true, By::Human).unwrap();
        hub.set_org_rules("一つ目の決まり。").unwrap();
        assert!(hub.chat_off().is_some() && !hub.store.data.lock().settings.chat_approve.on);
        let _ = std::fs::remove_dir_all(&d);
    }

    // 起動のとき：設定だけが「入」・記録だけが「入」・記録の最後が「切」・指紋や時刻が違う・文が無い なら「切」。画面に知らせる
    #[test]
    fn switch_survives_restart_only_when_the_record_agrees() {
        let (hub, d, _) = setup("chr");
        let dir = hub.store.dir().to_path_buf();
        let good = hub.store.data.lock().settings.chat_approve.clone();
        let rules = hub.store.data.lock().settings.org_rules.clone();
        let rec = std::fs::read_to_string(dir.join(RECORD)).unwrap();
        // 起動し直した形
        let boot = |c: &ChatApprove, rec: &str, rules: &str| {
            let (store, _) = crate::store::Store::open(d.join("boot").join(format!("{}", now_ms())).join("hub.json"), Some(d.join("work-default"))).unwrap();
            std::fs::create_dir_all(store.dir()).unwrap();
            let f = store.dir().join(RECORD);
            let _ = std::fs::remove_file(&f);
            if !rec.is_empty() {
                std::fs::write(&f, rec).unwrap();
            }
            store.data.lock().settings.chat_approve = c.clone();
            store.data.lock().settings.org_rules = rules.into();
            let (h, _rx) = Hub::new(store, Box::new(|_, _| {}));
            std::thread::sleep(std::time::Duration::from_millis(3));
            let on = h.chat_off().is_none();
            assert_eq!(h.store.data.lock().settings.chat_approve.on, on);
            let w = h.chat_warn.lock().clone();
            (on, w)
        };
        assert_eq!(boot(&good, &rec, &rules), (true, String::new()));
        assert_eq!(boot(&ChatApprove::default(), &rec, &rules), (false, String::new()), "記録だけが入");
        let off = format!("{rec}{}\n", chat_line_of(good.at + 1, false, &good.rules));
        let wrong = ChatApprove { at: good.at + 1, ..good.clone() };
        let print = ChatApprove { rules: "x".into(), ..good.clone() };
        for (c, r, why) in [(&good, "", "記録が無い"), (&good, "こわれた行\n", "読めない"), (&good, off.as_str(), "最後が切"), (&wrong, rec.as_str(), "時刻"), (&print, rec.as_str(), "指紋")] {
            let (on, w) = boot(c, r, &rules);
            assert!(!on && w.contains("記録と合わない"), "{why}：{w}");
        }
        let (on, w) = boot(&good, &rec, "別の決まり");
        assert!(!on && w.contains("文が無い"), "{w}");
        // 新しい版へ引き継いだときは、「切」から
        assert!(hub.store.data.lock().settings.chat_approve.on);
        crate::store::apply_first_run(&mut hub.store.data.lock(), 11, "V10");
        assert!(!hub.store.data.lock().settings.chat_approve.on);
        let _ = std::fs::remove_dir_all(&d);
    }

    // 社長の役の文は、いまの入・切にそろえる
    #[test]
    fn president_rules_follow_the_switch() {
        let (hub, d, [pres, ..]) = setup_off("cht");
        let text = || hub.identity_text(&hub.session(&pres).unwrap());
        let off = text();
        assert!(off.contains("「決-12 承認」は、承認ではない（会話での承認は、いまは「切」）") && !off.contains("と打っても決められる") && !off.contains(SLOT), "{off}");
        hub.set_org_rules(RULE).unwrap();
        hub.chat_set(true, By::Human).unwrap();
        let on = text();
        assert!(on.contains("と打っても決められる") && !on.contains("いまは「切」") && !on.contains(SLOT), "{on}");
        for t in [SLOT_ON, SLOT_OFF, RULE] {
            assert!(crate::guard::permission_words_in(t).is_empty(), "{t}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    // 会話での承認は、経営の承認の行だけ：組織の変更案・CLAUDE.md の変更案には効かない
    #[test]
    fn chat_approval_reaches_only_approval_rows() {
        let (hub, d, [pres, ..]) = setup("chu");
        no(&hub, "新しい順"); // 番号を付ける（打つ前に、画面で見ている）
        let r = hub.claude_md_propose("alpha", None, "# 案\n", "試す", By::Agent).unwrap();
        let md = r["id"].as_str().unwrap_or("").to_string();
        let op = hub.org_propose(Some(&pres), &json!({ "title": "事業A の目標", "reason": "試す", "items": [{ "type": "goals", "business": "alpha", "text": "# 目標\n- 試す" }] }));
        let props = || hub.org_proposals_ui();
        let (before, pend) = (props(), hub.claude_pending_list(None));
        assert!(op.is_ok() && hub.org_proposals_open() == 1, "{op:?}");
        assert_eq!(pend.as_array().unwrap().len(), 1);
        let last = hub.store.data.lock().decision_seq;
        let mut lines: Vec<String> = (1..=last + 3).map(|n| format!("決-{n} 承認")).collect();
        lines.extend([format!("決-{md} 承認"), "案-1 承認".into(), "1 承認".into(), "変更案 承認".into()]);
        for t in lines {
            hub.chat_line(&pres, &Line { text: t, bad: None, start: now_ms() });
        }
        assert!(approved(&hub, "新しい順"), "承認の行には効いている");
        assert_eq!(props(), before);
        assert_eq!(hub.claude_pending_list(None), pend);
        assert!(!d.join("work-alpha").join("CLAUDE.md").exists());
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
        hub.set_ready_for_test(&pres); // 入力を受けられる状態で打つ（Enter まで通す）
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
