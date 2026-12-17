// アプリ内ブラウザ。事業ごとにログインを分ける（WebView2 のプロファイル）。エージェントが MCP から操作できる。JS 版（browser.js）と同じ決まり：
//  - 開けるのは http／https だけ（ページの中の移動も同じ）
//  - ページからの権限の要求（カメラ・マイク・位置情報・通知など）は、すべて断る（不変条件 14）
//  - 「〜でログイン」のポップアップ（大きさ・位置の指定つき）は、WebView2 の本物の子ウィンドウで開く（同じプロファイル。window.opener で結果を返せる）。
//    ふつうのリンク（target=_blank）は、タブで開く
//  - 入力・撮影は、開発者ツールのプロトコル（CDP）で行う（画面が描画されていなくても動く）
//  - ブラウザのページは、Hub の画面とは別の webview で、Hub の操作の入口（hub_invoke）は入っていない（ページから Hub を操作できない）
// WebView2 は、画面の糸（メインの糸）でしか触れないので、操作は run_on_main_thread で画面の糸に渡し、結果を待つ。
use anyhow::{anyhow, bail, Result};
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{mpsc, Arc, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Manager};
use wry::{NewWindowResponse, PageLoadEvent, PermissionResponse, Rect, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

use crate::guard::is_allowed_url;

/// ページの要素を、番号つきで一覧にする（クリック・入力は、この番号で指定する）。JS 版と同じ
const SNAP: &str = r#"(() => {
  const vis = (el) => { const r = el.getBoundingClientRect(); const s = getComputedStyle(el); return r.width > 0 && r.height > 0 && s.visibility !== 'hidden' && s.display !== 'none'; };
  document.querySelectorAll('[data-hubref]').forEach((e) => e.removeAttribute('data-hubref'));
  const sel = 'a[href],button,input,select,textarea,summary,[role=button],[role=link],[role=tab],[role=menuitem],[role=checkbox],[role=textbox],[contenteditable=true],[onclick]';
  let n = 0; const items = [];
  for (const el of document.querySelectorAll(sel)) {
    if (!vis(el)) continue;
    n++; el.setAttribute('data-hubref', n);
    const label = (el.getAttribute('aria-label') || el.innerText || el.value || el.placeholder || el.title || el.alt || '').trim().replace(/\s+/g, ' ').slice(0, 80);
    items.push('[' + n + '] ' + el.tagName.toLowerCase() + (el.type ? '(' + el.type + ')' : '') + (el.href ? ' -> ' + String(el.href).slice(0, 100) : '') + ' "' + label + '"');
    if (n >= 250) break;
  }
  return { url: location.href, title: document.title, text: (document.body ? document.body.innerText : '').slice(0, 6000), items };
})()"#;

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TabInfo {
    pub id: String,
    pub business_id: String,
    pub title: String,
    pub url: String,
    pub active: bool,
    pub loading: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
}

struct Tab {
    id: String,
    view: WebView,
}

/// タブの数の上限（ページが窓を開き続けても、タブが増え続けないように。人の「＋」も同じ）
pub const MAX_TABS: usize = 30;
fn tab_room(open: usize) -> Result<()> {
    if open >= MAX_TABS {
        bail!("タブは {MAX_TABS} までです。使わないタブを閉じてから開いてください");
    }
    Ok(())
}

/// MCP の道具が使うタブを選ぶ（WebView なしで試せる形）。使えるのは、business（Hub が確かめた呼び出し元の事業）のタブだけ。
///  - want（tab の指定）があれば、その事業のタブのときだけ（ほかの事業のタブ・無いタブは、同じ文で断る）
///  - 省いたら、選んでいるタブがその事業のものならそれ、違えば、その事業でいちばん新しく開いたタブ
pub fn pick_tab(tabs: &[TabInfo], business: &str, want: Option<&str>) -> Result<String> {
    if let Some(w) = want.filter(|x| !x.is_empty()) {
        return tabs
            .iter()
            .find(|t| t.id == w && t.business_id == business)
            .map(|t| t.id.clone())
            .ok_or_else(|| anyhow!("そのタブはありません（使えるのは、この事業のタブだけ。browser_tabs で確かめる）"));
    }
    if let Some(t) = tabs.iter().find(|t| t.active && t.business_id == business) {
        return Ok(t.id.clone());
    }
    tabs.iter()
        .rev()
        .find(|t| t.business_id == business)
        .map(|t| t.id.clone())
        .ok_or_else(|| anyhow!("この事業のタブが開いていません（browser_open で開く）"))
}

/// 長い文字列の、後ろを残す（頭を「…」にする）
fn tail_of(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.to_string();
    }
    format!("…{}", s.chars().skip(n - max).collect::<String>())
}
/// 登録した名前（公開の接尾辞の一覧〔部品 psl〕の接尾辞と、その 1 つ前まで。login.example.co.jp → example.co.jp）。一覧の接尾辞そのものは、そのまま
fn site_name(host: &str) -> &str {
    psl::domain_str(host).unwrap_or(host)
}
/// http／https のページの「登録した名前＋ポート」と、ホスト名（登録した名前と同じ・IP のときは無し）。blob: のページは、それを作ったサイト。ほかは None
fn site_of(url: &str) -> Option<(String, Option<String>)> {
    let mut u = url::Url::parse(url).ok()?;
    if u.scheme() == "blob" {
        u = url::Url::parse(&u.origin().ascii_serialization()).ok()?; // 出どころの無いもの（null）は、ここで None
    }
    if !matches!(u.scheme(), "http" | "https") {
        return None;
    }
    let port = u.port().map(|p| format!(":{p}")).unwrap_or_default();
    Some(match u.host()? {
        // url の決まりで、小文字・xn-- の形になっている（見た目の似た文字で、別のサイトに見せかけられないように、戻さない）
        url::Host::Domain(d) => {
            let d = d.trim_end_matches('.');
            let site = site_name(d);
            (format!("{site}{port}"), (site != d).then(|| d.to_string()))
        }
        ip => (format!("{ip}{port}"), None),
    })
}
/// ログインのポップアップの窓の題。url：その窓に、いま出ているページ（移り終わったものだけ。Source）。
/// 題の欄は、長いと後ろから切られるので、登録した名前を前に（切らずに）出し、ホスト名は後ろを残す。ページの題（document.title）は使わない（ページが好きに書けるため）
/// 空のページ（about:blank・まだ何も出ていないとき）には、サイトの名前を出さない（中身は、開いたタブの中のほかのサイトの枠も書けるため、開いた元の名前も出さない）
fn popup_title(url: &str) -> String {
    match site_of(url) {
        Some((site, None)) => format!("ログイン － {site}"),
        Some((site, Some(host))) => format!("ログイン － {site}（{}）", tail_of(&host, 60)),
        None if url.is_empty() || url == "about:blank" => "ログイン － 空のページ（出どころは分かりません）".into(),
        None => "ログイン － 出どころの分からないページ".into(),
    }
}

