use crate::{
    error::{DownloadError, ErrorKind, Result},
    model::{now_ms, ApiStatus},
    network::{read_catalog_body, Network, SharedNetwork},
    source::{parse_release_url, parse_resource, Resource},
};
use reqwest::{header, StatusCode};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use url::Url;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Asset {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub url: String,
    pub sha256: Option<String>,
    pub hints: Vec<String>,
    pub unavailable: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub id: u64,
    pub tag: String,
    pub name: String,
    pub prerelease: bool,
    pub url: String,
    pub notes: String,
    pub assets: Vec<Asset>,
    #[serde(default)]
    pub published_at: Option<u64>,
    /// 由 Atom 降级发现：正式版/预发布状态未经 API 确认。
    #[serde(default)]
    pub atom: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogPage {
    pub repository: String,
    pub releases: Vec<Release>,
    pub page: u32,
    pub has_more: bool,
    pub selected_url: Option<String>,
    /// 仓库改名或迁移过时，用户输入的旧名称。
    pub renamed_from: Option<String>,
}

#[derive(Deserialize)]
struct ApiAsset {
    id: u64,
    name: String,
    size: u64,
    browser_download_url: String,
    digest: Option<String>,
}
#[derive(Deserialize)]
struct ApiRelease {
    id: u64,
    tag_name: String,
    name: Option<String>,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    draft: bool,
    html_url: String,
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    assets: Vec<ApiAsset>,
}
struct Cached {
    body: serde_json::Value,
    etag: Option<String>,
    checked: u64,
}
#[derive(Default)]
struct Cache {
    entries: HashMap<String, Cached>,
    inflight: HashMap<String, std::sync::Weak<tokio::sync::watch::Sender<bool>>>,
    next_allowed: u64,
    status: ApiStatus,
    auth_generation: u64,
}

impl Cache {
    fn sync_auth(&mut self, auth_generation: u64) {
        if self.auth_generation != auth_generation {
            *self = Self {
                auth_generation,
                ..Self::default()
            };
        }
    }
}

/// 预览时查询附件大小的结果；查不到时不影响下载，留到下载时确定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetSize {
    Known(u64),
    Missing,
    Unknown,
}

#[derive(Clone)]
pub struct Catalog {
    network: SharedNetwork,
    cache: Arc<Mutex<Cache>>,
    token: CancellationToken,
}

impl Catalog {
    pub fn new(network: Network) -> Self {
        Self::new_shared(SharedNetwork::new(network))
    }

    pub fn new_shared(network: SharedNetwork) -> Self {
        Self {
            network,
            cache: Arc::new(Mutex::new(Cache::default())),
            token: CancellationToken::new(),
        }
    }
    pub fn stop(&self) {
        self.token.cancel();
    }
    /// 预览时只读取 1 字节的分段响应头来获得文件大小，不下载正文。
    /// 只走第一条线路（正式环境为 GitHub 直连），不把附件地址发给加速服务。
    pub async fn asset_size(&self, source: &crate::source::ReleaseSource) -> AssetSize {
        match self.lookup_size(source).await {
            Some(Ok(size)) => AssetSize::Known(size),
            Some(Err(())) => AssetSize::Missing,
            None => AssetSize::Unknown,
        }
    }
    async fn lookup_size(
        &self,
        source: &crate::source::ReleaseSource,
    ) -> Option<std::result::Result<u64, ()>> {
        let network = self.network.current();
        let route = network.routes.first()?;
        let request = network
            .client
            .get(route.url(source))
            .header(reqwest::header::ACCEPT_ENCODING, "identity")
            .header(reqwest::header::RANGE, "bytes=0-0")
            .send();
        let response = tokio::select! {
            _ = self.token.cancelled() => return None,
            result = tokio::time::timeout(std::time::Duration::from_secs(5), request) => result.ok()?.ok()?,
        };
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::GONE {
            Some(Err(()))
        } else if status == reqwest::StatusCode::PARTIAL_CONTENT {
            crate::network::content_range(&response)
                .ok()
                .map(|range| Ok(range.total))
        } else if status.is_success() {
            response.content_length().map(Ok)
        } else {
            None
        }
    }
    #[cfg(test)]
    pub(crate) async fn expire_cache(&self) {
        for value in self.cache.lock().await.entries.values_mut() {
            value.checked = 0;
        }
    }
    pub async fn next_allowed(&self) -> u64 {
        let mut cache = self.cache.lock().await;
        cache.sync_auth(self.network.current_with_auth_generation().1);
        cache.next_allowed
    }

    /// 最近一次 GitHub 接口/Atom 调用的配额状态。
    pub async fn api_status(&self) -> ApiStatus {
        self.api_status_with_auth_generation().await.0
    }

    pub(crate) async fn api_status_with_auth_generation(&self) -> (ApiStatus, u64) {
        let mut cache = self.cache.lock().await;
        cache.sync_auth(self.network.current_with_auth_generation().1);
        (cache.status.clone(), cache.auth_generation)
    }

