//! Where a ring keeps its bytes.
//!
//! A ring is a few fixed files: `slots` slot files and two cursor copies. [`Storage`] is the
//! positional I/O the ring needs on them. `FileStorage` (Unix) keeps them in a directory
//! and makes them durable with fsync. [`MemoryStorage`] keeps them in memory, for tests and
//! for wasm hosts, which persist [`MemoryStorage::files`] themselves.

use std::collections::BTreeMap;
use std::io;

/// One file of a ring.
///
/// A ring uses `Slot(0)` to `Slot(slots - 1)` and `Cursor(0)` and `Cursor(1)`. Any other
/// cursor number names the second copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FileId {
    /// Slot file `i`.
    Slot(usize),
    /// Cursor copy 0 or 1.
    Cursor(u8),
}

impl FileId {
    /// The file name a directory backend uses: `slot-<i>.seg`, `cursor.a`, `cursor.b`.
    #[must_use]
    pub fn file_name(self) -> String {
        match self {
            Self::Slot(i) => format!("slot-{i}.seg"),
            Self::Cursor(0) => "cursor.a".to_owned(),
            Self::Cursor(_) => "cursor.b".to_owned(),
        }
    }
}

/// Positional I/O on a ring's files. A file opened with [`open`](Storage::open) exists from
/// then on; writes past its end extend it.
///
/// This is the whole contract between the ring and a disk. Implement it to put a ring on
/// something other than a Unix directory (a Windows file, a database blob, browser
/// storage). The ring's durability claims rest on these rules:
///
/// - After [`sync`](Storage::sync) returns `Ok`, every earlier write to that file survives
///   a crash. If the backend cannot promise that, the ring cannot either.
/// - A failed `sync` is final for that ring: the ring stops writing until it is reopened.
///   Do not retry inside the backend and report success, because a retry after a failed
///   fsync can succeed without the data being on disk.
/// - [`sync_created`](Storage::sync_created) makes the existence of new files durable. A
///   file system that needs a directory fsync for that does it here.
/// - Reads see earlier writes of the same instance, durable or not.
/// - One backend instance has one writer. Refuse a second one on the same files, as
///   `FileStorage` does with a lock file.
///
/// The ring never writes two files at once and does not rely on the order in which
/// unsynced writes reach the disk.
pub trait Storage {
    /// Opens `id`, creating it empty if missing, and returns its length.
    ///
    /// # Errors
    /// The backend's I/O error.
    fn open(&mut self, id: FileId) -> io::Result<u64>;

    /// Fills `buf` from `id` at `off`.
    ///
    /// # Errors
    /// [`io::ErrorKind::UnexpectedEof`] when the file is shorter, or the backend's error.
    fn read_at(&self, id: FileId, buf: &mut [u8], off: u64) -> io::Result<()>;

    /// Writes `data` to `id` at `off`.
    ///
    /// # Errors
    /// The backend's I/O error.
    fn write_at(&mut self, id: FileId, data: &[u8], off: u64) -> io::Result<()>;

    /// Truncates or extends `id` to `len` bytes.
    ///
    /// # Errors
    /// The backend's I/O error.
    fn set_len(&mut self, id: FileId, len: u64) -> io::Result<()>;

    /// Makes every write to `id` durable.
    ///
    /// # Errors
    /// The backend's I/O error; the ring treats it as fatal.
    fn sync(&mut self, id: FileId) -> io::Result<()>;

    /// Makes newly created files durable (a directory fsync).
    ///
    /// # Errors
    /// The backend's I/O error.
    fn sync_created(&mut self) -> io::Result<()>;
}

/// A ring held in memory. Nothing survives the process unless the host saves
/// [`files`](Self::files) and gives them back with [`insert`](Self::insert).
#[derive(Debug, Clone, Default)]
pub struct MemoryStorage {
    files: BTreeMap<FileId, Vec<u8>>,
}

impl MemoryStorage {
    /// An empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Every file and its bytes, for a host that persists them.
    pub fn files(&self) -> impl Iterator<Item = (FileId, &[u8])> {
        self.files.iter().map(|(id, b)| (*id, b.as_slice()))
    }

    /// Puts back a file saved from [`files`](Self::files).
    pub fn insert(&mut self, id: FileId, bytes: Vec<u8>) {
        self.files.insert(id, bytes);
    }

    fn file(&self, id: FileId) -> io::Result<&Vec<u8>> {
        self.files
            .get(&id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, id.file_name()))
    }
}

fn span(off: u64, len: usize) -> io::Result<std::ops::Range<usize>> {
    let start = usize::try_from(off).map_err(|_| io::ErrorKind::InvalidInput)?;
    let end = start.checked_add(len).ok_or(io::ErrorKind::InvalidInput)?;
    Ok(start..end)
}

impl Storage for MemoryStorage {
    fn open(&mut self, id: FileId) -> io::Result<u64> {
        Ok(self.files.entry(id).or_default().len() as u64)
    }

