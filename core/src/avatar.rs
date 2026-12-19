use crate::{network::configured_client, network_settings::NetworkSettings};
use std::{
    collections::HashMap,
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::{
    fs,
    io::AsyncReadExt,
    sync::{Mutex, Semaphore},
};

const MAX: usize = 256 * 1024;
const TTL: Duration = Duration::from_secs(7 * 86400);
const COOLDOWN: Duration = Duration::from_secs(600);

pub struct Avatars {
    dir: PathBuf,
    cooldown: Mutex<HashMap<String, Instant>>,
    slots: Semaphore,
}

impl Avatars {
    pub fn new(directory: &Path) -> Self {
        Self {
            dir: directory.join("cache/avatars"),
            cooldown: Mutex::default(),
            slots: Semaphore::new(4),
        }
    }

    pub async fn get(&self, owner: &str, settings: &NetworkSettings) -> Option<String> {
        if !valid_owner(owner) {
            return None;
        }
        let owner = owner.to_ascii_lowercase();
        // Prefix avoids Windows device names such as CON and COM1.
        let path = self.dir.join(format!("@{owner}"));
        if let Some(hit) = cached(&path).await {
            return Some(hit);
        }
        {
            let mut cooldown = self.cooldown.lock().await;
            cooldown.retain(|_, start| start.elapsed() < COOLDOWN);
            if cooldown.contains_key(&owner) {
                return None;
            }
            cooldown.insert(owner.clone(), Instant::now());
        }
        let _slot = self.slots.acquire().await.ok()?;
        let bytes = fetch(&owner, settings).await?;
        let url = data_url(&bytes)?;
        let dir = self.dir.clone();
        // A read-only data directory must not prevent displaying a valid response.
        let _ = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
            std::fs::create_dir_all(&dir)?;
            let mut file = tempfile::NamedTempFile::new_in(dir)?;
            file.write_all(&bytes)?;
            file.persist(path)?;
            Ok(())
        })
        .await;
        self.cooldown.lock().await.remove(&owner);
        Some(url)
    }
}

fn valid_owner(owner: &str) -> bool {
    (1..=39).contains(&owner.len())
        && !owner.starts_with('-')
        && !owner.ends_with('-')
        && !owner.contains("--")
        && owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

async fn cached(path: &Path) -> Option<String> {
    let file = fs::File::open(path).await.ok()?;
    let meta = file.metadata().await.ok()?;
    if meta.len() > MAX as u64 || meta.modified().ok()?.elapsed().ok()? >= TTL {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX as u64 + 1)
        .read_to_end(&mut bytes)
        .await
        .ok()?;
    data_url(&bytes)
}

async fn fetch(owner: &str, settings: &NetworkSettings) -> Option<Vec<u8>> {
    let policy = reqwest::redirect::Policy::custom(|attempt| {
        let url = attempt.url();
        if attempt.previous().len() < 5
            && url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && matches!(
                url.host_str(),
                Some("github.com" | "avatars.githubusercontent.com")
            )
        {
            attempt.follow()
        } else {
            attempt.stop()
        }
    });
    let client = configured_client(settings, policy).ok()?;
    let mut response = client
        .get(format!("https://github.com/{owner}.png?size=96"))
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() || response.content_length().is_some_and(|n| n > MAX as u64)
    {
        return None;
    }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if data.len() + chunk.len() > MAX {
            return None;
        }
        data.extend_from_slice(&chunk);
    }
    Some(data)
}

fn data_url(bytes: &[u8]) -> Option<String> {
    if bytes.len() > MAX {
        return None;
    }
    let mime = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "png"
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        "jpeg"
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        "webp"
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        "gif"
    } else {
        return None;
    };
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut url = format!("data:image/{mime};base64,");
    url.reserve(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let mut block = [0; 4];
        block[1..=chunk.len()].copy_from_slice(chunk);
        let n = u32::from_be_bytes(block);
        for i in 0..4 {
            url.push(if i > chunk.len() {
                '='
            } else {
                TABLE[((n >> (18 - i * 6)) & 63) as usize] as char
            });
        }
    }
    Some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_owner() {
        for name in ["a", "GitHub-123", &"a".repeat(39)] {
            assert!(valid_owner(name));
        }
        for name in [
            "",
            "-a",
            "a-",
            "a--b",
            "a_b",
            "你",
            "../a",
            r"..\a",
            "a/b",
            "a?b",
            "%2f",
            "https://x",
            &"x".repeat(40),
        ] {
            assert!(!valid_owner(name));
        }
    }

    #[test]
    fn bitmap_signatures_and_padding() {
        assert_eq!(
            data_url(b"\x89PNG\r\n\x1a\n").unwrap(),
            "data:image/png;base64,iVBORw0KGgo="
        );
        assert_eq!(
            data_url(b"\xff\xd8\xff").unwrap(),
            "data:image/jpeg;base64,/9j/"
        );
        assert_eq!(
            data_url(b"GIF89ax").unwrap(),
            "data:image/gif;base64,R0lGODlheA=="
        );
        assert!(data_url(b"RIFF1234WEBP")
            .unwrap()
            .starts_with("data:image/webp;"));
        for invalid in [
            b"<html>".as_slice(),
            b"<svg/>",
            b"RIFF1234WAVE",
            b"GIF",
            &b"GIF89a".repeat(MAX / 6 + 1),
        ] {
            assert!(data_url(invalid).is_none());
        }
    }

    #[tokio::test]
    async fn disk_hit_expiry_and_cooldown() {
        let root = tempfile::tempdir().unwrap();
        let cache = Avatars::new(root.path());
        fs::create_dir_all(&cache.dir).await.unwrap();
        let path = cache.dir.join("@test");
        fs::write(&path, b"GIF87a").await.unwrap();
        cache
            .cooldown
            .lock()
            .await
            .insert("test".into(), Instant::now());
        assert_eq!(
            cache.get("Test", &Default::default()).await,
            data_url(b"GIF87a")
        );
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - TTL - Duration::from_secs(2))
            .unwrap();
        assert!(cached(&path).await.is_none());
        assert!(cache.get("test", &Default::default()).await.is_none());
    }
}
