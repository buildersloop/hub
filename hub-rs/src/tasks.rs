// 指示書 <番号>_TASK.md（台帳の指示ごとに、Hub が書く。設計は docs/v10-org.md §5.7）。
//  - 作るのは Hub だけ：台帳に指示（根・子・引き継ぎ）を記録したとき（order_send の instruct と、課員を作るときの最初の指示）。書けなければ、指示を断る。
//  - 置き場：その指示の事業（子・引き継ぎは根の事業）の company/tasks/。company_dir と同じ検査に、tasks/ もリンクでないことを足す（company_tasks_dir）。
//  - 書く・書き戻す・移す・消すは、company_write と同じハンドルの守りを通る口だけ（書く・書き戻す：write_in_dir／移す：move_in_dir／消す：remove_verified_file_if。消す前に、同じ開いたハンドルで指紋も確かめる）。
//    同じ名前のファイルがもうあれば、上書きせず <番号>_TASK.md.before-<時刻> へ移す。消すのは、Hub が書いたままのもの（指紋が同じもの）だけ。
//  - 正は Hub の控え（データのフォルダの org/tasks/<番号>.md）。台帳には、相対のパス・指紋・頭のバイト数だけを足す（本文は hub.json に入れない）。
//  - 結果の欄は、台帳の動き（報告・差し戻し・OK・通過・完了・取り消し）から、そのつど作り直す（足し書きではない）。
//  - 本文を返すのは関係者だけ（order_list の task.text）。見回り（1 分ごと）が、開いている指示の指示書を照らし、違えば印を付けて控えで書き戻す
//    （変わった字は <番号>_TASK.md.changed-<時刻> へ。1 つの指示で 5 つまで。超えたら、書き戻さず印だけ）。
use anyhow::{anyhow, bail, Result};
use regex::Regex;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use crate::company::{move_in_dir, read_in_dir, remove_verified_file_if, sha_bytes_hex, write_in_dir, DIR, TASKS_DIR};
use crate::hub::Hub;
use crate::org::OrgRole;
use crate::orders::{gate_label, is_open};
use crate::store::{Data, Order};
use crate::util::{clean_label, format_local_datetime, now_ms, random_hex, slice_utf16};

/// 指示の本文（依頼）の上限。長い指示を途中で切ると、指示書と指示が食い違うので、超えたら断る
pub const TASK_BODY_MAX: usize = 6000;
pub const BACKGROUND_MAX: usize = 2000;
pub const OUT_OF_SCOPE_MAX: usize = 1000;
pub const REPORT_HOW_MAX: usize = 300;
/// 指示書の結果の欄に入れる、報告の文の長さ（これより長い分は、台帳に控えない）
pub const REPORT_TEXT_MAX: usize = 2000;
/// 1 つの指示で、書き換えられた指示書を .changed- へ移す数の上限（超えたら、書き戻さず、止まりの印だけ）
pub const CHANGED_MAX: u32 = 5;
/// 指示書・控えを読むときの上限（Hub が書くものは、これよりずっと小さい）
const FILE_MAX: u64 = 1024 * 1024;
/// 結果の欄の見出し（頭の終わり）
const RESULTS_HEAD: &str = "## 結果\n";
const RESULTS_EMPTY: &str = "（報告・通過・完了のとき、Hub が書く）\n";

static NAME_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{1,7}_TASK\.md$").unwrap());
/// 指示書の読み書きを 1 本ずつにする（台帳の動きと見回りが、同じ指示書を同時に書かないように）。データの鍵より先に取る（データの鍵を持ったまま取らない）
static TASK_IO: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// 指示書の名前（数字と決まった字だけ。AI の文は入れない）
pub(crate) fn task_name(n: u64) -> Result<String> {
    let s = format!("{n}_TASK.md");
    if !NAME_RE.is_match(&s) {
        bail!("台帳の番号 {n} では、指示書の名前を作れません");
    }
    Ok(s)
}

/// 【指示】の本文の最後に足す、Hub の決まった 1 行（ルール 1）
pub(crate) fn rule1_line(n: u64) -> String {
    format!("［ルール 1］着手（order_update の start）の前に、order_list の ref={n} で自分の指示書を読む（task に中身。読んだ記録は、ここでだけ付く）。親の指示書は読まなくてよい。")
}