    async fn get(&self, path: &[&str], query: &[(&str, String)]) -> Result<serde_json::Value> {
        if self.token.is_cancelled() {
            return Err(DownloadError::cancelled());
        }
        // 按 URL 去重并发中的重复请求（singleflight），同时允许不同仓库的请求无锁并发执行。
        let (network, auth_generation, url, key, etag, inflight_tx) = loop {
            let wait_rx = {
                let mut cache = tokio::select! {
                    _ = self.token.cancelled() => return Err(DownloadError::cancelled()),
                    cache = self.cache.lock() => cache,
                };
                if self.token.is_cancelled() {
                    return Err(DownloadError::cancelled());
                }
                let (network, auth_generation) = self.network.current_with_auth_generation();
                cache.sync_auth(auth_generation);
                let mut url = Url::parse(&network.api_base)
                    .map_err(|_| DownloadError::new(ErrorKind::InvalidInput, "官方接口配置错误"))?;
                url.path_segments_mut()
                    .map_err(|_| DownloadError::new(ErrorKind::InvalidInput, "官方接口地址无效"))?
                    .extend(path);
                if !query.is_empty() {
                    url.query_pairs_mut()
                        .extend_pairs(query.iter().map(|(k, v)| (*k, v)));
                }
                let key = url.to_string();
                let now = now_ms();
                if let Some(cached) = cache.entries.get(&key) {
                    if now.saturating_sub(cached.checked) < 60_000 {
                        return Ok(cached.body.clone());
                    }
                }
                if cache.next_allowed > now {
                    return Err(rate_error(cache.next_allowed - now));
                }
                if let Some(existing) = cache.inflight.get(&key).and_then(|w| w.upgrade()) {
                    Some(existing.subscribe())
                } else {
                    let (tx, _) = tokio::sync::watch::channel(false);
                    let tx = Arc::new(tx);
                    cache.inflight.retain(|_, w| w.strong_count() > 0);
                    cache.inflight.insert(key.clone(), Arc::downgrade(&tx));
                    let etag = cache.entries.get(&key).and_then(|v| v.etag.clone());
                    break (network, auth_generation, url, key, etag, tx);
                }
            };
            if let Some(mut rx) = wait_rx {
                tokio::select! {
                    _ = self.token.cancelled() => return Err(DownloadError::cancelled()),
                    _ = rx.changed() => {}
                }
            }
        };
        let mut request = network.apply_api_auth(
            network
                .client
                .get(url.clone())
                .header(header::ACCEPT_ENCODING, "gzip")
                .header(header::ACCEPT, "application/vnd.github+json"),
        );
        if let Some(etag) = etag.as_deref() {
            request = request.header(header::IF_NONE_MATCH, etag);
        }
        enum Outcome {
            NotModified,
            Body(serde_json::Value, Option<String>),
        }
        let operation = async {
            let mut response = request.send().await?;
            if response.url().origin() != url.origin() {
                return Err(DownloadError::new(
                    ErrorKind::Protocol,
                    "官方接口发生非官方重定向",
                ));
            }
            let status = response.status();
            let remaining = response
                .headers()
                .get("x-ratelimit-remaining")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse().ok());
            let limit = response
                .headers()
                .get("x-ratelimit-limit")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse().ok());
            let reset_at = response
                .headers()
                .get("x-ratelimit-reset")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok())
                .map(|v| v.saturating_mul(1000));
            let retry_after = response
                .headers()
                .get(header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .map(retry_delay_ms);
            let exhausted = remaining == Some(0);
            let secondary =
                if status == StatusCode::FORBIDDEN && !exhausted && retry_after.is_none() {
                    let body =
                        read_catalog_body(&mut response, 16 * 1024, "官方接口错误响应过大").await?;
                    let message = String::from_utf8_lossy(&body).to_ascii_lowercase();
                    message.contains("secondary rate limit")
                        || message.contains("abuse detection")
                        || message.contains("abuse rate limit")
                } else {
                    false
                };
            let rate_delay = if status == StatusCode::TOO_MANY_REQUESTS
                || secondary
                || retry_after.is_some()
                || exhausted
            {
                let reset = reset_at
                    .filter(|_| exhausted)
                    .map(|v| v.saturating_sub(now_ms()));
                Some(retry_after.or(reset).unwrap_or(60_000).max(1_000))
            } else {
                None
            };
            {
                let mut cache = self.cache.lock().await;
                if auth_generation != self.network.current_with_auth_generation().1 {
                    return Err(DownloadError::cancelled());
                }
                cache.status.remaining = remaining;
                cache.status.limit = limit;
                cache.status.reset_at = reset_at;
                cache.status.updated_at = Some(now_ms());
                cache.status.source = Some("api".into());
                if let Some(delay) = rate_delay {
                    cache.next_allowed = cache.next_allowed.max(now_ms().saturating_add(delay));
                    cache.status.error = Some(rate_error(delay).message);
                } else {
                    cache.status.error = None;
                }
            }
            if let Some(delay) = rate_delay {
                if !status.is_success() && status != StatusCode::NOT_MODIFIED {
                    return Err(rate_error(delay));
                }
            }
            if status == StatusCode::FORBIDDEN {
                return Err(DownloadError::new(
                    ErrorKind::Permission,
                    "访问 GitHub 接口被拒绝，请检查仓库权限或令牌权限",
                ));
            }
            if status == StatusCode::NOT_MODIFIED {
                return Ok(Outcome::NotModified);
            }
            if status == StatusCode::NOT_FOUND {
                return Err(DownloadError::new(
                    ErrorKind::NotFound,
                    "未找到公开仓库、正式版本或附件，请核对地址",
                ));
            }
            if !status.is_success() {
                return Err(DownloadError::new(
                    if status.is_server_error() || status == StatusCode::REQUEST_TIMEOUT {
                        ErrorKind::Network
                    } else {
                        ErrorKind::Protocol
                    },
                    format!(
                        "GitHub 官方接口返回 HTTP {}，标准附件直链仍可尝试下载",
                        status.as_u16()
                    ),
                ));
            }
            let response_etag = response
                .headers()
                .get(header::ETAG)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            let bytes =
                read_catalog_body(&mut response, 8 * 1024 * 1024, "官方接口响应过大").await?;
            let body: serde_json::Value = serde_json::from_slice(&bytes)
                .map_err(|_| DownloadError::new(ErrorKind::Protocol, "官方接口返回了无效数据"))?;
            Ok(Outcome::Body(body, response_etag))
        };
        let outcome = tokio::select! {
            _ = self.token.cancelled() => return Err(DownloadError::cancelled()),
            result = tokio::time::timeout(Duration::from_secs(25), operation) => {
                result.map_err(|_| DownloadError::new(ErrorKind::Network, "GitHub 官方接口请求超时"))??
            }
        };
        let mut cache = self.cache.lock().await;
        if auth_generation != self.network.current_with_auth_generation().1 {
            return Err(DownloadError::cancelled());
        }
        cache.inflight.remove(&key);
        let result = match outcome {
            Outcome::NotModified => {
                if let Some(cached) = cache.entries.get_mut(&key) {
                    cached.checked = now_ms();
                    Ok(cached.body.clone())
                } else {
                    Err(DownloadError::new(
                        ErrorKind::Network,
                        "缓存已失效，请稍后重试",
                    ))
                }
            }
            Outcome::Body(body, response_etag) => {
                if cache.entries.len() >= 128 {
                    cache
                        .entries
                        .retain(|_, v| now_ms().saturating_sub(v.checked) < 60_000);
                    if cache.entries.len() >= 128 {
                        cache.entries.clear();
                    }
                }
                cache.entries.insert(
                    key,
                    Cached {
                        body: body.clone(),
                        etag: response_etag,
                        checked: now_ms(),
                    },
                );
                Ok(body)
            }
        };
        drop(cache);
        let _ = inflight_tx.send(true);
        result
    }

    pub async fn browse(
        &self,
        input: &str,
        page: u32,
        include_prerelease: bool,
    ) -> Result<CatalogPage> {
        if page > 1000 {
            return Err(DownloadError::new(
                ErrorKind::InvalidInput,
                "版本页码超出范围",
            ));
        }
        // 输入框里可能是整段简介、跳转链接或只写了 owner/repo，先规范成标准地址。
        let resource = parse_resource(&crate::paste::normalize_input(input))?;
        if let Some(page) = self
            .browse_resource(&resource, page, include_prerelease)
            .await?
        {
            return Ok(page);
        }
        // 仓库改名或迁移后，接口会自动跳到新仓库，返回的地址都是新名称。
        // 查出当前名称后按新名称重新读取一次，结果仍按新名称严格校验。
        let old = resource.repository()?;
        let (owner, repo) = old
            .split_once('/')
            .ok_or_else(|| DownloadError::new(ErrorKind::InvalidInput, "仓库地址无效"))?;
        let moved = || DownloadError::new(ErrorKind::Protocol, "官方版本页面地址不一致");
        let current = self.get(&["repos", owner, repo], &[]).await?;
        let current = current
            .get("full_name")
            .and_then(|v| v.as_str())
            .ok_or_else(moved)?
            .to_string();
        let current = parse_resource(&format!("https://github.com/{current}"))
            .and_then(|r| r.repository())
            .map_err(|_| moved())?;
        if current.eq_ignore_ascii_case(&old) {
            return Err(moved());
        }
        let renamed = match resource {
            Resource::Repository(_) => Resource::Repository(current.clone()),
            Resource::Release(_, tag) => Resource::Release(current.clone(), tag),
            Resource::Latest(_, name) => Resource::Latest(current.clone(), name),
            Resource::Asset(url) => {
                let source = parse_release_url(&url)?;
                let mut url = source.url.clone();
                let (new_owner, new_repo) = current.split_once('/').ok_or_else(moved)?;
                url.path_segments_mut()
                    .map_err(|_| moved())?
                    .clear()
                    .extend([
                        new_owner,
                        new_repo,
                        "releases",
                        "download",
                        &source.tag,
                        &source.filename,
                    ]);
                Resource::Asset(url.to_string())
            }
        };
        let mut page = self
            .browse_resource(&renamed, page, include_prerelease)
            .await?
            .ok_or_else(moved)?;
        page.renamed_from = Some(old);
        Ok(page)
    }

    /// 读取一页版本。返回 `None` 表示官方数据都指向另一个仓库名（仓库已改名或迁移）。
    async fn browse_resource(
        &self,
        resource: &Resource,
        page: u32,
        include_prerelease: bool,
    ) -> Result<Option<CatalogPage>> {
        match self.browse_page(resource, page, include_prerelease).await {
            Err(error)
                if page == 1
                    && !include_prerelease
                    && matches!(resource, Resource::Repository(_))
                    && error.kind == ErrorKind::Network =>
            {
                // 第 0 页只含最新版，继续加载历史时仍从第 1 页开始。
                self.browse_page(resource, 0, false).await
            }
            result => result,
        }
    }

    async fn browse_page(
        &self,
        resource: &Resource,
        page: u32,
        include_prerelease: bool,
    ) -> Result<Option<CatalogPage>> {
        let repository = resource.repository()?;
        let (owner, repo) = repository
            .split_once('/')
            .ok_or_else(|| DownloadError::new(ErrorKind::InvalidInput, "仓库地址无效"))?;
        let (value, list) = match resource {
            Resource::Asset(url) => {
                let source = parse_release_url(url)?;
                (
                    self.get(
                        &["repos", owner, repo, "releases", "tags", &source.tag],
                        &[],
                    )
                    .await?,
                    false,
                )
            }
            Resource::Release(_, tag) => (
                self.get(&["repos", owner, repo, "releases", "tags", tag], &[])
                    .await?,
                false,
            ),
            Resource::Repository(_) if page > 0 || include_prerelease => (
                self.get(
                    &["repos", owner, repo, "releases"],
                    &[("per_page", "10".into()), ("page", page.max(1).to_string())],
                )
                .await?,
                true,
            ),
            _ => (
                self.get(&["repos", owner, repo, "releases", "latest"], &[])
                    .await?,
                false,
            ),
        };
        let parse_error = |_| DownloadError::new(ErrorKind::Protocol, "官方版本数据不完整");
        let raw: Vec<ApiRelease> = if list {
            serde_json::from_value(value).map_err(parse_error)?
        } else {
            vec![serde_json::from_value(value).map_err(parse_error)?]
        };
        let has_more = if list {
            raw.len() == 10
        } else {
            matches!(resource, Resource::Repository(_))
        };
        let mut releases = Vec::new();
        for mut release in raw {
            if release.draft || (list && release.prerelease && !include_prerelease) {
                continue;
            }
            if release.assets.len() >= 100 {
                let id = release.id.to_string();
                let mut all = Vec::new();
                for asset_page in 1..=100 {
                    let values = self
                        .get(
                            &["repos", owner, repo, "releases", &id, "assets"],
                            &[("per_page", "100".into()), ("page", asset_page.to_string())],
                        )
                        .await?;
                    let values: Vec<ApiAsset> =
                        serde_json::from_value(values).map_err(parse_error)?;
                    let last = values.len() < 100;
                    all.extend(values);
                    if last {
                        break;
                    }
                    if asset_page == 100 {
                        return Err(DownloadError::new(
                            ErrorKind::Protocol,
                            "附件数量过多，请使用附件直链",
                        ));
                    }
                }
                release.assets = all;
            }
            let mut assets = Vec::new();
            for asset in release.assets {
                let parsed = crate::source::parse_asset_location(&asset.browser_download_url)?;
                let same_repository =
                    format!("{}/{}", parsed.owner, parsed.repo).eq_ignore_ascii_case(&repository);
                if !same_repository
                    && parsed.tag == release.tag_name
                    && parsed.filename == asset.name
                {
                    return Ok(None);
                }
                if !same_repository
                    || parsed.tag != release.tag_name
                    || parsed.filename != asset.name
                {
                    return Err(DownloadError::new(
                        ErrorKind::Protocol,
                        "官方附件与来源仓库或版本不一致",
                    ));
                }
                assets.push(Asset {
                    unavailable: crate::source::validate_filename(&asset.name)
                        .err()
                        .map(|error| error.message),
                    id: asset.id,
                    hints: hints(&asset.name),
                    name: asset.name,
                    size: asset.size,
                    url: parsed.url.to_string(),
                    sha256: digest(asset.digest),
                });
            }
            if matches!(parse_resource(&release.html_url), Ok(Resource::Release(ref actual, ref tag)) if !actual.eq_ignore_ascii_case(&repository) && *tag == release.tag_name)
            {
                return Ok(None);
            }
            if !matches!(parse_resource(&release.html_url), Ok(Resource::Release(ref actual, ref tag)) if actual.eq_ignore_ascii_case(&repository) && *tag == release.tag_name)
            {
                return Err(DownloadError::new(
                    ErrorKind::Protocol,
                    "官方版本页面地址不一致",
                ));
            }
            releases.push(Release {
                id: release.id,
                tag: release.tag_name,
                name: release.name.unwrap_or_default(),
                prerelease: release.prerelease,
                url: release.html_url,
                notes: release.body.unwrap_or_default(),
                assets,
                published_at: release.published_at.as_deref().and_then(parse_timestamp),
                atom: false,
            });
        }
        let selected_url = if let Resource::Latest(_, Some(name)) = resource {
            Some(
                releases
                    .iter()
                    .flat_map(|r| &r.assets)
                    .find(|asset| asset.name == *name)
                    .ok_or_else(|| {
                        DownloadError::new(
                            ErrorKind::NotFound,
                            "最新正式版中没有此附件，请重新选择",
                        )
                    })?
                    .url
                    .clone(),
            )
        } else {
            None
        };
        Ok(Some(CatalogPage {
            repository,
            releases,
            page,
            has_more,
            selected_url,
            renamed_from: None,
        }))
    }

    /// 官方 API 不可用时，从公开的 releases.atom 获取最新版本（无附件、无预发布过滤）。
    pub async fn atom_latest(&self, repository: &str) -> Result<Release> {
        if self.token.is_cancelled() {
            return Err(DownloadError::cancelled());
        }
        let resource = parse_resource(&format!("https://github.com/{repository}"))?;
        let repository = resource.repository()?;
        let url = Url::parse(&format!("https://github.com/{repository}/releases.atom"))
            .map_err(|_| DownloadError::new(ErrorKind::InvalidInput, "仓库地址无效"))?;
        let (network, auth_generation) = self.network.current_with_auth_generation();
        let operation = async {
            let mut response = network
                .client
                .get(url.clone())
                .header(
                    header::ACCEPT,
                    "application/atom+xml, application/xml;q=0.9",
                )
                .send()
                .await?;
            if response.url().origin() != url.origin() {
                return Err(DownloadError::new(
                    ErrorKind::Protocol,
                    "版本源发生非官方重定向",
                ));
            }
            if response.status() == StatusCode::NOT_FOUND {
                return Err(DownloadError::new(
                    ErrorKind::NotFound,
                    "未找到公开仓库或版本源",
                ));
            }
            if !response.status().is_success() {
                return Err(DownloadError::new(
                    ErrorKind::Network,
                    format!("GitHub 版本源返回 HTTP {}", response.status().as_u16()),
                ));
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await? {
                if bytes.len() + chunk.len() > 2 * 1024 * 1024 {
                    return Err(DownloadError::new(ErrorKind::Protocol, "版本源响应过大"));
                }
                bytes.extend_from_slice(&chunk);
            }
            let body = String::from_utf8_lossy(&bytes).into_owned();
            let canonical = response
                .url()
                .path()
                .strip_prefix('/')
                .and_then(|p| p.strip_suffix("/releases.atom"))
                .filter(|repo| repo.split('/').count() == 2)
                .ok_or_else(|| DownloadError::new(ErrorKind::Protocol, "版本源重定向地址无效"))?;
            parse_atom(&body, canonical)
                .ok_or_else(|| DownloadError::new(ErrorKind::Protocol, "版本源中没有可用版本"))
        };
        let result = tokio::select! {
            _ = self.token.cancelled() => Err(DownloadError::cancelled()),
            result = tokio::time::timeout(Duration::from_secs(15), operation) => result.map_err(|_| DownloadError::new(ErrorKind::Network, "GitHub 版本源请求超时"))?
        };
        let mut cache = self.cache.lock().await;
        if auth_generation != self.network.current_with_auth_generation().1 {
            return result;
        }
        cache.sync_auth(auth_generation);
        cache.status.updated_at = Some(now_ms());
        match &result {
            Ok(_) => {
                cache.status.source = Some("atom".into());
                cache.status.error = None;
            }
            Err(error) => cache.status.error = Some(error.message.clone()),
        }
        result
    }

    pub async fn resolve(&self, input: &str) -> Result<(String, Option<Asset>)> {
        match parse_resource(input)? {
            Resource::Asset(url) => {
                // 标准直链不依赖目录 API 成功，下载核心仍会重新获取官方摘要。
                let source = parse_release_url(&url)?;
                let asset = self.browse(&url, 0, true).await.ok().and_then(|page| {
                    let renamed = page.renamed_from.is_some();
                    page.releases
                        .into_iter()
                        .filter(|r| r.tag == source.tag)
                        .flat_map(|r| r.assets)
                        .find(|a| a.url == url || (renamed && a.name == source.filename))
                });
                Ok((asset.as_ref().map_or(url, |a| a.url.clone()), asset))
            }
            Resource::Latest(_, Some(_)) => {
                let page = self.browse(input, 0, false).await?;
                let url = page
                    .selected_url
                    .ok_or_else(|| DownloadError::new(ErrorKind::NotFound, "未找到附件"))?;
                let asset = page
                    .releases
                    .into_iter()
                    .flat_map(|r| r.assets)
                    .find(|a| a.url == url);
                Ok((url, asset))
            }
            _ => Err(DownloadError::new(
                ErrorKind::InvalidInput,
                "请先从版本列表选择附件；批量输入只接受附件直链",
            )),
        }
    }
}

