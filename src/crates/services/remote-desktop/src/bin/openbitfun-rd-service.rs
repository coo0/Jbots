//! `OpenBitFunRemoteDesktopService` (`NT AUTHORITY\SYSTEM`, Session 0) for Windows.
//! Other systems need no service and refuse to run it.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(err) = openbitfun_remote_desktop::system_service::run_service_cli(&args) {
        eprintln!("openbitfun-rd-service: {err}");
        std::process::exit(1);
    }
}
