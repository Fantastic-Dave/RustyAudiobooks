use serde::{Serialize, de::DeserializeOwned};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Plain JSON files, each replaced atomically, so a killed app never leaves a half-written one.
#[derive(Clone, Debug)]
pub struct Store { pub dir: PathBuf }
impl Store {
    pub fn new(dir: impl AsRef<Path>) -> Self {
        let dir = dir.as_ref().to_path_buf();
        let _ = std::fs::create_dir_all(&dir);
        Self { dir }
    }
    pub fn get<T: DeserializeOwned + Default>(&self, name: &str) -> T {
        std::fs::read(self.dir.join(name)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn put<T: Serialize + ?Sized>(&self, name: &str, v: &T) {
        let _ = self.try_put(name, v);
    }
    pub fn try_put<T: Serialize + ?Sized>(&self, name: &str, v: &T) -> std::io::Result<()> {
        let to = self.dir.join(name);
        let tmp = self.dir.join(format!("{name}.{:?}.tmp", std::thread::current().id()).replace(['(', ')'], ""));
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&serde_json::to_vec(v)?)?;
        f.sync_data()?;
        std::fs::rename(tmp, to)
    }
    pub fn del(&self, name: &str) { let _ = std::fs::remove_file(self.dir.join(name)); }
}