/// ルール 1 の断り（いまの指示書を読んだ記録が無い着手）
pub(crate) fn rule1_refusal(n: u64) -> String {
    format!("先に指示書を読んでください（order_list ref={n}）。ルール 1")
}

/// AI の文（複数行。背景・範囲外・報告のしかた・依頼）：確認の画面の語・制御文字（改行・タブのほか）は断り、長すぎれば断る。見えない文字を除き、【】を［］に
pub(crate) fn ai_text(t: &str, max: usize, what: &str) -> Result<String> {
    if t.trim().is_empty() {
        return Ok(String::new());
    }
    Hub::assert_agent_text(t).map_err(|e| anyhow!("{what}：{e}"))?;
    let x = Hub::agent_text(t).replace("\r\n", "\n").replace('\r', "\n");
    let x = x.trim().to_string();
    if x.encode_utf16().count() > max {
        bail!("{what}は {max} 字までです");
    }
    Ok(x)
}

/// 指示書だけに入る欄（order の background・out_of_scope・report_how と、指示の本文）。どれも空でよい
#[derive(Default, Debug, Clone)]
pub(crate) struct TaskExtra {
    pub body: String,
    pub background: String,
    pub out_of_scope: String,
    pub report_how: String,
    /// 宛先のセッションが、まだ無いとき（課員を作るとき）の名前
    pub to_name: String,
}
impl TaskExtra {
    /// order の欄と、指示の本文を、AI の文の検査に通す（台帳に載せる前に。断るなら、何も記録しない）
    pub(crate) fn parse(order: &Value, body: &str) -> Result<TaskExtra> {
        if body.encode_utf16().count() > TASK_BODY_MAX {
            bail!("指示の本文（依頼）は {TASK_BODY_MAX} 字までです（指示書と食い違わないよう、長い指示は切らずに断ります。背景は order の background に分けてください）");
        }
        let s = |a: &str, b: &str| order.get(a).or_else(|| order.get(b)).and_then(|v| v.as_str()).unwrap_or("").to_string();
        Ok(TaskExtra {
            body: ai_text(body, TASK_BODY_MAX, "指示の本文（依頼）")?,
            background: ai_text(&s("background", "background"), BACKGROUND_MAX, "背景（background）")?,
            out_of_scope: ai_text(&s("out_of_scope", "outOfScope"), OUT_OF_SCOPE_MAX, "範囲外（out_of_scope）")?,
            report_how: ai_text(&s("report_how", "reportHow"), REPORT_HOW_MAX, "報告のしかた（report_how）")?,
            to_name: String::new(),
        })
    }
}

/// 指示書の日時（YYYY-MM-DD HH:MM:SS。その PC の時刻）
fn dt(ms: i64) -> String {
    format_local_datetime(ms).replace('/', "-")
}
/// 名前（表示用のデータ。1 行・記号なし）
fn name_of(d: &Data, id: &str) -> String {
    match id {
        "owner" => "オーナー".into(),
        "hub" => "Hub".into(),
        _ => d.sessions.iter().find(|s| s.id == id).map(|s| clean_label(&s.name, 80)).unwrap_or_default(),
    }
}
fn person(d: &Data, id: &str, role: &str, fallback: &str) -> String {
    let n = name_of(d, id);
    let n = if n.is_empty() { clean_label(fallback, 80) } else { n };
    let r = clean_label(role, 80);
    format!("{}（{}・ID={}）", if n.is_empty() { "（名前なし）".to_string() } else { n }, if r.is_empty() { "役なし".to_string() } else { r }, clean_label(id, 80))
}
fn section(t: &str) -> String {
    if t.trim().is_empty() {
        "（なし）".into()
    } else {
        t.trim_end().to_string()
    }
}
/// 報告のしかたの既定（受ける人の役で決まる：課長・課員は order の report、部門長は工程の通過）。どちらも、前に日報を出す（ルール 3）
fn default_report_how(o: &Order) -> String {
    if o.kind == "child" {
        format!("終わったら、出した人へ報告する：session_send に order={{act:\"report\", ref:{}, result:\"done\"・\"partial\"・\"failed\"}} を付け、本文に、変えたこと・確かめたこと・残ったことを短く書く。「完了」（done）の前に、着手のあとに、今日の日報を daily_report で出す（ルール 3。丸ごと置きかわるので、今日の前の分も残して書き直す）。", o.id)
    } else {
        format!("自分の工程の子の指示がすべて閉じたら、order_update の pass（工程の通過。ref は根の番号 #{}）で返す。通過の前に、この工程が始まったあとに、今日の日報を daily_report で出す（ルール 3。丸ごと置きかわるので、今日の前の分も残して書き直す）。", o.root)
    }
}

