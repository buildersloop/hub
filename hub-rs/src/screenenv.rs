// 画面（WebView2）の起動の設定：配る版では、環境変数から受け取らない（Hub の画面は、Hub が決めた設定だけで動かす）。
//  - 起動のいちばん初め（画面を作る前・ほかの糸を作る前）に、WEBVIEW2_ で始まる環境変数を、自分の環境から外す。外したら、画面に知らせる。
//  - Windows のポリシー（起動の引数・部品の本体の場所・データの場所・版の選び方）は、Hub からは外せないので、付いていたら知らせる。
//  - 環境変数を使うのは、通しの試験だけ（--features test-hooks で作った版で、BL_HUB_TEST=1 のとき）。試験用の版は、起動のたびに、そうと知らせる（配る版と取り違えないように）。
//  - 子のセッションには、どの版でも渡さない（pty.rs の clean_env）。

const PREFIX: &str = "WEBVIEW2_";
const POLICY: &str = "Software\\Policies\\Microsoft\\Edge\\WebView2";
/// 見るポリシー（この下のキーの、値の名前が「この exe」か「*」のもの）
const POLICIES: [&str; 6] = ["AdditionalBrowserArguments", "BrowserExecutableFolder", "UserDataFolder", "ReleaseChannelPreference", "ReleaseChannels", "ChannelSearchKind"];

const TEST_BUILD: &str = "⚠ これは、試験用に作った版（test-hooks）です。ふだんの仕事には使わず、配る版を使ってください。";

/// 画面の起動の設定の環境変数か（大文字・小文字は区別しない）
pub fn is_screen_env(k: &str) -> bool {
    k.get(..PREFIX.len()).is_some_and(|h| h.eq_ignore_ascii_case(PREFIX))
}

/// 環境変数をそのまま使ってよい版か（通しの試験だけ）
fn allowed(hooks: bool, test: bool) -> bool {
    hooks && test
}

/// 起動のいちばん初めに 1 回だけ呼ぶ。戻り値：画面に出す知らせ
pub fn clean() -> Vec<String> {
    let mut out = Vec::new();
    if cfg!(feature = "test-hooks") {
        out.push(TEST_BUILD.to_string());
    }
    let names: Vec<String> = std::env::vars_os().filter_map(|(k, _)| k.into_string().ok()).filter(|k| is_screen_env(k)).collect();
    if !allowed(cfg!(feature = "test-hooks"), std::env::var("BL_HUB_TEST").as_deref() == Ok("1")) && !names.is_empty() {
        for k in &names {
            std::env::remove_var(k);
        }
        out.push(format!("⚠ 画面の部品（WebView2）の起動の設定が、環境変数（{}）に付いていました。使わずに起動しました。自分で付けた覚えがなければ、Windows の環境変数を確かめてください。", crate::company::one_line(&names.join("・"), 200)));
    }
    let exe = std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string())).unwrap_or_default();
    let places = policies_on(&exe, policy_values);
    if !places.is_empty() {
        out.push(format!("⚠ この PC のポリシー（{POLICY} の {}）が、画面の部品（WebView2）の起動の設定を変えています。Hub からは外せません。自分や会社で決めた覚えがなければ、確かめてください。", places.join("・")));
    }
    out
}

/// この exe に効くポリシー（「HKLM の BrowserExecutableFolder」の形）。read：キーにある値の名前を読む
fn policies_on(exe: &str, read: impl Fn(bool, &str) -> Vec<String>) -> Vec<String> {
    let places = [("HKCU", true), ("HKLM", false)];
    places.iter().flat_map(|(n, user)| POLICIES.iter().map(move |p| (n, user, p))).filter(|(_, user, p)| policy_hits(&read(**user, &format!("{POLICY}\\{p}")), exe)).map(|(n, _, p)| format!("{n} の {p}")).collect()
}
/// ポリシーの値の名前が、この exe（か、すべてのアプリ）を指しているか
/// （値の名前には、アプリの ID〔AUMID〕も書ける。Hub は AUMID を付けていないので、見ない。付けるようにしたら、ここでも照らす）
fn policy_hits(names: &[String], exe: &str) -> bool {
    names.iter().any(|n| n == "*" || n.eq_ignore_ascii_case(exe))
}

