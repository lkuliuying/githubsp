use crate::{
    error::{DownloadError, ErrorKind, Result},
    installer::InstallMode,
    model::now_ms,
    network::{protocol, read_catalog_body, SharedNetwork},
};
use reqwest::{header, StatusCode};
use serde::{Deserialize, Deserializer, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};
use url::Url;

const BUNDLED: &str = include_str!("../assets/bundled-store-index.json");
const MAX_BYTES: usize = 4 * 1024 * 1024;

// 协议可选字段允许缺省，但显式 null 必须拒绝。
fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoreIndex {
    pub schema_version: u32,
    pub generated_at: u64,
    pub source_repo: String,
    pub categories: Vec<StoreCategory>,
    pub collections: Vec<StoreCollection>,
    pub apps: Vec<StoreApp>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoreCategory {
    pub id: String,
    pub name: String,
    pub highlight: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoreCollection {
    pub id: String,
    pub title: String,
    pub description: String,
    pub badge: String,
    pub app_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoreApp {
    pub id: String,
    pub repository: String,
    pub name: String,
    pub tagline: String,
    pub summary: String,
    pub category: String,
    pub tags: Vec<String>,
    pub featured: bool,
    pub beginner_badges: Vec<String>,
    pub gpu_hint: String,
    pub install_strategy: InstallStrategy,
    pub latest_snapshot: LatestSnapshot,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub homepage: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub alternatives_for_keywords: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstallStrategy {
    pub preferred_mode: InstallMode,
    pub asset_patterns: AssetPatterns,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub executable_hint: Option<String>,
    pub smart_screen_tip: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AssetPatterns {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub installer_x64: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub installer_arm64: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub portable_x64: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub portable_arm64: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub gpu_cuda_x64: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub cpu_x64: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LatestSnapshot {
    pub tag: String,
    pub published_at: u64,
    pub summary_zh: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub stars: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreIndexResponse {
    pub index: StoreIndex,
    pub source: String,
    pub fetched_at: u64,
    pub etag: Option<String>,
    pub refresh_error: Option<String>,
}

pub(crate) fn validate_catalog_url(s: &str) -> Result<Url> {
    let invalid = || {
        DownloadError::new(
            ErrorKind::InvalidInput,
            "目录地址必须为 HTTPS，不能包含账号、密码、查询参数或锚点",
        )
    };
    let url = Url::parse(s).map_err(|_| invalid())?;
    if !s.to_ascii_lowercase().starts_with("https://")
        || s[8..].starts_with('/')
        || s[8..]
            .split('/')
            .next()
            .is_some_and(|host| host.contains('@'))
        || s.contains(['\\', '?', '#'])
        || s.chars().any(|c| c.is_whitespace() || c.is_control())
        || url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(invalid());
    }
    Ok(url)
}

pub(crate) fn valid_id(s: &str) -> bool {
    s.len() <= 80
        && s.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}
fn repository(s: &str) -> bool {
    s.split_once('/').is_some_and(|(owner, repo)| {
        owner.len() <= 39
            && owner
                .split('-')
                .all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_alphanumeric()))
            && (1..=100).contains(&repo.len())
            && !matches!(repo, "." | "..")
            && repo
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    })
}
fn text(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.trim() == s
        && s.chars().count() <= max
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}
fn chinese(s: &str, max: usize) -> bool {
    text(s,max) && s.chars().any(|c| matches!(c,'㐀'..='䶿'|'一'..='鿿'|'\u{f900}'..='\u{faff}'|'\u{20000}'..='\u{323af}'))
}
fn list(v: &[String]) -> bool {
    let mut seen = HashSet::new();
    !v.is_empty() && v.iter().all(|s| text(s, 80) && seen.insert(s))
}
fn homepage(s: &str) -> bool {
    if !text(s, 500)
        || !s.to_ascii_lowercase().starts_with("https://")
        || s.contains(['\\', '@'])
        || s.chars().any(char::is_whitespace)
    {
        return false;
    }
    let Ok(url) = Url::parse(s) else { return false };
    let Some(host) = url.domain() else {
        return false;
    };
    let Some((_, tld)) = host.rsplit_once('.') else {
        return false;
    };
    url.port().is_none()
        && !matches!(tld, "local" | "internal" | "localhost")
        && tld.len() >= 2
        && tld.bytes().all(|b| b.is_ascii_alphabetic())
        && host.split('.').all(|p| {
            !p.is_empty()
                && !p.starts_with('-')
                && !p.ends_with('-')
                && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}
fn strategy(s: &InstallStrategy) -> bool {
    let p = &s.asset_patterns;
    if let Some(name) = &s.executable_hint {
        if !text(name, 255)
            || name.len() <= 4
            || !name.to_ascii_lowercase().ends_with(".exe")
            || name.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*'])
        {
            return false;
        }
    }
    for (installer, patterns) in [
        (true, &[&p.installer_x64, &p.installer_arm64][..]),
        (
            false,
            &[
                &p.portable_x64,
                &p.portable_arm64,
                &p.gpu_cuda_x64,
                &p.cpu_x64,
            ][..],
        ),
    ] {
        for pattern in patterns.iter().filter_map(|s| s.as_deref()) {
            let lower = pattern.to_ascii_lowercase();
            if !text(pattern, 200)
                || pattern
                    .replace("{version}", "")
                    .contains(['<', '>', ':', '"', '/', '\\', '|', '{', '}'])
                || !(lower.ends_with(".exe")
                    || lower.ends_with(if installer { ".msi" } else { ".zip" }))
            {
                return false;
            }
        }
    }
    match s.preferred_mode {
        InstallMode::Installer => p.installer_x64.is_some(),
        mode => p.portable_x64.as_ref().is_some_and(|s| {
            s.to_ascii_lowercase()
                .ends_with(if mode == InstallMode::PortableZip {
                    ".zip"
                } else {
                    ".exe"
                })
        }),
    }
}

pub fn validate_index(index: &StoreIndex) -> Result<()> {
    const CATEGORIES: [(&str, &str); 8] = [
        ("ai", "AI 软件专区"),
        ("productivity", "办公效率"),
        ("media", "影音图像"),
        ("files", "下载与传输"),
        ("system", "系统增强"),
        ("network", "网络工具"),
        ("notes", "笔记与写作"),
        ("dev", "开发辅助"),
    ];
    let time = |t| (1_000_000_000_000..=8_640_000_000_000_000u64).contains(&t);
    if index.schema_version != 1
        || !time(index.generated_at)
        || index.source_repo != "lkuliuying/githubsp-store"
        || index.apps.is_empty()
        || index.collections.len() < 4
        || !index
            .categories
            .iter()
            .map(|c| (c.id.as_str(), c.name.as_str(), c.highlight))
            .eq(CATEGORIES.map(|(id, name)| (id, name, id == "ai")))
    {
        return Err(protocol("商店目录版本、来源、时间或分类不符合协议"));
    }
    let mut ids = HashSet::new();
    let mut repos = HashSet::new();
    for (i, a) in index.apps.iter().enumerate() {
        let ends = ['。', '！', '？'];
        let mut sentences = a.summary.split_terminator(ends);
        if !valid_id(&a.id)
            || !ids.insert(&a.id)
            || !repository(&a.repository)
            || !repos.insert(a.repository.to_ascii_lowercase())
            || !text(&a.name, 100)
            || !chinese(&a.tagline, 40)
            || !chinese(&a.summary, 500)
            || !a.summary.ends_with(ends)
            || !(2..=3).contains(&sentences.clone().count())
            || sentences.any(str::is_empty)
            || !CATEGORIES.iter().any(|(id, _)| a.category == *id)
            || !(3..=5).contains(&a.tags.len())
            || !list(&a.tags)
            || !list(&a.beginner_badges)
            || !matches!(
                a.gpu_hint.as_str(),
                "none" | "optional_gpu" | "recommended_vram_8g"
            )
            || !strategy(&a.install_strategy)
            || a.homepage.as_ref().is_some_and(|s| !homepage(s))
            || a.alternatives_for_keywords
                .as_ref()
                .is_some_and(|v| !list(v))
        {
            return Err(protocol(format!(
                "商店目录第 {} 款软件字段或安装规则无效",
                i + 1
            )));
        }
        let snap = &a.latest_snapshot;
        let tag = &snap.tag;
        if !time(snap.published_at)
            || !chinese(&snap.summary_zh, 300)
            || snap.stars.is_some_and(|n| n > 9_007_199_254_740_991)
            || !text(tag, 200)
            || tag
                .chars()
                .any(|c| c.is_whitespace() || "~^:?*[]\\".contains(c))
            || tag.contains("..")
            || tag.contains("@{")
            || tag.split('/').any(str::is_empty)
        {
            return Err(protocol(format!("商店目录第 {} 款软件快照无效", i + 1)));
        }
    }
    let mut groups = HashSet::new();
    for c in &index.collections {
        if !valid_id(&c.id)
            || !groups.insert(&c.id)
            || ![&c.title, &c.description, &c.badge]
                .iter()
                .all(|s| text(s, 500))
            || !list(&c.app_ids)
            || !c.app_ids.iter().all(|id| ids.contains(id))
        {
            return Err(protocol("商店合集字段或软件引用无效"));
        }
    }
    Ok(())
}

pub fn find_by_repository<'a>(index: &'a StoreIndex, repo: &str) -> Option<&'a StoreApp> {
    index
        .apps
        .iter()
        .find(|a| a.repository.eq_ignore_ascii_case(repo))
}
pub fn find_by_id<'a>(index: &'a StoreIndex, id: &str) -> Option<&'a StoreApp> {
    index.apps.iter().find(|a| a.id == id)
}
pub fn recommend_alternatives<'a>(
    index: &'a StoreIndex,
    query_or_repo: &str,
    limit: usize,
) -> Vec<&'a StoreApp> {
    let query = query_or_repo
        .trim()
        .trim_end_matches('/')
        .to_ascii_lowercase();
    let key = query.rsplit('/').next().unwrap_or_default();
    if key.is_empty() || limit == 0 {
        return vec![];
    }
    let mut ranked = Vec::new();
    for a in &index.apps {
        if a.repository.eq_ignore_ascii_case(&query) {
            continue;
        }
        let matches = |s: &String| {
            let s = s.to_ascii_lowercase();
            s.contains(key) || key.contains(&s)
        };
        let score = if a.alternatives_for_keywords.iter().flatten().any(matches) {
            0
        } else if a.tags.iter().any(matches) {
            1
        } else if matches(&a.name) {
            2
        } else if matches(&a.tagline) {
            3
        } else {
            continue;
        };
        ranked.push((score, a));
    }
    ranked.sort_by_key(|(score, _)| *score);
    ranked.into_iter().take(limit).map(|(_, a)| a).collect()
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Cache {
    catalog_url: String,
    endpoint: String,
    index: StoreIndex,
    fetched_at: u64,
    etag: Option<String>,
}
impl Cache {
    fn response(self, source: &str) -> StoreIndexResponse {
        StoreIndexResponse {
            index: self.index,
            source: source.into(),
            fetched_at: self.fetched_at,
            etag: self.etag,
            refresh_error: None,
        }
    }
}

fn bundled() -> StoreIndexResponse {
    StoreIndexResponse {
        index: serde_json::from_str(BUNDLED).expect("内置商店目录应通过构建测试"),
        source: "bundled".into(),
        fetched_at: 0,
        etag: None,
        refresh_error: None,
    }
}

#[derive(Clone)]
pub struct StoreCatalog {
    path: PathBuf,
}
impl StoreCatalog {
    pub fn new(data_dir: impl AsRef<Path>) -> Self {
        Self {
            path: data_dir.as_ref().join("store-cache.json"),
        }
    }
    fn cache(&self) -> Option<Cache> {
        let mut bytes = Vec::new();
        fs::File::open(&self.path)
            .ok()?
            .take((MAX_BYTES + 65536) as u64)
            .read_to_end(&mut bytes)
            .ok()?;
        let cache: Cache = serde_json::from_slice(&bytes).ok()?;
        if let Some(tag) = &cache.etag {
            header::HeaderValue::from_str(tag).ok()?;
        }
        validate_index(&cache.index).ok()?;
        Some(cache)
    }
    fn save(&self, cache: &Cache) -> Result<()> {
        let parent = self
            .path
            .parent()
            .ok_or_else(|| protocol("商店缓存路径无效"))?;
        fs::create_dir_all(parent)?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(&mut tmp, cache)?;
        tmp.as_file().sync_all()?;
        tmp.persist(&self.path).map_err(|e| e.error)?;
        Ok(())
    }
    pub fn load_cached_or_bundled(&self) -> StoreIndexResponse {
        self.cache().map_or_else(bundled, |c| c.response("cache"))
    }
    pub async fn refresh(
        &self,
        network: &SharedNetwork,
        catalog_url: &str,
        force: bool,
    ) -> StoreIndexResponse {
        let url = match validate_catalog_url(catalog_url) {
            Ok(url) => url,
            Err(e) => {
                return StoreIndexResponse {
                    refresh_error: Some(e.message),
                    ..self.load_cached_or_bundled()
                }
            }
        };
        let net = network.current();
        self.refresh_from(
            &net.client,
            catalog_url,
            force,
            Self::endpoints(&net, &url, catalog_url),
        )
        .await
    }
    fn endpoints(net: &crate::network::Network, url: &Url, catalog_url: &str) -> Vec<String> {
        let mut endpoints = vec![catalog_url.to_owned()];
        if matches!(
            url.host_str(),
            Some("raw.githubusercontent.com" | "github.com")
        ) {
            for route in &net.routes {
                if route.id.starts_with("mirror:") {
                    if let Some(prefix) = route
                        .prefix
                        .as_deref()
                        .filter(|p| p.starts_with("https://"))
                    {
                        endpoints.push(format!("{prefix}{catalog_url}"));
                    }
                }
            }
        }
        endpoints
    }
    async fn refresh_from(
        &self,
        client: &reqwest::Client,
        catalog_url: &str,
        force: bool,
        endpoints: Vec<String>,
    ) -> StoreIndexResponse {
        let cached = self.cache();
        let same = cached.as_ref().filter(|c| c.catalog_url == catalog_url);
        if !force
            && same.is_some_and(|c| {
                now_ms()
                    .checked_sub(c.fetched_at)
                    .is_some_and(|age| age < 30 * 60 * 1000)
            })
        {
            return cached.unwrap().response("cache");
        }
        let mut error = String::new();
        for endpoint in endpoints {
            let previous = same.filter(|c| c.endpoint == endpoint);
            match fetch(client, catalog_url, &endpoint, previous).await {
                Ok(cache) => {
                    if let Err(e) = self.save(&cache) {
                        error = format!("无法写入商店缓存：{e}");
                        break;
                    }
                    return cache.response("remote");
                }
                Err(e) => error = format!("刷新商店目录失败：{e}"),
            }
        }
        let mut fallback = cached.map_or_else(bundled, |c| c.response("cache"));
        fallback.refresh_error = Some(error);
        fallback
    }
}

async fn fetch(
    client: &reqwest::Client,
    catalog_url: &str,
    endpoint: &str,
    previous: Option<&Cache>,
) -> Result<Cache> {
    let mut req = client
        .get(endpoint)
        .header(header::ACCEPT_ENCODING, "gzip")
        .timeout(Duration::from_secs(15));
    let conditional = previous.filter(|c| c.etag.is_some());
    if let Some(tag) = conditional.and_then(|c| c.etag.as_ref()) {
        req = req.header(header::IF_NONE_MATCH, tag);
    }
    let mut response = req.send().await?;
    let etag = response
        .headers()
        .get(header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    if response.status() == StatusCode::NOT_MODIFIED {
        let c = conditional.ok_or_else(|| protocol("服务器返回 304，但缺少对应缓存"))?;
        return Ok(Cache {
            catalog_url: catalog_url.into(),
            endpoint: endpoint.into(),
            index: c.index.clone(),
            fetched_at: now_ms(),
            etag: etag.or_else(|| c.etag.clone()),
        });
    }
    if response.status() != StatusCode::OK {
        return Err(protocol(format!("服务器返回 {}", response.status())));
    }
    let body = read_catalog_body(&mut response, MAX_BYTES, "商店目录超过 4 MiB").await?;
    let index = serde_json::from_slice(&body).map_err(|_| protocol("商店目录 JSON 格式无效"))?;
    validate_index(&index)?;
    Ok(Cache {
        catalog_url: catalog_url.into(),
        endpoint: endpoint.into(),
        index,
        fetched_at: now_ms(),
        etag,
    })
}

#[cfg(test)]
mod tests;