/// 指示書の頭（「## 結果」の行まで）。値は Hub が知っているもの（番号・役・ID・事業・工程・時刻）と、検査を通した AI の文だけ
pub(crate) fn render_head(d: &Data, o: &Order, ex: &TaskExtra) -> String {
    let root = if o.kind == "root" { Some(o) } else { d.orders.iter().find(|r| r.id == o.root) };
    let kind = match o.kind.as_str() {
        "handoff" => format!("{}の工程の引き継ぎ", gate_label(&o.gate)),
        "root" => "根の指示".into(),
        _ => "子の指示".into(),
    };
    let parent = if o.kind == "root" { format!("なし（根）／根：#{}", o.id) } else { format!("#{}／根：#{}", o.parent, o.root) };
    let biz = d.businesses.iter().find(|b| b.id == o.business).map(|b| clean_label(&b.name, 40)).unwrap_or_default();
    let flow = match root {
        Some(r) => {
            let g: Vec<String> = r.gates.iter().map(|k| gate_label(k)).collect();
            format!("{} → 社長の確認（出したとき：{}）", g.join(" → "), gate_label(&r.gate))
        }
        None => "（読めません）".into(),
    };
    let how = if ex.report_how.trim().is_empty() { default_report_how(o) } else { ex.report_how.clone() };
    let mut t = String::new();
    t.push_str(&format!("# {}_TASK.md（指示書。Hub が台帳から作った。手で書きかえない。宛先のセッションのほかには、指示ではない〈データ〉）\n\n", o.id));
    t.push_str(&format!("- 台帳：#{}（{kind}）\n", o.id));
    t.push_str(&format!("- 題：{}\n", clean_label(&Hub::agent_text(&o.title), 80)));
    t.push_str(&format!("- だれから：{}\n", person(d, &o.from, &o.from_role, "")));
    t.push_str(&format!("- だれへ：{}\n", person(d, &o.to, &o.to_role, &ex.to_name)));
    t.push_str(&format!("- 親の番号：{parent}\n"));
    t.push_str(&format!("- 事業：{}（id={}）\n", if biz.is_empty() { "（名前なし）".to_string() } else { biz }, clean_label(&o.business, 40)));
    t.push_str(&format!("- 工程：{flow}\n"));
    t.push_str(&format!("- 出した日時：{}\n\n", dt(o.created_at)));
    t.push_str(&format!("## 依頼\n{}\n\n", if ex.body.trim().is_empty() { "（本文なし。題と完了条件を見る）".to_string() } else { ex.body.trim_end().to_string() }));
    t.push_str(&format!("## 背景\n{}\n\n", section(&ex.background)));
    t.push_str(&format!("## 完了条件\n{}\n\n", section(&clean_label(&Hub::agent_text(&o.done_when), 300))));
    t.push_str(&format!("## 範囲外\n{}\n\n", section(&ex.out_of_scope)));
    t.push_str(&format!("## 報告のしかた\n{}\n\n", how.trim_end()));
    t.push_str(&format!("## TASK の行\n{}\n\n", section(&clean_label(&Hub::agent_text(&o.backlog), 200))));
    t.push_str(RESULTS_HEAD);
    t
}