thread_local! {
    /// 画面の糸だけが触る：タブの webview と、プロファイルの文脈
    static TABS: RefCell<Vec<Tab>> = const { RefCell::new(Vec::new()) };
    static CONTEXTS: RefCell<HashMap<String, WebContext>> = RefCell::new(HashMap::new());
    /// ログインのポップアップ（Hub が作った子ウィンドウ）：窓のハンドル → webview
    static POPUPS: RefCell<HashMap<isize, WebView>> = RefCell::new(HashMap::new());
    /// 作成中のポップアップの数（上限の判定に含める）
    static POPUPS_BUILDING: Cell<usize> = const { Cell::new(0) };
}

// ---- ログインのポップアップ（大きさ・位置つきの window.open）
// WebView2 に任せて子ウィンドウを作らせると、タブに付けた守り（移動は http／https だけ・権限は断る・新しい窓の扱い）が付かない。
// そこで、Hub が窓（Windows の窓）を作り、開いたページと同じ環境・同じプロファイルの webview を置いて、同じ守りを付けて渡す
// （NewWindowResponse::Create。window.opener は保たれるので、ログインの結果は元のページへ返る）。
#[cfg(windows)]
mod popup_window {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, IsWindow, PostMessageW, RegisterClassW, SetWindowTextW, CW_USEDEFAULT, WM_CLOSE, WM_DESTROY, WM_SIZE, WNDCLASSW,
        WS_OVERLAPPEDWINDOW, WS_VISIBLE,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }
    const CLASS: &str = "BuildersLoopHubPopup";

    unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            WM_SIZE => {
                let (w, h) = client_size(hwnd);
                super::POPUPS.with(|p| {
                    if let Ok(p) = p.try_borrow() {
                        if let Some(v) = p.get(&(hwnd as isize)) {
                            let _ = v.set_bounds(wry::Rect { position: dpi::PhysicalPosition::new(0, 0).into(), size: dpi::PhysicalSize::new(w, h).into() });
                        }
                    }
                });
                0
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                // webview は、窓が消えたあとで手放す（この中で手放すと、WebView2 の後始末と重なるため）
                let key = hwnd as isize;
                std::thread::spawn(move || {
                    if let Some(app) = crate::APP.get() {
                        let _ = app.run_on_main_thread(move || {
                            let v = super::POPUPS.with(|p| p.borrow_mut().remove(&key));
                            drop(v);
                        });
                    }
                });
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
    pub fn client_size(hwnd: HWND) -> (u32, u32) {
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        unsafe {
            GetClientRect(hwnd, &mut r);
        }
        ((r.right - r.left).max(1) as u32, (r.bottom - r.top).max(1) as u32)
    }
    /// 窓を作る（owner：Hub の窓。visible：試験のときは出さない）
    pub fn create(owner: isize, title: &str, w: i32, h: i32, visible: bool) -> Option<HWND> {
        unsafe {
            let hinst = GetModuleHandleW(std::ptr::null());
            let class = wide(CLASS);
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(proc_),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: std::ptr::null_mut(),
                hCursor: std::ptr::null_mut(),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class.as_ptr(),
            };
            RegisterClassW(&wc); // 2 回目からは失敗するが、登録済みなのでよい
            let style = WS_OVERLAPPEDWINDOW | if visible { WS_VISIBLE } else { 0 };
            let title = wide(title);
            let hwnd = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), style, CW_USEDEFAULT, CW_USEDEFAULT, w, h, owner as HWND, std::ptr::null_mut(), hinst, std::ptr::null());
            if hwnd.is_null() {
                None
            } else {
                Some(hwnd)
            }
        }
    }
    pub fn set_title(hwnd: isize, title: &str) {
        let t = wide(title);
        unsafe {
            SetWindowTextW(hwnd as HWND, t.as_ptr());
        }
    }
    pub fn is_alive(hwnd: HWND) -> bool {
        unsafe { IsWindow(hwnd) != 0 }
    }
    pub fn close(hwnd: isize) {
        unsafe {
            PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0);
        }
    }
}

/// その webview に、いま出ているページの URL（移っている途中のもの・断ったものは入らない）
#[cfg(windows)]
fn source_of(core: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2) -> String {
    let mut p = windows_core::PWSTR::null();
    unsafe {
        match core.Source(&mut p) {
            Ok(()) => webview2_com::take_pwstr(p),
            Err(_) => String::new(),
        }
    }
}

