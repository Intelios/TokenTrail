<h1 align="center">TokenTrail</h1>

<p align="center">
  One dashboard for all the AI tokens you burn while coding.
</p>

<p align="center">
  <img alt="License" src="https://img.shields.io/badge/license-MIT-black?style=flat-square">
  <img alt="Platform" src="https://img.shields.io/badge/platform-macOS%20%7C%20Windows-black?style=flat-square">
  <img alt="Built with" src="https://img.shields.io/badge/built%20with-Rust%20%2B%20Rune-black?style=flat-square">
</p>

---

TokenTrail is a desktop app that reads the usage logs your AI coding tools already write on your machine and turns them into a single, clear picture: tokens, estimated cost, models, projects and trends. No accounts, no setup: open it and your history is there.

![TokenTrail's overview, drawn with sample data](images/overview.png)

## Supported tools

| Tool | What is read |
| --- | --- |
| Claude Code | Session logs, including subagents |
| Codex | Sessions and subagent threads |
| WackCode | Its local usage ledger, never its chats ([details](docs/wackcode-usage-v1.md)) |
| OpenCode | Its local database |
| Antigravity | Conversations from the app and the CLI |
| Devin CLI | Its local session database |
| DeepSeek Harness | Session logs, including subagents |
| Vibe (Mistral) | Vibe 3 session journals, including subagents ([details](docs/vibe-integration.md)) |
| WorkBuddy (Tencent) | Session transcripts, including subagents ([details](docs/workbuddy-integration.md)) |
| Grok Build (formerly Cursor) | The agent-host daemon log, never its chats ([details](docs/grok-build-integration.md)) |
| WackChatter | Its usage ledger and libraries ([details](docs/wackchatter-integration.md)) |
| ZCode | Its local usage database |
| Gemini CLI | Session history |

A tool that isn't installed is skipped.

Many of these tools delete their own logs after a while. TokenTrail keeps its own copy of the usage, so your history outlives them, but it can only copy what is still there: open it now and then.

## What you get

- **Overview**: total tokens, estimated cost, cache use, your streak, every day by tool, and when you work
- **Models** and **Families**: every model and its maker, with a page for each and a leaderboard of who overtook whom
- **Projects**: usage by repository, following one that moves and folding its worktrees into it
- **Trends**: who has held the top six places, how each model's share has shifted, and tokens by month
- **Activity**: records, streaks, peak days and late nights
- **Compare**: two models side by side
- **WackCode** and **WackChatter**: a page each for what only they record
- **Settings**: merge or rename models, group projects, hide what you don't want to see, and export everything as CSV or JSON

Costs are estimates at API list prices, not what a subscription charges you. The prices come from [models.dev](https://models.dev), so a new model gets one without an update to TokenTrail.

## Private by design

- Your usage stays **on your machine**: no accounts, no telemetry, no cloud.
- TokenTrail downloads one thing: the public price list from [models.dev](https://models.dev), once a day, or hourly on the first day you use a model it has no price for. The request says which version of TokenTrail is asking and which list it already has, and nothing about you. You can turn it off in **Settings › Sources**.
- Your tools' files and databases are opened **read-only**. TokenTrail never writes to them.
- Your history lives in TokenTrail's own local database, which you can export at any time.

## Getting started

Download TokenTrail from the [Releases](../../releases) page. Not every release has installers; take the newest one that does.

- **macOS** (Apple Silicon, macOS 13 or later): open the `.dmg` and drag TokenTrail to Applications. The app isn't notarized, so macOS may block the first launch: open **System Settings › Privacy & Security** and choose **Open Anyway**.
- **Windows** (64-bit): run the `-setup.exe`. It installs for your user and opens TokenTrail. If SmartScreen appears, choose **More info › Run anyway**.

**Windows support in TokenTrail 2 is experimental.** It may work correctly, but it has not yet undergone thorough testing on Windows. For a proven Windows experience, use `tokentrail-1-legacy` or an earlier release.

TokenTrail then syncs in the background every 30 seconds while it is open.

### Coming from TokenTrail 1

The first launch copies your whole history across, with your model names, hidden models and projects. TokenTrail 1's own database is only read, never changed.

### Building from source

You'll need [Rust](https://rustup.rs); the right version installs itself on the first build.

```bash
cargo run --release -p tokentrail
```

Without `--release` you get a development build, which keeps its history in a separate database. To run the tests:

```bash
cargo test --workspace
```

## Built with

Rust, with a native interface drawn on the GPU by [Rune](https://github.com/anomalyco/rune), and SQLite.

## License

[MIT](LICENSE): do whatever you want with it. The model prices are from [models.dev](https://models.dev), also [MIT](crates/app/assets/LICENSE.models.dev). Most model logos are drawn by [Lobe Icons](https://github.com/lobehub/lobe-icons), [MIT](crates/app/assets/LICENSE.lobe-icons) too, and come through [WackCore](https://github.com/Intelios/WackCore). The logos are trademarks of their owners.
