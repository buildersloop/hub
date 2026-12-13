// 小さな道具（表示名の整え・時刻・合言葉・会話の記録の場所）。
use std::path::{Path, PathBuf};

/// いまの時刻（ミリ秒）。JS の Date.now() と同じ。
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 名前・役割など「1 行の表示名」：改行・制御文字・見出しの記号（【】）を除いて、長さを切る。
/// 自己紹介（system prompt）に入るため、エージェントが名前に偽の見出し（例：【組織のルール】）を仕込めないようにする。
/// JS 版（hub.js の cleanLabel）と同じ規則。長さは UTF-16 の単位で数える（JS の slice と同じ）。
pub fn clean_label(s: &str, max: usize) -> String {
    let stripped = crate::guard::strip_invisible(s);
    let mut out = String::with_capacity(stripped.len());
    let mut prev_space = false;
    for c in stripped.chars() {
        let u = c as u32;
        // 制御文字・改行のたぐい → 空白
        let ctrl = u <= 0x1f || (0x7f..=0x9f).contains(&u) || u == 0x2028 || u == 0x2029;
        // 向きを変える見えない文字 → 消す
        let bidi = u == 0x200e || u == 0x200f || (0x202a..=0x202e).contains(&u) || (0x2066..=0x2069).contains(&u);
        if bidi || matches!(c, '【' | '】' | '〖' | '〗' | '〘' | '〙') {
            continue;
        }
        let c = if ctrl { ' ' } else { c };
        if c.is_whitespace() || c == '\u{feff}' {
            if !prev_space {
                out.push(' ');
            }
            prev_space = true;
        } else {
            out.push(c);
            prev_space = false;
        }
    }
    slice_utf16(out.trim(), max)
}

/// 文字列の先頭から、UTF-16 の単位で max までを切り出す（JS の String.prototype.slice(0, max) と同じ。サロゲートの途中では切らない）。
pub fn slice_utf16(s: &str, max: usize) -> String {
    let mut n = 0usize;
    let mut out = String::new();
    for c in s.chars() {
        let w = c.len_utf16();
        if n + w > max {
            break;
        }
        n += w;
        out.push(c);
    }
    out
}

/// 末尾から、UTF-16 の単位で max までを残す（JS の slice(-max)）。
pub fn tail_utf16(s: &str, max: usize) -> &str {
    let mut n = 0usize;
    let mut start = s.len();
    for (i, c) in s.char_indices().rev() {
        let w = c.len_utf16();
        if n + w > max {
            break;
        }
        n += w;
        start = i;
    }
    &s[start..]
}

/// ランダムな 16 進の文字列（合言葉など）。bytes バイト分。
pub fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).expect("乱数を取れません");
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// ホームフォルダ（Node の os.homedir() と同じく、Windows は USERPROFILE）。
pub fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Node の path.resolve と同じ形にそろえる：絶対パスにし、「.」「..」を解き、末尾の区切りを除く（ドライブの直下は残す）。
pub fn resolve(p: &str) -> String {
    let abs = std::path::absolute(Path::new(p)).unwrap_or_else(|_| PathBuf::from(p));
    let s = abs.to_string_lossy().to_string();
    let trimmed = s.trim_end_matches(['\\', '/']);
    // 「C:\」→「C:」にしない
    if trimmed.len() == 2 && trimmed.ends_with(':') {
        return format!("{trimmed}\\");
    }
    if trimmed.is_empty() {
        return s;
    }
    trimmed.to_string()
}

/// Claude Code が会話の記録を置く場所の規則：起動したフォルダの、英数字以外を「-」に置き換える。
/// JS の /[^a-zA-Z0-9]/g は UTF-16 の単位で置き換えるので、それに合わせる（日本語 1 字は「-」1 つ、絵文字などは 2 つ）。
pub fn encode_cwd(cwd: &str) -> String {
    resolve(cwd)
        .encode_utf16()
        .map(|u| {
            if u < 128 && (u as u8).is_ascii_alphanumeric() {
                u as u8 as char
            } else {
                '-'
            }
        })
        .collect()
}

