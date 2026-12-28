//! COSMIC Store on GPUI. The backends, the catalogue and the settings are the
//! libcosmic app's; this crate draws them.

use std::{sync::Arc, time::Duration};

use clap::Parser;
use cosmic_config::CosmicConfigEntry;
use cosmic_gpui::{Activation, CosmicTheme, Instance, single_instance};
use futures::{StreamExt, channel::mpsc};
use gpui::{
    App, AppContext as _, AsyncApp, Bounds, Entity, QuitMode, TitlebarOptions, WindowBounds,
    WindowDecorations, WindowOptions, px, size,
};

// Shared with the libcosmic app. Some of what they offer is only used there.
#[allow(dead_code, clippy::all)]
#[path = "../../src/app_id.rs"]
mod app_id;
#[allow(dead_code, clippy::all)]
#[path = "../../src/app_info.rs"]
mod app_info;
#[allow(dead_code, clippy::all)]
#[path = "../../src/appstream_cache.rs"]
mod appstream_cache;
#[allow(dead_code, clippy::all)]
#[path = "../../src/backend/mod.rs"]
mod backend;
#[allow(dead_code, clippy::all)]
#[path = "../../src/editors_choice.rs"]
mod editors_choice;
#[allow(dead_code, clippy::all)]
#[path = "../../src/explore.rs"]
mod explore;
#[allow(dead_code, clippy::all)]
#[path = "../../src/gstreamer.rs"]
mod gstreamer;
#[path = "../../src/localize.rs"]
mod localize;
#[cfg(feature = "logind")]
#[path = "../../src/logind.rs"]
mod logind;
#[allow(dead_code, clippy::all)]
#[path = "../../src/operation.rs"]
mod operation;
#[allow(dead_code, clippy::all)]
#[path = "../../src/preview_cache.rs"]
mod preview_cache;
#[path = "../../src/priority.rs"]
mod priority;
#[path = "../../src/screenshot_image.rs"]
mod screenshot_image;
#[allow(dead_code, clippy::all)]
#[path = "../../src/stats.rs"]
mod stats;

mod app;
mod assets;
mod catalog;
mod config;
/// What `nav.rs` asks for. The view draws the icons itself.
mod icon_cache {
    pub fn icon_cache_icon(_: &'static str, _: u16) -> cosmic::widget::icon::Icon {
        cosmic::widget::icon::Icon
    }
}
#[allow(dead_code, clippy::all)]
#[path = "../../src/nav.rs"]
mod nav;
mod results;
mod view;

use app::{ExitCode, Store};
use app_id::AppId;
use app_info::{AppIcon, AppInfo, AppUrl};
use appstream_cache::AppstreamCache;
use config::{CONFIG_VERSION, Config};
use gstreamer::GStreamerCodec;
use localize::LANGUAGE_SORTER;
use operation::{Operation, OperationKind, RepositoryRemoveError};

const APP_ID: &str = "com.system76.CosmicStore";
const DIALOG_APP_ID: &str = "com.system76.CosmicStoreDialog";

#[derive(Debug, Default, Parser)]
struct Cli {
    /// A search phrase, an `appstream:`, `file:` or `mime:` address, or a
    /// GStreamer codec request.
    request: Option<String>,
    // The rest of what gst-install-plugins-helper passes, accepted and unused.
    #[arg(long)]
    transient_for: Option<String>,
    #[arg(long)]
    interaction: Option<String>,
    #[arg(long)]
    desktop_id: Option<String>,
    #[arg(long)]
    startup_notification_id: Option<String>,
}

