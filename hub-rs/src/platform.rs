// Windows の機能（クリップボード・外のブラウザで開く・知らせの窓・同じ版の 2 つ目の起動を防ぐ）。
use anyhow::{anyhow, Result};

pub fn set_clipboard(t: &str) -> Result<()> {
    let mut c = arboard::Clipboard::new().map_err(|e| anyhow!("クリップボードを使えません：{e}"))?;
    c.set_text(t.to_string()).map_err(|e| anyhow!("コピーできません：{e}"))
}
pub fn get_clipboard() -> String {
    arboard::Clipboard::new().and_then(|mut c| c.get_text()).unwrap_or_default()
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 外のブラウザで開く（http／https だけ）
pub fn open_external(url: &str) -> bool {
    if !crate::guard::is_allowed_url(url) || url == "about:blank" {
        return false;
    }
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let r = ShellExecuteW(std::ptr::null_mut(), wide("open").as_ptr(), wide(url).as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
        return r as isize > 32;
    }
    #[allow(unreachable_code)]
    false
}

/// エクスプローラーでフォルダを開く（フォルダのときだけ）
pub fn open_folder(path: &str) -> bool {
    if !std::path::Path::new(path).is_dir() {
        return false;
    }
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let r = ShellExecuteW(std::ptr::null_mut(), wide("explore").as_ptr(), wide(path).as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
        return r as isize > 32;
    }
    #[allow(unreachable_code)]
    false
}

pub fn message_box(title: &str, text: &str) {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONWARNING, MB_OK};
        MessageBoxW(std::ptr::null_mut(), wide(text).as_ptr(), wide(title).as_ptr(), MB_OK | MB_ICONWARNING);
    }
    #[cfg(not(windows))]
    eprintln!("{title}: {text}");
}

/// 同じデータを使う Hub が、もう動いているか（名前つきの鍵。データのフォルダごと）。動いていなければ、鍵を持ち続ける。
pub fn single_instance(key: &str) -> bool {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
        use windows_sys::Win32::System::Threading::CreateMutexW;
        let name = format!("Local\\buildersloop-hub-{key}");
        let h = CreateMutexW(std::ptr::null(), 1, wide(&name).as_ptr());
        if h.is_null() {
            return true; // 作れないときは、止めない
        }
        let exists = GetLastError() == ERROR_ALREADY_EXISTS;
        // h は閉じない（アプリが終わるまで持つ）
        return !exists;
    }
    #[allow(unreachable_code)]
    true
}