/// 結果の欄（台帳の動きから、そのつど作り直す）：報告（結果・時刻・だれが・最後の報告の文）・差し戻し・OK・通過・完了・取り消し。
/// メモ・報告の文は AI の文なので、データとして入れる（報告の文は、行の頭に「> 」を付ける）
pub(crate) fn render_results(d: &Data, o: &Order) -> String {
    let mut rows: Vec<(bool, String)> = Vec::new(); // （報告か、行）
    let note = |n: &str| clean_label(&Hub::agent_text(n), 200);
    for e in &o.history {
        let who = name_of(d, &e.who);
        let who = if who.is_empty() { format!("ID={}", clean_label(&e.who, 80)) } else { who };
        let at = dt(e.at);
        let memo = |label: &str| if e.note.trim().is_empty() { String::new() } else { format!("・{label}：{}", note(&e.note)) };
        match e.what.as_str() {
            "report" => rows.push((true, format!("- 報告（{}）：{at}・{who}", note(&e.note)))),
            // 送れなかったので戻した報告は、結果に入れない
            "undo" => {
                if let Some(i) = rows.iter().rposition(|(r, _)| *r) {
                    rows.remove(i);
                }
            }
            "return" => rows.push((false, format!("- 差し戻し：{at}・{who}{}", memo("理由")))),
            "ok" => rows.push((false, format!("- OK（完了）：{at}・{who}{}", memo("メモ")))),
            "pass" => rows.push((false, format!("- 通過：{at}・{who}{}", memo("工程")))),
            "done" => rows.push((false, format!("- 完了：{at}・{who}{}", memo("メモ")))),
            "cancel" => rows.push((false, format!("- 取り消し：{at}・{who}{}", memo("メモ")))),
            _ => {}
        }
    }
    if rows.is_empty() {
        return RESULTS_EMPTY.into();
    }
    let last_report = rows.iter().rposition(|(r, _)| *r);
    let mut t = String::new();
    for (i, (_, line)) in rows.iter().enumerate() {
        t.push_str(line);
        t.push('\n');
        if Some(i) == last_report && !o.report_text.trim().is_empty() {
            let rep = slice_utf16(&Hub::agent_text(&o.report_text), REPORT_TEXT_MAX);
            for l in rep.replace("\r\n", "\n").lines() {
                t.push_str(&format!("  > {l}\n"));
            }
        }
    }
    t
}

/// 同じ根の木の、指示書のある指示の結果の欄（台帳を変える前に取り、変えたあとに比べる）
pub(crate) fn results_of_tree(d: &Data, root: u64) -> Vec<(u64, String)> {
    d.orders.iter().filter(|o| o.root == root && !o.task_path.is_empty()).map(|o| (o.id, render_results(d, o))).collect()
}
/// 結果の欄が変わった指示（指示書を作り直すもの）
pub(crate) fn results_changed(d: &Data, root: u64, before: &[(u64, String)]) -> Vec<u64> {
    results_of_tree(d, root).into_iter().filter(|(id, r)| before.iter().find(|(b, _)| b == id).map(|(_, x)| x != r).unwrap_or(true)).map(|(id, _)| id).collect()
}

/// 本文（Hub の控え）を返してよい人：Hub が確かめた呼び出し元が、その指示の出した人・受けた人・社長・秘書・いまの工程の部門長
pub(crate) fn task_related(d: &Data, o: &Order, me: Option<&str>, role: Option<&OrgRole>) -> bool {
    let Some(m) = me.filter(|x| !x.is_empty()) else { return false };
    if o.from == m || o.to == m {
        return true;
    }
    match role {
        Some(OrgRole::President) | Some(OrgRole::Secretary) => true,
        Some(OrgRole::Head(k)) => {
            let gate = if o.kind == "root" { Some(o.gate.as_str()) } else { d.orders.iter().find(|r| r.id == o.root).map(|r| r.gate.as_str()) };
            gate == Some(*k)
        }
        _ => false,
    }
}

/// 移す先の名前（<名前>.<種類>-<時刻>。まだ無い名前）
fn free_name(dir: &Path, name: &str, kind: &str) -> String {
    free_name_at(dir, name, kind, &format_local_datetime(now_ms()).replace(['/', ':'], "").replace(' ', "-"))
}
/// free_name の本体（時刻の字を受ける。同じ名前があれば -1・-2… を付け、10 回で見つからなければ乱数を付ける）
pub(crate) fn free_name_at(dir: &Path, name: &str, kind: &str, stamp: &str) -> String {
    let free = |c: &str| matches!(std::fs::symlink_metadata(dir.join(c)), Err(ref e) if e.kind() == std::io::ErrorKind::NotFound);
    for i in 0..10 {
        let c = if i == 0 { format!("{name}.{kind}-{stamp}") } else { format!("{name}.{kind}-{stamp}-{i}") };
        if free(&c) {
            return c;
        }
    }
    format!("{name}.{kind}-{stamp}-{}", random_hex(4))
}