/// タブとポップアップに共通の守り（wry の外の、WebView2 の知らせ）：
///  - 外部のアプリを開く（mailto: 以外のアプリの呼び出し・iframe の中のものも）→ 断る
///  - 画面の共有（getDisplayMedia）を始める → 断る（権限の要求とは別の知らせで来るため）
/// 古い WebView2 で、その知らせが無いときは、付けない（WebView2 の既定の確認が出る）。両方を付けられたら true
#[cfg(windows)]
fn harden(core: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2) -> bool {
    use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2_18, ICoreWebView2_27};
    use windows_core::Interface;
    let mut all = true;
    unsafe {
        let mut token = 0i64;
        if let Ok(w) = core.cast::<ICoreWebView2_18>() {
            let _ = w.add_LaunchingExternalUriScheme(
                &webview2_com::LaunchingExternalUriSchemeEventHandler::create(Box::new(|_, args| {
                    if let Some(a) = args {
                        let _ = a.SetCancel(true);
                    }
                    Ok(())
                })),
                &mut token,
            );
        } else {
            all = false;
        }
        if let Ok(w) = core.cast::<ICoreWebView2_27>() {
            let _ = w.add_ScreenCaptureStarting(
                &webview2_com::ScreenCaptureStartingEventHandler::create(Box::new(|_, args| {
                    if let Some(a) = args {
                        let _ = a.SetCancel(true);
                    }
                    Ok(())
                })),
                &mut token,
            );
        } else {
            all = false;
        }
    }
    all
}

/// harden を付けられなかったことを、画面に 1 回だけ知らせる（黙って弱い守りで動かさない）
static HARDEN_WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn warn_not_hardened(emit: &Emit) {
    if !HARDEN_WARNED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        (emit)("ui:notice", json!(["WebView2 が古いため、アプリ内ブラウザの守りの一部（外部のアプリの呼び出し・画面の共有を断る）を付けられませんでした。それらは WebView2 の確認が出ます。Windows の更新で WebView2 を新しくしてください。"]));
    }
}

/// ダウンロードは断り、画面に知らせる（確かめずに保存しない。エージェントのクリックで .exe などが置かれないように）
fn deny_download(emit: &Emit, url: &str) -> bool {
    let short: String = url.chars().take(120).collect();
    (emit)("ui:notice", json!([format!("アプリ内ブラウザのダウンロードは断りました：{short}（要るときは、ふつうのブラウザで開いてください）")]));
    false
}

/// ポップアップの webview を作る（タブと同じ守りを付ける）。作れなければ None（そのときは、開かない）
#[cfg(windows)]
fn create_popup(me: Arc<Browser>, owner: isize, env: webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment, profile: String, business: String, features: &wry::NewWindowFeatures) -> Option<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2> {
    use wry::WebViewBuilderExtWindows;
    struct BuildingGuard;
    impl BuildingGuard {
        fn new() -> Self {
            POPUPS_BUILDING.with(|c| c.set(c.get() + 1));
            Self
        }
    }
    impl Drop for BuildingGuard {
        fn drop(&mut self) {
            POPUPS_BUILDING.with(|c| c.set(c.get().saturating_sub(1)));
        }
    }
    // ポップアップは 5 つまで（作っている途中も数え、窓を重ねて増やされないように）
    if POPUPS.with(|p| p.borrow().len()) + POPUPS_BUILDING.with(|c| c.get()) >= 5 {
        return None;
    }
    let _building = BuildingGuard::new();
    let (w, h) = features.size.map(|s| (s.width.clamp(300.0, 1600.0) as i32, s.height.clamp(300.0, 1200.0) as i32)).unwrap_or((540, 760));
    let emit = me.emit.clone();
    let emit_w = me.emit.clone();
    let visible = std::env::var("BL_HUB_TEST").as_deref() != Ok("1");
    // 窓の題には、いまのサイトの名前を出す（どのサイトの窓かを、人が見分けられるように）。はじめは空のページ
    let hwnd = popup_window::create(owner, &popup_title(""), w, h, visible)?;
    let (cw, ch) = popup_window::client_size(hwnd);
    let built = WebViewBuilder::new()
        .with_environment(env)
        .with_profile_name(profile)
        .with_bounds(Rect { position: dpi::PhysicalPosition::new(0, 0).into(), size: dpi::PhysicalSize::new(cw, ch).into() })
        // タブと同じ守り：移動は http／https だけ・権限の要求は断る・ダウンロードは断る・さらに開く窓はタブにする（窓は開かない）
        .with_navigation_handler(|u| is_allowed_url(&u) || u == "about:blank")
        .with_permission_handler(|_kind| PermissionResponse::Deny)
        .with_download_started_handler(move |u, _p| deny_download(&emit, &u))
        .with_new_window_req_handler(move |u, _f| {
            if is_allowed_url(&u) && u != "about:blank" {
                let (m, b) = (me.clone(), business.clone());
                std::thread::spawn(move || {
                    let _ = m.open_tab(&u, &b);
                });
            }
            NewWindowResponse::Deny
        })
        .build_as_child(&Parent(hwnd as isize));
    let view = match built {
        Ok(v) => v,
        Err(_) => {
            popup_window::close(hwnd as isize);
            return None;
        }
    };
    // 作っている間に窓が閉じられていたら、登録せずに手放す
    if !popup_window::is_alive(hwnd) {
        drop(view);
        return None;
    }
    let core = view.webview();
    if !harden(&core) {
        warn_not_hardened(&emit_w);
    }
    unsafe {
        let key = hwnd as isize;
        let mut token = 0i64;
        // ページが移り終わったら、題を直す（移り始めではなく、移ったあとの URL で。断った移動・中身の無い答えでは変わらない）
        let _ = core.add_SourceChanged(
            &webview2_com::SourceChangedEventHandler::create(Box::new(move |wv, _| {
                if let Some(wv) = wv {
                    popup_window::set_title(key, &popup_title(&source_of(&wv)));
                }
                Ok(())
            })),
            &mut token,
        );
        // ページが window.close() を呼んだら、窓を閉じる
        let _ = core.add_WindowCloseRequested(
            &webview2_com::WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                popup_window::close(key);
                Ok(())
            })),
            &mut token,
        );
    }
    let old = POPUPS.with(|p| p.borrow_mut().insert(hwnd as isize, view));
    drop(old);
    Some(core)
}

type Emit = Arc<dyn Fn(&str, Value) + Send + Sync>;

pub struct Browser {
    app: AppHandle,
    info: Arc<Mutex<Vec<TabInfo>>>,
    active: Mutex<Option<String>>,
    bounds: Mutex<(f64, f64, f64, f64)>,
    visible: Mutex<bool>,
    mode: Mutex<String>,
    data_dir: PathBuf,
    emit: Emit,
}

