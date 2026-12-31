# 版の出し方（Releasing）

## 版の名前
- `package.json` の `hubVersion`（例：`V9`）が版の名前。ウィンドウの題名・データの置き場（`%APPDATA%\buildersloop-hub-v9`）・MCP のポート（17890＋9）に使われる。
- `version` は `<n>.<小さな修正>.0`。V9 は `9.0.0`、V9 の小さな修正は `9.1.0`。小さな修正では `hubVersion` を変えない（データとポートを、そのまま使う）。

## 1 版の流れ
1. **範囲を決める**：マイルストーン（例：V9）に入れる Issue を選ぶ。持ち主が決める。
2. **作る**：Issue ごとにブランチ → PR。AI のレビューと安全の検査が通れば `main` へ（外の人の PR は、持ち主が見てから）。
3. **版の準備**（PR 1 つ）：
   - V8（Electron）：`package.json` の `hubVersion` と `version` を上げる。Rust 版（V9 以降）：`hub-rs/src/main.rs` の `HUB_VERSION`・`VER_N` と、`hub-rs/Cargo.toml`・`hub-rs/tauri.conf.json` の `version` を上げる（`package.json` は V8 のまま変えない）。
   - `CHANGELOG.md` に、`## V9（9.0.0）— …` の節を作り、変更点と「入れ替えるとき」の注意を書く。節の中の `- **太字**` の項目（上から 3 つ）が、前の版から入れ替えた初回の、起動時のお知らせになる。節や太字の項目が無いと、単体試験が落ちる。
   - Rust 版（V9 以降）：作っているあいだは「## 次の版（まだ出していない）」に書き、`hub-rs/src/changelog.rs` の `UNRELEASED_BUILDS` に版の名前を入れる。出すときに、その節を「## V<n>（<n>.0.0）— …」に直し（頭に「大きな変更」の太字 3 つと「入れ替えるとき」）、`UNRELEASED_BUILDS` から外す。
   - Rust 版の小さな修正の版（V10.1 など）：`HUB_VERSION`・`VER_N` は変えない（データの置き場とポートは前の版と同じ。同時には動かせない）。`hub-rs/Cargo.toml`・`hub-rs/tauri.conf.json` の `version` だけを `<n>.<m>.0` に上げ、節は「## V<n>.<m>（<n>.<m>.0）— …」。`hub-rs/src/changelog.rs` に、その版の起動時のお知らせの試験を足す。exe の名前は `buildersloop-hub-v<n>.exe` のまま、`V<n>.<m>` のフォルダに置く。
   - `npm test` と `npm run e2e` が通ること。
4. **ビルド**：版ごとに、別のフォルダへ（起動中の exe は上書きできないため）。**Git Bash で**実行する（PowerShell・cmd からだと、`npx.cmd` を通るため、`|` と `^` が cmd に解釈されて壊れる）。
   ```
   npx --yes @electron/packager@20.3.0 . Buildersloop-hub-v9 --platform=win32 --arch=x64 --out=<出力先>/V9 --overwrite --asar=false --prune=true --ignore='^/(test|smoke|private|docs|[.]github)' --ignore='^/CLAUDE[.]local[.]md$' --ignore='[.]last-sessions$' --ignore='[.]log$' --ignore='^/smoke[.](err|out)$'
   ```
   - ビルドの道具は、版を固定する（いまは 20.3.0）。上げるときは、試験してから。
   - 作業フォルダには、git に入れないファイル（`private/`・`CLAUDE.local.md` など）もある。`--ignore` で exe に入れない。ビルドのあと、出力の `resources\app` に、それらが無いことを確かめる。
   - できた exe を、`E2E_EXE=<exe のパス> node test/e2e.js` で試験する。
5. **リリース**：GitHub のタグ（`v9.0.0`）とリリースを作り、CHANGELOG の該当の節を本文にする。**リリースの作成・公開は、持ち主の名指しの承認のあと。**
6. **入れ替え**：持ち主が行う。動いているセッションが終わってから、新しい版を起動する。

