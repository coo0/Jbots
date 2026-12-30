//! The runner outside a package: `desktop:dev` streams the UI from NSH's
//! development server, and the other development commands run the bundle in
//! `NSH_APP_DIR`. NSH's own release runners read the bundle of their package
//! only, since bytecode is trusted code; so a build without debug assertions
//! ignores the variable here too.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::ExitCode,
};

#[cfg(target_os = "linux")]
use nsh_platform_linux as host;
#[cfg(target_os = "macos")]
use nsh_platform_macos as host;
#[cfg(windows)]
use nsh_platform_windows as host;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppIdentity {
    id: String,
    name: String,
    #[cfg(target_os = "macos")]
    icon: Option<PathBuf>,
    data_dir: Option<String>,
    log_dir: Option<String>,
}

/// The unpackaged `nsh` directory to run, in a development build.
pub(super) fn app_dir() -> Option<PathBuf> {
    if cfg!(debug_assertions) {
        env::var_os("NSH_APP_DIR").map(PathBuf::from)
    } else {
        None
    }
}

/// Runs the UI of NSH's development server at `url`.
#[cfg(feature = "dev-server")]
pub(super) fn run_server(url: String) -> ExitCode {
    let port = url
        .strip_prefix("ws://127.0.0.1:")
        .and_then(|address| address.strip_suffix("/ws"))
        .and_then(|port| port.parse::<u16>().ok());
    if port.unwrap_or(0) == 0 {
        return failure("expected a loopback NSH development server URL");
    }
    // Use the same identity and storage location as desktop:preview:debug.
    let Some(dir) = app_dir() else {
        return failure("NSH_APP_DIR is required for desktop UI development");
    };
    match app_options(&dir) {
        Ok(options) => run_app(host::AppSource::DevServer(url), options),
        Err(error) => failure(&error),
    }
}

/// Runs the built bundle in `dir` as the platform's release runner runs its
/// package's.
pub(super) fn run_bundle(dir: &Path) -> ExitCode {
    let mut options = match app_options(dir) {
        Ok(options) => options,
        Err(error) => return failure(&error),
    };
    let path = dir.join("bundle.nshc");
    // SAFETY: a development build runs the bytecode its developer names.
    let bundle = match unsafe { host::Bundle::read_trusted(&path) } {
        Ok(bundle) => bundle,
        Err(error) => return failure(&format!("Reading {}: {error}", path.display())),
    };
    let launch = nsh_engine::updates::launch(
        bundle,
        dir,
        nsh_engine::support_dir().as_deref(),
        &host::host_profile(),
    );
    options.asset_base = Some(host::AssetBase::Directories(launch.asset_dirs()));
    #[cfg(target_os = "macos")]
    {
        options.fps = env::args().any(|arg| arg == "--fps");
    }
    run_app(host::AppSource::Bundle(launch.bundle), options)
}

fn failure(error: &str) -> ExitCode {
    eprintln!("openbitfun-nsh: {error}");
    ExitCode::FAILURE
}

fn run_app(source: host::AppSource, options: host::AppOptions) -> ExitCode {
    let status = host::run_app(source, options);
    #[cfg(target_os = "linux")]
    let status = ExitCode::from(status.get());
    status
}

fn app_options(dir: &Path) -> Result<host::AppOptions, String> {
    let manifest = dir.join("app.json");
    let contents =
        fs::read(&manifest).map_err(|error| format!("Reading {}: {error}", manifest.display()))?;
    let mut identity: AppIdentity = serde_json::from_slice(&contents)
        .map_err(|error| format!("Parsing {}: {error}", manifest.display()))?;
    if let Some(id) = super::product::bundle_id() {
        identity.id = id.to_owned();
    }
    if let Some(name) = super::product::display_name() {
        identity.name = name.to_owned();
    }
    let data_dir = identity
        .data_dir
        .as_deref()
        .and_then(nsh_engine::resolve_data_dir);
    let log_dir = identity
        .log_dir
        .as_deref()
        .and_then(nsh_engine::resolve_data_dir);

    let mut logging = nsh_engine::logging::LogOptions::default();
    logging.development = true;
    logging.directory =
        nsh_engine::logging::log_directory(&identity.id, data_dir.as_deref(), log_dir.as_deref());
    logging.output = Some(Box::new(|record| {
        eprintln!("{} {}: {}", record.level(), record.target(), record.args());
    }));
    nsh_engine::logging::install(logging);

    #[cfg(windows)]
    let icon = dir.join("icon.ico");
    Ok(host::AppOptions {
        app_id: identity.id,
        title: identity.name,
        data_dir,
        #[cfg(target_os = "macos")]
        icon: super::product::icon_png().or(identity.icon),
        #[cfg(windows)]
        icon: icon.is_file().then_some(icon),
        limits: host::Limits::standalone(),
        ..Default::default()
    })
}