static BROWSER: OnceLock<Arc<Browser>> = OnceLock::new();
pub fn get() -> Result<Arc<Browser>> {
    BROWSER.get().cloned().ok_or_else(|| anyhow!("ブラウザの準備がまだです"))
}
pub fn init(app: AppHandle, data_dir: PathBuf, mode: String, emit: Emit) {
    let _ = BROWSER.set(Arc::new(Browser {
        app,
        info: Arc::new(Mutex::new(Vec::new())),
        active: Mutex::new(None),
        bounds: Mutex::new((0.0, 0.0, 0.0, 0.0)),
        visible: Mutex::new(true),
        mode: Mutex::new(mode),
        data_dir,
        emit,
    }));
}

/// 親のウィンドウ（Tauri の窓）を、wry に渡す形
struct Parent(isize);
impl raw_window_handle::HasWindowHandle for Parent {
    fn window_handle(&self) -> std::result::Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        let nz = std::num::NonZeroIsize::new(self.0).ok_or(raw_window_handle::HandleError::Unavailable)?;
        let raw = raw_window_handle::RawWindowHandle::Win32(raw_window_handle::Win32WindowHandle::new(nz));
        Ok(unsafe { raw_window_handle::WindowHandle::borrow_raw(raw) })
    }
}

/// 画面の糸で f を動かし、結果を待つ
fn on_main<T: Send + 'static>(app: &AppHandle, f: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    let (tx, rx) = mpsc::channel();
    app.run_on_main_thread(move || {
        let _ = tx.send(f());
    })
    .map_err(|e| anyhow!("ブラウザに頼めません：{e}"))?;
    rx.recv_timeout(Duration::from_secs(30)).map_err(|_| anyhow!("ブラウザが応えません"))
}

fn with_tab<T>(id: &str, f: impl FnOnce(&WebView) -> T) -> Result<T> {
    TABS.with(|t| {
        let t = t.borrow();
        let tab = t.iter().find(|x| x.id == id).ok_or_else(|| anyhow!("開いているタブがありません（browser_open で開く）"))?;
        Ok(f(&tab.view))
    })
}

/// キーの情報（CDP の Input.dispatchKeyEvent 用）。JS 版と同じ
fn key_info(key: &str) -> Result<Value> {
    let m: &[(&str, i64, &str, Option<&str>)] = &[
        ("Enter", 13, "Enter", Some("\r")),
        ("Escape", 27, "Escape", None),
        ("Tab", 9, "Tab", None),
        ("Backspace", 8, "Backspace", None),
        ("Delete", 46, "Delete", None),
        ("ArrowUp", 38, "ArrowUp", None),
        ("ArrowDown", 40, "ArrowDown", None),
        ("ArrowLeft", 37, "ArrowLeft", None),
        ("ArrowRight", 39, "ArrowRight", None),
        ("Space", 32, "Space", Some(" ")),
        ("Home", 36, "Home", None),
        ("End", 35, "End", None),
        ("PageUp", 33, "PageUp", None),
        ("PageDown", 34, "PageDown", None),
    ];
    if let Some((k, vk, code, text)) = m.iter().find(|x| x.0 == key) {
        let mut v = json!({ "key": if *k == "Space" { " " } else { k }, "code": code, "windowsVirtualKeyCode": vk });
        if let Some(t) = text {
            v["text"] = json!(t);
        }
        return Ok(v);
    }
    let mut cs = key.chars();
    if let (Some(c), None) = (cs.next(), cs.next()) {
        let code = if c.is_ascii_alphabetic() { format!("Key{}", c.to_ascii_uppercase()) } else { String::new() };
        return Ok(json!({ "key": key, "code": code, "windowsVirtualKeyCode": c.to_ascii_uppercase() as u32, "text": key }));
    }
    bail!("使えないキーです：{key}（Enter・Escape・Tab・Backspace・Delete・Arrow*・Space・Home・End・PageUp・PageDown・1 文字）")
}

impl Browser {
    pub fn info(&self) -> Vec<TabInfo> {
        let active = self.active.lock().clone();
        self.info.lock().iter().cloned().map(|mut t| {
            t.active = Some(&t.id) == active.as_ref();
            t
        }).collect()
    }
    /// その事業のタブだけの一覧（MCP の browser_tabs）
    pub fn info_of(&self, business: &str) -> Vec<TabInfo> {
        self.info().into_iter().filter(|t| t.business_id == business).collect()
    }
    /// MCP の道具が使うタブ（その事業のものだけ。pick_tab）
    pub fn tab_for(&self, business: &str, want: Option<&str>) -> Result<String> {
        pick_tab(&self.info(), business, want)
    }
    fn changed(&self) {
        (self.emit)("browser:tabs", json!([self.info()]));
    }
    fn tab_id(&self, id: Option<&str>) -> Result<String> {
        match id.filter(|x| !x.is_empty()) {
            Some(x) => Ok(x.to_string()),
            None => self.active.lock().clone().ok_or_else(|| anyhow!("開いているタブがありません（browser_open で開く）")),
        }
    }

