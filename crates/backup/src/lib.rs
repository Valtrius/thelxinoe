//! Portable archives, age-encrypted or plaintext. Restore only into a new private staging directory.
//!
//! Both are TAR streams whose bytes depend only on the names, contents, owners and permissions
//! of the files, in name order, so a plaintext archive of mostly unchanged state shares most of
//! its bytes, at the same relative positions, with the previous one.
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufReader, BufWriter, Read, Write},
    path::{Component, Path},
};
const MAX_BYTES: u64 = 100 * 1024 * 1024 * 1024;
const MAX_FILES: usize = 1_000_000;
const MAX_TRAILER: usize = 1024 * 1024;
pub fn encrypt(source: &Path, destination: &Path, passphrase: String) -> Result<()> {
    ensure!(
        (16..=1024).contains(&passphrase.len()),
        "Backup passphrase must have 16 to 1024 bytes"
    );
    let file = create(destination)?;
    let encryptor = age::Encryptor::with_user_passphrase(passphrase.into());
    let output = encryptor.wrap_output(file)?;
    write_archive(source, output)?.finish()?.sync_all()?;
    Ok(())
}
/// Writes an uncompressed, unencrypted archive and returns its SHA-256 in hex.
pub fn pack(source: &Path, destination: &Path) -> Result<String> {
    let output = Hashing::new(BufWriter::new(create(destination)?));
    let output = write_archive(source, output)?;
    let digest = output.digest();
    output.inner.into_inner()?.sync_all()?;
    Ok(digest)
}
fn create(destination: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    Ok(options.open(destination)?)
}
fn write_archive<W: Write>(source: &Path, output: W) -> Result<W> {
    let mut archive = tar::Builder::new(output);
    let mut count = 0;
    let mut size = 0;
    append(&mut archive, source, source, &mut count, &mut size)?;
    Ok(archive.into_inner()?)
}
fn append<W: Write>(
    archive: &mut tar::Builder<W>,
    root: &Path,
    path: &Path,
    count: &mut usize,
    size: &mut u64,
) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_dir() || meta.is_file(),
        "Backup contains an unsupported entry"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            meta.is_dir() || meta.nlink() == 1,
            "Backup contains a hard link"
        );
    }
    *count += 1;
    *size = size
        .checked_add(meta.len())
        .ok_or_else(|| anyhow::anyhow!("Backup size overflow"))?;
    ensure!(
        *count <= MAX_FILES && *size <= MAX_BYTES,
        "Backup limit exceeded"
    );
    let name = path.strip_prefix(root)?;
    if meta.is_dir() {
        if !name.as_os_str().is_empty() {
            archive.append_data(&mut header(&meta, 0), name, io::empty())?;
        }
        let mut children = fs::read_dir(path)?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<io::Result<Vec<_>>>()?;
        children.sort();
        for child in children {
            append(archive, root, &child, count, size)?;
        }
    } else {
        archive.append_data(&mut header(&meta, meta.len()), name, File::open(path)?)?;
    }
    Ok(())
}
fn header(meta: &fs::Metadata, size: u64) -> tar::Header {
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(if meta.is_dir() {
        tar::EntryType::Directory
    } else {
        tar::EntryType::Regular
    });
    header.set_size(size);
    // Restores never apply modification times, which would otherwise change unchanged entries.
    header.set_mtime(0);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        header.set_uid(meta.uid().into());
        header.set_gid(meta.gid().into());
        header.set_mode(meta.mode() & 0o7777);
    }
    #[cfg(not(unix))]
    header.set_mode(if meta.is_dir() { 0o755 } else { 0o644 });
    header
}
fn staging(source: &Path, destination: &Path) -> Result<()> {
    ensure!(
        destination.is_dir() && fs::read_dir(destination)?.next().is_none(),
        "Restore staging must be empty"
    );
    ensure!(
        fs::metadata(source)?.len() <= MAX_BYTES + MAX_BYTES / 100,
        "Archive limit exceeded"
    );
    Ok(())
}
pub fn decrypt(source: &Path, destination: &Path, passphrase: String) -> Result<()> {
    staging(source, destination)?;
    let identity = age::scrypt::Identity::new(passphrase.into());
    let decryptor = age::Decryptor::new(File::open(source)?)?;
    ensure!(
        decryptor.is_scrypt(),
        "Expected a passphrase-encrypted backup"
    );
    let reader = decryptor.decrypt(std::iter::once(&identity as &dyn age::Identity))?;
    // TAR's end markers are not the authenticated end of the age stream.
    let remaining = trailer(&mut extract(reader, destination)?)?;
    ensure!(
        remaining.len() < MAX_TRAILER && remaining.iter().all(|v| *v == 0),
        "Unexpected archive trailer"
    );
    Ok(())
}
/// Restores a plaintext archive. `checksum` is the SHA-256 that `pack` returned, when known.
pub fn unpack(source: &Path, destination: &Path, checksum: Option<&str>) -> Result<()> {
    staging(source, destination)?;
    let mut reader = extract(
        Hashing::new(BufReader::new(File::open(source)?)),
        destination,
    )?;
    // Without a checksum, the end marker at least tells a complete archive from a truncated one.
    let remaining = trailer(&mut reader)?;
    ensure!(
        !remaining.is_empty() && remaining.len() < MAX_TRAILER && remaining.iter().all(|v| *v == 0),
        "Unexpected archive trailer"
    );
    if let Some(checksum) = checksum {
        ensure!(
            reader.digest() == checksum.to_ascii_lowercase(),
            "Archive checksum mismatch"
        );
    }
    Ok(())
}
fn trailer<R: Read>(reader: &mut R) -> Result<Vec<u8>> {
    let mut remaining = Vec::new();
    reader
        .take(MAX_TRAILER as u64)
        .read_to_end(&mut remaining)?;
    Ok(remaining)
}
fn extract<R: Read>(reader: R, destination: &Path) -> Result<R> {
    let mut archive = tar::Archive::new(reader);
    let mut seen = std::collections::HashSet::new();
    let mut total = 0u64;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let name = entry.path()?.into_owned();
        ensure!(
            !name.as_os_str().is_empty()
                && name.components().all(|c| matches!(c, Component::Normal(_))),
            "Unsafe archive path"
        );
        ensure!(
            seen.insert(name.clone()) && seen.len() <= MAX_FILES,
            "Duplicate or excessive archive entries"
        );
        let kind = entry.header().entry_type();
        ensure!(
            kind.is_file() || kind.is_dir(),
            "Archive links and special files are unsupported"
        );
        total = total
            .checked_add(entry.size())
            .ok_or_else(|| anyhow::anyhow!("Archive size overflow"))?;
        ensure!(total <= MAX_BYTES, "Expanded archive limit exceeded");
        let output = destination.join(&name);
        if kind.is_dir() {
            fs::create_dir_all(&output)?;
        } else {
            fs::create_dir_all(output.parent().unwrap())?;
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&output)?;
            std::io::copy(&mut entry, &mut file)?;
            file.sync_all()?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::os::unix::fs::chown(
                &output,
                Some(u32::try_from(entry.header().uid()?)?),
                Some(u32::try_from(entry.header().gid()?)?),
            )?;
            fs::set_permissions(
                &output,
                fs::Permissions::from_mode(entry.header().mode()? & 0o777),
            )?;
        }
    }
    Ok(archive.into_inner())
}
/// Hashes every byte that passes through.
struct Hashing<T> {
    inner: T,
    hasher: Sha256,
}
impl<T> Hashing<T> {
    fn new(inner: T) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
        }
    }
    fn digest(&self) -> String {
        self.hasher
            .clone()
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}
impl<T: Write> Write for Hashing<T> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(buf)?;
        self.hasher.update(&buf[..written]);
        Ok(written)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}