## Rust 版（V9 以降）のビルド
V9 からは、Rust 版（`hub-rs/`）を配る。版の名前は `hub-rs/src/main.rs` の `HUB_VERSION`・`VER_N`、版の番号は `hub-rs/Cargo.toml` と `hub-rs/tauri.conf.json` の `version`。
1. リポジトリの直下で `npm ci`（`package-lock.json` のとおりの部品だけを入れるため。画面の xterm を `node_modules` から写すため）。
2. `cd hub-rs` → `cargo test --locked`（単体）→ リポジトリの直下に戻って `node test/build-release.js`（中身は `cargo build --release --locked` に、パスの置き換えを足したもの。`--locked` は、`Cargo.lock` のとおりの部品だけで組み立てるため。`cargo test` にも付ける：付けないと、`Cargo.toml` とずれているときに `Cargo.lock` を黙って書き換え、そのあとの `--locked` の組み立てが通ってしまう）。できるのは `hub-rs\target\release\buildersloop-hub-v<n>.exe`（V10 なら `-v10`）（exe 1 つ。WebView2 は Windows のものを使う）。
   - **配る exe は、`cargo build` を直に打たず、この台本で作る**：exe に入る場所の文字（panic の場所など）の、部品の置き場（`CARGO_HOME`）・リポジトリ・外の出力先を、`/cargo`・`/hub`・`/target` に置き換える（`--remap-path-prefix`）。組み立てた PC の利用者名・フォルダの名前を、exe に入れないため。出力先を変えるときは、`node test/build-release.js --target-dir <場所>`。`RUSTFLAGS` が入っていると、混ざらないよう止まる。`TAURI_CONFIG` が入っていても止まる（空でも。tauri が `tauri.conf.json` に重ねるので、確かめていない設定が exe に入りうるため）。台本は置き換えを `CARGO_ENCODED_RUSTFLAGS` で渡すので、`.cargo/config(.toml)` の `rustflags` は使われない（いまは、どこにも無い）。config に `rustflags` を足すときは、台本にも足す。
   - **組み立ては、利用者のフォルダ（`C:\Users\…`）の外で行う**：リポジトリと出力先を、利用者名の入らない場所（例：`D:\` の下のフォルダ）に置く。**組み立てたフォルダの場所（`<リポジトリ>\hub-rs`）が、1 回 exe に入る**（tauri が、いまの組み立て方で、設定のフォルダの場所を文字で入れる。上の置き換えは効かない）。だから、名前・メール・事業名の入らない専用の場所（例：`D:\hub-build`）で組み立てる。`tauri.conf.json` に `devUrl`・`devCsp` は書かない（いまの組み立て方では、配る exe でもそちらが使われるため。単体試験が見る）。
   - **配る exe は、`--features test-hooks` を付けずに作る**（付けると、試験用のしかけ〔画面で JavaScript を動かす〕が入る。付けた版は、計測などの手元の試験だけに使う）。
   - 先に、公開の接尾辞の一覧（部品 `psl`。一覧は部品の版に入っている）を新しくする：`hub-rs/Cargo.toml` の `psl = "=…"` を、crates.io のいちばん新しい版に書き換え、`cargo test` を流して、`Cargo.lock` と一緒に PR で入れる。この部品は、自動で数日ごとに版が出るので、上げるたびに前の版と比べて確かめ、PR に書く：① 持ち主が同じ ② `build = false` と `#![forbid(unsafe_code)]` のまま ③ 依存が `psl-types` だけ ④ 変わったのが `data/rules.txt` と `src/list.rs`（と版の番号）だけ。違えば、上げずに中を見る。
   - 画面（WebView2）の起動の設定の環境変数（`WEBVIEW2_…`）を使うのも、試験用の版だけ。配る exe は、起動のときに外す。
   - `npm ci` か `--locked` が失敗したら、記録（lock のファイル）を書き換えて通さず、止めて、何が違うかを確かめる。
