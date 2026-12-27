//! MPV's control connection: a named pipe on Windows, a Unix socket elsewhere.
#[cfg(windows)]
pub type Connection = tokio::net::windows::named_pipe::NamedPipeClient;
#[cfg(unix)]
pub type Connection = tokio::net::UnixStream;

pub fn address() -> String {
    let name = format!("thelxinoe-{}", uuid::Uuid::new_v4());
    #[cfg(windows)]
    return format!(r"\\.\pipe\{name}");
    #[cfg(unix)]
    return std::env::var_os("XDG_RUNTIME_DIR")
        .map_or_else(std::env::temp_dir, Into::into)
        .join(name)
        .display()
        .to_string();
}

pub async fn connect(address: &str) -> std::io::Result<Connection> {
    #[cfg(windows)]
    return tokio::net::windows::named_pipe::ClientOptions::new().open(address);
    #[cfg(unix)]
    {
        let connection = tokio::net::UnixStream::connect(address).await?;
        // MPV never removes its socket file, and one connection is all it serves.
        let _ = std::fs::remove_file(address);
        Ok(connection)
    }
}
