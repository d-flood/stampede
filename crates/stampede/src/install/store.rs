use super::{Installed, SERVICE_TIMEOUT, platform, tray};
use crate::{config, dirs, ipc};
use std::{
    fs,
    io::{self, Write},
    net::TcpListener,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};
use tokio::io::AsyncReadExt;

fn socket() -> PathBuf {
    dirs::config_dir().join("service.sock")
}

pub(super) fn installed() -> io::Result<Installed> {
    let port = fs::read_to_string(dirs::config_dir().join("port"))?
        .parse()
        .map_err(io::Error::other)?;
    Ok(Installed {
        port,
        https_port: 0,
        data_dir: dirs::data_dir(),
        config: dirs::config_file(),
        program: crate::program_path().to_owned(),
    })
}

pub(super) fn service_running() -> bool {
    ipc::connect_blocking(&socket()).is_ok()
}

pub(super) fn start() -> io::Result<()> {
    let dir = dirs::config_dir();
    fs::create_dir_all(&dir)?;
    let lock = fs::File::options().create(true).write(true).truncate(false).open(dir.join("start.lock"))?;
    lock.lock()?;
    if service_running() {
        return Ok(());
    }
    let config = dirs::config_file();
    if !config.exists() {
        config::write_edition(&config, config::Edition::Work).map_err(io::Error::other)?;
    }
    // Keep the PWA's origin stable across launches and package upgrades.
    let port = match installed() {
        Ok(host) => host.port,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let port = platform::next_port(4580, |port| TcpListener::bind(("127.0.0.1", port)).is_err())?;
            fs::write(dir.join("port"), port.to_string())?;
            port
        }
        Err(error) => return Err(error),
    };
    let mut host = tray::background(crate::program_path())
        .args(["serve", "--login-task", "--port", &port.to_string()])
        .stderr(fs::File::create(dir.join("host.log"))?)
        .spawn()?;
    let deadline = Instant::now() + SERVICE_TIMEOUT;
    while !service_running() {
        if host.try_wait()?.is_some() || Instant::now() >= deadline {
            return Err(io::Error::other(format!("Couldn’t start Stampede on port {port}. See {}", dir.join("host.log").display())));
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

pub(super) fn stop() -> io::Result<()> {
    ipc::connect_blocking(&socket())?.write_all(b"q")?;
    let deadline = Instant::now() + SERVICE_TIMEOUT;
    while service_running() {
        if Instant::now() >= deadline {
            return Err(io::Error::other("Stampede did not stop."));
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

pub(crate) async fn wait_for_stop() -> io::Result<()> {
    let listener = ipc::Listener::bind(&socket())?;
    loop {
        let mut connection = listener.accept().await?;
        if let Ok(Ok(b'q')) = tokio::time::timeout(Duration::from_secs(1), connection.read_u8()).await {
            return Ok(());
        }
    }
}
