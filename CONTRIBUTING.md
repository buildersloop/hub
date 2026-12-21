# 参加のしかた（Contributing）

日本語でも英語でも大丈夫です。Japanese or English is fine.

## 要望・不具合
- [Issue](https://github.com/buildersloop/hub/issues) に、テンプレートに沿って書いてください。
- 版ごとのマイルストーン（V9・V10…）に振り分けて、まとめて出します。
- 弱点（セキュリティ）は、Issue ではなく [SECURITY.md](SECURITY.md) の方法で。

## 変更（PR）の出し方
1. Issue で、何を変えるかを先に相談してください（小さな修正は、いきなり PR でも大丈夫です）。
2. ブランチを作り、変更します。
3. 試験を通します：
   ```
   npm install                                    # 画面の部品（xterm）を写すため。cargo の前に要る
   npm test                                       # 単体（公開するファイルの検査を含む）
   cargo test --manifest-path hub-rs/Cargo.toml   # Rust 版（hub-rs/）の単体
   ```
   - 通しの試験は、試験用の版（`--features test-hooks` を付けて作った exe）を `E2E_EXE` で指定して流します。作り方：`cargo build --release --features test-hooks --manifest-path hub-rs/Cargo.toml --target-dir hub-rs/target/hooks`。流し方（Git Bash）：`E2E_EXE=hub-rs/target/hooks/release/buildersloop-hub-v10.exe npm run e2e`（PowerShell では `$env:E2E_EXE="hub-rs/target/hooks/release/buildersloop-hub-v10.exe"; npm run e2e`）。
   - `E2E_EXE` を付けずに `npm run e2e` を流すと、サポート外の V8（Electron 版）が起動します。V10 の変更の試験にはなりません。
   - 試験用の版は、配らないでください。ふだんの仕事にも使わないでください（試験用のしかけが入るため）。配る exe の作り方は [docs/RELEASING.md](docs/RELEASING.md)。
4. PR に、何を・なぜ・どう試したかを書きます。画面が変わるときは、画像を付けてください。

## 守ってほしいこと
- **[CLAUDE.md](CLAUDE.md) の「弱めてはいけない安全の不変条件」を、弱めないでください。** 迷ったら、PR に「安全に関わる」と書いてください。
- MCP に、書き込み・承認・秘密の値を扱うツールを足さないでください（人が画面で行う操作にします）。
- 個人のパス・アカウント名・秘密の値を、コード・試験・文書に書かないでください（単体テストが検査します）。
- 依存するライブラリを足すときは、ライセンス（MIT・Apache-2.0・BSD など）を確かめてください。

## 合流の決まり
- 持ち主以外からの PR は、持ち主が見てから合流します。
- 版の変更点は、合流のときに `CHANGELOG.md` に書きます。

By contributing, you agree that your contributions are licensed under the [MIT License](LICENSE).

## In English (summary)
- **Issues & bugs**: Use the [Issue](https://github.com/buildersloop/hub/issues) templates. Work is grouped by version milestone (V9, V10, ...). For security vulnerabilities, follow [SECURITY.md](SECURITY.md) instead of opening an issue.
- **Pull requests**: Discuss changes in an Issue first (small fixes can go straight to a PR). Create a branch, make your changes, and run tests:
  ```
  npm install                                    # copies UI assets (xterm); required before cargo
  npm test                                       # unit tests (including published-file checks)
  cargo test --manifest-path hub-rs/Cargo.toml   # Rust (hub-rs/) unit tests
  ```
  For E2E tests, build with `--features test-hooks` and pass it via `E2E_EXE`: `cargo build --release --features test-hooks --manifest-path hub-rs/Cargo.toml --target-dir hub-rs/target/hooks`, then in Git Bash: `E2E_EXE=hub-rs/target/hooks/release/buildersloop-hub-v10.exe npm run e2e` (in PowerShell: `$env:E2E_EXE="hub-rs/target/hooks/release/buildersloop-hub-v10.exe"; npm run e2e`). Running `npm run e2e` without `E2E_EXE` launches unsupported V8 (Electron), not V10. Do not distribute the `test-hooks` build or use it for everyday work (see [docs/RELEASING.md](docs/RELEASING.md) for release builds).
  In the PR, describe what changed, why, and how you tested it (attach screenshots for UI changes).
- **Rules**: Do not weaken the security invariants in [CLAUDE.md](CLAUDE.md) (if unsure, note that the PR touches security). Do not add MCP tools that write, approve, or handle secrets (those stay UI-only). Never commit personal paths, account names, or secrets in code, tests, or docs (checked by unit tests). Check licenses (MIT, Apache-2.0, BSD, etc.) before adding dependencies.
- **Merging**: PRs from outside contributors are reviewed by the owner before merging. Version changes are recorded in `CHANGELOG.md` on merge.
