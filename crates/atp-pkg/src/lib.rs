pub mod appimage;
pub mod backend;
pub mod detector;
pub mod flatpak;
pub mod global;
pub mod manager;
pub mod native;
pub mod privileged;
pub mod snap;

pub use appimage::AppImageBackend;
pub use backend::{PackageBackend, PackageInfo, PackagePlan, PackageUpdate};
pub use detector::{DistroFamily, HostSystemProfile};
pub use flatpak::FlatpakBackend;
pub use global::{GlobalBackend, GlobalTool};
pub use manager::PackageManagerManager;
pub use native::NativeBackend;
pub use privileged::{PackageOpOutcome, PrivilegedHelper};
pub use snap::SnapBackend;