pub use crate::network::parse_checksum_file as parse_checksum_manifest;

#[test]
fn companion_checksums_and_ai_labels() {
    let hash = "AB".repeat(32);
    for manifest in [
        format!("{hash}  app.exe"),
        format!("{hash} *app.exe"),
        format!("SHA256 (app.exe) = {hash}"),
        format!("{hash} ./app.exe"),
    ] {
        assert_eq!(
            parse_checksum_manifest(&manifest, "app.exe", false),
            Some(hash.to_lowercase())
        );
        assert!(parse_checksum_manifest(&manifest, "other.exe", false).is_none());
    }
    assert_eq!(
        parse_checksum_manifest(&hash, "app.exe", true),
        Some(hash.to_lowercase())
    );
    assert!(parse_checksum_manifest(&hash, "app.exe", false).is_none());
    assert!(parse_checksum_manifest(
        &format!("{hash}{}", " ".repeat(512 * 1024)),
        "app.exe",
        true
    )
    .is_none());
    let make = |name: &str| Asset {
        id: 1,
        name: name.into(),
        size: 64,
        url: String::new(),
        sha256: None,
        hints: vec![],
        unavailable: None,
    };
    let mut assets = [make("SHA256SUMS.txt"), make("app.exe.sha256")];
    assert_eq!(
        find_checksum_asset(&assets, "app.exe").unwrap().name,
        "app.exe.sha256"
    );
    assets[1].size = 512 * 1024 + 1;
    assert_eq!(
        find_checksum_asset(&assets, "app.exe").unwrap().name,
        "SHA256SUMS.txt"
    );
    for marker in ["CUDA", "DirectML", "ROCm", "Vulkan", "CPU"] {
        assert!(hints(marker).iter().any(|hint| hint.contains(marker)));
    }
}