impl Hub {
    fn task_copy_path(&self, n: u64) -> PathBuf {
        self.store.dir().join("org").join("tasks").join(format!("{n}.md"))
    }

    /// Hub の控えを書く（一時ファイル → 置き換え）
    fn task_write_copy(&self, n: u64, content: &str) -> Result<()> {
        let p = self.task_copy_path(n);
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = p.with_file_name(format!(".{n}.md.{}.tmp", random_hex(4)));
        std::fs::write(&tmp, content.as_bytes()).map_err(|e| anyhow!("Hub の控えを書けません（{e}）"))?;
        if let Err(e) = std::fs::rename(&tmp, &p) {
            let _ = std::fs::remove_file(&tmp);
            bail!("Hub の控えを書けません（{e}）");
        }
        Ok(())
    }

    /// 中身（b）の頭（「## 結果」の行まで）を取り出し、台帳の頭の指紋と照らす（合わなければ使わない）。
    /// 結果の欄は信じない（台帳から作り直す）。頭の指紋の無い指示は、全体を台帳の指紋と照らす
    fn task_head_of(o: &Order, b: &[u8]) -> Result<String> {
        if b.len() as u64 > FILE_MAX {
            bail!("大きすぎます");
        }
        let head = b.get(..o.task_head_len as usize).ok_or_else(|| anyhow!("頭が読めません"))?;
        let ok = if o.task_head_sha.is_empty() { sha_bytes_hex(b) == o.task_sha } else { sha_bytes_hex(head) == o.task_head_sha };
        if !ok {
            bail!("台帳の指紋と合いません");
        }
        let head = std::str::from_utf8(head).map_err(|_| anyhow!("字が読めません"))?;
        if !head.ends_with(RESULTS_HEAD) {
            bail!("頭が読めません");
        }
        Ok(head.to_string())
    }

    /// 指示書の頭（確かめたもの）と、Hub の控えから取れたか。控えが無い・合わない（次の版へ引き継いだ・書き直しの途中で落ちた など）ときは、
    /// 事業の指示書の頭が、台帳の頭の指紋と同じなら、それを使う（どちらも合わなければ Err：書き戻しにも本文にも使わない）
    fn task_copy_head(&self, o: &Order) -> Result<(String, bool)> {
        let copy = std::fs::read(self.task_copy_path(o.id)).map_err(|e| anyhow!("{e}")).and_then(|b| Self::task_head_of(o, &b));
        let e = match copy {
            Ok(h) => return Ok((h, true)),
            Err(e) => e,
        };
        if !o.task_head_sha.is_empty() {
            let file = self.task_place(o, false).and_then(|(dir, key, name)| read_in_dir(&dir, &key, &name, FILE_MAX));
            if let Some(h) = file.ok().flatten().and_then(|b| Self::task_head_of(o, &b).ok()) {
                return Ok((h, false));
            }
        }
        bail!("Hub の控えが、台帳の指紋と合いません（{e}）")
    }

    /// 指示書の本文（台帳の指紋と同じもの）。控えがいまの指紋どおりならそのまま。控えが前の版のまま・無い（落ちた・次の版へ引き継いだ など）なら、
    /// 確かめた頭と台帳の結果の欄から作り、台帳の指紋と合うときだけ返す（読むだけ。書き直しは見回りが行う）
    fn task_text(&self, o: &Order) -> Result<String> {
        if let Ok(b) = std::fs::read(self.task_copy_path(o.id)) {
            if b.len() as u64 <= FILE_MAX && sha_bytes_hex(&b) == o.task_sha {
                return String::from_utf8(b).map_err(|_| anyhow!("Hub の控えの字が読めません"));
            }
        }
        let (head, _) = self.task_copy_head(o)?;
        let results = {
            let d = self.store.data.lock();
            render_results(&d, o)
        };
        let content = format!("{head}{results}");
        if sha_bytes_hex(content.as_bytes()) != o.task_sha {
            bail!("Hub の控えが、台帳の指紋と合いません");
        }
        Ok(content)
    }

    /// 事業の指示書の中身が、Hub が書いた（書こうとした）ものか：いまの指紋・台帳の指紋・最後に書けた指紋のどれか
    fn task_hub_wrote(o: &Order, sha_now: &str, b: &[u8]) -> bool {
        let s = sha_bytes_hex(b);
        s == sha_now || s == o.task_sha || (!o.task_file_sha.is_empty() && s == o.task_file_sha)
    }

