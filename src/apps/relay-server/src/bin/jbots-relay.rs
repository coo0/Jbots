//! JBots control plane. Standalone mode requires a trusted HTTPS reverse proxy;
//! NAS mode separates the encrypted relay from the trusted-LAN HTTP console.
#[path = "jbots_relay/nas_tls.rs"]
mod nas_tls;
#[cfg(feature = "jbots-updates")]
#[path = "jbots_relay/updates.rs"]
mod updates;
use anyhow::{ensure, Context};
use clap::{Parser, Subcommand};
use openbitfun_relay_server::issuer_key::read_key;
use openbitfun_relay_service::{
    build_jbots_router, db, directory_hygiene, jbots, mesh_issuer::MeshIssuerConfig,
};
use std::{net::Ipv4Addr, path::PathBuf, sync::Arc};

#[derive(Parser)]
struct Cli {
    /// Existing private directory for both JBots databases.
    #[arg(long, env = "JBOTS_STATE_DIR")]
    state: PathBuf,
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    InitAdmin {
        username: String,
        /// For a local installer only. Never put the password in argv.
        #[arg(long)]
        password_stdin: bool,
    },
    ExportLinkKey,
    /// Prints a new group ID and one-time display of its secret. Treat stdout as sensitive.
    Create,
    /// Prints the replacement access key once; existing authorized devices stay online.
    Rotate {
        group: String,
    },
    Approve {
        group: String,
        request: String,
    },
    /// Revoke an identity session by enrollment ID, not a Link device ID.
    Revoke {
        group: String,
        request: String,
    },
    Serve {
        #[arg(long, env = "JBOTS_ADMIN_DIST")]
        admin_dist: Option<PathBuf>,
        #[arg(long, env = "JBOTS_PUBLIC_ORIGIN")]
        origin: Option<String>,
        #[arg(long, conflicts_with = "origin", requires_all = ["admin_dist", "local_link_port"])]
        nas_web_port: Option<u16>,
        #[arg(long, default_value_t = 35730)]
        port: u16,
        #[arg(long, env = "MESH_ISSUER_KEY_FILE")]
        issuer_key: String,
        #[arg(
            long,
            env = "MESH_ISSUER_PEERS",
            value_delimiter = ',',
            required_unless_present = "local_link_port"
        )]
        peers: Vec<String>,
        /// Publish a bundled loopback Link node through this HTTP listener.
        #[arg(long, conflicts_with = "peers")]
        local_link_port: Option<u16>,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let root = cli.state.canonicalize()?;
    ensure!(root.is_dir(), "Expected a private state directory");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            root.metadata()?.permissions().mode() & 0o077 == 0,
            "State directory requires mode 0700"
        );
    }
    let identity = root.join("identity.sqlite");
    let config = root.join("admin.json");
    match cli.action {
        Action::InitAdmin {
            username,
            password_stdin,
        } => {
            let password = if password_stdin {
                use std::io::Read;
                let mut value = String::new();
                std::io::stdin()
                    .take(4 * 256 + 3)
                    .read_to_string(&mut value)?;
                let value = value.trim_end_matches(['\r', '\n']);
                ensure!(!value.contains(['\r', '\n']), "Expected one password");
                value.to_owned()
            } else {
                let value = rpassword::prompt_password("Admin password (6-256 characters): ")?;
                ensure!(
                    value == rpassword::prompt_password("Confirm password: ")?,
                    "Passwords differ"
                );
                value
            };
            let admin = openbitfun_relay_service::jbots_admin::Admin::new(username, &password)?;
            let seed = root.join("issuer.key");
            if password_stdin && !seed.try_exists()? {
                create_private(&seed, jbots::new_issuer_seed()?.as_bytes())?;
            }
            create_private(&config, &serde_json::to_vec(&admin)?)?;
        }
        Action::ExportLinkKey => {
            let seed = root.join("issuer.key");
            let key = read_key(seed.to_str().context("Expected UTF-8 state directory")?)?;
            let public =
                openbitfun_relay_service::link_token::JoinTokenSigner::from_issuer_key(&key)
                    .public_key_hex();
            let file = root.join("join.pub");
            if file.try_exists()? {
                ensure!(
                    std::fs::read_to_string(file)? == public,
                    "Link public key does not match the issuer"
                );
            } else {
                create_private(&file, public.as_bytes())?;
            }
        }
        Action::Create => {
            let (id, key) = jbots::create_group(&identity).await?;
            println!("{id} {key}");
        }
        Action::Rotate { group } => println!("{}", jbots::rotate_key(&identity, &group).await?),
        Action::Approve { group, request } => {
            jbots::approve_join(&identity, &group, &request).await?
        }
        Action::Revoke { group, request } => {
            jbots::revoke_device(&identity, &group, &request).await?
        }
        Action::Serve {
            admin_dist,
            origin,
            nas_web_port,
            port,
            issuer_key,
            mut peers,
            local_link_port,
        } => {
            if let Some(web) = nas_web_port {
                ensure!(
                    web >= 1024 && port >= 1024 && web != port && Some(web) != local_link_port,
                    "Invalid NAS ports"
                );
            }
            if let Some(link) = local_link_port {
                ensure!(link != 0 && link != port, "Expected a distinct Link port");
                if let Some(origin) = &origin {
                    let host = origin
                        .strip_prefix("https://")
                        .context("Expected HTTPS origin")?;
                    peers.push(format!("wss://{host}/mesh/et/"));
                }
            }
            let key = read_key(&issuer_key)?;
            let path = root.join("directory.sqlite");
            let filename = path.to_str().context("Expected UTF-8 state directory")?;
            ensure!(
                !filename.contains(['?', '#', '%']),
                "Unsupported state path"
            );
            let nas_ip = if std::env::var_os("JBOTS_NAS_LOOPBACK").as_deref()
                == Some(std::ffi::OsStr::new("1"))
            {
                Ipv4Addr::LOCALHOST
            } else {
                Ipv4Addr::UNSPECIFIED
            };
            let relay_ip = nas_web_port.map_or(Ipv4Addr::LOCALHOST, |_| nas_ip);
            let listener = tokio::net::TcpListener::bind((relay_ip, port))
                .await
                .context("Bind relay listener")?;
            let directory = Arc::new(db::connect(filename).await?);
            let version = env!("CARGO_PKG_VERSION");
            let fnos_version = option_env!("JBOTS_FNOS_VERSION");
            let mut app = if nas_web_port.is_some() {
                openbitfun_relay_service::build_nas_router(
                    &identity,
                    directory.clone(),
                    key,
                    fnos_version.unwrap_or(version),
                    local_link_port.context("Missing Link port")?,
                )
                .await?
            } else {
                let issuer = MeshIssuerConfig {
                    key,
                    peers,
                    easytier_version: "2.7.1".into(),
                };
                let mut app = build_jbots_router(
                    origin.as_deref().context("Missing HTTPS origin")?,
                    &identity,
                    directory.clone(),
                    issuer,
                    version,
                )
                .await?;
                if let Some(link) = local_link_port {
                    app = app.merge(openbitfun_relay_service::local_link_router(link));
                }
                app
            };
            let mut web = None;
            if let Some(dist) = admin_dist {
                let dist = dist.canonicalize()?;
                ensure!(
                    dist.join("index.html").is_file()
                        && !root.starts_with(&dist)
                        && !dist.starts_with(&root),
                    "Expected a separate built admin directory"
                );
                let admin = serde_json::from_slice(
                    &std::fs::read(config).context("Run init-admin first")?,
                )?;
                let api = match origin {
                    Some(origin) => openbitfun_relay_service::jbots_admin::router(
                        admin,
                        identity.clone(),
                        origin,
                    ),
                    None => match nas_web_port {
                        #[cfg(feature = "jbots-updates")]
                        Some(_) => updates::with_routes(
                            admin,
                            identity.clone(),
                            root.clone(),
                            fnos_version,
                        ),
                        _ => openbitfun_relay_service::jbots_admin::nas_router(
                            admin,
                            identity.clone(),
                        ),
                    },
                };
                use tower_http::services::{ServeDir, ServeFile};
                let console = axum::Router::new()
                    .nest("/admin/api", api)
                    .route(
                        "/admin",
                        axum::routing::get(|| async {
                            axum::response::Redirect::permanent("/admin/")
                        }),
                    )
                    .route_service("/admin/", ServeFile::new(dist.join("index.html")))
                    .nest_service("/admin/assets", ServeDir::new(dist.join("assets")))
                    .layer(axum::middleware::map_response(admin_headers));
                if let Some(port) = nas_web_port {
                    let socket = tokio::net::TcpListener::bind((nas_ip, port))
                        .await
                        .context("Bind NAS admin listener")?;
                    web = Some(nas_tls::serve(socket, console));
                } else {
                    app = app.merge(console);
                }
            }
            let _sweeper = directory_hygiene::spawn_sweeper(
                directory,
                directory_hygiene::DirectoryHygiene::from_env()?,
            );
            if let Some(web) = web {
                tokio::try_join!(web, nas_tls::serve_relay(listener, app, root, identity))?;
            } else {
                eprintln!(
                    "JBots control plane listening on {}",
                    listener.local_addr()?
                );
                axum::serve(
                    listener,
                    app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
                )
                .await?;
            }
        }
    }
    Ok(())
}

async fn admin_headers(mut response: axum::response::Response) -> axum::response::Response {
    use axum::http::{header, HeaderValue};
    response.headers_mut().insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(
        "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
    ));
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    response
}

fn create_private(path: &std::path::Path, bytes: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}
