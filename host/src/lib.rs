//! Remo Frost(Host)の本体(PC 版の remo-host と Android 版で共有する)
pub mod auth;
pub mod certs;
pub mod config;
pub mod rfb;
pub mod serve;
pub mod server;
pub mod sidech;
pub mod sys;
pub mod transfer;
pub mod update;
#[cfg(target_os = "linux")]
pub mod rdp;
#[cfg(windows)]
pub mod win;
#[cfg(target_os = "android")]
pub mod android;