    /// タブの見え方（見えるのは、選んでいるタブだけ。パネルが隠れているとき・小さすぎるときは、隠す）
    fn layout(self: &Arc<Self>) {
        let (x, y, w, h) = *self.bounds.lock();
        let show_ok = *self.visible.lock() && self.mode.lock().as_str() != "hidden" && w > 4.0 && h > 4.0;
        let active = self.active.lock().clone();
        let app = self.app.clone();
        let _ = app.run_on_main_thread(move || {
            TABS.with(|t| {
                for tab in t.borrow().iter() {
                    let show = show_ok && Some(&tab.id) == active.as_ref();
                    if show {
                        let _ = tab.view.set_bounds(Rect { position: dpi::LogicalPosition::new(x, y).into(), size: dpi::LogicalSize::new(w, h).into() });
                    }
                    let _ = tab.view.set_visible(show);
                }
            })
        });
    }
    pub fn set_bounds(self: &Arc<Self>, b: &Value) {
        let f = |k: &str| b.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0).round();
        *self.bounds.lock() = (f("x"), f("y"), f("width"), f("height"));
        self.layout();
    }
    pub fn set_visible(self: &Arc<Self>, v: bool) {
        *self.visible.lock() = v;
        self.layout();
    }
    /// 表示（右・小・隠す）を変える。変わったら true
    pub fn set_mode(self: &Arc<Self>, m: &str) -> bool {
        let old = std::mem::replace(&mut *self.mode.lock(), m.to_string());
        self.layout();
        (self.emit)("browser:mode", json!([m]));
        old != m
    }

    /// 戻る・進むができるかを読み直して、知らせる（ページの読み込みの知らせのあと、画面の糸で）
    fn refresh_nav(self: &Arc<Self>, id: String) {
        let me = self.clone();
        let _ = self.app.run_on_main_thread(move || {
            let r = with_tab(&id, |v| unsafe {
                let wv = v.webview();
                let (mut back, mut fwd) = (windows_core::BOOL(0), windows_core::BOOL(0));
                let _ = wv.CanGoBack(&mut back);
                let _ = wv.CanGoForward(&mut fwd);
                (back.as_bool(), fwd.as_bool(), v.url().unwrap_or_default())
            });
            if let Ok((b, f, url)) = r {
                if let Some(t) = me.info.lock().iter_mut().find(|t| t.id == id) {
                    t.can_go_back = b;
                    t.can_go_forward = f;
                    if !url.is_empty() {
                        t.url = url;
                    }
                }
                me.changed();
            }
        });
    }

    pub fn open_tab(self: &Arc<Self>, url: &str, business: &str) -> Result<String> {
        let url = if url.is_empty() { "about:blank" } else { url };
        // 空のタブ（画面の「＋」）は開ける。それ以外は http／https だけ
        if !is_allowed_url(url) && url != "about:blank" {
            bail!("http／https の URL のみ開けます");
        }
        let id = uuid::Uuid::new_v4().to_string();
        let hwnd = self.app.get_webview_window("main").ok_or_else(|| anyhow!("画面がありません"))?.hwnd().map_err(|e| anyhow!("{e}"))?.0 as isize;
        let me = self.clone();
        let (id2, biz, url2) = (id.clone(), business.to_string(), url.to_string());
        let data_dir = self.data_dir.clone();
        on_main(&self.app, move || -> Result<()> {
            // 事業ごとのプロファイル（ログイン・Cookie を分ける）。名前は英数字・_・- だけ
            let profile: String = format!("biz-{biz}").chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
            let info = me.info.clone();
            // 数の確かめと追加は、どちらも画面の糸で行う（同時に開いても、上限を超えない）
            tab_room(info.lock().len())?;
            let emit = me.emit.clone();
            let (i1, i2, i3) = (id2.clone(), id2.clone(), id2.clone());
            let (info1, info2) = (info.clone(), info.clone());
            let (m1, m2, m3) = (me.clone(), me.clone(), me.clone());
            // 置き場を変えて 2 回まで試すので、中で使うものは、毎回写してから渡す
            let build = |ctx: &mut WebContext| -> wry::Result<WebView> {
                let (i1, i2, i3) = (i1.clone(), i2.clone(), i3.clone());
                let (info1, info2) = (info1.clone(), info2.clone());
                let (m1, m2, m3) = (m1.clone(), m2.clone(), m3.clone());
                let emit_dl = me.emit.clone();
                WebViewBuilder::new_with_web_context(ctx)
                    .with_url(&url2)
                    .with_autoplay(true)
                    .with_profile_name(profile.clone())
                    .with_bounds(Rect { position: dpi::LogicalPosition::new(0.0, 0.0).into(), size: dpi::LogicalSize::new(1.0, 1.0).into() })
                    .with_visible(false)
                    // ページの中の移動も、http／https だけ（空のページは可）
                    .with_navigation_handler(|u| is_allowed_url(&u) || u == "about:blank")
                    // 権限の要求は、すべて断る
                    .with_permission_handler(|_kind| PermissionResponse::Deny)
                    // ダウンロードは、断って知らせる
                    .with_download_started_handler(move |u, _p| deny_download(&emit_dl, &u))
                    .with_new_window_req_handler(move |u, features| {
                        // 空のページで開いてから移すログインの方式（MSAL など）も、ポップアップとして受ける（V8 と同じ）
                        let ok = is_allowed_url(&u) || u.is_empty() || u == "about:blank";
                        let popup = features.size.is_some() || features.position.is_some();
                        let b = m3.info.lock().iter().find(|t| t.id == i3).map(|t| t.business_id.clone()).unwrap_or_default();
                        if popup && ok {
                            // ログインのポップアップ：Hub が作る子ウィンドウ（同じ環境・同じプロファイル・タブと同じ守り）
                            let prof: String = format!("biz-{b}").chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
                            return match create_popup(m3.clone(), hwnd, features.opener.environment.clone(), prof, b, &features) {
                                Some(webview) => NewWindowResponse::Create { webview },
                                None => NewWindowResponse::Deny,
                            };
                        }
                        if is_allowed_url(&u) && u != "about:blank" {
                            let m = m3.clone();
                            std::thread::spawn(move || {
                                let _ = m.open_tab(&u, &b);
                            });
                        }
                        NewWindowResponse::Deny
                    })
                    .with_document_title_changed_handler(move |title| {
                        if let Some(t) = info1.lock().iter_mut().find(|t| t.id == i1) {
                            t.title = title;
                        }
                        m1.changed();
                    })
                    .with_on_page_load_handler(move |ev, u| {
                        if let Some(t) = info2.lock().iter_mut().find(|t| t.id == i2) {
                            t.loading = matches!(ev, PageLoadEvent::Started);
                            t.url = u;
                        }
                        m2.changed();
                        if matches!(ev, PageLoadEvent::Finished) {
                            m2.refresh_nav(i2.clone());
                        }
                    })
                    .build_as_child(&Parent(hwnd))
            };
            // 画面と同じ置き場（WebView2 の本体を共有して、プロセスを増やさない）。合わなければ、ブラウザ用の置き場に分ける
            let view = CONTEXTS.with(|c| {
                let mut c = c.borrow_mut();
                let shared = c.entry("shared".into()).or_insert_with(|| WebContext::new(Some(data_dir.join("webview"))));
                match build(shared) {
                    Ok(v) => Ok(v),
                    Err(_) => {
                        let own = c.entry("browser".into()).or_insert_with(|| WebContext::new(Some(data_dir.join("browser"))));
                        build(own)
                    }
                }
            })
            .map_err(|e| anyhow!("ブラウザを開けません：{e}"))?;
            if !harden(&view.webview()) {
                warn_not_hardened(&emit);
            }
            TABS.with(|t| t.borrow_mut().push(Tab { id: id2.clone(), view }));
            info.lock().push(TabInfo { id: id2.clone(), business_id: biz, title: "(読み込み中)".into(), url: url2, active: true, loading: true, can_go_back: false, can_go_forward: false });
            Ok(())
        })??;
        *self.active.lock() = Some(id.clone());
        self.layout();
        self.changed();
        Ok(id)
    }

    pub fn activate(self: &Arc<Self>, id: &str) {
        if self.info.lock().iter().any(|t| t.id == id) {
            *self.active.lock() = Some(id.to_string());
            self.layout();
            self.changed();
        }
    }
    pub fn close_tab(self: &Arc<Self>, id: &str) -> Result<()> {
        let id2 = id.to_string();
        on_main(&self.app, move || TABS.with(|t| t.borrow_mut().retain(|x| x.id != id2)))?;
        self.info.lock().retain(|t| t.id != id);
        {
            let mut a = self.active.lock();
            if a.as_deref() == Some(id) {
                *a = self.info.lock().last().map(|t| t.id.clone());
            }
        }
        self.layout();
        self.changed();
        Ok(())
    }

    pub fn navigate(self: &Arc<Self>, url: &str, id: Option<&str>) -> Result<Value> {
        if !is_allowed_url(url) {
            bail!("http／https の URL のみ開けます");
        }
        let tab = self.tab_id(id)?;
        let (t2, u2) = (tab.clone(), url.to_string());
        // 読み込みの始まりの知らせが来る前に戻らないよう、先に「読み込み中」にする
        if let Some(t) = self.info.lock().iter_mut().find(|t| t.id == tab) {
            t.loading = true;
        }
        let loaded = on_main(&self.app, move || with_tab(&t2, |v| v.load_url(&u2).map_err(|e| anyhow!("{e}"))))
            .and_then(|r| r)
            .and_then(|r| r);
        if let Err(e) = loaded {
            if let Some(t) = self.info.lock().iter_mut().find(|t| t.id == tab) {
                t.loading = false;
            }
            return Err(e);
        }
        // 読み込みの終わりを、少し待つ
        for _ in 0..60 {
            std::thread::sleep(Duration::from_millis(250));
            if !self.info.lock().iter().find(|t| t.id == tab).map(|t| t.loading).unwrap_or(false) {
                break;
            }
        }
        let t = self.info.lock().iter().find(|t| t.id == tab).cloned();
        Ok(json!({ "url": t.as_ref().map(|t| t.url.clone()), "title": t.map(|t| t.title) }))
    }
    fn history(self: &Arc<Self>, id: Option<&str>, what: &'static str) -> Result<()> {
        let tab = self.tab_id(id)?;
        on_main(&self.app, move || {
            with_tab(&tab, |v| unsafe {
                let wv = v.webview();
                let _ = match what {
                    "back" => wv.GoBack(),
                    "forward" => wv.GoForward(),
                    _ => wv.Reload(),
                };
            })
        })??;
        Ok(())
    }
    pub fn back(self: &Arc<Self>) -> Result<()> {
        self.history(None, "back")
    }
    pub fn forward(self: &Arc<Self>) -> Result<()> {
        self.history(None, "forward")
    }
    pub fn reload(self: &Arc<Self>) -> Result<()> {
        self.history(None, "reload")
    }

    /// ページで JavaScript を動かし、結果（JSON）を返す
    pub fn evaluate(self: &Arc<Self>, code: &str, id: Option<&str>) -> Result<Value> {
        // CDP の Runtime.evaluate で動かす（Promise の答えも待つ。JS 版の executeJavaScript と同じ）
        let tab = self.tab_id(id)?;
        let r = self.cdp(&tab, "Runtime.evaluate", json!({ "expression": code, "awaitPromise": true, "returnByValue": true, "userGesture": true }))?;
        if let Some(ex) = r.get("exceptionDetails") {
            bail!("ページの JavaScript のエラー：{}", ex["exception"]["description"].as_str().or(ex["text"].as_str()).unwrap_or(""));
        }
        Ok(r["result"]["value"].clone())
    }

    /// 開発者ツールのプロトコル（CDP）を呼ぶ
    fn cdp(self: &Arc<Self>, tab: &str, method: &str, params: Value) -> Result<Value> {
        let (tx, rx) = mpsc::channel::<std::result::Result<String, String>>();
        let (t2, m2) = (tab.to_string(), method.to_string());
        on_main(&self.app, move || {
            with_tab(&t2, |v| unsafe {
                let wv = v.webview();
                let handler = webview2_com::CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |hr, json| {
                    let _ = tx.send(hr.map(|_| json).map_err(|e| e.to_string()));
                    Ok(())
                }));
                wv.CallDevToolsProtocolMethod(&windows_core::HSTRING::from(m2.as_str()), &windows_core::HSTRING::from(params.to_string()), &handler).map_err(|e| anyhow!("{e}"))
            })
        })???;
        let s = rx.recv_timeout(Duration::from_secs(30)).map_err(|_| anyhow!("ブラウザが応えません（{method}）"))?.map_err(|e| anyhow!("{method}：{e}"))?;
        Ok(serde_json::from_str(&s).unwrap_or(Value::Null))
    }

    pub fn snapshot(self: &Arc<Self>, id: Option<&str>) -> Result<Value> {
        self.evaluate(SNAP, id)
    }
    fn center(self: &Arc<Self>, tab: &str, r: i64) -> Result<(f64, f64)> {
        let js = format!("(() => {{ const el = document.querySelector('[data-hubref=\"{r}\"]'); if (!el) return null; el.scrollIntoView({{block:'center', inline:'center'}}); const b = el.getBoundingClientRect(); return {{ x: Math.round(b.left + b.width / 2), y: Math.round(b.top + b.height / 2) }}; }})()");
        let v = self.evaluate(&js, Some(tab))?;
        match (v.get("x").and_then(|x| x.as_f64()), v.get("y").and_then(|x| x.as_f64())) {
            (Some(x), Some(y)) => Ok((x, y)),
            _ => bail!("ref {r} が見つかりません（先に browser_snapshot を実行）"),
        }
    }
    fn key(self: &Arc<Self>, tab: &str, key: &str) -> Result<()> {
        let k = key_info(key)?;
        let mut down = k.clone();
        down["type"] = json!(if k.get("text").is_some() { "keyDown" } else { "rawKeyDown" });
        self.cdp(tab, "Input.dispatchKeyEvent", down)?;
        self.cdp(tab, "Input.dispatchKeyEvent", json!({ "type": "keyUp", "key": k["key"], "code": k["code"], "windowsVirtualKeyCode": k["windowsVirtualKeyCode"] }))?;
        Ok(())
    }
    pub fn click(self: &Arc<Self>, r: i64, id: Option<&str>) -> Result<Value> {
        let tab = self.tab_id(id)?;
        let (x, y) = self.center(&tab, r)?;
        let wait = || std::thread::sleep(Duration::from_millis(40));
        self.cdp(&tab, "Input.dispatchMouseEvent", json!({ "type": "mouseMoved", "x": x, "y": y, "buttons": 0 }))?;
        wait();
        self.cdp(&tab, "Input.dispatchMouseEvent", json!({ "type": "mousePressed", "x": x, "y": y, "button": "left", "buttons": 1, "clickCount": 1 }))?;
        wait();
        self.cdp(&tab, "Input.dispatchMouseEvent", json!({ "type": "mouseReleased", "x": x, "y": y, "button": "left", "buttons": 0, "clickCount": 1 }))?;
        std::thread::sleep(Duration::from_millis(400));
        Ok(json!({ "clicked": r }))
    }
    pub fn type_text(self: &Arc<Self>, r: i64, text: &str, submit: bool, clear: bool, id: Option<&str>) -> Result<Value> {
        let tab = self.tab_id(id)?;
        self.center(&tab, r)?;
        let sel = if clear { "if (el.select) el.select(); else if (el.isContentEditable) document.execCommand('selectAll');" } else { "" };
        self.evaluate(&format!("(() => {{ const el = document.querySelector('[data-hubref=\"{r}\"]'); el.focus(); {sel} }})()"), Some(&tab))?;
        if clear {
            self.key(&tab, "Delete")?;
        }
        self.cdp(&tab, "Input.insertText", json!({ "text": text }))?;
        if submit {
            self.key(&tab, "Enter")?;
        }
        std::thread::sleep(Duration::from_millis(300));
        Ok(json!({ "typed": text.chars().count(), "submit": submit }))
    }
    pub fn press(self: &Arc<Self>, key: &str, id: Option<&str>) -> Result<Value> {
        let tab = self.tab_id(id)?;
        self.key(&tab, key)?;
        std::thread::sleep(Duration::from_millis(200));
        Ok(json!({ "pressed": key }))
    }
    /// 撮影（PNG の base64）。幅が width を超えるときは、縮めて撮る
    pub fn screenshot(self: &Arc<Self>, id: Option<&str>, width: u32) -> Result<String> {
        let tab = self.tab_id(id)?;
        let m = self.evaluate("({ w: window.innerWidth, h: window.innerHeight })", Some(&tab))?;
        let (w, h) = (m["w"].as_f64().unwrap_or(0.0), m["h"].as_f64().unwrap_or(0.0));
        let mut p = json!({ "format": "png" });
        if w > width as f64 && h > 0.0 {
            p["clip"] = json!({ "x": 0, "y": 0, "width": w, "height": h, "scale": width as f64 / w });
        }
        let r = self.cdp(&tab, "Page.captureScreenshot", p)?;
        r["data"].as_str().map(String::from).ok_or_else(|| anyhow!("撮影できませんでした"))
    }
}