fn open_window(store: &Entity<Store>, codec: bool, cx: &mut App) {
    let (width, height) = if codec {
        (640.0, 464.0)
    } else {
        (1024.0, 768.0)
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(width), px(height)),
            cx,
        ))),
        window_min_size: Some(size(px(420.0), px(300.0))),
        // The dialog's own id lets the compositor float it.
        app_id: Some(if codec { DIALOG_APP_ID } else { APP_ID }.into()),
        titlebar: Some(TitlebarOptions {
            title: Some(fl!("app-name").into()),
            ..Default::default()
        }),
        window_decorations: Some(WindowDecorations::Client),
        ..Default::default()
    };
    let store = store.clone();
    let opened = cx.open_window(options, move |window, cx| {
        store.update(cx, |store, cx| store.open_window_focus(window, cx));
        store
    });
    cx.spawn(async move |cx: &mut AsyncApp| {
        if let Err(error) = opened.await {
            log::error!("failed to open the window: {error:#}");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn"))
        .format_timestamp_millis()
        .init();
    localize::localize();
    let cli = Cli::parse();
    let codec = cli
        .request
        .as_deref()
        .is_some_and(|r| GStreamerCodec::parse(r).is_some());
    let runtime = Arc::new(tokio::runtime::Runtime::new()?);

    // Later launches hand what they were asked to the instance already running.
    // A codec installer is its own process: its exit code is the answer.
    let mut activations = None;
    if !codec {
        let request = cli.request.as_deref();
        match runtime.block_on(single_instance(APP_ID, request)) {
            Ok(Instance::Forwarded) => return Ok(()),
            Ok(Instance::Primary(connection, receiver)) => {
                activations = Some((connection, receiver));
            }
            Err(err) => log::warn!("running without single instance: {err}"),
        }
    }

    let (config_handler, config) = match cosmic_config::Config::new(APP_ID, CONFIG_VERSION) {
        Ok(handler) => {
            let config = Config::get_entry(&handler).unwrap_or_else(|(errors, config)| {
                log::info!("errors loading config: {errors:?}");
                config
            });
            (Some(handler), config)
        }
        Err(err) => {
            log::error!("failed to create config handler: {err}");
            (None, Config::default())
        }
    };

    gpui_platform::application()
        .with_assets(assets::Assets)
        // Installs go on after the window is closed.
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
            CosmicTheme::set_mode(config.app_theme.mode(), cx);
            CosmicTheme::follow_changes(cx);
            let store =
                cx.new(|cx| Store::new(runtime, config_handler, config, cli.request.clone(), cx));
            watch_config(&store, cx);
            let kept = store.clone();
            cx.on_window_closed(move |cx, _| {
                if !cx.windows().is_empty() {
                    return;
                }
                if codec && kept.read(cx).codec.as_ref().is_some_and(|c| !c.installing) {
                    std::process::exit(ExitCode::UserAbort as i32);
                }
                if kept.read(cx).pending.is_empty() {
                    cx.quit();
                } else {
                    kept.update(cx, |store, _| store.notify_in_background());
                }
            })
            .detach();
            open_window(&store, codec, cx);
            cx.activate(true);

            if let Some((connection, mut receiver)) = activations {
                cx.spawn(async move |cx: &mut AsyncApp| {
                    // The name is held for as long as the connection lives.
                    let _connection = connection;
                    while let Some(activation) = receiver.next().await {
                        cx.update(|cx| activate(&store, activation, cx));
                    }
                })
                .detach();
            }
        });

    Ok(())
}

fn activate(store: &Entity<Store>, activation: Activation, cx: &mut App) {
    match cx.windows().first() {
        Some(window) => {
            window
                .update(cx, |_, window, _| window.activate_window())
                .ok();
        }
        None => open_window(store, false, cx),
    }
    if let Activation::Action { action, .. } = activation {
        store.update(cx, |store, cx| store.search_for(&action, cx));
    }
}

/// Follows changes to the settings and to the theme.
fn watch_config(store: &Entity<Store>, cx: &mut App) {
    let (sender, mut changes) = mpsc::unbounded();
    let watcher = cosmic_config::Config::new(APP_ID, CONFIG_VERSION)
        .and_then(|config| {
            config.watch(move |_, _| {
                sender.unbounded_send(()).ok();
            })
        })
        .map_err(|err| log::warn!("not following settings changes: {err}"))
        .ok();
    let store = store.downgrade();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let _watcher = watcher;
        while changes.next().await.is_some() {
            // Several keys are written together.
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            while changes.try_recv().is_ok() {}
            if store
                .update(cx, |store, cx| store.reload_config(cx))
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
}