    fn read_at(&self, id: FileId, buf: &mut [u8], off: u64) -> io::Result<()> {
        let f = self.file(id)?;
        let r = span(off, buf.len())?;
        let src = f.get(r).ok_or(io::ErrorKind::UnexpectedEof)?;
        buf.copy_from_slice(src);
        Ok(())
    }

    fn write_at(&mut self, id: FileId, data: &[u8], off: u64) -> io::Result<()> {
        let r = span(off, data.len())?;
        let f = self.files.entry(id).or_default();
        if f.len() < r.end {
            f.resize(r.end, 0);
        }
        f[r].copy_from_slice(data);
        Ok(())
    }

    fn set_len(&mut self, id: FileId, len: u64) -> io::Result<()> {
        let len = usize::try_from(len).map_err(|_| io::ErrorKind::InvalidInput)?;
        self.files.entry(id).or_default().resize(len, 0);
        Ok(())
    }

    fn sync(&mut self, _id: FileId) -> io::Result<()> {
        Ok(())
    }

    fn sync_created(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(unix)]
mod file {
    use std::collections::BTreeMap;
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::unix::fs::FileExt;
    use std::path::{Path, PathBuf};

    use super::{FileId, Storage};

    /// Name of the file that holds the writer lock in a ring directory.
    const LOCK_FILE: &str = "writer.lock";

    /// A ring in a directory: one file per [`FileId`], fsynced on [`Storage::sync`].
    ///
    /// Holds an exclusive advisory lock on `writer.lock` in the directory for as long as
    /// it lives, so a second writer on the same directory is refused instead of
    /// corrupting the ring.
    #[derive(Debug)]
    pub struct FileStorage {
        dir: PathBuf,
        files: BTreeMap<FileId, File>,
        /// Held for its lock; the lock goes when the file is closed.
        _lock: File,
    }

    impl FileStorage {
        /// Uses `dir`, creating it if needed, and takes the writer lock on it.
        ///
        /// # Errors
        /// When the directory cannot be created, or the lock file cannot be opened. With
        /// [`io::ErrorKind::WouldBlock`] when another writer, in this process or another,
        /// holds the lock; the lock goes with the process, so a crash never leaves it held.
        pub fn new(dir: impl AsRef<Path>) -> io::Result<Self> {
            let dir = dir.as_ref().to_path_buf();
            std::fs::create_dir_all(&dir)?;
            let lock = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(dir.join(LOCK_FILE))?;
            lock.try_lock().map_err(|e| match e {
                std::fs::TryLockError::WouldBlock => io::Error::new(
                    io::ErrorKind::WouldBlock,
                    format!(
                        "ring directory {} is in use by another writer",
                        dir.display()
                    ),
                ),
                std::fs::TryLockError::Error(e) => e,
            })?;
            Ok(Self {
                dir,
                files: BTreeMap::new(),
                _lock: lock,
            })
        }

        /// The directory.
        #[must_use]
        pub fn dir(&self) -> &Path {
            &self.dir
        }

        fn file(&self, id: FileId) -> io::Result<&File> {
            self.files
                .get(&id)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, id.file_name()))
        }
    }

    impl Storage for FileStorage {
        fn open(&mut self, id: FileId) -> io::Result<u64> {
            if let Some(f) = self.files.get(&id) {
                return Ok(f.metadata()?.len());
            }
            let f = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(self.dir.join(id.file_name()))?;
            let len = f.metadata()?.len();
            self.files.insert(id, f);
            Ok(len)
        }

        fn read_at(&self, id: FileId, buf: &mut [u8], off: u64) -> io::Result<()> {
            self.file(id)?.read_exact_at(buf, off)
        }

        fn write_at(&mut self, id: FileId, data: &[u8], off: u64) -> io::Result<()> {
            self.file(id)?.write_all_at(data, off)
        }

        fn set_len(&mut self, id: FileId, len: u64) -> io::Result<()> {
            self.file(id)?.set_len(len)
        }

        fn sync(&mut self, id: FileId) -> io::Result<()> {
            // `sync_all` is F_FULLFSYNC on Apple targets and fsync elsewhere; it also
            // covers a length change (cursor copies are truncated and rewritten).
            self.file(id)?.sync_all()
        }

        fn sync_created(&mut self) -> io::Result<()> {
            File::open(&self.dir)?.sync_all()
        }
    }
}

#[cfg(unix)]
pub use file::FileStorage;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_reads_back_writes_and_refuses_short_reads() {
        let mut m = MemoryStorage::new();
        let id = FileId::Slot(0);
        assert_eq!(m.open(id).expect("open"), 0);
        m.write_at(id, b"abc", 4).expect("write");
        let mut b = [9u8; 7];
        m.read_at(id, &mut b, 0).expect("read");
        assert_eq!(&b, b"\0\0\0\0abc");
        assert_eq!(
            m.read_at(id, &mut b, 1).map_err(|e| e.kind()),
            Err(io::ErrorKind::UnexpectedEof)
        );
        m.set_len(id, 2).expect("truncate");
        assert_eq!(m.open(id).expect("reopen"), 2);
        assert!(m.read_at(FileId::Cursor(0), &mut b, 0).is_err());
    }
}