/// アプリの画面（Hub の画面）を撮る（PNG の base64。幅 1400 まで）。ブラウザのタブは、別の webview なので写らない
pub fn ui_screenshot(app: &AppHandle) -> Result<String> {
    let win = app.get_webview_window("main").ok_or_else(|| anyhow!("画面がありません"))?;
    let (tx, rx) = mpsc::channel::<std::result::Result<String, String>>();
    let call = |method: &str, params: Value, tx: mpsc::Sender<std::result::Result<String, String>>| {
        let m = method.to_string();
        win.with_webview(move |pw| unsafe {
            let Ok(wv) = pw.controller().CoreWebView2() else {
                let _ = tx.send(Err("画面の webview がありません".into()));
                return;
            };
            let tx2 = tx.clone();
            let handler = webview2_com::CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |hr, json| {
                let _ = tx2.send(hr.map(|_| json).map_err(|e| e.to_string()));
                Ok(())
            }));
            if let Err(e) = wv.CallDevToolsProtocolMethod(&windows_core::HSTRING::from(m.as_str()), &windows_core::HSTRING::from(params.to_string()), &handler) {
                let _ = tx.send(Err(e.to_string()));
            }
        })
    };
    call("Page.getLayoutMetrics", json!({}), tx.clone()).map_err(|e| anyhow!("{e}"))?;
    let lm: Value = serde_json::from_str(&rx.recv_timeout(Duration::from_secs(20)).map_err(|_| anyhow!("画面が応えません"))?.map_err(|e| anyhow!(e))?).unwrap_or(Value::Null);
    let w = lm["cssLayoutViewport"]["clientWidth"].as_f64().unwrap_or(0.0);
    let h = lm["cssLayoutViewport"]["clientHeight"].as_f64().unwrap_or(0.0);
    let mut p = json!({ "format": "png" });
    if w > 1400.0 && h > 0.0 {
        p["clip"] = json!({ "x": 0, "y": 0, "width": w, "height": h, "scale": 1400.0 / w });
    }
    call("Page.captureScreenshot", p, tx).map_err(|e| anyhow!("{e}"))?;
    let r: Value = serde_json::from_str(&rx.recv_timeout(Duration::from_secs(20)).map_err(|_| anyhow!("画面が応えません"))?.map_err(|e| anyhow!(e))?).unwrap_or(Value::Null);
    r["data"].as_str().map(String::from).ok_or_else(|| anyhow!("撮影できませんでした"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        assert_eq!(key_info("Enter").unwrap()["text"], "\r");
        assert_eq!(key_info("Space").unwrap()["key"], " ");
        assert_eq!(key_info("a").unwrap()["code"], "KeyA");
        assert!(key_info("F13").is_err());
    }

    fn tab(id: &str, biz: &str, active: bool) -> TabInfo {
        TabInfo { id: id.into(), business_id: biz.into(), title: String::new(), url: String::new(), active, loading: false, can_go_back: false, can_go_forward: false }
    }

    #[test]
    fn mcp_tabs_stay_in_callers_business() {
        // 選んでいるのは事業 alpha のタブ（人が画面で選んだ・ほかの事業の AI が開いた）
        let tabs = vec![tab("a1", "alpha", false), tab("b1", "beta", false), tab("b2", "beta", false), tab("a2", "alpha", true)];
        // 指定：その事業のタブだけ
        assert_eq!(pick_tab(&tabs, "beta", Some("b1")).unwrap(), "b1");
        let other = pick_tab(&tabs, "beta", Some("a1")).unwrap_err().to_string();
        let missing = pick_tab(&tabs, "beta", Some("nope")).unwrap_err().to_string();
        assert_eq!(other, missing, "ほかの事業のタブと無いタブを、同じ文で断る");
        // 省いた：選んでいるタブがほかの事業なら、その事業でいちばん新しいタブ（ほかの事業のタブは使わない）
        assert_eq!(pick_tab(&tabs, "beta", None).unwrap(), "b2");
        assert_eq!(pick_tab(&tabs, "beta", Some("")).unwrap(), "b2");
        // 選んでいるタブがその事業のものなら、それ
        assert_eq!(pick_tab(&tabs, "alpha", None).unwrap(), "a2");
        // その事業のタブが無い
        assert!(pick_tab(&tabs, "gamma", None).is_err());
        assert!(pick_tab(&tabs, "gamma", Some("a1")).is_err());
        assert!(pick_tab(&[], "beta", None).is_err());
    }

    #[test]
    fn tab_limit() {
        assert!(tab_room(0).is_ok());
        assert!(tab_room(MAX_TABS - 1).is_ok());
        assert!(tab_room(MAX_TABS).is_err());
        assert!(tab_room(MAX_TABS + 5).is_err());
    }

    #[test]
    fn popup_titles_show_the_registered_name_first() {
        let t = popup_title;
        for (u, want) in [
            ("https://example.com/login", "ログイン － example.com"),
            ("https://accounts.example.com/o/oauth2?x=1", "ログイン － example.com（accounts.example.com）"),
            ("https://login.example.co.jp/", "ログイン － example.co.jp（login.example.co.jp）"),
            ("https://example.co.jp./", "ログイン － example.co.jp"),
            // だれでも名前を取れる置き場（一覧に入っているもの）は、その利用者の名前まで
            ("https://someone.github.io/", "ログイン － someone.github.io"),
            // 名乗りの部分（user@）は出さず、本当の行き先を出す
            ("https://accounts.example.com@evil.example/", "ログイン － evil.example"),
            ("http://127.0.0.1:18123/auth", "ログイン － 127.0.0.1:18123"),
            ("http://localhost:8080/", "ログイン － localhost:8080"),
            ("http://[::1]:8080/", "ログイン － [::1]:8080"),
            // blob: のページは、それを作ったサイト
            ("blob:https://login.other.example/0b1c-22", "ログイン － other.example（login.other.example）"),
            ("blob:http://127.0.0.1:18123/0b1c-22", "ログイン － 127.0.0.1:18123"),
            // サイトの分からないもの
            ("blob:null/0b1c-22", "ログイン － 出どころの分からないページ"),
            ("data:text/html,example.com", "ログイン － 出どころの分からないページ"),
            ("about:srcdoc", "ログイン － 出どころの分からないページ"),
            ("こわれた URL", "ログイン － 出どころの分からないページ"),
            // 空のページには、サイトの名前を出さない
            ("about:blank", "ログイン － 空のページ（出どころは分かりません）"),
            ("", "ログイン － 空のページ（出どころは分かりません）"),
        ] {
            assert_eq!(t(u), want, "{u}");
        }
        // 国際化ドメインは xn-- の形
        let idn = t("https://例え.jp/");
        assert!(idn.starts_with("ログイン － xn--") && idn.ends_with(".jp"), "{idn}");
        // 登録した名前は、長くても切らない
        let long = format!("{}.example", "a".repeat(63));
        assert_eq!(t(&format!("https://{long}/")), format!("ログイン － {long}"));
        assert!(t(&format!("https://login.{long}/")).starts_with(&format!("ログイン － {long}（…")));
        // 長いサブドメインでも、登録した名前が前に出て、ホスト名は後ろが残る
        for sub in ["a".repeat(63), format!("{0}.{0}.{0}", "a".repeat(50)), "login".into()] {
            let t = t(&format!("https://accounts.example.com.{sub}.evil.example/"));
            assert!(t.starts_with("ログイン － evil.example（"), "{t}");
            assert!(t.ends_with(".evil.example）") && t.chars().count() < 100, "{t}");
        }
    }
}