pub fn find_checksum_asset<'a>(assets: &'a [Asset], filename: &str) -> Option<&'a Asset> {
    use crate::network::{is_checksum_asset, is_single_file_checksum, MAX_CHECKSUM_BYTES};
    assets
        .iter()
        .filter(|a| {
            a.unavailable.is_none()
                && (1..=MAX_CHECKSUM_BYTES).contains(&a.size)
                && is_checksum_asset(&a.name, filename)
        })
        .min_by_key(|a| !is_single_file_checksum(&a.name, filename))
}

pub async fn resolve_companion_sha256(
    network: &SharedNetwork,
    release: &Release,
    asset: &Asset,
) -> Option<String> {
    if release.atom {
        return None;
    }
    let candidate = find_checksum_asset(&release.assets, &asset.name)?;
    let source = parse_release_url(&asset.url).ok()?;
    let sums = parse_release_url(&candidate.url).ok()?;
    if source.tag != release.tag
        || source.tag != sums.tag
        || source.filename != asset.name
        || sums.filename != candidate.name
        || !source.owner.eq_ignore_ascii_case(&sums.owner)
        || !source.repo.eq_ignore_ascii_case(&sums.repo)
    {
        return None;
    }
    let net = network.current();
    tokio::time::timeout(
        net.probe_timeout,
        net.read_checksum(&candidate.url, &candidate.name, &asset.name),
    )
    .await
    .ok()?
}

