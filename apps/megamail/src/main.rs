//! MegaMail desktop entrypoint: CLI dispatch (`mcp`, `--demo`, `--help`) and pure GPU-native
//! GPUI Kit 1.1 + GPUI Fast application boot (native Wayland with X11 fallback).

mod store;
mod ui;
mod views;

use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use gpui_kit::http_client::{self, AsyncBody, HttpClient};
use gpui_kit::{AppContext as _, KeyBinding, TaskExt as _, WindowBounds, WindowOptions, px, size};

use crate::store::{MailStore, run_mcp_stdio};
use crate::views::workspace::WorkspaceView;
use crate::views::{
    Archive, BackToList, Compose, CycleLayout, CycleReaderMode, Escape, FocusSearch, Forward,
    NextThread, OpenPalette, OpenSettings, OpenThread, PrevThread, Reply, ReplyAll, ScreenerAllow,
    ScreenerBlock, SelectAll, SyncNow, ToggleNav, TogglePin, ToggleRead, ToggleShortcuts,
    ToggleStar, Trash, Undo, Unsubscribe,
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
        KeyBinding::new("p", TogglePin, Some("Workspace && !Input")),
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
        KeyBinding::new("ctrl-a", SelectAll, Some("Workspace && !Input")),
    ]);
}

/// Lightweight async `HttpClient` backed by `ureq` so GPUI Kit's native GPU `TextView::html`
/// fetches remote `https://` email images off the UI thread without needing WebKitGTK.
struct UreqHttpClient {
    agent: ureq::Agent,
    user_agent: http_client::http::HeaderValue,
}

impl UreqHttpClient {
    fn new() -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(6))
            .timeout_read(Duration::from_secs(12))
            .redirects(5)
            .user_agent("MegaMail/0.1")
            .build();
        Self {
            agent,
            user_agent: http_client::http::HeaderValue::from_static("MegaMail/0.1"),
        }
    }
}

impl HttpClient for UreqHttpClient {
    fn user_agent(&self) -> Option<&http_client::http::HeaderValue> {
        Some(&self.user_agent)
    }

    fn proxy(&self) -> Option<&http_client::Url> {
        None
    }

    fn send(
        &self,
        req: http_client::Request<AsyncBody>,
    ) -> BoxFuture<'static, anyhow::Result<http_client::Response<AsyncBody>>> {
        let uri = req.uri().to_string();
        let method = req.method().as_str().to_owned();
        let agent = self.agent.clone();

        Box::pin(async move {
            if !uri.starts_with("https://") && !uri.starts_with("http://") {
                anyhow::bail!("refused non-HTTP URL: {uri}");
            }
            let (tx, rx) = futures::channel::oneshot::channel();
            std::thread::spawn(move || {
                use std::io::Read as _;
                let res = (|| -> anyhow::Result<http_client::Response<AsyncBody>> {
                    let resp = agent.request(&method, &uri).call()?;
                    let status = resp.status();
                    let content_type = resp.header("content-type").map(str::to_owned);
                    let mut buf = Vec::new();
                    resp.into_reader()
                        .take(12 * 1024 * 1024)
                        .read_to_end(&mut buf)?;
                    let mut builder = http_client::Response::builder().status(status);
                    if let Some(ct) = content_type {
                        builder = builder.header("content-type", ct);
                    }
                    Ok(builder.body(AsyncBody::from(buf))?)
                })();
                let _ = tx.send(res);
            });
            rx.await
                .map_err(|_| anyhow::anyhow!("image fetch worker cancelled"))?
        })
    }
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

    // Run natively on Wayland (Hyprland/GNOME/KDE) with automatic X11 fallback.
    // Pure GPU-native GPUI Fast — no XWayland bridge, no GTK3/WebKitGTK focus grabs.
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .with_http_client(Arc::new(UreqHttpClient::new()))
        .run(move |cx| {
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