impl<T: Read> Read for Hashing<T> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buf)?;
        self.hasher.update(&buf[..read]);
        Ok(read)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    const PASSWORD: &str = "test archive password";
    /// Restores `file` as either format.
    fn restore(encrypted: bool, file: &Path, output: &Path) -> Result<()> {
        if encrypted {
            decrypt(file, output, PASSWORD.into())
        } else {
            unpack(file, output, None)
        }
    }
    fn malformed<W: Write>(kind: &str, writer: W) -> W {
        let mut builder = tar::Builder::new(writer);
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o600);
        header.set_uid(0);
        header.set_gid(0);
        if kind == "link" {
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_size(0);
            header.set_link_name("../../outside").unwrap();
            header.set_cksum();
            builder
                .append_data(&mut header, "link", std::io::empty())
                .unwrap();
        } else if kind == "traversal" {
            header.set_size(1);
            header.as_mut_bytes()[..10].copy_from_slice(b"../escape\0");
            header.set_cksum();
            builder.append(&header, &b"x"[..]).unwrap();
        } else {
            header.set_size(1);
            header.set_cksum();
            builder.append_data(&mut header, "same", &b"x"[..]).unwrap();
            builder.append_data(&mut header, "same", &b"y"[..]).unwrap();
        }
        builder.into_inner().unwrap()
    }
    #[test]
    fn rejects_archive_traversal_links_and_duplicate_entries() {
        for encrypted in [true, false] {
            for kind in ["traversal", "link", "duplicate"] {
                let root = tempfile::tempdir().unwrap();
                let output = root.path().join("staging");
                fs::create_dir(&output).unwrap();
                let file = root.path().join("fixture");
                let created = File::create(&file).unwrap();
                if encrypted {
                    let writer = age::Encryptor::with_user_passphrase(PASSWORD.into())
                        .wrap_output(created)
                        .unwrap();
                    malformed(kind, writer).finish().unwrap();
                } else {
                    malformed(kind, created);
                }
                assert!(
                    restore(encrypted, &file, &output).is_err(),
                    "{kind} encrypted={encrypted}"
                );
                assert!(!root.path().join("escape").exists());
            }
        }
    }
    #[test]
    fn portable_roundtrip_rejects_wrong_password_and_corruption() {
        let root = tempfile::tempdir().unwrap();
        let input = root.path().join("input");
        fs::create_dir(&input).unwrap();
        fs::write(input.join("master.key"), b"private marker").unwrap();
        let archive = root.path().join("backup.age");
        let password = "a long test only passphrase";
        encrypt(&input, &archive, password.into()).unwrap();
        assert!(
            !fs::read(&archive)
                .unwrap()
                .windows(14)
                .any(|w| w == b"private marker")
        );
        let output = root.path().join("output");
        fs::create_dir(&output).unwrap();
        assert!(decrypt(&archive, &output, "incorrect passphrase".into()).is_err());
        decrypt(&archive, &output, password.into()).unwrap();
        assert_eq!(
            fs::read(output.join("master.key")).unwrap(),
            b"private marker"
        );
        let mut bytes = fs::read(&archive).unwrap();
        let n = bytes.len();
        bytes[n - 1] ^= 1;
        fs::write(&archive, bytes).unwrap();
        let corrupted = root.path().join("corrupt");
        fs::create_dir(&corrupted).unwrap();
        assert!(decrypt(&archive, &corrupted, password.into()).is_err());
    }
    fn tree(root: &Path, names: &[&str], value: &[u8]) {
        for name in names {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, value).unwrap();
        }
    }
    // Content-defined chunking only deduplicates bytes that recur unchanged and in order.
    #[test]
    fn plaintext_archives_of_unchanged_state_are_identical_and_restore_with_permissions() {
        let root = tempfile::tempdir().unwrap();
        let (first, second) = (root.path().join("first"), root.path().join("second"));
        let names = [
            "server/thelxinoe.sqlite3",
            "server/secrets/master.key",
            "a/config.xml",
        ];
        let body = vec![b'x'; 70_000];
        tree(&first, &names, &body);
        // The same state, created in another order and at another time.
        let reversed: Vec<_> = names.iter().rev().copied().collect();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        tree(&second, &reversed, &body);
        #[cfg(unix)]
        for input in [&first, &second] {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(
                input.join("server/secrets/master.key"),
                fs::Permissions::from_mode(0o600),
            )
            .unwrap();
            fs::set_permissions(
                input.join("server/secrets"),
                fs::Permissions::from_mode(0o700),
            )
            .unwrap();
        }
        let (a, b) = (root.path().join("a.tar"), root.path().join("b.tar"));
        let checksum = pack(&first, &a).unwrap();
        assert_eq!(pack(&second, &b).unwrap(), checksum);
        assert_eq!(fs::read(&a).unwrap(), fs::read(&b).unwrap());
        assert!(fs::read(&a).unwrap().windows(body.len()).any(|w| w == body));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&a).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        // Changing one file changes only that file's bytes.
        fs::write(second.join("a/config.xml"), vec![b'y'; body.len()]).unwrap();
        fs::remove_file(&b).unwrap();
        assert_ne!(pack(&second, &b).unwrap(), checksum);
        let (old, new) = (fs::read(&a).unwrap(), fs::read(&b).unwrap());
        assert_eq!(old.len(), new.len());
        let changed: Vec<_> = (0..old.len()).filter(|&i| old[i] != new[i]).collect();
        assert_eq!(changed.len(), body.len());
        assert_eq!(changed.last().unwrap() - changed[0] + 1, body.len());
        let output = root.path().join("output");
        fs::create_dir(&output).unwrap();
        unpack(&a, &output, Some(&checksum)).unwrap();
        for name in names {
            assert_eq!(fs::read(output.join(name)).unwrap(), body, "{name}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            let key = fs::metadata(output.join("server/secrets/master.key")).unwrap();
            assert_eq!(key.permissions().mode() & 0o777, 0o600);
            assert_eq!(key.uid(), fs::metadata(&first).unwrap().uid());
            let secrets = fs::metadata(output.join("server/secrets")).unwrap();
            assert_eq!(secrets.permissions().mode() & 0o777, 0o700);
        }
    }
    #[test]
    fn plaintext_restore_rejects_a_changed_or_truncated_archive() {
        let root = tempfile::tempdir().unwrap();
        let input = root.path().join("input");
        tree(&input, &["server/marker", "service/marker"], b"state");
        let archive = root.path().join("backup.tar");
        let checksum = pack(&input, &archive).unwrap();
        let bytes = fs::read(&archive).unwrap();
        let attempt = |bytes: &[u8], checksum: Option<&str>| {
            let output = tempfile::tempdir().unwrap();
            let file = output.path().join("archive.tar");
            fs::write(&file, bytes).unwrap();
            let staging = output.path().join("staging");
            fs::create_dir(&staging).unwrap();
            unpack(&file, &staging, checksum)
        };
        attempt(&bytes, Some(&checksum)).unwrap();
        attempt(&bytes, None).unwrap();
        let mut changed = bytes.clone();
        let at = changed.windows(5).position(|w| w == b"state").unwrap();
        changed[at] = b'S';
        assert!(attempt(&changed, Some(&checksum)).is_err());
        assert!(attempt(&bytes, Some(&"0".repeat(64))).is_err());
        // Cut after the last complete entry, where TAR alone sees a clean end.
        let end = bytes.len() - 1024;
        assert!(attempt(&bytes[..end], None).is_err());
    }
}
