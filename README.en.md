# BuildersLoop Hub

English ｜ [日本語](README.md)

**A Windows desktop app for running many projects in parallel with Claude Code.**

Hub puts per-project Claude Code sessions (the real `claude` CLI) side by side in one window, together with an in-app browser whose logins are isolated per project, and an MCP server that lets the agents coordinate with each other. You can start a whole team of sessions — "dev", "review", "security", "ops" — with one click and let them talk to each other while you stay in control of every approval.

> Current version: **V10.2** (v10.2.0, the Rust version; see [CHANGELOG.md](CHANGELOG.md)). Security fixes go into the latest version only ([SECURITY.md](SECURITY.md)). V8 is no longer supported; please use V10. License: [MIT](LICENSE). The executable includes the [Public Suffix List](https://publicsuffix.org/list/) (MPL-2.0), unmodified, through the [`psl`](https://crates.io/crates/psl) crate.
> The user interface is in Japanese for now. Contributions for English UI are welcome.

## Features
- **Per-project sessions**: real `claude` processes in ConPTY terminals, shown as tabs or a grid. Stopped sessions resume from the same conversation (`--resume`).
- **Presets and profiles**: saved prompts (presets) and sets of sessions to start together (profiles).
- **Per-project browser**: an in-app browser with cookies isolated per project. Agents can drive it through MCP.
- **Coordination board**: what each session is touching right now (`work_board`) and work claims (`work_claim`). Conflicts are flagged when two sessions touch the same file.
- **Roster and messaging**: every session is told its name, role and ID; sessions can message each other with `session_send` (with the sender shown). Hub verifies the sender with a per-session token (V9.1; messages spoofing another session are rejected). If the recipient is stopped, Hub holds the message and delivers it when that session starts (shown as 📨 in the UI).
- **CLAUDE.md management**: edit each project's instructions in the UI. Agents can only *propose* changes; a human reviews the diff and applies it.
- **Organization rules**: write rules once (e.g. "use only the work account") and Hub passes them to every session.
- **Setup agent**: a dedicated Claude Code session that configures Hub (projects, presets, profiles) through conversation.
- **MCP connections**: enable GitHub, Slack and other MCP servers per session. Secrets are stored encrypted with Windows DPAPI.
- **🏢 Office view** (V9.1): a top-down pixel-art office showing each session's state (typing while working, "!" when waiting for approval, break room when idle, trouble spot on crash). Switch between this and the normal view with one button. Rooms and desk islands grow automatically as you add projects and roles. Choose layout (by department / by project / open floor), theme (default, wood, night, future) and info panels (headcount, org, approval inbox, activity feed). When agents message each other (`session_send`), the sender walks over to the recipient's desk. Read-only view; adds no MCP tools.
  - **By department** (V10; default when a company-wide project is set, otherwise open floor): CEO office and meeting room on top; department rooms in the middle (Dev, QA, Security, Marketing — department head at the entrance, unit islands inside with unit chief and member desks); break room and trouble spot below. Unassigned sessions go into per-project rooms. Desks show the current order (`#<num> <title>`, red badge if stalled). During an executive meeting, the CEO, secretary and department heads gather in the meeting room. Ledger orders and reports show distinct badges so plain messages cannot spoof them. The org panel shows headcounts, open/stalled orders, items waiting for the owner, and meeting status (`ui:office` is UI-only; unit lists and counts come from the read-only `ui:officeOrg`; MCP is unchanged; agent-written text is rendered only as canvas text or `textContent`).
- **🏛 Company management** (V9.1+; company-wide org in V10): the human owner talks only to one company-wide CEO, and work flows CEO → department heads → unit chiefs → members. Unit chiefs spawn the members they need using models and effort levels allowed by the owner. Hub verifies reporting lines and records orders, reports and stage handoffs in a ledger (dev work always goes through QA). Daily reports and Hub-collected metrics (usage, models, spawned agents, rework) are reviewed by the CEO and department heads in executive meetings. Only the owner assigns roles. Goals, backlog, decisions, approvals and daily reports live as plain Markdown in each project's `company/` folder, and human tasks (goals, approvals, reports, emergency stop) are managed in the UI. You can also place an owner's **secretary** in the company-wide project to summarize reports, organize pending approvals and consult with the CEO (without approving, rejecting or stopping anything).
- **Launch settings and plan approval**: pick Claude Code's model, effort and mode per session or per department (⚙ in the UI and "🏛 経営" → department settings). With `mode` set to `plan`, the agent writes a plan and waits; Hub shows the plan text under "📝 計画の承認待ち" in "🏛 経営" (you answer using the terminal's prompt).

## Safety model
Hub's first rule: **an agent must never approve things on behalf of the human.**

