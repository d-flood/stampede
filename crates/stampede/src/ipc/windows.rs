use std::{
    future::Future, io::{self, Read, Write}, net::Shutdown, os::windows::io::{FromRawHandle, OwnedHandle},
    path::Path, pin::Pin, ptr, sync::{Arc, Mutex as BlockingMutex, OnceLock},
    task::{Context, Poll}, time::Duration,
};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf, ReadHalf, WriteHalf},
    net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions},
    runtime::Runtime,
    sync::{Mutex, watch},
};
use windows_sys::Win32::{
    Foundation::{ERROR_PIPE_BUSY, LocalFree},
    Security::{
        GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
        Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

fn name(path: &Path) -> io::Result<String> {
    let path = std::path::absolute(path)?;
    let path = match (path.parent(), path.file_name()) {
        (Some(parent), Some(file)) => crate::paths::canonicalize(parent).map(|parent| parent.join(file)).unwrap_or(path),
        _ => path,
    };
    let path = path.to_string_lossy();
    let path = path.strip_prefix(r"\\?\").unwrap_or(&path);
    let hash: String = Sha256::digest(path.replace('/', "\\").to_lowercase()).iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!(r"\\.\pipe\stampede-{hash}"))
}

pub(crate) fn user_sid() -> io::Result<String> {
    unsafe {
        let mut token = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let _token = OwnedHandle::from_raw_handle(token);
        let mut size = 0;
        GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut size);
        let mut buffer = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
        if GetTokenInformation(token, TokenUser, buffer.as_mut_ptr().cast(), size, &mut size) == 0 {
            return Err(io::Error::last_os_error());
        }
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        let mut sid = ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut sid) == 0 {
            return Err(io::Error::last_os_error());
        }
        let result = String::from_utf16_lossy(std::slice::from_raw_parts(sid, (0..).take_while(|&i| *sid.add(i) != 0).count()));
        LocalFree(sid.cast());
        Ok(result)
    }
}

fn instance(name: &str, first: bool) -> io::Result<NamedPipeServer> {
    let sddl: Vec<u16> = format!("D:P(A;;GA;;;{})", user_sid()?).encode_utf16().chain([0]).collect();
    let mut descriptor = ptr::null_mut();
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut descriptor, ptr::null_mut()) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let result = ServerOptions::new().first_pipe_instance(first).reject_remote_clients(true)
            .create_with_security_attributes_raw(name, (&mut attributes as *mut SECURITY_ATTRIBUTES).cast());
        LocalFree(descriptor);
        result
    }
}

pub struct Listener {
    name: String,
    pending: Mutex<NamedPipeServer>,
}

impl Listener {
    pub fn bind(path: &Path) -> io::Result<Self> {
        let name = name(path)?;
        let pending = Mutex::new(instance(&name, true)?);
        Ok(Self { name, pending })
    }

    pub async fn accept(&self) -> io::Result<Stream> {
        let mut pending = self.pending.lock().await;
        pending.connect().await?;
        let next = instance(&self.name, false)?;
        Ok(Stream::Server(std::mem::replace(&mut *pending, next)))
    }
}

pub async fn connect(path: &Path) -> io::Result<Stream> {
    let name = name(path)?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        match ClientOptions::new().open(&name) {
            Ok(client) => return Ok(Stream::Client(client)),
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) && tokio::time::Instant::now() < deadline => tokio::time::sleep(Duration::from_millis(10)).await,
            Err(error) => return Err(error),
        }
    }
}

pub async fn alive(path: &Path) -> bool {
    !matches!(connect(path).await, Err(error) if super::gone(&error))
}

pub fn remove(_: &Path) -> io::Result<()> { Ok(()) }

pub enum Stream {
    Server(NamedPipeServer),
    Client(NamedPipeClient),
}

pub type OwnedReadHalf = ReadHalf<Stream>;
pub type OwnedWriteHalf = WriteHalf<Stream>;

impl Stream {
    pub fn into_split(self) -> (OwnedReadHalf, OwnedWriteHalf) { tokio::io::split(self) }
}

macro_rules! poll_pipe {
    ($self:ident, $method:ident, $($arg:expr),*) => {
        match $self.get_mut() {
            Stream::Server(pipe) => Pin::new(pipe).$method($($arg),*),
            Stream::Client(pipe) => Pin::new(pipe).$method($($arg),*),
        }
    };
}

impl AsyncRead for Stream {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        poll_pipe!(self, poll_read, cx, buf)
    }
}

