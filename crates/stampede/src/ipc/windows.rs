use std::{io::{self, Read, Write}, net::Shutdown, path::Path, pin::Pin, task::{Context, Poll}, time::Duration};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf, ReadHalf, WriteHalf};

fn unsupported() -> io::Error { crate::windows_unsupported("Local IPC") }

pub struct BlockingStream { _private: () }
impl BlockingStream {
    pub fn try_clone(&self) -> io::Result<Self> { Err(unsupported()) }
    pub fn shutdown(&self, _: Shutdown) -> io::Result<()> { Err(unsupported()) }
    pub fn set_read_timeout(&self, _: Option<Duration>) -> io::Result<()> { Err(unsupported()) }
}
impl Read for BlockingStream {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> { Err(unsupported()) }
}
impl Write for BlockingStream {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> { Err(unsupported()) }
    fn flush(&mut self) -> io::Result<()> { Err(unsupported()) }
}

pub struct BlockingListener { _private: () }
impl BlockingListener {
    pub fn bind(_: &Path) -> io::Result<Self> { Err(unsupported()) }
    pub fn accept(&self) -> io::Result<BlockingStream> { Err(unsupported()) }
    pub fn incoming(&self) -> impl Iterator<Item = io::Result<BlockingStream>> + '_ {
        std::iter::once(Err(unsupported()))
    }
}

pub struct Stream { _private: () }
pub type OwnedReadHalf = ReadHalf<Stream>;
pub type OwnedWriteHalf = WriteHalf<Stream>;
impl Stream {
    pub fn into_split(self) -> (OwnedReadHalf, OwnedWriteHalf) { tokio::io::split(self) }
}
impl AsyncRead for Stream {
    fn poll_read(self: Pin<&mut Self>, _: &mut Context<'_>, _: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Err(unsupported()))
    }
}
impl AsyncWrite for Stream {
    fn poll_write(self: Pin<&mut Self>, _: &mut Context<'_>, _: &[u8]) -> Poll<io::Result<usize>> { Poll::Ready(Err(unsupported())) }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> { Poll::Ready(Err(unsupported())) }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> { Poll::Ready(Err(unsupported())) }
}

pub struct Listener { _private: () }
impl Listener {
    pub fn bind(_: &Path) -> io::Result<Self> { Err(unsupported()) }
    pub async fn accept(&self) -> io::Result<Stream> { Err(unsupported()) }
}

pub fn connect_blocking(_: &Path) -> io::Result<BlockingStream> { Err(unsupported()) }
pub async fn connect(_: &Path) -> io::Result<Stream> { Err(unsupported()) }
pub fn remove(_: &Path) -> io::Result<()> { Err(unsupported()) }
