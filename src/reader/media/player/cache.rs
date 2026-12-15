//! The directory lock outlives both the partial download and the player.
//! A second window or process can sweep a crashed writer, never a live one.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use prmarmot_core::reader::media::video::Format;

fn directory() -> Option<PathBuf> {
    #[cfg(all(test, feature = "shots"))]
    let root = PathBuf::from(std::env::var_os("XDG_CONFIG_HOME")?);
    #[cfg(not(all(test, feature = "shots")))]
    let root = dirs::cache_dir()?;
    Some(root.join("prmarmot/video-preview"))
}

fn lock(path: &Path) -> Option<File> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_dir() || meta.permissions().mode() & 0o077 != 0 {
        return None;
    }
    let dir = File::open(path).ok()?;
    dir.try_lock().ok()?;
    for name in ["clip.mp4", "clip.mov"] {
        match fs::remove_file(path.join(name)) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(_) => return None,
        }
    }
    Some(dir)
}

const SLOTS: [&str; 2] = ["0", "1"];

pub(crate) fn sweep() {
    if let Some(root) = directory() {
        sweep_in(&root);
    }
}

fn sweep_in(root: &Path) {
    if root.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        for slot in SLOTS {
            drop(lock(&root.join(slot)));
        }
    }
}

pub(super) struct CopyFile {
    pub path: PathBuf,
    pub lock: Arc<File>,
}

impl CopyFile {
    pub fn create(format: Format) -> Option<(Self, File)> {
        Self::in_dir(&directory()?, format)
    }

    fn in_dir(root: &Path, format: Format) -> Option<(Self, File)> {
        let name = match format {
            Format::Mp4 => "clip.mp4",
            Format::Mov => "clip.mov",
            Format::WebM => return None,
        };
        let mut builder = DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder.create(root).ok()?;
        let meta = root.symlink_metadata().ok()?;
        if !meta.is_dir() || meta.permissions().mode() & 0o077 != 0 {
            return None;
        }
        SLOTS.into_iter().find_map(|slot| {
            let dir = root.join(slot);
            builder.create(&dir).ok()?;
            let guard = lock(&dir)?;
            let path = dir.join(name);
            let writer = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .ok()?;
            Some((
                Self {
                    path,
                    lock: Arc::new(guard),
                },
                writer,
            ))
        })
    }
}

impl Drop for CopyFile {
    fn drop(&mut self) {
        // Unlink immediately, even if a cancelled request is still in read().
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn two_private_slots_and_only_abandoned_copies_swept() {
        let root = std::env::temp_dir().join(format!("prmarmot-slots-{}", std::process::id()));
        let (a, mut old) = CopyFile::in_dir(&root, Format::Mov).unwrap();
        let (b, _) = CopyFile::in_dir(&root, Format::Mp4).unwrap();
        assert!(CopyFile::in_dir(&root, Format::Mp4).is_none());
        assert_eq!(
            a.path.metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(root.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        let path = a.path.clone();
        let writing = a.lock.clone();
        drop(a);
        assert!(!path.exists());
        assert!(CopyFile::in_dir(&root, Format::Mov).is_none());
        old.write_all(b"late bytes").unwrap();
        drop(old);
        drop(writing);
        let (c, _) = CopyFile::in_dir(&root, Format::Mov).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"");
        drop(c);
        fs::write(&path, b"partial").unwrap();
        let other = path.with_file_name("other.mov");
        fs::write(&other, b"keep").unwrap();
        sweep_in(&root);
        assert!(!path.exists());
        assert!(other.exists() && b.path.exists());
        drop(b);
        fs::remove_dir_all(root).unwrap();
    }
}