impl AsyncWrite for Stream {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        poll_pipe!(self, poll_write, cx, buf)
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        poll_pipe!(self, poll_flush, cx)
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        poll_pipe!(self, poll_shutdown, cx)
    }
}

fn runtime() -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().expect("IPC runtime"))
}

fn block_on<T: Send>(future: impl Future<Output = T> + Send) -> T {
    if tokio::runtime::Handle::try_current().is_ok() {
        // Callers such as Update also use blocking IPC inside an async runtime.
        std::thread::scope(|scope| scope.spawn(|| runtime().block_on(future)).join().unwrap())
    } else {
        runtime().block_on(future)
    }
}

struct BlockingConnection {
    reader: Mutex<Option<OwnedReadHalf>>,
    writer: Mutex<Option<OwnedWriteHalf>>,
    timeout: BlockingMutex<Option<Duration>>,
    shutdown: watch::Sender<(bool, bool)>,
}

#[derive(Clone)]
pub struct BlockingStream(Arc<BlockingConnection>);

impl BlockingStream {
    fn new(stream: Stream) -> Self {
        let (reader, writer) = stream.into_split();
        Self(Arc::new(BlockingConnection {
            reader: Mutex::new(Some(reader)), writer: Mutex::new(Some(writer)),
            timeout: BlockingMutex::new(None), shutdown: watch::channel((false, false)).0,
        }))
    }

    pub fn try_clone(&self) -> io::Result<Self> { Ok(self.clone()) }

    pub fn shutdown(&self, how: Shutdown) -> io::Result<()> {
        self.0.shutdown.send_modify(|(read, write)| {
            *read |= how != Shutdown::Write;
            *write |= how != Shutdown::Read;
        });
        if how == Shutdown::Both {
            block_on(async {
                self.0.reader.lock().await.take();
                self.0.writer.lock().await.take();
            });
        }
        Ok(())
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        if timeout == Some(Duration::ZERO) { return Err(io::ErrorKind::InvalidInput.into()); }
        *self.0.timeout.lock().unwrap() = timeout;
        Ok(())
    }
}

impl Read for BlockingStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut shutdown = self.0.shutdown.subscribe();
        let timeout = *self.0.timeout.lock().unwrap();
        block_on(async {
            let mut reader = self.0.reader.lock().await;
            let Some(reader) = reader.as_mut() else { return Ok(0); };
            let read = async {
                tokio::select! {
                    biased;
                    _ = shutdown.wait_for(|state| state.0) => Ok(0),
                    result = reader.read(buf) => match result {
                        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(0),
                        result => result,
                    },
                }
            };
            match timeout {
                Some(timeout) => tokio::time::timeout(timeout, read).await.map_err(|_| io::ErrorKind::TimedOut)?,
                None => read.await,
            }
        })
    }
}

impl Write for BlockingStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut shutdown = self.0.shutdown.subscribe();
        block_on(async {
            let mut writer = self.0.writer.lock().await;
            let Some(writer) = writer.as_mut() else { return Err(io::ErrorKind::BrokenPipe.into()); };
            tokio::select! {
                biased;
                _ = shutdown.wait_for(|state| state.1) => Err(io::ErrorKind::BrokenPipe.into()),
                result = writer.write(buf) => result,
            }
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        block_on(async {
            match self.0.writer.lock().await.as_mut() {
                Some(writer) => writer.flush().await,
                None => Err(io::ErrorKind::BrokenPipe.into()),
            }
        })
    }
}

pub struct BlockingListener(Listener);

impl BlockingListener {
    pub fn bind(path: &Path) -> io::Result<Self> {
        let _entered = runtime().enter();
        Ok(Self(Listener::bind(path)?))
    }

    pub fn accept(&self) -> io::Result<BlockingStream> {
        block_on(self.0.accept()).map(BlockingStream::new)
    }

    pub fn incoming(&self) -> impl Iterator<Item = io::Result<BlockingStream>> + '_ {
        std::iter::from_fn(|| Some(self.accept()))
    }
}

pub fn connect_blocking(path: &Path) -> io::Result<BlockingStream> {
    block_on(connect(path)).map(BlockingStream::new)
}

pub(crate) fn server_pid(path: &Path) -> io::Result<u32> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
    let Stream::Client(client) = block_on(connect(path))? else { unreachable!() };
    let mut pid = 0;
    if unsafe { GetNamedPipeServerProcessId(client.as_raw_handle(), &mut pid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(pid)
}
