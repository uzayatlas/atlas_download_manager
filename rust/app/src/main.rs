mod about;
mod add;
mod api_server;
mod batch;
mod categories;
mod checksum;
mod category_window;
mod cli;
mod credits;
mod dates;
mod disk_tracker;
#[cfg(windows)]
mod dnd;
mod dns_settings;
mod edit;
mod errors;
mod extension;
mod extra;
mod extract;
mod fonts;
mod hash;
mod integration;
mod ipc;
mod location_window;
mod message_dialog;
mod multi;
mod native_messaging;
mod notifications;
mod opener;
mod original;
mod paths;
mod per_host;
mod per_host_window;
mod power;
mod progress;
mod qr;
mod proxy_settings;
mod queues;
mod settings;
mod share;
mod sort;
mod tr;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod setup;
#[cfg(windows)]
mod shell;
mod size_units;
mod sound;
mod speed_meter;
mod table;
#[cfg(windows)]
mod taskbar;
mod ui;
#[cfg(test)]
mod ui_layout_test;
mod units;
mod usage;
#[cfg(windows)]
mod updater;

use std::net::SocketAddr;

use axum::serve::ListenerExt;
use original::shutdown_signal;

#[tokio::main]
async fn main() {
    #[cfg(windows)]
    updater::wait_for_old_app(&std::env::args().skip(1).collect::<Vec<_>>());
    #[cfg(windows)]
    if setup::run(&std::env::args().skip(1).collect::<Vec<_>>()) {
        return;
    }
    let paths = paths::Paths::detect();
    // `download ...` is the CLI (the Kotlin `AtlasDownloadManagerCli`): it talks to the running
    // app and exits.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if cli::wants_cli(&args) {
        std::process::exit(cli::run(&args, &paths).await);
    }
    // A browser started this program to talk to it: it must print nothing else and open nothing.
    if native_messaging::started_by_browser(&args) {
        std::process::exit(native_messaging::run_host(&paths).await);
    }
    // The Slint window (ADR-003) answers every window and request in Rust. `ATLAS_UI=kotlin` is
    // the front door of the port, for comparisons: the Kotlin reference build is the window.
    let slint_ui = std::env::var("ATLAS_UI").map_or(true, |v| v != "kotlin");
    if slint_ui {
        // Before the first request can come, from the API or from the native messaging host.
        add::expect_ui();
    }
    let settings = integration::Settings::load(&paths.config());
    // One engine for the CLI's service and the integration API.
    let mut engine_settings = atlas_engine::Settings::new(paths.download_data());
    engine_settings.db_dir = Some(paths.download_db());
    engine_settings.global_speed_limit = settings.global_speed_limit;
    engine_settings.proxy = proxy_settings::load(&paths.config());
    settings::engine_settings_at_start(&paths.config(), &mut engine_settings);
    let engine = atlas_engine::Engine::new(engine_settings);
    usage::start(engine.clone(), paths.config());
    let queues = atlas_engine::queue::QueueManager::boot(engine.clone(), &paths.download_db());
    let manual = atlas_engine::manual::ManualQueue::boot(engine.clone(), settings.max_concurrent_downloads);
    let downloads = engine
        .list()
        .into_iter()
        .map(|s| categories::CategoryItem {
            id: i64::try_from(s.id).unwrap_or(i64::MAX),
            file_name: s.name,
            url: s.link,
        })
        .collect();
    let categories = categories::CategoryManager::boot(
        &paths.download_db(),
        &settings.default_download_folder,
        downloads,
    );
    let default_folder = settings.default_download_folder.clone();
    let instance = match ipc::start(engine.clone(), queues.clone(), categories.clone(), manual.clone(), &paths.config(), default_folder).await {
        Ok(instance) => instance,
        Err(ipc::StartError::AnotherInstance) => {
            eprintln!("Atlas Download Manager is already running");
            ipc::open_running(&paths.config()).await;
            return;
        }
        Err(ipc::StartError::Io(e)) => panic!("starting the single instance service: {e}"),
    };
    original::report_fallbacks();
    #[cfg(windows)]
    shell::leave_own_console();
    let original = if slint_ui {
        original::Original::absent()
    } else {
        original::Original::start(false).await
    };
    let extension_config = paths.config();
    let app = units::router().with_state(original.clone()).layer(axum::middleware::from_fn(
        move |request: axum::extract::Request, next: axum::middleware::Next| {
            let origin = request.headers().get(axum::http::header::ORIGIN);
            if origin.is_some_and(|o| extension::is_extension_origin(o.as_bytes())) {
                extension::mark_seen(&extension_config);
            }
            next.run(request)
        },
    ));
    // Same as the Kotlin app: loopback only (the API can add downloads without a key), the
    // saved port (15152 by default) unless PORT overrides it (ADR-005, ADR-011), and no server
    // when the API is turned off in the settings.
    let port = api_server::port(&settings, api_server::port_override());
    // The Slint app starts and stops the server as the settings change.
    let slint_settings = slint_ui.then(|| settings.clone());
    integration::install(integration::Context {
        engine: engine.clone(),
        queues: queues.clone(),
        categories: categories.clone(),
        manual: manual.clone(),
        settings: std::sync::RwLock::new(settings),
        original: original.clone(),
    });
    if let Some(settings) = slint_settings {
        if let Err(e) = native_messaging::install(&paths) {
            eprintln!("can't install native messaging manifests: {e}");
        }
        let server = api_server::boot(app, &settings);
        let runtime = tokio::runtime::Handle::current();
        let (ui_engine, ui_manual, ui_queues, ui_categories) = (engine.clone(), manual.clone(), queues.clone(), categories.clone());
        let ui_config = paths.config();
        // `startSilent`: no home window (the start with the system).
        let background = args.iter().any(|a| a == "--background");
        let shown = tokio::task::block_in_place(|| ui::run(ui_engine, ui_manual, ui_queues, ui_categories, runtime, ui_config, background));
        if let Err(e) = shown {
            eprintln!("the window could not open: {e}");
        }
        server.abort();
        engine.shutdown().await;
        original.stop();
        drop(instance);
        return;
    }
    let Some(port) = port else {
        shutdown_signal().await;
        engine.shutdown().await;
        original.stop();
        drop(instance);
        return;
    };
    let listener = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], port)))
        .await
        .expect("binding the port");
    let listener = listener.tap_io(|tcp| {
        let _ = tcp.set_nodelay(true);
    });
    let serving = axum::serve(listener, app).with_graceful_shutdown(shutdown_signal());
    tokio::select! {
        served = std::future::IntoFuture::into_future(serving) => served.expect("serving"),
        () = async {
            shutdown_signal().await;
            tokio::time::sleep(std::time::Duration::from_secs(10)).await;
        } => {}
    }
    // Running downloads are saved Paused, so they resume from their parts on the next start.
    engine.shutdown().await;
    original.stop();
    drop(instance);
}
