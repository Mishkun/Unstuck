//! Native integrations have a separate, narrow FFI boundary so the UI binary
//! remains `forbid(unsafe_code)`.
#[cfg(target_os = "macos")]
pub mod attachment_preview;
#[cfg(target_os = "macos")]
pub mod browser_profile;
#[cfg(target_os = "macos")]
pub mod image_picker;
#[cfg(target_os = "macos")]
pub mod macos_status;
pub mod instance;
