<p align="center">
  <img src="docs/assets/megamail-hero.svg" alt="MegaMail — Native GPU-Accelerated Rust Email Client" width="100%" />
</p>

<p align="center">
  <a href="https://github.com/DerpcatMusic/MegaMail/releases/latest"><img src="https://img.shields.io/github/v/release/DerpcatMusic/MegaMail?style=for-the-badge&color=3b82f6" alt="Latest Release" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-AGPL--3.0--or--later-22c55e?style=for-the-badge" alt="License: AGPL-3.0-or-later" /></a>
  <img src="https://img.shields.io/badge/Rust-Edition%202024-f97316?style=for-the-badge&logo=rust&logoColor=white" alt="Rust Edition 2024" />
  <img src="https://img.shields.io/badge/UI-GPUI%20Kit%20%2B%20Blitz-06b6d4?style=for-the-badge" alt="GPUI Kit + Blitz" />
  <img src="https://img.shields.io/badge/AI-23%20MCP%20Tools-a855f7?style=for-the-badge" alt="23 MCP Tools" />
</p>

<p align="center">
  <strong>A blazing-fast, Linux-first native email client written in pure Rust.</strong><br />
  GPU-accelerated GPUI interface · Pure-Rust Blitz HTML engine (zero Electron, zero WebKitGTK) · Side-by-side owner Catch-up · Built-in AI MCP server.
</p>

---

<p align="center">
  <img src="docs/assets/screenshot-inbox.png" alt="MegaMail Inbox and Blitz HTML Reader" width="100%" />
</p>

## Why MegaMail?

Most modern desktop email clients wrap a 400 MB browser inside Electron or struggle with sluggish webviews. **MegaMail** compiles to a single native Rust binary powered by **GPUI** (hardware-accelerated GPU rendering) and **Dioxus Blitz** (Firefox Stylo CSS + Taffy layout + Parley text shaping + Vello rasterization) — giving you instant keyboard triage, native HTML newsletters with reversible Auto-Dark mode, and a built-in Model Context Protocol (MCP) server for AI assistants.

### Measured Release Performance

Measured on `v2.1.0` (`--release`, Linux x86_64) via built-in test benchmarks (`cargo test --manifest-path apps/megamail/Cargo.toml --release -- --nocapture perf_`):

| Operation | Measured Latency | Architecture |
| --- | ---: | --- |
| **Cold HTML email render** (Stylo + Taffy + Parley + Auto-Dark + Vello) | **4.93 ms** | Shared process-wide `parley::FontContext`, cached UA sheets, reused Vello tile renderer |
| **Cached HTML tile hit** (revisit or prefetched `J`/`K`) | **0.07 µs** *(70 ns)* | Byte-budgeted GPU `RenderImage` LRU + background next-thread prefetch |
| **Warm recompute (5,000 threads)** | **1.31 ms** | Zero-clone `Arc<ThreadRow>` views & cached group snapshots |
| **Group by sender (5,000 threads)** | **2.20 ms** | Incremental view rebuilds & independent sort/group modes |
| **5× inbox split counts** | **0.03 µs** *(30 ns)* | O(1) incremental counters |
| **SQLite local cache** | **WAL + mmap** | `PRAGMA synchronous = NORMAL`, 128 MiB mmap, 32 MiB page cache, off-UI-thread queries |

---

## Highlights

### Side-by-Side Catch-Up & Business Triage
Scrub through **Needs a Decision**, **Owe Reply**, **Waiting on Others**, **Deadlines**, **Paper Trail** (invoices, receipts, failed charges tracked per document), and your **Agent Review Queue** — right beside the live thread reader without ever losing your place.

<p align="center">
  <img src="docs/assets/screenshot-catchup.png" alt="MegaMail Side-by-Side Catch-up Workspace" width="100%" />
</p>