- Agents (via MCP) **cannot send approval words** (y / yes / OK / はい …). While a permission prompt is on screen, Enter and typing are refused too. First prompts and held messages are not delivered while a confirmation prompt is on screen either. Right after a session starts (until it is ready for input), text from agents is held and Enter/keys are refused, so they cannot answer a confirmation (such as "trust this folder?") that appears a moment later. Hub also re-checks for a confirmation prompt just before it sends Enter (agent text that contains the wording of a confirmation prompt is refused up front, because it could not be told apart; agent text that contains control characters other than newline and tab is refused up front as well, and control characters are always stripped from text before it goes into the terminal, including the human's). Hub looks for a prompt both in the screen text and in the session state that Claude Code itself reports (`claude agents --json`, "waiting"); if either says a prompt is up, nothing is sent (with an older Claude Code that cannot report its state, only the screen text is used).
- Agents (via MCP) can create **Claude Code sessions only**. They cannot create or restart shell or custom-command sessions (including through `session_resume` and `profile_run`), and cannot type into shells the human opened (so MCP is never a way to run commands without Claude Code's permission prompt). The working folder must be inside the project's registered folders (the setup agent can register folders, but not the home folder, drive roots and the like).
- Text written by agents (first prompts from `session_create`, agent-made profiles, `setup_agent_start`, and agent-made presets even when the human clicks them) starts with a "【送信元：…】" (sender) header, so the receiving session can tell it apart from the human.
- Through Hub's MCP tools, agents **cannot change** CLAUDE.md, safety-related settings, organization rules or MCP connections. Only the human can, in the UI.
- The MCP server listens on `127.0.0.1` only, requires a bearer token, and rejects calls from browsers.
- The in-app browser denies page permission requests (camera, microphone, location, notifications and so on) by default.
- MCP browser tools (`browser_*`) can only access tabs belonging to that session's project, and only from sessions launched by Hub (Rust version).
- Hub's MCP folder tools (folder listing, reading CLAUDE.md and proposing changes) work only inside folders registered to a project. Drive roots, the home folder and its parents, `~\.claude`, Hub's data folders and network shares cannot be registered (junctions and links are checked by their real target). (What Claude Code itself can read is governed by Claude Code's own permission settings.)
- Hub never loosens Claude Code's permission settings (no `--dangerously-skip-permissions`).
- For company management (`company/`), **editing goals, approving, rejecting and triggering an emergency stop are human-only actions in the UI**. Hub records each line the human approves and instructs the CEO to act only on lines approved in the UI and not yet consumed (`approvedInHub`); each approval works once. Emergency stop is stored in Hub's data, and Hub refuses agent session starts, input and messages for any stopped project.

**These protections assume Claude Code's permission prompts are in use.** The limits above apply to Hub's MCP tools. What Claude Code's own tools (file edits, shell commands) may do is decided by Claude Code's permission settings. We also recommend not setting Hub's tools that drive other sessions (`session_create`, `session_send`, `session_resume`, `profile_run`) or the browser (`browser_*`) to "always allow", so that text planted in a web page (prompt injection) cannot pass instructions on to other sessions unnoticed.

Turning on the "CDP" setting (to let an external tool such as Playwright drive Hub's browser) opens a debugging port on `127.0.0.1:9333` with no token. Any program on this PC can then control Hub's windows. It is off by default; turn it on only when you need it.

See "安全の不変条件" in [CLAUDE.md](CLAUDE.md) for the full list. To report a vulnerability, follow [SECURITY.md](SECURITY.md).

## Requirements
- Windows 10 / 11 (x64)
- [Node.js](https://nodejs.org/) 22.12 or later
- [Claude Code](https://docs.claude.com/en/docs/claude-code) installed and logged in (`claude` on your PATH)
- [Rust](https://www.rust-lang.org/) (stable, MSVC) and the WebView2 runtime (included in Windows 10 and 11)

## Run from source
Build the exe of the current version (V10, the Rust version) and start it:
```
git clone https://github.com/buildersloop/hub.git
cd hub
npm install            # provides the UI parts (xterm)
cd hub-rs
cargo build --release  # target\release\buildersloop-hub-v10.exe
```
(`npm start` runs V8, the older Electron version. It is no longer supported and gets no security fixes; please use V10.)

First steps after starting the exe:
1. You start with one sample project ("はじめての事業") whose working folder is `~\BuildersLoopHub\general`. Open "🗂 事業の設定" (project settings) and set its name and working folder.
2. Optionally write rules for all sessions in "📜 組織のルール" (organization rules).
3. Start Claude Code with "＋ 新規セッション" (new session). Hub's MCP server is passed to the session automatically.
4. You can also ask "⚙ セットアップ担当" (setup agent) to configure things for you.

**Using the UI**
- Copy from a terminal: select by dragging, then press `Ctrl+C` or right-click. In Claude Code's full-screen view, copying inside Claude Code goes straight to the clipboard. If you cannot select, hold `Shift` while dragging. Paste with `Ctrl+V`, or right-click when nothing is selected (pasting text with a line break into a shell asks first, with right-click or Ctrl+V).
- In a command session, run scripts in the working folder with a path such as `.\start.bat` (a bare name is looked up only on PATH).
- "☰" at the top left folds the side panel. With many tabs, scroll the tab row with the mouse wheel (the colored edge of a tab is its project's color).
- Switch the side panel between "組織" (org) and "事業" (project) at the top (V10.1). Org view groups sessions by CEO/secretary, department heads and units (with unassigned sessions folded at the bottom), shows status, held messages and current order (`#<num>`, red if stalled), and includes a current-project selector at the top for browser isolation. Org view is the default when a company-wide project is set. Project presets, links and notes appear in project view and on the project screen in "🏛 経営".
- Everything waiting for your decision (pending approvals, plan approvals, org proposals, CLAUDE.md proposals, and meeting items for the owner) is grouped by type in "📥 決裁箱" (approval inbox) at the top of "🏛 経営" → "🏛 全体" (V10.1). Pending approvals are sorted into shelves with a `決-<num>` ID per line; summaries and recommendations are written by the CEO (AI), and you can open the full original text. The "🏛 経営" button shows separate counts for 📥 items to decide and ⚠ items to check (such as `[x]` lines without your approval record, or `[ ]` lines outside the pending section); marking a ⚠ item as seen clears the badge without approving it.
- If you enable "💬 会話での承認" (chat approval, off by default; requires the chat-approval note in organization rules), you can approve, reject or undo up to 5 items directly from the CEO session input by typing e.g. `決-12 承認` and pressing Enter (sensitive items such as money or public actions require the exact target shown in the inbox, e.g. `決-21 承認 先:…`; domains, URLs, addresses and `owner/repo` are typed without `先:`). Only a single line typed directly by hand is accepted (pasted text or extra text is ignored; close `@`/`/` completion popups first). Project name, working folder, color, notes, registered folders and CLAUDE.md are edited via "🗂 事業の設定" ("事業" tab in "🏛 経営").

To package an exe, see [docs/RELEASING.md](docs/RELEASING.md).

**Rust version (V9+)**
V9 rewrote Hub in Rust with Tauri 2 (`hub-rs/`, same for V10). It keeps the same UI, MCP tools and data format as V8 while staying lighter with many concurrent sessions. The "軽さ" button at the top shows memory usage and lighter-weight options (sleeping idle conversations, starting with Hub's MCP only, low-memory mode). See [docs/rust-v9.md](docs/rust-v9.md) for design and measurements.

**Chat log**
- **Location**: `log\<YYYY-MM-DD>.jsonl` next to the exe (one file per day, local date). If the app folder is not writable (e.g. Program Files), Hub writes to `%APPDATA%\buildersloop-hub-v<n>\log\` (`-v10` for V10).
- **What is saved**: human/Claude conversation text, tool **names only**, compaction markers, and agent-to-agent messages (`session_send`). Searchable and toggleable (on by default) in "📒 記録".
- **What is not saved**: tool arguments or results (`tool_result`), thinking, subagent/internal lines (`isSidechain`, `isMeta`), compaction summaries, Hub tokens, and MCP connection secrets.
- **Safety**: because logs may contain plain-text secrets pasted into chat, **MCP tools cannot read them** (UI only), and the `log` folder cannot be set as a working or registered folder. Be careful with backups and shared folders.

## Known limitations
- If your Windows user name contains non-ASCII characters or spaces, Hub cannot pass its data paths to Claude Code as arguments. Sessions then start without the identity file (roster, organization rules) and without Hub's MCP server, and Hub shows a notice. (The setup agent starts with its role sent as the first message, but without Hub's MCP tools.)
  - Workaround: in the UI, "MCP" → copy the command, and register Hub's MCP server with `claude mcp add` (user scope). Then every session can use it.
- In-app browser logins and MCP connection secrets are not carried over to a new version; enter them again.

## Where data lives
- `%APPDATA%\buildersloop-hub-v<n>\hub.json`: projects, sessions and settings (one folder per version; a new version copies the previous version's settings on first start).
- Conversations stay in Claude Code's usual place (`~\.claude\projects\…`). Hub reads those transcripts to build the coordination board.

### Regenerating the MCP token
`hub.json` holds Hub's shared MCP token. If it may have been seen by someone else or another AI (a screenshot or log showed it, or you lost the PC or drive), regenerate it:
1. In the UI, "MCP" → "🔑 合言葉を作り直す…" → read the note and press "作り直す". The old token stops working at once. The new token is not shown on screen or in logs.
2. Sessions that Hub starts use per-session tokens, so they keep working (the default once a version has been inherited). If Hub is set not to pass its MCP server to sessions, restart the running sessions after step 3 (sessions started with "Hub の MCP だけ" use per-session tokens and keep working).
3. Re-register anything you added outside Hub with `claude mcp add`: "コマンドをコピー" → in a terminal, `claude mcp remove buildersloop-hub -s user` → run the copied command → restart that Claude Code → copy some other text to overwrite the clipboard (if you use clipboard history, Win+V, delete that entry too).
- Only a person pressing the button can regenerate the token. No MCP tool can regenerate or read it.

## Feedback and contributing
- Feature requests and bugs: [Issues](https://github.com/buildersloop/hub/issues) (English or Japanese is fine).
- How to send changes: [CONTRIBUTING.md](CONTRIBUTING.md).