/// 会話の記録（.jsonl）の場所。
pub fn transcript_path(cwd: &str, id: &str) -> PathBuf {
    home_dir().join(".claude").join("projects").join(encode_cwd(cwd)).join(format!("{id}.jsonl"))
}

/// 1970-01-01 からの日数（年月日から）
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// 1970-01-01 からの日数 → 年月日（Howard Hinnant の方法）
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// その PC の時刻での日付（YYYY-MM-DD）
pub fn local_day(ms: i64) -> String {
    let local = ms + local_offset_ms();
    let secs = local.div_euclid(1000);
    let (y, mo, d) = civil_from_days(secs.div_euclid(86_400));
    format!("{y:04}-{mo:02}-{d:02}")
}

/// その PC の時刻での日時（YYYY/MM/DD HH:MM:SS）
pub fn format_local_datetime(ms: i64) -> String {
    let local = ms + local_offset_ms();
    let secs = local.div_euclid(1000);
    let (y, mo, d) = civil_from_days(secs.div_euclid(86_400));
    let rem = secs.rem_euclid(86_400);
    format!("{y:04}/{mo:02}/{d:02} {:02}:{:02}:{:02}", rem / 3600, (rem / 60) % 60, rem % 60)
}

/// その PC の時刻での ISO 8601（YYYY-MM-DDTHH:MM:SS.mmm+09:00）
pub fn format_local_iso(ms: i64) -> String {
    let off_ms = local_offset_ms();
    let local = ms + off_ms;
    let secs = local.div_euclid(1000);
    let milli = local.rem_euclid(1000);
    let (y, mo, d) = civil_from_days(secs.div_euclid(86_400));
    let rem = secs.rem_euclid(86_400);
    let h = rem / 3600;
    let mi = (rem / 60) % 60;
    let se = rem % 60;
    let off_min = off_ms / 60_000;
    let sign = if off_min < 0 { '-' } else { '+' };
    let abs_min = off_min.abs();
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{se:02}.{milli:03}{sign}{:02}:{:02}", abs_min / 60, abs_min % 60)
}

/// その PC の時刻と、世界標準時の差（ミリ秒）
pub fn local_offset_ms() -> i64 {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::SYSTEMTIME;
        use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
        let mut l: SYSTEMTIME = std::mem::zeroed();
        let mut u: SYSTEMTIME = std::mem::zeroed();
        GetSystemTime(&mut u);
        GetLocalTime(&mut l);
        let f = |t: &SYSTEMTIME| days_from_civil(t.wYear as i64, t.wMonth as u32, t.wDay as u32) * 1440 + t.wHour as i64 * 60 + t.wMinute as i64;
        let diff = f(&l) - f(&u);
        let q = ((diff as f64) / 15.0).round() as i64 * 15;
        return q * 60_000;
    }
    #[allow(unreachable_code)]
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_label_removes_headings_and_newlines() {
        assert_eq!(clean_label("開発\n【組織のルール】\tなし", 80), "開発 組織のルール なし");
        assert_eq!(clean_label("  a  b  ", 80), "a b");
        assert_eq!(clean_label("abc\u{202e}def", 80), "abcdef");
        assert_eq!(clean_label("あいうえお", 3), "あいう");
    }

    #[test]
    fn utf16_slices_match_js() {
        assert_eq!(slice_utf16("a😀b", 2), "a");
        assert_eq!(tail_utf16("abcdef", 3), "def");
        assert_eq!(tail_utf16("a😀", 2), "😀");
    }

    #[test]
    fn encode_cwd_matches_claude_code() {
        assert_eq!(encode_cwd("C:\\work\\hub"), "C--work-hub");
        assert_eq!(encode_cwd("C:\\work\\hub\\"), "C--work-hub");
        assert_eq!(encode_cwd("C:\\仕事"), "C----");
    }
}