fn digest(value: Option<String>) -> Option<String> {
    value
        .and_then(|v| v.strip_prefix("sha256:").map(str::to_ascii_lowercase))
        .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
}
fn hints(name: &str) -> Vec<String> {
    let name = name.to_ascii_lowercase();
    let mut result = Vec::new();
    for (matched, label) in [
        (
            name.contains("win")
                || name.ends_with(".exe")
                || name.ends_with(".msi")
                || name.contains("windows"),
            "Windows",
        ),
        (
            name.contains("macos")
                || name.contains("darwin")
                || name.ends_with(".dmg")
                || name.contains("osx"),
            "macOS",
        ),
        (
            name.contains("linux")
                || name.ends_with(".appimage")
                || name.ends_with(".deb")
                || name.ends_with(".rpm"),
            "Linux",
        ),
        (
            name.contains("x64")
                || name.contains("amd64")
                || name.contains("x86_64")
                || name.contains("win64"),
            "x64",
        ),
        (
            name.contains("arm64") || name.contains("aarch64") || name.contains("universal"),
            "ARM64",
        ),
        (name.ends_with(".exe") || name.ends_with(".msi"), "安装包"),
        (
            [".zip", ".7z", ".tar.gz", ".rar"]
                .iter()
                .any(|s| name.ends_with(s)),
            "压缩包",
        ),
    ] {
        if matched {
            result.push(label.into());
        }
    }
    crate::selection::add_ai_hints(&name, &mut result);
    result
}

