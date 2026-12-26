//! Records a few samples and seals them into a file in a scratch directory.

use std::{error::Error, fs, path::PathBuf, time::SystemTime};

type Outcome<T> = Result<T, Box<dyn Error>>;

/// A fresh temporary directory, removed on drop.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new() -> Outcome<Self> {
        let nonce = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?;
        let name = format!(
            "blackbox-restore-{}-{}",
            std::process::id(),
            nonce.as_nanos()
        );
        let path = std::env::temp_dir().join(name);
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn main() -> Outcome<()> {
    Scratch::new()?;
    Ok(())
}