/// レジストリのキーにある値の名前（キーが無い・読めないときは空）
#[cfg(windows)]
fn policy_values(user: bool, path: &str) -> Vec<String> {
    use windows_sys::Win32::System::Registry::{RegCloseKey, RegEnumValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ};
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    let mut key: HKEY = std::ptr::null_mut();
    let mut out = Vec::new();
    // SAFETY: wide は終わりの 0 つき。key は、開けたときだけ使って閉じる。name は、渡した長さの分だけ、呼び出しのあいだ有効
    unsafe {
        if RegOpenKeyExW(if user { HKEY_CURRENT_USER } else { HKEY_LOCAL_MACHINE }, wide.as_ptr(), 0, KEY_READ, &mut key) != 0 {
            return out;
        }
        // 値の名前は 16,383 文字まで
        let mut name = vec![0u16; 16384];
        for i in 0..1000 {
            let mut n = name.len() as u32;
            if RegEnumValueW(key, i, name.as_mut_ptr(), &mut n, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) != 0 {
                break;
            }
            out.push(String::from_utf16_lossy(&name[..n as usize]));
        }
        RegCloseKey(key);
    }
    out
}
#[cfg(not(windows))]
fn policy_values(_user: bool, _path: &str) -> Vec<String> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_settings_are_not_taken_from_the_environment() {
        for k in ["WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", "WEBVIEW2_BROWSER_EXECUTABLE_FOLDER", "WEBVIEW2_USER_DATA_FOLDER", "WEBVIEW2_RELEASE_CHANNEL_PREFERENCE", "webview2_additional_browser_arguments"] {
            assert!(is_screen_env(k), "{k}");
        }
        for k in ["", "WEBVIEW2", "WEBVIEW", "MY_WEBVIEW2_X", "PATH", "あいうえおか"] {
            assert!(!is_screen_env(k), "{k}");
        }
        // 使ってよいのは、試験用に作った版の、試験のときだけ
        assert!(allowed(true, true) && !allowed(true, false) && !allowed(false, true) && !allowed(false, false));
        // いまの環境から外れ、知らせが出る（試験のプロセスの環境なので、ほかの試験に響かない名前を使う）
        std::env::set_var("WEBVIEW2_BLH_UNIT_TEST", "x");
        let told = clean();
        if !cfg!(feature = "test-hooks") {
            assert!(std::env::var_os("WEBVIEW2_BLH_UNIT_TEST").is_none());
            assert!(told.iter().any(|m| m.contains("WEBVIEW2_BLH_UNIT_TEST") && m.contains("使わずに起動")), "{told:?}");
            assert!(!clean().iter().any(|m| m.contains("環境変数（")));
        }
        std::env::remove_var("WEBVIEW2_BLH_UNIT_TEST");
    }

    #[test]
    fn policy_is_found_only_for_this_exe() {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(policy_hits(&v(&["other.exe", "Buildersloop-Hub-v10.exe"]), "buildersloop-hub-v10.exe"));
        assert!(policy_hits(&v(&["*"]), "a.exe"));
        assert!(!policy_hits(&v(&["other.exe", ""]), "buildersloop-hub-v10.exe") && !policy_hits(&[], "a.exe"));
        // 見るキーを、両方の場所ですべて見る
        let asked = std::cell::RefCell::new(Vec::new());
        let on = policies_on("hub.exe", |user, path| {
            asked.borrow_mut().push((user, path.to_string()));
            v(if !user && path.ends_with("WebView2\\BrowserExecutableFolder") { &["HUB.exe"] } else if user && path.ends_with("WebView2\\ReleaseChannels") { &["*"] } else { &["other.exe"] })
        });
        assert_eq!(on, ["HKCU の ReleaseChannels", "HKLM の BrowserExecutableFolder"]);
        let asked = asked.into_inner();
        assert!(asked.len() == POLICIES.len() * 2 && asked.iter().all(|(_, p)| p.starts_with(POLICY)), "{asked:?}");
        // 読み方：必ずある値の名前・無いキー
        #[cfg(windows)]
        {
            assert!(policy_values(false, "Software\\Microsoft\\Windows NT\\CurrentVersion").iter().any(|n| n == "ProductName"));
            assert!(policy_values(true, "Software\\BLH\\無いキー").is_empty());
        }
    }
}
