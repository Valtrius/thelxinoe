//! MPV's control connection: a named pipe on Windows, a Unix socket elsewhere.
#[cfg(windows)]
pub type Connection = tokio::net::windows::named_pipe::NamedPipeClient;
#[cfg(unix)]
pub type Connection = tokio::net::UnixStream;

pub fn address() -> String {
    #[cfg(windows)]
    return format!(r"\\.\pipe\thelxinoe-{}", uuid::Uuid::new_v4());
    #[cfg(unix)]
    {
        // The managed MPV's sandbox only shares this directory.
        let directory = std::env::var_os("XDG_RUNTIME_DIR")
            .map_or_else(std::env::temp_dir, std::path::PathBuf::from)
            .join("thelxinoe");
        let _ = std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
            .create(&directory);
        directory
            .join(uuid::Uuid::new_v4().to_string())
            .display()
            .to_string()
    }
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
