use super::*;

fn unsupported() -> io::Error { crate::windows_unsupported("Service management") }
pub(super) const OPENER: &str = "";
pub(super) const TAILSCALE_URL: &str = "https://tailscale.com/download/windows";
pub(super) fn available(program: &str) -> bool { crate::programs::resolve(program, None).is_file() }
pub(super) fn service_running(_: &str) -> bool { false }
pub fn install(_: InstallArgs) -> io::Result<()> { Err(unsupported()) }
pub fn uninstall(_: UninstallArgs) -> io::Result<()> { Err(unsupported()) }
pub fn start(_: ServiceArgs) -> io::Result<()> { Err(unsupported()) }
pub fn stop(_: ServiceArgs) -> io::Result<()> { Err(unsupported()) }
pub fn installed(_: &str) -> io::Result<Installed> { Err(unsupported()) }
pub(crate) async fn restart(_: &str, _: Option<impl FnOnce()>) -> Result<(), String> { Err(unsupported().to_string()) }
pub(crate) async fn stop_for_restore(_: &str) {}
pub(crate) async fn start_restored(_: &str) -> Result<(), String> { Err(unsupported().to_string()) }
pub(crate) fn swap(_: &Path, _: &Path, _: &[u8]) -> io::Result<()> { Err(crate::windows_unsupported("Update")) }
pub(crate) fn restore_program(_: &Path, _: &Path) -> io::Result<()> { Err(crate::windows_unsupported("Update")) }
