//! Reading a user's file without trusting it: only a regular file (a
//! symlink is followed to what it names), and never more than the cap even
//! if its size lied. A named pipe would block the open and `/dev/zero`
//! reports 0 bytes and never ends; both are refused before they are opened
//! (review 0c5ed7a H2).

use std::io::Read;
use std::path::Path;

/// The file's bytes, at most `max`; why not otherwise.
pub(crate) fn read_regular(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a regular file".to_owned());
    }
    if meta.len() > max {
        return Err(format!("{} bytes is larger than {max}", meta.len()));
    }
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    // Swapped between the check and the open: checked again on the handle.
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("not a regular file".to_owned());
    }
    let mut bytes = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > max {
        return Err(format!("larger than {max} bytes"));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("prmarmot-bounded-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_regular_file_reads_whole_up_to_the_cap() {
        let dir = scratch("regular");
        std::fs::write(dir.join("a.json"), b"{}").unwrap();
        assert_eq!(read_regular(&dir.join("a.json"), 2).unwrap(), b"{}");
        assert_eq!(
            read_regular(&dir.join("a.json"), 1).unwrap_err(),
            "2 bytes is larger than 1"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_is_refused() {
        let dir = scratch("folder");
        std::fs::create_dir_all(dir.join("x.json")).unwrap();
        assert_eq!(
            read_regular(&dir.join("x.json"), 64).unwrap_err(),
            "not a regular file"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Without the checks, the pipe blocks the open forever and the device
    /// reads until memory runs out; neither can fail a test, only hang it.
    #[cfg(unix)]
    #[test]
    fn a_pipe_or_a_device_behind_a_link_is_refused_at_once() {
        let dir = scratch("special");
        let fifo = dir.join("pipe.json");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("mkfifo");
        assert!(made.success());
        assert_eq!(read_regular(&fifo, 64).unwrap_err(), "not a regular file");
        let zero = dir.join("zero.json");
        std::os::unix::fs::symlink("/dev/zero", &zero).unwrap();
        assert_eq!(read_regular(&zero, 64).unwrap_err(), "not a regular file");
        let linked = dir.join("linked.json");
        std::fs::write(dir.join("target"), b"{}").unwrap();
        std::os::unix::fs::symlink(dir.join("target"), &linked).unwrap();
        assert_eq!(read_regular(&linked, 64).unwrap(), b"{}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
