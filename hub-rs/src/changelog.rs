// 変更の記録（CHANGELOG.md）から、版の主な変更を取り出す（純粋な関数）。節と項目の取り出し方は、JS 版（changelog.js）と同じ規則。
// お知らせの文は、わざと違う（V9 は画面で変更点を開ける〔左上の版の名前〕ので、その案内にする。V8 は CHANGELOG.md を案内する）。
// 新しい版を初めて起動したとき（前の版を引き継いだとき）の、起動時のお知らせに使う。

/// 同梱の変更の記録（リポジトリの CHANGELOG.md を、組み立てのときに取り込む）
pub const CHANGELOG: &str = include_str!("../../CHANGELOG.md");

/// 「## V9（9.0.0）— …」のような見出しから、次の「## 」の前までを返す。無ければ空。
/// V1 と V10 を取り違えないよう、版の名前のあとは、空白・（・(・—・- または行の終わりだけを許す。
pub fn version_section(md: &str, ver: &str) -> String {
    if md.is_empty() || ver.is_empty() {
        return String::new();
    }
    let lines: Vec<&str> = md.lines().collect();
    let is_head = |l: &str| -> bool {
        let Some(rest) = l.strip_prefix("##") else { return false };
        let rest = rest.trim_start();
        if rest.len() == l.len() - 2 {
            return false; // 「##」のあとに空白が要る
        }
        let Some(after) = rest.strip_prefix(ver) else { return false };
        match after.chars().next() {
            None => true,
            Some(c) => c.is_whitespace() || "（(—-".contains(c),
        }
    };
    let Some(start) = lines.iter().position(|l| is_head(l)) else { return String::new() };
    let end = lines.iter().enumerate().skip(start + 1).find(|(_, l)| l.starts_with("## ") || l.starts_with("##\t")).map(|(i, _)| i).unwrap_or(lines.len());
    lines[start..end].join("\n")
}

/// 節の中の「- **太字**」の項目（主な変更）を、上から順に取り出す。末尾の句読点は除き、長いものは切る。
pub fn version_highlights(md: &str, ver: &str, max_len: usize) -> Vec<String> {
    let sec = version_section(md, ver);
    let mut out = Vec::new();
    for l in sec.split('\n') {
        let t = l.trim_start();
        let Some(rest) = t.strip_prefix("- **").or_else(|| t.strip_prefix("* **")) else { continue };
        let Some(end) = rest.find("**") else { continue };
        let item = rest[..end].trim_end_matches(|c: char| c.is_whitespace() || "。、：:".contains(c)).trim().to_string();
        if item.is_empty() {
            continue;
        }
        let chars: Vec<char> = item.chars().collect();
        out.push(if chars.len() > max_len { chars[..max_len].iter().collect::<String>() + "…" } else { item });
    }
    out
}

/// 組み立ての版の番号から、版の名前を作る（「9.1.0」→「V9.1」、「9.0.0」→「V9」）
pub fn release_name(ver: &str) -> String {
    let mut it = ver.split('.');
    let major = it.next().unwrap_or("");
    match it.next() {
        Some(m) if !m.is_empty() && m != "0" => format!("V{major}.{m}"),
        _ => format!("V{major}"),
    }
}