### Native Composer, Resizable Pop-Out & Rich Templates
Write in a docked drawer or pop out into a true resizable native OS window with remembered geometry, inline formatting (`Ctrl+B` / `Ctrl+I` / `Ctrl+U`), editable **Recipient View** preview, compact Signature Studio, reusable variable templates, recoverable mass campaigns, and Undo-Send countdowns that preserve your full editable draft.

<p align="center">
  <img src="docs/assets/screenshot-compose.png" alt="MegaMail Native Rich Composer" width="100%" />
</p>

### Everything Else Under the Hood
- **Pure-Rust HTML Email Engine (Blitz):** Full CSS flexbox/grid/table layout, HiDPI vertical GPU tile strips (`1024 px`), reversible WCAG-checked **Auto-Dark Mode**, remote-image privacy blocking with per-message *Load once* / *Always allow sender*, link tracking-parameter stripping, and native click-drag text selection.
- **ProtonMail-Style Group Mega-List:** Group by sender or type while sorting by latest activity; click a group to open the latest message, toggle **All N** for a full-pane group stream, or expand inline chevrons without losing reader scroll.
- **Smart Replies & Provenance:** Shared desktop/MCP `Reply-To` routing with organizational-domain matching (no false-positive banners on `mail@notifications.example.com` → `support@example.com`), DMARC verification, and quoted conversation history.
- **Safe Bulk Unsubscribe & Paper Trail:** Scoped strictly to reviewed sender lists per account — protects receipts and invoices from accidental sweeps.
- **Live Adaptive Theme Engine:** Dark/light presets, live accent & surface color pickers, adjustable corner radii, density, UI scale, and custom local typography (`$MEGAMAIL_FONT_DIR` or `~/.local/share/megamail/fonts/`, with bundled open-source **Geist** fallback).
- **One-Click Thunderbird Account Import:** Discovers real IMAP accounts from standard Linux Thunderbird profiles in a private read-only copy without modifying your Thunderbird profile.

---

## Built-in AI Server (MCP)

`megamail mcp` exposes **23 Model Context Protocol tools** (or **11 read-only tools** with `--read-only`) over stdio using your local accounts and SQLite cache:

```sh
# Claude Code
claude mcp add megamail -s user -- megamail mcp

# Read-only mode (inspection & search only, zero mutations)
claude mcp add megamail-ro -s user -- megamail mcp --read-only
```

For Claude Desktop (`claude_desktop_config.json`):

```json
{
  "mcpServers": {
    "megamail": {
      "command": "megamail",
      "args": ["mcp"]
    }
  }
}
```

- **Read without mutating:** `peek_message` inspects mail without marking it read; `search_messages` searches `folder`, `all_folders`, or `local_cache` with typo tolerance (`allow_typos`) while keeping addresses, IDs, and quoted phrases exact.
- **Safe-by-default replies:** `prepare_reply` stages a quoted reply in the desktop review queue; `reply` saves to Drafts by default (`draft=false` required for explicit send, plus `confirm_to` / `confirm_cc` guards for redirected or copied recipients).
- **Attachments:** every compose tool (`send_message`, `reply`, `prepare_reply`, `forward`, `save_draft`, `stage_draft_for_review`, `stage_template_draft`, and `send_mass_email`) takes `attachments` (absolute paths, 25 MB total; Microsoft Graph MIME uploads have a smaller provider limit). Staged files are copied, so a review draft keeps them after the original is deleted. `forward` carries the original's files, `read_message` / `peek_message` list a message's files, and `download_attachments` saves them (never overwriting, never for encrypted mail).
- **Templates & automation:** `save_template`, `render_template`, `stage_template_draft`, and `replay_draft_automation` (previews matches by default; `apply=true` stages drafts for human review and never auto-sends).

---

## Quick Start

### 1. Download a Prebuilt Linux Binary (`x86_64` / `aarch64`)

