//! Small filesystem helpers shared by the persisted state files.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Write `contents` to `path` through a sibling temporary file and a rename, so
/// a crash can never leave a half-written settings, history or session file.
pub fn write_atomic(path: &Path, contents: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, contents)?;
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_atomic_creates_directories_and_replaces() {
        let dir = std::env::temp_dir().join(format!("rondone-fsutil-{}", std::process::id()));
        let path = dir.join("nested").join("file.json");
        write_atomic(&path, "first").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "first");
        write_atomic(&path, "second").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "second");
        assert!(!dir.join("nested").join("file.json.tmp").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
