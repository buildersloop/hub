// 画面の部品（xterm）を、npm の部品から ui/vendor に写してから、Tauri の準備をする。
use std::path::Path;

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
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
