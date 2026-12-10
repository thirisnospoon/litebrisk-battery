//! Operating-system services the rest of the workspace needs.
//!
//! Windows only for now. Every `unsafe` block in the workspace lives in this crate.

#![cfg_attr(
    windows,
    expect(
        unsafe_code,
        reason = "Windows API calls; each block states why it is sound"
    )
)]

#[cfg(not(windows))]
compile_error!("Litebrisk Battery runs on Windows only for now; see docs/architecture.md.");

mod handle;

pub mod battery;
pub mod crypto;
pub mod http;
pub mod install;
pub mod lenovo;
pub mod mode;
pub mod notify;
pub mod power;
pub mod process;
pub mod saver;
pub mod tray;
pub mod usage;
pub mod window;