/// 把 `YYYY-MM-DDTHH:MM:SSZ` 或带小数/偏移的时间转换为 Unix 毫秒。
fn parse_timestamp(value: &str) -> Option<u64> {
    let value = value.trim();
    let bytes = value.as_bytes();
    if bytes.len() < 19 || bytes[4] != b'-' || bytes[7] != b'-' || bytes[10] != b'T' {
        return None;
    }
    let number = |range: std::ops::Range<usize>| -> Option<i64> {
        std::str::from_utf8(&bytes[range]).ok()?.parse().ok()
    };
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=60).contains(&second)
    {
        return None;
    }
    let mut index = 19;
    let mut frac_ms = 0_i64;
    if bytes.get(index) == Some(&b'.') {
        index += 1;
        let digits = bytes[index..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if digits > 0 {
            let fraction: String =
                String::from_utf8_lossy(&bytes[index..index + digits]).into_owned();
            let fraction = format!("{:0<3}", &fraction[..fraction.len().min(3)]);
            frac_ms = fraction.parse::<i64>().unwrap_or(0);
            index += digits;
        }
    }
    let mut offset_seconds = 0_i64;
    match bytes.get(index) {
        None | Some(b'Z') | Some(b'z') => {}
        Some(sign @ (b'+' | b'-')) => {
            let tail = &bytes[index + 1..];
            if tail.len() < 5 || tail[2] != b':' {
                return None;
            }
            let tz_hour: i64 = std::str::from_utf8(&tail[0..2]).ok()?.parse().ok()?;
            let tz_min: i64 = std::str::from_utf8(&tail[3..5]).ok()?.parse().ok()?;
            if !(0..=23).contains(&tz_hour) || !(0..=59).contains(&tz_min) {
                return None;
            }
            let total = tz_hour * 3_600 + tz_min * 60;
            // RFC3339 偏移表示本地时间相对 UTC 的差值，换算 UTC 须减去偏移。
            offset_seconds = if *sign == b'+' { total } else { -total };
        }
        Some(_) => return None,
    }
    let days = days_from_civil(year, month, day);
    let seconds = days * 86_400 + hour * 3_600 + minute * 60 + second - offset_seconds;
    let millis = seconds.checked_mul(1_000)?.checked_add(frac_ms)?;
    Some(millis.max(0) as u64)
}