3. 通しの試験は、2 つの exe に流す。
   - **試験用の版**（すべての試験。画面に打鍵を送る試験を含む）：`cargo build --release --locked --features test-hooks --target-dir target/hooks` → `E2E_EXE=<target/hooks/release の exe> node test/e2e.js`
   - **配る exe**（同じ試験から、画面に打鍵を送るものを除く。画面の起動の設定を環境から受け取らないことも確かめる）：`E2E_EXE=<配る exe> E2E_SHIP=1 node test/e2e.js`
   - 試験用の版を、配るフォルダに写さない（試験用の版は、起動のたびに「試験用に作った版」と画面に出す）。
   - 配る exe を、出す前に `node test/release-check.js <配る exe> <PDB>` で確かめる。「よい」（値 0）が出るまで出さない。exe の中に、利用者のフォルダのパス（`\Users\`）が 0 か所、部品の置き場（`CARGO_HOME`）の実のパスが 0 回、リポジトリの実のパスが tauri の入れる 1 回（`<リポジトリの実のパス>\hub-rs` と字がぴったり同じもの）だけで、PDB が同じ組み立てで、Hub の関数の名前が入っていることを見る（読むだけ。見つけた利用者のフォルダのパスは、利用者名を伏せて出し、リポジトリと部品の置き場は、数だけを出す）。許した 1 回の字に、利用者名・メールの形・手元の禁止語（`private/forbidden-words.txt`）が入っていれば「よくない」。このファイルが無いときは「見ていません」と出るので、組み立てる場所のリポジトリにも置いてから流す。組み立てたのと同じリポジトリで、同じ `CARGO_HOME` のまま動かす。
   - 2 つの exe を組み立てたら、リポジトリの直下で `git diff --exit-code HEAD -- package-lock.json hub-rs/Cargo.lock` を流し、lock のファイルが 1 バイトも変わっていないことを見る（`HEAD` を付けて、`git add` 済みの変更も見る）（変わっていれば止める。どの手順が書き換えても、ここで気づける）。
4. 版ごとのフォルダ（例：`<出力先>\V9\`）に exe を写す。起動中の exe は上書きできない。
5. 配る exe と同じ組み立ての PDB（`hub-rs/target/release/buildersloop_hub_v<n>.pdb`。`--target-dir`〔`CARGO_TARGET_DIR`〕を変えたときは、その下の `release`）を、公開しない所（git に入れないフォルダ。例：`private/pdb/<版>/`）に写して残す。
   - Hub が落ちてメモリの写し（ダンプ）が取れたとき、落ちた所を読む手がかりにするため。同じ組み立ての PDB でないと読めない。
   - `[profile.release]` は `debug = "line-tables-only"`：PDB に、Hub の本体と部品（tauri など）の関数の名前と行が入る（exe には入らない）。v10.2.0 までの PDB は debug なしの組み立てなので、std・WebView2 の読み込みなどの関数の名前と、exe の中の位置までしか分からない。
   - 次の組み立てで上書きされるので、出すたびに写す。写した PDB が exe と同じ組み立てかは、`node test/pdb-id.js <exe> <PDB>` で照らす（exe の中の記録〔RSDS〕と PDB の GUID・age が合えば「合う」と出る）。
   - PDB は、リリースに付けない・リポジトリに入れない（組み立てた PC のパスが入る）。シンボルサーバーや、外の解析のサービスにも上げない（メモリの写しと組で外に出すことにつながるため。写しには、合言葉や画面の文が入りうる）。

## 入れ替えのしくみ
- 新しい版を初めて起動すると、直前の版（無ければ、それより前の版・版のない旧版）の `hub.json` をコピーする。元のデータは変えない。
- 合言葉（トークン）とポートは、新しい版のものに作り直す。新しい版で起動・再開したセッションには、新しい版の MCP が渡る。
- 古い版も、そのまま動かせる。ただし、**同じ会話（セッション）を、2 つの Hub で同時に再開しない**（同じ記録に、同時に書いてしまう）。
- **経営の台帳を使う事業は、2 つの版の Hub で同時に動かさない**（指示・報告が台帳ごとに分かれるため。引き継いだ `hub.json` も同じ作業フォルダを指すので、指示書〔`company/tasks/`〕も、両方の Hub が書く）。
- 手元の試験（`cargo test`・`npm test`・通しの試験）は、一時のフォルダのデータと作業フォルダで動き、本物の事業の作業フォルダ（`company/tasks/` を含む）を開かない。次の 2 つは、本物の作業フォルダに書きうるので、PR を試す Hub には使わない（使うなら、事業の作業フォルダも一時のフォルダにしたデータで起動する）：
  - 組み立てた exe を、`BL_HUB_USERDATA` なしで起動する（その版のデータの置き場、つまり、いま使っている Hub と同じデータを開く。同じデータの Hub が動いている間は、起動できない）。
  - 本物の `hub.json` を写して、`BL_HUB_USERDATA` で起動する（写した事業は、もとの作業フォルダを指すので、見回りが指示書を書く）。
- 入れ替えると、Hub の中で動いている会話も止まる。Hub の中の会話から入れ替えるときは、先に、会話の保存と、再開の手順を確かめる。
- 新しい版を初めて起動したあとで、古い版で設定を変えても、新しい版には入らない（コピーは初回だけ）。

## 引き継がれないもの（いまの限界）
- アプリ内ブラウザのログイン（Cookie）は、版ごとに別。新しい版では、ログインし直す。
- MCP の接続の秘密の値（トークンなど）。暗号化の鍵が、データのフォルダごとに違うため、新しい版では読めない。初回の起動で消し、画面に「入れ直してください」と出す。接続の定義（名前・URL など）は引き継ぐ。
- 元のデータ（hub.json）が読めない版は、飛ばして、その前の版から引き継ぐ。