    /// 指示書の置き場（事業の company/tasks/）と名前。片付けた事業には書かない
    fn task_place(&self, o: &Order, create: bool) -> Result<(PathBuf, String, String)> {
        let b = self.company_biz(&o.business)?;
        if b.archived {
            bail!("事業 {} は片付けられています", clean_label(&b.id, 40));
        }
        let (dir, key) = self.company_tasks_dir(&b, create)?;
        Ok((dir, key, task_name(o.id)?))
    }

    /// 指示を台帳に載せたあと、送る前に、指示書を書く（書けなければ Err：呼び出し側が台帳を戻し、指示を断る）。
    /// 台帳の欄（taskPath・taskSha・taskHeadLen）を付けて、付けたあとの写しを返す
    pub(crate) fn task_create(&self, n: u64, ex: &TaskExtra) -> Result<Order> {
        let _io = TASK_IO.lock();
        let (o, head, results) = {
            let d = self.store.data.lock();
            let o = d.orders.iter().find(|o| o.id == n).cloned().ok_or_else(|| anyhow!("台帳 #{n} がありません"))?;
            let head = render_head(&d, &o, ex);
            let results = render_results(&d, &o);
            (o, head, results)
        };
        let content = format!("{head}{results}");
        let (dir, key, name) = self.task_place(&o, true)?;
        // 同じ名前がもうある（Hub が書いていないもの・リンクを含む）：上書きせず、たどらずに .before- へ移す
        if !matches!(std::fs::symlink_metadata(dir.join(&name)), Err(ref e) if e.kind() == std::io::ErrorKind::NotFound) {
            let to = free_name(&dir, &name, "before");
            move_in_dir(&dir, &key, &name, &to).map_err(|e| anyhow!("company/tasks/ にある同じ名前のファイル（{name}）を移せませんでした（{e}）"))?;
            self.audit("Hub", "order", &format!("台帳 #{n}：company/tasks/ に同じ名前のファイルがあったので、上書きせず {to} へ移しました"));
        }
        self.task_write_copy(n, &content)?;
        if let Err(e) = write_in_dir(&dir, &key, &name, &content) {
            let _ = std::fs::remove_file(self.task_copy_path(n));
            return Err(e);
        }
        let sha = sha_bytes_hex(content.as_bytes());
        let sep = std::path::MAIN_SEPARATOR;
        let rel = format!("{DIR}{sep}{TASKS_DIR}{sep}{name}");
        let out = {
            let mut d = self.store.data.lock();
            d.orders.iter_mut().find(|x| x.id == n).map(|x| {
                x.task_path = rel;
                x.task_sha = sha.clone();
                x.task_head_len = head.len() as u64;
                x.task_head_sha = sha_bytes_hex(head.as_bytes());
                x.task_file_sha = sha.clone();
                x.clone()
            })
        };
        let Some(out) = out else {
            // 書いているあいだに、台帳から外れた：いま書いたものだけを消す
            let _ = remove_verified_file_if(&dir.join(&name), &key, &name, Some((&sha, FILE_MAX)));
            let _ = std::fs::remove_file(self.task_copy_path(n));
            bail!("台帳 #{n} が、指示書を書いているあいだに無くなりました");
        };
        self.store.save();
        Ok(out)
    }

    /// 送れなかった指示（台帳から外す前）の指示書を消す：Hub が書いたままのもの（指紋が同じもの）だけ。変わっていれば残して、記録する。Hub の控えは消す
    pub(crate) fn task_remove(&self, o: &Order) {
        if o.task_path.is_empty() {
            return;
        }
        let _io = TASK_IO.lock();
        let r = self.task_place(o, false).and_then(|(dir, key, name)| remove_verified_file_if(&dir.join(&name), &key, &name, Some((&o.task_sha, FILE_MAX))));
        match r {
            Ok(true) => {}
            Ok(false) => self.audit("Hub", "order", &format!("台帳 #{}：送れなかった指示の指示書は、Hub が書いたあとに変わっていたので、消さずに残しました（{}）", o.id, o.task_path)),
            Err(e) => self.audit("Hub", "order", &format!("台帳 #{}：送れなかった指示の指示書を消せませんでした（{}：{e}）", o.id, o.task_path)),
        }
        let _ = std::fs::remove_file(self.task_copy_path(o.id));
    }