/// 起動時のお知らせの 1 行。取り出せる項目が無ければ空（お知らせを出さない）。
pub fn version_notice(md: &str, ver: &str, max: usize) -> String {
    let items = version_highlights(md, ver, 40);
    if items.is_empty() {
        return String::new();
    }
    let more = if items.len() > max { format!("（ほか {} 件）", items.len() - max) } else { String::new() };
    let caution = if version_section(md, ver).contains("**入れ替えるとき") { "「入れ替えるとき」の注意もあります。" } else { "" };
    format!("{ver} の主な変更：{}{more}。くわしくは、左上の版の名前を押すと見られます。{caution}", items.iter().take(max).cloned().collect::<Vec<_>>().join("／"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_as_js() {
        let a50 = "あ".repeat(50);
        let md = [
            "# 変更の記録", "", "## V10（10.0.0）", "- **十番目。**", "", "## V1（1.0.0）— 最初", "**大きな変更**", "- **一つ目を足した。**", "- ふつうの行", "- **二つ目：**", "  - **入れ子も拾う**",
            &format!("- **{a50}**"), "", "**入れ替えるとき（V0 から）**", "- 注意", "", "## V0", "- **古い**",
        ]
        .join("\r\n");
        assert!(version_section(&md, "V1").starts_with("## V1（1.0.0）"));
        assert!(!version_section(&md, "V1").contains("十番目") && !version_section(&md, "V1").contains("古い"));
        assert_eq!(version_section(&md, "V2"), "");
        assert_eq!(version_section(&md, ""), "");
        let h = version_highlights(&md, "V1", 40);
        assert_eq!(h[..3], ["一つ目を足した", "二つ目", "入れ子も拾う"]);
        assert_eq!(h[3], format!("{}…", "あ".repeat(40)));
        assert_eq!(version_notice(&md, "V1", 3), "V1 の主な変更：一つ目を足した／二つ目／入れ子も拾う（ほか 1 件）。くわしくは、左上の版の名前を押すと見られます。「入れ替えるとき」の注意もあります。");
        assert_eq!(version_notice(&md, "V0", 3), "V0 の主な変更：古い。くわしくは、左上の版の名前を押すと見られます。");
        assert_eq!(version_notice(&md, "V9", 3), "");
        assert_eq!(release_name("9.1.0"), "V9.1");
        assert_eq!(release_name("9.0.0"), "V9");
        assert_eq!(release_name("10.2.0"), "V10.2");
        // 「## V9.1（…）」は、V9 の節に入らない
        assert!(!version_section("## V9.1（9.1.0）\n- **a**\n## V9（9.0.0）\n- **b**", "V9").contains("**a**"));
        assert_eq!(version_notice("", "V1", 3), "");
    }

    #[test]
    fn bundled_changelog_has_v9() {
        // 版を上げて、CHANGELOG の節を書き忘れると、起動時のお知らせが黙って出なくなる。それを、ここで落として気づく
        assert!(version_notice(CHANGELOG, "V9", 3).starts_with("V9 の主な変更："), "CHANGELOG.md に「## V9（9.0.0）」の節と、「- **主な変更**」の項目を書いてください");
    }

    /// 版の名前を先に上げたが、まだ出していない組み立て（作っているあいだは「## 次の版（まだ出していない）」に書き、ここに版の名前を足す。
    /// 版を出すときに「## V<n>（<n>.0.0）」の節を書き、ここから消す。V10 は 10.0.0 で出した）
    const UNRELEASED_BUILDS: &[&str] = &[];

    #[test]
    fn bundled_changelog_has_v10() {
        // V9.1 から入れ替えた初回のお知らせ（太字の上から 3 つ）が出ること
        let n = version_notice(CHANGELOG, "V10", 3);
        assert!(n.starts_with("V10 の主な変更："), "CHANGELOG.md の「## V10（10.0.0）」の節に、「- **主な変更**」の項目を書いてください：{n}");
        assert!(n.contains("全社の組織") && n.contains("日報と経営会議"), "{n}");
    }

    #[test]
    fn bundled_changelog_has_v10_1() {
        // V10 から入れ替えた初回（同じデータの置き場）のお知らせ（太字の上から 3 つ）が出ること
        let n = version_notice(CHANGELOG, "V10.1", 3);
        assert!(n.starts_with("V10.1 の主な変更："), "CHANGELOG.md の「## V10.1（10.1.0）」の節に、「- **主な変更**」の項目を書いてください：{n}");
        assert!(n.contains("組織の変更案") && n.contains("決裁箱") && n.contains("左の一覧"), "{n}");
        // 「## V10.1（…）」は、V10 の節に入らない
        assert!(!version_section(CHANGELOG, "V10").contains("決裁箱"));
    }

    #[test]
    fn bundled_changelog_has_v10_2() {
        // V10.1 から入れ替えた初回（同じデータの置き場）のお知らせ（太字の上から 3 つ）が出ること
        let n = version_notice(CHANGELOG, "V10.2", 3);
        assert!(n.starts_with("V10.2 の主な変更："), "CHANGELOG.md の「## V10.2（10.2.0）」の節に、「- **主な変更**」の項目を書いてください：{n}");
        assert!(n.contains("1 枚の一覧") && n.contains("会話で承認できる（はじめは「切」）") && n.contains("ブラウザの道具") && n.contains("入れ替えるとき"), "{n}");
        assert!(!version_section(CHANGELOG, "V10.1").contains("決-12"));
    }

    #[test]
    fn bundled_changelog_has_this_build() {
        // 組み立ての版（Cargo.toml）を上げて、その版の節を書き忘れると、画面の変更点は黙って全文に落ち、同じ版の中の更新のお知らせも出なくなる
        let name = release_name(env!("CARGO_PKG_VERSION"));
        if version_section(CHANGELOG, &name).is_empty() && UNRELEASED_BUILDS.contains(&name.as_str()) {
            // 出す前の版：変更点は「次の版」の節に書いてあること（節が無いまま出さないよう、版を出すときに上の一覧から消す）
            assert!(!version_section(CHANGELOG, "次の版").is_empty(), "CHANGELOG.md に「## 次の版（まだ出していない）」の節を書いてください");
            return;
        }
        assert!(!version_section(CHANGELOG, &name).is_empty(), "CHANGELOG.md に「## {name}（{}）」の節を書いてください", env!("CARGO_PKG_VERSION"));
    }
}
