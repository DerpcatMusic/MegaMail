//! MegaMail desktop entrypoint: CLI dispatch (`mcp`, `--demo`, `--help`) and GPUI Kit 1.1 +
//! GPUI Fast + GPUI WebView application boot.

mod store;
mod ui;
mod views;

use gpui_kit::{AppContext as _, KeyBinding, TaskExt as _, WindowBounds, WindowOptions, px, size};

use crate::store::{MailStore, run_mcp_stdio};
use crate::views::workspace::WorkspaceView;
use crate::views::{
    Archive, BackToList, Compose, CycleLayout, CycleReaderMode, Escape, FocusSearch, Forward,
    NextThread, OpenPalette, OpenSettings, OpenThread, PrevThread, Reply, ReplyAll, ScreenerAllow,
    ScreenerBlock, SyncNow, ToggleNav, ToggleRead, ToggleShortcuts, ToggleStar, Trash, Undo,
    Unsubscribe,
};

const USAGE: &str = "\
MegaMail — Linux-first native email client (GPUI Fast + Adobe Spectrum 2)

Usage:
  megamail              Launch MegaMail desktop UI
  megamail --demo       Launch with built-in demo mailbox
  megamail mcp          Run MCP stdio server
  megamail mcp --read-only
                        Run MCP stdio server in read-only mode
  megamail --help       Show this help text
";

fn bind_shortcuts(cx: &mut gpui_kit::App) {
    cx.bind_keys([
        KeyBinding::new("j", NextThread, Some("Workspace && !Input")),
        KeyBinding::new("down", NextThread, Some("Workspace && !Input")),
        KeyBinding::new("k", PrevThread, Some("Workspace && !Input")),
        KeyBinding::new("up", PrevThread, Some("Workspace && !Input")),
        KeyBinding::new("enter", OpenThread, Some("Workspace && !Input")),
        KeyBinding::new("backspace", BackToList, Some("Workspace && !Input")),
        KeyBinding::new("escape", Escape, Some("Workspace")),
        KeyBinding::new("e", Archive, Some("Workspace && !Input")),
        KeyBinding::new("#", Trash, Some("Workspace && !Input")),
        KeyBinding::new("s", ToggleStar, Some("Workspace && !Input")),
        KeyBinding::new("u", ToggleRead, Some("Workspace && !Input")),
        KeyBinding::new("c", Compose, Some("Workspace && !Input")),
        KeyBinding::new("r", Reply, Some("Workspace && !Input")),
        KeyBinding::new("a", ReplyAll, Some("Workspace && !Input")),
        KeyBinding::new("f", Forward, Some("Workspace && !Input")),
        KeyBinding::new("y", ScreenerAllow, Some("Workspace && !Input")),
        KeyBinding::new("n", ScreenerBlock, Some("Workspace && !Input")),
        KeyBinding::new("f8", CycleLayout, Some("Workspace")),
        KeyBinding::new("v", CycleReaderMode, Some("Workspace && !Input")),
        KeyBinding::new("ctrl-b", ToggleNav, Some("Workspace")),
        KeyBinding::new("ctrl-k", OpenPalette, Some("Workspace")),
        KeyBinding::new("ctrl-,", OpenSettings, Some("Workspace")),
        KeyBinding::new("/", FocusSearch, Some("Workspace && !Input")),
        KeyBinding::new("ctrl-u", Unsubscribe, Some("Workspace")),
        KeyBinding::new("z", Undo, Some("Workspace && !Input")),
        KeyBinding::new("?", ToggleShortcuts, Some("Workspace && !Input")),
        KeyBinding::new("ctrl-r", SyncNow, Some("Workspace")),
    ]);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.iter().any(|a| a == "-h" || a == "--help") {
        print!("{USAGE}");
        return;
    }

    if args.first().map(String::as_str) == Some("mcp") {
        let read_only = args.iter().any(|a| a == "--read-only");
        std::process::exit(run_mcp_stdio(read_only));
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let demo = args.iter().any(|a| a == "--demo");

    // WebKitGTK embeds into X11 / XWayland windows on Linux; GPUI Kit 1.1 exposes
    // `platform::linux(WindowingModes::X11)` so `gpui-webview` works cleanly under Wayland too.
    #[cfg(target_os = "linux")]
    let app = gpui_kit::platform::linux(gpui_kit::WindowingModes::X11);
    #[cfg(not(target_os = "linux"))]
    let app = gpui_kit::application();

    // Always bundle `gpui_kit::assets::Assets` so outline icons never render blank.
    app.with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        bind_shortcuts(cx);

        let window_options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(
                None,
                size(px(1280.0), px(820.0)),
                cx,
            )),
            ..Default::default()
        };

        // `gpui_kit::open_window` wraps the returned view inside `gpui_kit::component::Root`.
        gpui_kit::open_window(window_options, cx, move |window, cx| {
            let store = cx.new(|_| MailStore::new(demo));
            cx.new(|cx| WorkspaceView::new(store, window, cx))
        })
        .detach_and_log_err(cx);
    });
}