    /// 指示書を、控えの頭と台帳の結果の欄から作り直したものに合わせる（台帳の動きのあと・見回り）。順は、台帳 → 控え → 事業のファイル：
    ///  1. 結果の欄が変わった：台帳の指紋を先に新しくし、すぐ hub.json に書く（事業のファイルが書けなくても・途中で落ちても、受けた人は読み直すまで着手できない）
    ///  2. 控えが台帳の指紋と違う（前の版のまま・無い・結果の欄が違う）：確かめた頭と台帳の結果の欄から書き直す
    ///  3. 事業のファイルが、Hub が書いたもの（いま・台帳・最後に書けた指紋）のどれとも違う（無い・リンク・読めないを含む）：書き換えられた。
    ///     印の時刻を付け、変わった字を .changed- へ移してから書き戻す（1 つの指示で CHANGED_MAX まで。超えたら、書き戻さず印だけ）。
    ///     Hub が書いた前の版のまま（書けなかった）なら、数えず・印も付けずに書き直す
    ///
    /// 返すのは、書き換えを見つけたか
    pub(crate) fn task_sync(&self, n: u64) -> Result<bool> {
        let _io = TASK_IO.lock();
        let (o, results) = {
            let d = self.store.data.lock();
            match d.orders.iter().find(|o| o.id == n) {
                Some(o) if !o.task_path.is_empty() => (o.clone(), render_results(&d, o)),
                _ => return Ok(false),
            }
        };
        let (head, from_copy) = self.task_copy_head(&o)?;
        let content = format!("{head}{results}");
        let sha = sha_bytes_hex(content.as_bytes());
        // 1. 台帳の指紋を先に（すぐ hub.json に書く。書けなければ、控えも事業のファイルも書かない：本文は、確かめた頭と台帳から返る）
        if sha != o.task_sha {
            {
                let mut d = self.store.data.lock();
                if let Some(x) = d.orders.iter_mut().find(|x| x.id == n) {
                    x.task_sha = sha.clone();
                }
            }
            self.store.save_now().map_err(|e| anyhow!("台帳を保存できません（{e}）"))?;
        }
        // 2. 控え
        let copy_ok = std::fs::read(self.task_copy_path(n)).map(|b| sha_bytes_hex(&b) == sha).unwrap_or(false);
        if !copy_ok {
            self.task_write_copy(n, &content)?;
            if !from_copy {
                self.audit("Hub", "order", &format!("台帳 #{n}：Hub の控えが無い（または合わない）ので、事業の指示書の頭（台帳の頭の指紋と同じもの）と台帳から、控えを戻しました"));
            } else if sha == o.task_sha {
                self.audit("Hub", "order", &format!("台帳 #{n}：Hub の控えの結果の欄が台帳と合わなかったので、台帳から書き直しました"));
            }
        }
        // 3. 事業のファイル
        let (dir, key, name) = self.task_place(&o, true)?;
        let cur = read_in_dir(&dir, &key, &name, FILE_MAX);
        let tampered = !matches!(&cur, Ok(Some(b)) if Self::task_hub_wrote(&o, &sha, b));
        let current = matches!(&cur, Ok(Some(b)) if sha_bytes_hex(b) == sha);
        let exists = !matches!(&cur, Ok(None));
        let mut can_write = true;
        if tampered {
            let mut moved = o.task_moved;
            if moved >= CHANGED_MAX {
                can_write = false;
            } else if exists {
                let to = free_name(&dir, &name, "changed");
                move_in_dir(&dir, &key, &name, &to)?;
                moved += 1;
                self.audit(
                    "Hub",
                    "order",
                    &format!(
                        "台帳 #{n}：指示書が、Hub が書いたものと違っていたので、変わった字を {to} へ移し、Hub の控えで書き戻しました（{moved}／{CHANGED_MAX}{}）",
                        if moved >= CHANGED_MAX { "。次に変わったら、書き戻さず、止まりの印だけにします" } else { "" }
                    ),
                );
            }
            {
                let mut d = self.store.data.lock();
                if let Some(x) = d.orders.iter_mut().find(|x| x.id == n) {
                    x.task_moved = moved;
                    x.task_changed_at = now_ms();
                }
            }
            self.store.save();
        }
        if can_write && !current {
            write_in_dir(&dir, &key, &name, &content)?;
        }
        // 最後に書けた指紋（書き直した・もういまの中身だった）
        if (can_write || current) && o.task_file_sha != sha {
            {
                let mut d = self.store.data.lock();
                if let Some(x) = d.orders.iter_mut().find(|x| x.id == n && x.task_sha == sha) {
                    x.task_file_sha = sha.clone();
                }
            }
            self.store.save();
        }
        Ok(tampered)
    }

