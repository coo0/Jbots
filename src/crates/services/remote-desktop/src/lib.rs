//! Multi-device Remote Desktop over OpenBitFun Link backed by the isolated
//! `openbitfun-rustdesk` sidecar (`AGPL-3.0-only`, invoked strictly over process
//! and loopback TCP boundaries so OpenBitFun stays MIT-clean).

pub mod binaries;
pub mod ports;
pub mod tunnel;
pub mod viewer_tunnel;

#[cfg(feature = "host")]
pub mod host;
#[cfg(feature = "host")]
pub use host::{local_access, local_setup};
#[cfg(feature = "host")]
mod host_process;

#[cfg(feature = "viewer")]
pub mod viewer;

#[cfg(feature = "host")]
pub mod system_service;
#[cfg(feature = "host")]
pub mod unlock;
