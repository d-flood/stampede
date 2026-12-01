use std::{io, path::{Path, PathBuf}, process::Command, time::Duration};

pub fn executable() -> io::Result<PathBuf> { std::env::current_exe() }
pub fn pids() -> Vec<u32> { Vec::new() }
pub fn parents() -> Vec<(u32, u32)> { Vec::new() }
pub fn children(_: u32) -> Vec<u32> { Vec::new() }
pub fn arguments(_: u32) -> Option<Vec<u8>> { None }
pub fn cwd(_: u32) -> Option<PathBuf> { None }
pub fn environment(_: u32) -> Vec<Vec<u8>> { Vec::new() }
pub fn started(_: u32) -> Option<String> { None }
pub(crate) fn adopt_orphans() {}
pub(crate) fn reap(_: Option<u32>) {}

fn unsupported() -> io::Error { crate::windows_unsupported("Process control") }

pub(crate) enum Detach { Background, Wait }
pub(crate) fn detach<A, T, E: From<io::Error>>(_: Detach, _: A, _: fn(A) -> Result<T, E>, _: fn(T) -> Result<i32, E>) -> Result<i32, E> {
    Err(unsupported().into())
}
pub(crate) enum Group { Independent, WithoutTerminal }
pub(crate) fn spawn_grouped(_: &mut Command, _: Group) -> io::Result<std::process::Child> { Err(unsupported()) }
pub(crate) fn spawn_grouped_async(_: &mut tokio::process::Command, _: Group) -> io::Result<tokio::process::Child> { Err(unsupported()) }
pub(crate) async fn end_group(_: &mut tokio::process::Child, _: Option<u32>, _: Duration) {}
pub(crate) enum DescendantKind { Terminal, Agent }
#[derive(Default)]
pub(crate) struct DescendantShutdown;
impl DescendantShutdown {
    pub(crate) fn begin(&mut self, _: DescendantKind, _: Duration) {}
    pub(crate) fn closing(&self) -> bool { false }
    pub(crate) fn alive(&self) -> bool { false }
    pub(crate) fn remaining(&self) -> bool { false }
}
pub(crate) fn foreground(_: &dyn portable_pty::MasterPty) -> Option<i32> { None }
pub(crate) fn lower_priority() {}
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Holder {
    pub(crate) chat: bool,
    pub(crate) id: String,
}
pub(crate) fn holders(_: &Path) -> Vec<Holder> { Vec::new() }
pub(crate) fn end_holders(_: &[Holder], _: Duration) {}