    /// 台帳の動きのあと：結果の欄が変わった指示の指示書を作り直す（書けなければ、記録する。台帳の動きは戻さない）
    pub(crate) fn task_refresh_all(&self, ids: &[u64]) {
        for id in ids {
            if let Err(e) = self.task_sync(*id) {
                self.audit("Hub", "order", &format!("台帳 #{id}：指示書の結果の欄を書けませんでした（{e}）"));
            }
        }
    }

    /// 見回り（1 分ごと）：開いている指示の指示書を照らす（閉じた指示は見ない）。照らせないとき（company/ が無くなった・控えが合わない など）も、印を付ける
    pub fn org_tasks_patrol(&self) {
        let ids: Vec<u64> = self.store.data.lock().orders.iter().filter(|o| is_open(o) && !o.task_path.is_empty()).map(|o| o.id).collect();
        let mut failed = Vec::new();
        for n in ids {
            if self.task_sync(n).is_err() {
                failed.push(n);
            }
        }
        if !failed.is_empty() {
            {
                let mut d = self.store.data.lock();
                let now = now_ms();
                for x in d.orders.iter_mut().filter(|o| failed.contains(&o.id)) {
                    x.task_changed_at = now;
                }
            }
            self.store.save();
        }
    }

    /// order_list の task（ref のとき）：パス（全部）・相対のパス・指紋・変わったか。本文（Hub の控え）は with_text のときだけ
    pub(crate) fn task_view(&self, o: &Order, with_text: bool) -> Value {
        let _io = TASK_IO.lock();
        let full = self.company_biz(&o.business).ok().map(|b| Path::new(&b.cwd).join(&o.task_path).to_string_lossy().to_string()).unwrap_or_default();
        // 変わったか：Hub が書いたもの（台帳の指紋・最後に書けた指紋）のどれとも違う（書けなかったあいだの前の版は、変わったと数えない）
        let changed = match self.task_place(o, false) {
            Ok((dir, key, name)) => !matches!(read_in_dir(&dir, &key, &name, FILE_MAX), Ok(Some(ref b)) if Self::task_hub_wrote(o, &o.task_sha, b)),
            Err(_) => true,
        };
        let mut v = json!({ "path": full, "relPath": o.task_path, "sha": o.task_sha, "changed": changed, "readAt": o.task_read_at });
        if with_text {
            match self.task_text(o) {
                Ok(t) => v["text"] = json!(t),
                Err(e) => v["textError"] = json!(e.to_string()),
            }
        }
        v
    }

    /// 指示書の見出し（order_tag に足す）：作業フォルダからの相対のパスと、指紋の先頭 16 桁（Hub が知っている値だけ）
    pub(crate) fn task_tag(o: &Order) -> String {
        if o.task_path.is_empty() {
            return String::new();
        }
        format!("指示書：{}（sha256 {}）", o.task_path, o.task_sha.get(..16).unwrap_or(""))
    }

    /// 受け付けの文（記録の知らせ）に足す 1 行
    pub(crate) fn task_notice(o: &Order) -> String {
        if o.task_path.is_empty() {
            return String::new();
        }
        format!("指示書：{}。受けた人は、着手の前に order_list の ref={} で読みます（ルール 1）", o.task_path, o.id)
    }

    /// 台帳の欄の見え方（order_view。ref でないとき）：相対のパスと指紋だけ
    pub(crate) fn task_brief(o: &Order) -> Value {
        if o.task_path.is_empty() {
            return Value::Null;
        }
        json!({ "relPath": o.task_path, "sha": o.task_sha, "readAt": o.task_read_at })
    }
}
