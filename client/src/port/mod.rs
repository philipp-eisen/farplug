//! Virtual USB ports. The operating system shows a device there like a real one.

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
mod system;

pub use system::SystemPorts;
