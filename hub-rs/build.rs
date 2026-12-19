// 画面の部品（xterm）を、npm の部品から ui/vendor に写してから、Tauri の準備をする。
use std::path::Path;

fn main() {
    // 組み立てるたびに、いまの作業場所を聞く（env! は、この台本を作ったときの場所のまま。組み立ての置き場〔CARGO_TARGET_DIR〕を分け合うと、別の作業場所へ写してしまう）
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR がありません");
    let root = Path::new(&dir);
    let nm = root.join("..").join("node_modules").join("@xterm");
    let vendor = root.join("ui").join("vendor");
    std::fs::create_dir_all(&vendor).expect("ui/vendor を作れません");
    for (from, to) in [("xterm/lib/xterm.js", "xterm.js"), ("xterm/css/xterm.css", "xterm.css"), ("addon-fit/lib/addon-fit.js", "addon-fit.js")] {
        let src = nm.join(from);
        if !src.exists() {
            panic!("{} がありません。リポジトリの直下で npm install をしてください", src.display());
        }
        std::fs::copy(&src, vendor.join(to)).expect("xterm を写せません");
        println!("cargo:rerun-if-changed={}", src.display());
    }
    println!("cargo:rerun-if-changed=ui");
    println!("cargo:rerun-if-changed=../CHANGELOG.md");
    tauri_build::build();
}
