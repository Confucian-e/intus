//! Disposable, address-scoped metadata. Never store endpoints, API keys or traces.
use crate::config::{Config, user_dir};
use alloy::primitives::{Address, keccak256};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs,
    io::{Read, Write},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

pub struct Cache(Option<PathBuf>);
impl Cache {
    pub fn new(config: &Config, chain: u64, scope: &str) -> Self {
        let root = config.cache_dir.clone().or_else(|| user_dir("cache"));
        Self(root.filter(|_| !config.no_cache).map(|dir| {
            dir.join("v1")
                .join(chain.to_string())
                .join(keccak256(scope).to_string())
        }))
    }
    pub fn read<T: DeserializeOwned>(&self, address: Address) -> Option<T> {
        let file = fs::File::open(self.0.as_ref()?.join(address.to_string())).ok()?;
        if file.metadata().ok()?.modified().ok()?.elapsed().ok()? > Duration::from_secs(86400) {
            return None;
        }
        serde_json::from_reader(file.take(3 * 1024 * 1024)).ok()
    }
    pub fn save(&self, address: Address, data: &impl Serialize) -> std::io::Result<()> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let Some(dir) = &self.0 else { return Ok(()) };
        fs::create_dir_all(dir)?;
        let temp = dir.join(format!(
            ".{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let bytes = serde_json::to_vec(data)?;
        let mut f = fs::File::create_new(&temp)?;
        let result = f
            .write_all(&bytes)
            .and_then(|_| fs::rename(&temp, dir.join(address.to_string())));
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
}