/// Howard Hinnant 的 civil_from_days 逆运算；返回 1970-01-01 起的天数。
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn xml_block<'a>(body: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}");
    let start = body.find(&open)?;
    let start = body[start..].find('>')? + start + 1;
    let close = format!("</{tag}>");
    let end = body[start..].find(&close)? + start;
    Some(&body[start..end])
}

fn xml_attr(block: &str, attribute: &str) -> Option<String> {
    let needle = format!("{attribute}=\"");
    let start = block.find(&needle)? + needle.len();
    let end = block[start..].find('"')? + start;
    Some(decode_entities(&block[start..end]))
}

fn xml_text(block: &str, tag: &str) -> Option<String> {
    xml_block(block, tag)
        .map(decode_entities)
        .map(|value| value.trim().to_string())
}

fn decode_entities(value: &str) -> String {
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn strip_tags(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    let mut inside = false;
    for ch in value.chars() {
        match ch {
            '<' => inside = true,
            '>' => {
                inside = false;
                result.push(' ');
            }
            _ if !inside => result.push(ch),
            _ => {}
        }
    }
    result.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_atom(body: &str, repository: &str) -> Option<Release> {
    let entry = xml_block(body, "entry")?;
    let tag = xml_text(entry, "title").unwrap_or_default();
    let link = entry
        .find("<link")
        .and_then(|start| {
            let end = entry[start..].find('>')? + start;
            entry[start..end].to_string().into()
        })
        .and_then(|element| xml_attr(&element, "href"))
        .or_else(|| xml_attr(entry, "href"))?;
    let (repo_name, release_tag) = match parse_resource(&link).ok()? {
        Resource::Release(repo, tag) => (repo, tag),
        Resource::Asset(url) => {
            let parsed = parse_release_url(&url).ok()?;
            (format!("{}/{}", parsed.owner, parsed.repo), parsed.tag)
        }
        Resource::Repository(_) | Resource::Latest(_, _) => return None,
    };
    if !repo_name.eq_ignore_ascii_case(repository) {
        return None;
    }
    let published_at = xml_text(entry, "updated")
        .or_else(|| xml_text(entry, "published"))
        .as_deref()
        .and_then(parse_timestamp);
    let notes = xml_text(entry, "content")
        .or_else(|| xml_text(entry, "summary"))
        .map(|value| strip_tags(&value))
        .unwrap_or_default();
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in format!("{}:{release_tag}", repository.to_ascii_lowercase()).as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    Some(Release {
        id: hash.max(1),
        name: if tag.trim().is_empty() {
            release_tag.clone()
        } else {
            tag
        },
        tag: release_tag,
        prerelease: false,
        url: link,
        notes,
        assets: Vec::new(),
        published_at,
        atom: true,
    })
}

fn rate_error(delay: u64) -> DownloadError {
    let mut error = DownloadError::new(
        ErrorKind::Network,
        format!("GitHub 接口限流，请在约 {} 秒后重试", delay.div_ceil(1000)),
    );
    error.retry_after = Some(Duration::from_millis(delay));
    error
}
fn retry_delay_ms(value: &str) -> u64 {
    value
        .parse::<u64>()
        .map(|v| v.saturating_mul(1000))
        .unwrap_or_else(|_| {
            httpdate::parse_http_date(value)
                .ok()
                .and_then(|v| v.duration_since(std::time::SystemTime::now()).ok())
                .map(|v| v.as_millis() as u64)
                .unwrap_or(60_000)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn token_changes_clear_cooldown_and_ignore_old_rate_limit_responses() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::{TcpListener, TcpStream};
        use tokio::sync::oneshot;

        async fn accept_request(listener: &TcpListener, authenticated: bool) -> TcpStream {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(&mut socket);
            let mut request = String::new();
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                request.push_str(&line);
            }
            assert_eq!(
                request
                    .to_ascii_lowercase()
                    .contains("authorization: bearer test_token\r\n"),
                authenticated
            );
            socket
        }

        const LIMITED: &[u8] = b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 3600\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        const OK: &[u8] =
            b"HTTP/1.1 200 OK\r\nX-RateLimit-Remaining: 49\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]";
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let shared = SharedNetwork::new(Network {
            api_base: format!("http://{}", listener.local_addr().unwrap()),
            client: reqwest::Client::builder().no_proxy().build().unwrap(),
            ..Network::production().unwrap()
        });
        let catalog = Catalog::new_shared(shared.clone());
        let (started, pending) = oneshot::channel();
        let (release, released) = oneshot::channel();
        let server = tokio::spawn(async move {
            accept_request(&listener, false)
                .await
                .write_all(LIMITED)
                .await
                .unwrap();
            accept_request(&listener, true)
                .await
                .write_all(OK)
                .await
                .unwrap();
            let mut old = accept_request(&listener, true).await;
            started.send(()).unwrap();
            accept_request(&listener, false)
                .await
                .write_all(OK)
                .await
                .unwrap();
            released.await.unwrap();
            old.write_all(LIMITED).await.unwrap();
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            assert!(catalog.get(&["first"], &[]).await.is_err());
            assert!(catalog.next_allowed().await > now_ms());
            assert!(catalog.api_status().await.error.is_some());

            shared.set_github_token(Some("test_token".into()));
            assert_eq!(catalog.next_allowed().await, 0);
            assert!(catalog.api_status().await.error.is_none());
            assert!(catalog.get(&["first"], &[]).await.is_ok());

            let old_catalog = catalog.clone();
            let old_request = tokio::spawn(async move { old_catalog.get(&["second"], &[]).await });
            pending.await.unwrap();
            shared.set_github_token(None);
            assert!(catalog.api_status().await.remaining.is_none());
            assert!(catalog.get(&["second"], &[]).await.is_ok());
            release.send(()).unwrap();
            assert_eq!(
                old_request.await.unwrap().unwrap_err().kind,
                ErrorKind::Cancelled
            );
            assert_eq!(catalog.next_allowed().await, 0);
            assert_eq!(catalog.api_status().await.remaining, Some(49));
            assert!(catalog.api_status().await.error.is_none());
            server.await.unwrap();
        })
        .await
        .unwrap();
    }

    #[test]
    fn parse_atom_accepts_real_github_release_tag_links() {
        let feed = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>Release notes from githubsp</title>
  <entry>
    <id>tag:github.com,2008:Repository/1/v0.5.0</id>
    <updated>2026-11-20T10:30:00+08:00</updated>
    <link rel="alternate" type="text/html" href="https://github.com/lkuliuying/githubsp/releases/tag/v0.5.0"/>
    <title>GitHubSP v0.5.0</title>
    <content type="html">&lt;p&gt;宽屏右侧栏更新&lt;/p&gt;</content>
  </entry>
</feed>"#;
        let release = parse_atom(feed, "lkuliuying/githubsp").expect("应解析真实 GitHub Atom feed");
        assert_eq!(release.tag, "v0.5.0");
        assert_eq!(release.name, "GitHubSP v0.5.0");
        let unnamed =
            parse_atom(&feed.replace("GitHubSP v0.5.0", ""), "LKULIUYING/githubsp").unwrap();
        assert_eq!(unnamed.id, release.id);
        assert_eq!(unnamed.name, release.tag);
        assert!(release.atom);
        assert_eq!(
            release.url,
            "https://github.com/lkuliuying/githubsp/releases/tag/v0.5.0"
        );
        assert_eq!(release.notes, "宽屏右侧栏更新");
        assert_eq!(
            release.published_at,
            parse_timestamp("2026-11-20T02:30:00Z")
        );
        assert!(parse_atom(feed, "other/repo").is_none());
    }

    #[test]
    fn parse_timestamp_handles_utc_and_timezone_offsets() {
        let utc = parse_timestamp("2026-11-20T02:30:00Z").unwrap();
        assert_eq!(parse_timestamp("2026-11-20T10:30:00+08:00"), Some(utc));
        assert_eq!(parse_timestamp("2026-11-19T19:30:00-07:00"), Some(utc));
        assert_eq!(parse_timestamp("2026-11-20T02:30:00.25Z"), Some(utc + 250));
        assert_eq!(parse_timestamp("not-a-timestamp"), None);
    }

    #[tokio::test]
    async fn catalog_get_allows_concurrent_requests_without_holding_cache_lock() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let server_barrier = barrier.clone();
        let server = tokio::spawn(async move {
            let mut tasks = Vec::new();
            for _ in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let b = server_barrier.clone();
                tasks.push(tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let _ = socket.read(&mut buf).await;
                    // 若 Catalog::get 持锁串行请求，第二个请求永远到不了这里，会超时死锁。
                    b.wait().await;
                    let body = "[]";
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                }));
            }
            for task in tasks {
                task.await.unwrap();
            }
        });
        let network = Network {
            client: reqwest::Client::builder().no_proxy().build().unwrap(),
            routes: Vec::new(),
            api_base: format!("http://{addr}"),
            probe_timeout: Duration::from_secs(5),
            idle_timeout: Duration::from_secs(5),
            retry_delay: Duration::from_millis(10),
            github_token: None,
        };
        let catalog = Catalog::new(network);
        let (a, b) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(
                catalog.browse("https://github.com/test/repo-a", 1, false),
                catalog.browse("https://github.com/test/repo-b", 1, false),
            )
        })
        .await
        .expect("并发请求不应被缓存锁串行阻塞");
        assert!(a.is_ok());
        assert!(b.is_ok());
        server.await.unwrap();
    }
}