Grab the latest archive from **[GitHub Releases](https://github.com/DerpcatMusic/MegaMail/releases/latest)**:

```sh
# Example for Linux x86_64:
tar -xzf megamail-v2.1.0-linux-x86_64.tar.gz
cd megamail-v2.1.0-linux-x86_64
./install.sh
```

Try the offline interactive sandbox immediately without adding an account:

```sh
megamail --demo
```

### 2. Build from Source

Requires Rust stable (`edition = 2024`) and standard Linux Wayland/X11/SQLite dev libraries (`clang`, `pkg-config`, `libfontconfig-dev`, `libwayland-dev`, `libxkbcommon-dev`, `libxkbcommon-x11-dev`, `libxcb-xkb-dev`, `libx11-xcb-dev`, `libssl-dev`, `libzstd-dev`, `libdbus-1-dev`, `libglib2.0-dev`, `libsqlite3-dev`):

```sh
git clone https://github.com/DerpcatMusic/MegaMail.git
cd MegaMail
cargo build --manifest-path apps/megamail/Cargo.toml --release --locked
install -Dm755 target/release/megamail ~/.local/bin/megamail
```

### CLI Usage

```text
megamail                  Launch MegaMail desktop UI
megamail --demo           Launch with built-in offline demo mailbox
megamail organize         Preview server-side Auto-Rules (add --apply to execute)
megamail mcp              Run MCP stdio server (23 tools)
megamail mcp --read-only  Run MCP stdio server in read-only mode (11 tools)
megamail --help           Show usage help
```

---

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `J` / `K` or `↓` / `↑` | Next / previous conversation |
| `E` | Done / Archive |
| `R` / `A` / `F` | Reply / Reply All / Forward |
| `Ctrl+N` | Compose new message (or resume parked draft) |
| `/` or `Ctrl+K` | Search mail / Command palette |
| `Ctrl+Shift+L` | All Inboxes |
| `Ctrl+Alt+S` | Sort by sender |
| `Ctrl+B` / `Ctrl+I` / `Ctrl+U` | Bold / Italic / Underline in Composer |
| `Ctrl+Enter` | Send message (with Undo countdown) |

See [docs/KEYBOARD_SHORTCUTS.md](docs/KEYBOARD_SHORTCUTS.md) and [docs/MAIL_COMFORT_CHECKLIST.md](docs/MAIL_COMFORT_CHECKLIST.md) for full details.

---

## Architecture & Security

- **App crate:** [`apps/megamail/`](apps/megamail/) — GPUI Kit 1.1 shell, Blitz HTML renderer, Catch-up engine, Composer, and MCP server.
- **Core crate:** [`crates/mail-core/`](crates/mail-core/) — IMAP/SMTP/JMAP protocol workers, OAuth2, SQLite WAL cache, MIME/PGP handling, and isolated MegaMail profile paths (`~/.config/megamail`, `~/.local/share/megamail`).
- **Privacy guarantees:** Remote images blocked by default; encrypted mail excluded from disk cache; TLS/OAuth validation; OS keyring secrets (`secret-service`); never mutates existing Hylki or Thunderbird profiles.
- **Docs:** [Architecture](docs/MEGAMAIL_ARCHITECTURE.md) · [Visual Contract](DESIGN.md) · [Security](docs/SECURITY.md) · [Validation](docs/MEGAMAIL_VALIDATION.md) · [Research Index](docs/research/README.md)

---

## Upstream & License

MegaMail is a history-preserving fork of **[Hylki](https://github.com/hyprlab/hylki)** (forked at commit `43f2d4665f01a1f0ef4474d719179b8e5b61471c`; the upstream GTK crate in `src/` and [upstream README](docs/HYLKI_UPSTREAM_README.md) remain preserved).

MegaMail is licensed under **AGPL-3.0-or-later**. See [LICENSE](LICENSE), [docs/LICENSE.md](docs/LICENSE.md), and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for Zeron (MIT), Lucide (ISC), and Geist (SIL OFL) attribution.
