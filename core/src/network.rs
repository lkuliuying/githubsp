use crate::{
    error::{DownloadError, ErrorKind, Result},
    source::ReleaseSource,
};
use reqwest::{header, Client, Response, StatusCode};
use serde::Deserialize;
use std::{
    sync::{Arc, RwLock},
    time::{Duration, Instant, SystemTime},
};
use tokio_util::sync::CancellationToken;
use url::Url;

pub const PROBE_BYTES: u64 = 512 * 1024;
pub(crate) const MAX_COOLDOWN: Duration = Duration::from_secs(30 * 60);
/// 测速时至少收到这么多数据，才用部分样本估算速度。
pub const PROBE_MIN_SAMPLE: u64 = 16 * 1024;

pub fn report(route: &Route, result: &Result<Probe>) -> crate::model::RouteReport {
    crate::model::RouteReport {
        id: route.id.clone(),
        name: route.name.clone(),
        checked_at: crate::model::now_ms(),
        bytes_per_second: result.as_ref().map(|p| p.throughput()).unwrap_or(0.0),
        available: result.is_ok(),
        error: result.as_ref().err().map(|e| e.message.clone()),
    }
}

#[cfg(test)]
pub(crate) fn redirect_allowed(url: &Url, previous: usize) -> bool {
    redirect_allowed_with(url, previous, &[])
}

/// `extra` 为用户添加的镜像主机，允许镜像把请求重定向到自身。
pub(crate) fn redirect_allowed_with(url: &Url, previous: usize, extra: &[String]) -> bool {
    const HOSTS: &[&str] = &[
        "github.com",
        "api.github.com",
        "release-assets.githubusercontent.com",
        "objects.githubusercontent.com",
        "github-releases.githubusercontent.com",
        "gh-proxy.org",
        "gh-proxy.com",
        "ghproxy.net",
    ];
    previous < 5
        && url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some_and(|host| {
            (url.port().is_none() && HOSTS.contains(&host))
                || extra
                    .iter()
                    .any(|item| item == &url[url::Position::BeforeHost..url::Position::AfterPort])
        })
}

#[cfg(test)]
pub(crate) fn redirect_policy() -> reqwest::redirect::Policy {
    redirect_policy_with(Vec::new())
}

pub(crate) fn redirect_policy_with(extra: Vec<String>) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        if redirect_allowed_with(attempt.url(), attempt.previous().len(), &extra) {
            attempt.follow()
        } else {
            attempt.error("重定向目标不在允许列表或重定向次数超限")
        }
    })
}

#[derive(Debug, Clone)]
pub struct Route {
    pub id: String,
    pub name: String,
    pub prefix: Option<String>,
}

impl Route {
    pub fn url(&self, source: &ReleaseSource) -> String {
        match &self.prefix {
            Some(prefix) => format!("{prefix}{}", source.url),
            None => source.url.to_string(),
        }
    }
}

#[derive(Clone)]
pub struct Network {
    pub client: Client,
    pub routes: Vec<Route>,
    pub api_base: String,
    pub probe_timeout: Duration,
    pub idle_timeout: Duration,
    pub retry_delay: Duration,
    pub github_token: Option<String>,
}

/// 进程内可热替换的网络配置句柄，供 Engine、Catalog、Manager 共享。
#[derive(Clone)]
pub struct SharedNetwork(Arc<RwLock<(Arc<Network>, u64)>>);

impl SharedNetwork {
    pub fn new(network: Network) -> Self {
        Self(Arc::new(RwLock::new((Arc::new(network), 0))))
    }

    pub fn current(&self) -> Arc<Network> {
        self.current_with_auth_generation().0
    }

    pub(crate) fn current_with_auth_generation(&self) -> (Arc<Network>, u64) {
        self.0
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn replace(&self, network: Network) {
        let mut guard = self
            .0
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.1 = guard.1.wrapping_add(1);
        guard.0 = Arc::new(network);
    }

    pub(crate) fn set_github_token(&self, token: Option<String>) {
        let mut guard = self
            .0
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Arc::make_mut(&mut guard.0).github_token = token;
        guard.1 = guard.1.wrapping_add(1);
    }
}

pub(crate) fn configured_client(
    settings: &crate::network_settings::NetworkSettings,
    policy: reqwest::redirect::Policy,
) -> Result<Client> {
    use crate::network_settings::ProxyMode;
    settings.validate()?;
    let builder = Client::builder()
        .user_agent(concat!("GitHubSP/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .redirect(policy)
        .https_only(true);
    let client = match settings.proxy_mode {
        ProxyMode::Direct => builder.no_proxy(),
        ProxyMode::System => builder,
        ProxyMode::Custom => builder
            .no_proxy()
            .proxy(reqwest::Proxy::all(&settings.proxy_url)?),
    }
    .build()?;
    Ok(client)
}

impl Network {
    pub fn production() -> Result<Self> {
        Self::production_with(&Default::default())
    }

    pub fn production_with(settings: &crate::network_settings::NetworkSettings) -> Result<Self> {
        Self::production_with_token(settings, None)
    }

    pub fn production_with_token(
        settings: &crate::network_settings::NetworkSettings,
        github_token: Option<String>,
    ) -> Result<Self> {
        let mirrors = settings.mirror_routes();
        let client = configured_client(
            settings,
            redirect_policy_with(mirrors.iter().map(|(_, host, _)| host.clone()).collect()),
        )?;
        let mut routes = vec![
            Route {
                id: "github".into(),
                name: "GitHub 直连".into(),
                prefix: None,
            },
            Route {
                id: "gh-proxy".into(),
                name: "GH-Proxy".into(),
                prefix: Some("https://gh-proxy.org/".into()),
            },
            Route {
                id: "ghproxy-net".into(),
                name: "ghproxy.net".into(),
                prefix: Some("https://ghproxy.net/".into()),
            },
        ];
        routes.extend(mirrors.into_iter().map(|(id, host, prefix)| Route {
            id,
            name: host,
            prefix: Some(prefix),
        }));
        Ok(Self {
            client,
            routes,
            api_base: "https://api.github.com".into(),
            probe_timeout: Duration::from_secs(10),
            idle_timeout: Duration::from_secs(30),
            retry_delay: Duration::from_secs(1),
            github_token: github_token.filter(|token| !token.trim().is_empty()),
        })
    }

    /// 仅对 GitHub 官方 API 请求附加认证头，绝不发往第三方镜像。
    pub(crate) fn apply_api_auth(
        &self,
        request: reqwest::RequestBuilder,
    ) -> reqwest::RequestBuilder {
        if let Some(token) = self.github_token.as_deref() {
            request.header(header::AUTHORIZATION, format!("Bearer {token}"))
        } else {
            request
        }
    }

    pub async fn metadata(
        &self,
        source: &ReleaseSource,
        token: &CancellationToken,
    ) -> Option<Metadata> {
        let lookup = async {
            let mut url = Url::parse(&self.api_base).ok()?;
            url.path_segments_mut().ok()?.extend([
                "repos",
                &source.owner,
                &source.repo,
                "releases",
                "tags",
                &source.tag,
            ]);
            let mut response = self
                .apply_api_auth(
                    self.client
                        .get(url)
                        .header(header::ACCEPT, "application/vnd.github+json"),
                )
                .send()
                .await
                .ok()?;
            if !response.status().is_success()
                || response.url().host_str() != Url::parse(&self.api_base).ok()?.host_str()
            {
                return None;
            }
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.ok()? {
                if body.len() + chunk.len() > 4 * 1024 * 1024 {
                    return None;
                }
                body.extend_from_slice(&chunk);
            }
            let release: ReleaseMetadata = serde_json::from_slice(&body).ok()?;
            let assets = release.assets;
            let asset = assets.iter().find(|asset| {
                crate::source::parse_release_url(&asset.browser_download_url)
                    .is_ok_and(|parsed| parsed.url == source.url)
            })?;
            let sha256 = asset
                .digest
                .as_deref()
                .and_then(|digest| digest.strip_prefix("sha256:").map(str::to_owned))
                .filter(|digest| {
                    digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
                .map(|digest| digest.to_ascii_lowercase());
            Some((
                Metadata {
                    asset_id: asset.id,
                    size: asset.size,
                    sha256,
                },
                assets,
            ))
        };
        let (mut metadata, assets) = tokio::select! {
            _ = token.cancelled() => return None,
            result = tokio::time::timeout(self.probe_timeout, lookup) => result.ok().flatten()?,
        };
        if metadata.sha256.is_none() {
            let timeout = self.probe_timeout.min(Duration::from_secs(2));
            let checksum = self.lookup_checksum_asset(&assets, &source.filename);
            metadata.sha256 = tokio::select! {
                _ = token.cancelled() => return None,
                result = tokio::time::timeout(timeout, checksum) => result.ok().flatten(),
            };
        }
        Some(metadata)
    }

    async fn lookup_checksum_asset(
        &self,
        assets: &[AssetMetadata],
        filename: &str,
    ) -> Option<String> {
        let mut candidates: Vec<_> = assets
            .iter()
            .filter(|asset| {
                asset.size > 0
                    && asset.size <= MAX_CHECKSUM_BYTES
                    && asset
                        .name
                        .as_deref()
                        .is_some_and(|name| is_checksum_asset(name, filename))
            })
            .collect();
        candidates.sort_by_key(|asset| {
            !is_single_file_checksum(asset.name.as_deref().unwrap_or_default(), filename)
        });
        for candidate in candidates {
            if let Some(hash) = self
                .read_checksum(
                    &candidate.browser_download_url,
                    candidate.name.as_deref()?,
                    filename,
                )
                .await
            {
                return Some(hash);
            }
        }
        None
    }
    pub(crate) async fn read_checksum(
        &self,
        address: &str,
        name: &str,
        filename: &str,
    ) -> Option<String> {
        let url = Url::parse(address).ok()?;
        // 仅从 GitHub 官方地址拉取校验和，不走镜像。
        if url.scheme() != "https" || url.host_str() != Some("github.com") {
            return None;
        }
        let mut response = self
            .client
            .get(url)
            .header(header::ACCEPT_ENCODING, "identity")
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        if !matches!(
            response.url().host_str(),
            Some(
                "github.com"
                    | "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
                    | "github-releases.githubusercontent.com"
            )
        ) {
            return None;
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if bytes.len() + chunk.len() > MAX_CHECKSUM_BYTES as usize {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }
        let text = String::from_utf8(bytes).ok()?;
        let single_target = is_single_file_checksum(name, filename);
        parse_checksum_file(&text, filename, single_target)
    }

    pub async fn probe(
        &self,
        route: Route,
        source: &ReleaseSource,
        metadata: Option<&Metadata>,
        token: &CancellationToken,
    ) -> Result<Probe> {
        let started = Instant::now();
        let deadline = tokio::time::Instant::now() + self.probe_timeout;
        let work = async {
            let mut response = self
                .client
                .get(route.url(source))
                .header(header::ACCEPT_ENCODING, "identity")
                .header(header::RANGE, format!("bytes=0-{}", PROBE_BYTES - 1))
                .send()
                .await?;
            if response.status() == StatusCode::RANGE_NOT_SATISFIABLE
                && (metadata.is_some_and(|value| value.size == 0)
                    || response
                        .headers()
                        .get(header::CONTENT_RANGE)
                        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"bytes */0")))
            {
                response = self
                    .client
                    .get(route.url(source))
                    .header(header::ACCEPT_ENCODING, "identity")
                    .send()
                    .await?;
            }
            check_status(&response)?;
            check_encoding(&response)?;
            let range = if response.status() == StatusCode::PARTIAL_CONTENT {
                let parsed = content_range(&response)?;
                if parsed.start != 0 || parsed.end != (PROBE_BYTES - 1).min(parsed.total - 1) {
                    return Err(protocol("线路返回了错误的探测范围"));
                }
                if response
                    .content_length()
                    .is_some_and(|length| length != parsed.end + 1)
                {
                    return Err(protocol("线路返回的分段长度与范围不一致"));
                }
                Some(parsed)
            } else {
                None
            };
            let mut total = range
                .as_ref()
                .map(|range| range.total)
                .or(response.content_length());
            if let Some(metadata) = metadata {
                if total.is_some_and(|total| total != metadata.size) {
                    return Err(protocol("线路文件大小与 GitHub 官方记录不一致"));
                }
                total = Some(metadata.size);
            }
            if total.is_some_and(|size| size > i64::MAX as u64) {
                return Err(protocol("文件大小超出支持范围"));
            }
            let etag = strong_etag(&response);
            let html_type = is_html_type(&response);
            let mut sample = Vec::new();
            // 慢速网络读不满 512 KB 时，用已收到的数据估算速度，避免所有线路都被判为超时。
            // 给外层超时留出处理样本的时间，响应头也占用探测预算。
            let reserve = Duration::from_millis(250).min(self.probe_timeout / 10);
            let read_until = (tokio::time::Instant::now() + self.probe_timeout.mul_f32(0.7))
                .min(deadline - reserve);
            let mut partial = false;
            while sample.len() < PROBE_BYTES as usize {
                let chunk = match tokio::time::timeout_at(read_until, response.chunk()).await {
                    Ok(chunk) => chunk?,
                    Err(_) if sample.len() as u64 >= PROBE_MIN_SAMPLE => {
                        partial = true;
                        break;
                    }
                    Err(_) => return Err(DownloadError::new(ErrorKind::Network, "线路探测超时")),
                };
                let Some(chunk) = chunk else {
                    break;
                };
                let count = chunk.len().min(PROBE_BYTES as usize - sample.len());
                sample.extend_from_slice(&chunk[..count]);
            }
            reject_error_page(&sample, html_type, &source.filename)?;
            if let Some(total) = total {
                if !partial && sample.len() as u64 != total.min(PROBE_BYTES) {
                    return Err(protocol("线路探测内容被截断"));
                }
            }
            Ok(Probe {
                route,
                total,
                etag,
                range_supported: range.is_some(),
                bytes: sample.len() as u64,
                seconds: started.elapsed().as_secs_f64().max(0.001),
            })
        };
        tokio::select! {
            _ = token.cancelled() => Err(DownloadError::cancelled()),
            result = tokio::time::timeout_at(deadline, work) => result.map_err(|_| DownloadError::new(ErrorKind::Network, "线路探测超时"))?,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Metadata {
    pub asset_id: Option<u64>,
    pub size: u64,
    pub sha256: Option<String>,
}

#[derive(Deserialize)]
struct ReleaseMetadata {
    assets: Vec<AssetMetadata>,
}

#[derive(Deserialize)]
struct AssetMetadata {
    id: Option<u64>,
    #[serde(default)]
    name: Option<String>,
    browser_download_url: String,
    size: u64,
    digest: Option<String>,
}

pub(crate) const MAX_CHECKSUM_BYTES: u64 = 512 * 1024;
pub(crate) fn is_single_file_checksum(asset_name: &str, target: &str) -> bool {
    let lower = asset_name.to_ascii_lowercase();
    let target_lower = target.to_ascii_lowercase();
    lower == format!("{target_lower}.sha256.txt")
        || lower == format!("{target_lower}.sha256")
        || lower == format!("{target_lower}.sha256sum")
}

pub(crate) fn is_checksum_asset(asset_name: &str, target: &str) -> bool {
    if is_single_file_checksum(asset_name, target) {
        return true;
    }
    asset_name.to_ascii_lowercase().ends_with("_checksums.txt")
        || matches!(
            asset_name.to_ascii_lowercase().as_str(),
            "sha256sums"
                | "sha256sums.txt"
                | "checksums.txt"
                | "sha256.txt"
                | "checksums-sha256.txt"
        )
}

pub fn parse_checksum_file(text: &str, filename: &str, single_target: bool) -> Option<String> {
    if text.len() > MAX_CHECKSUM_BYTES as usize {
        return None;
    }
    let is_sha256 = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // 支持 `SHA256 (file) = <hex>` 与 `<hex>  [*./]file`
        if let Some(rest) = line.strip_prefix("SHA256 (") {
            if let Some((name, hash)) = rest.split_once(") = ") {
                let hash = hash.trim();
                if name
                    .trim()
                    .rsplit(['/', '\\'])
                    .next()?
                    .eq_ignore_ascii_case(filename)
                    && is_sha256(hash)
                {
                    return Some(hash.to_ascii_lowercase());
                }
            }
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let first = parts.next()?.trim();
        if !is_sha256(first) {
            continue;
        }
        if let Some(rest) = parts.next() {
            let candidate = rest
                .trim()
                .trim_start_matches('*')
                .trim_start_matches("./")
                .trim_start_matches(".\\");
            let basename = candidate.rsplit(['/', '\\']).next().unwrap_or(candidate);
            if basename.eq_ignore_ascii_case(filename) {
                return Some(first.to_ascii_lowercase());
            }
        } else if single_target {
            return Some(first.to_ascii_lowercase());
        }
    }
    None
}

#[derive(Debug, Clone)]
pub struct Probe {
    pub route: Route,
    pub total: Option<u64>,
    pub etag: Option<String>,
    pub range_supported: bool,
    pub bytes: u64,
    pub seconds: f64,
}

impl Probe {
    pub fn throughput(&self) -> f64 {
        self.bytes as f64 / self.seconds
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct ContentRange {
    pub start: u64,
    pub end: u64,
    pub total: u64,
}

pub fn parse_content_range(value: &str) -> Result<ContentRange> {
    let invalid = || protocol("服务返回了无效的 Content-Range");
    let (range, total) = value
        .strip_prefix("bytes ")
        .and_then(|value| value.split_once('/'))
        .ok_or_else(invalid)?;
    let (start, end) = range.split_once('-').ok_or_else(invalid)?;
    let start: u64 = start.parse().map_err(|_| invalid())?;
    let end: u64 = end.parse().map_err(|_| invalid())?;
    let total: u64 = total.parse().map_err(|_| invalid())?;
    if start > end || end >= total {
        return Err(invalid());
    }
    Ok(ContentRange { start, end, total })
}

pub fn content_range(response: &Response) -> Result<ContentRange> {
    parse_content_range(
        response
            .headers()
            .get(header::CONTENT_RANGE)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| protocol("分段响应缺少 Content-Range"))?,
    )
}

pub fn strong_etag(response: &Response) -> Option<String> {
    response
        .headers()
        .get(header::ETAG)
        .and_then(|value| value.to_str().ok())
        .filter(|value| value.starts_with('"') && value.ends_with('"') && value.len() >= 2)
        .map(str::to_owned)
}

pub(crate) async fn read_catalog_body(
    response: &mut Response,
    limit: usize,
    oversized: &str,
) -> Result<Vec<u8>> {
    use std::io::Read;

    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(protocol(oversized));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if chunk.len() > limit - body.len() {
            return Err(protocol(oversized));
        }
        body.extend_from_slice(&chunk);
    }
    let gzip = response
        .headers()
        .get_all(header::CONTENT_ENCODING)
        .iter()
        .flat_map(|v| v.as_bytes().split(|&b| b == b','))
        .any(|coding| coding.trim_ascii().eq_ignore_ascii_case(b"gzip"));
    if !gzip {
        return Ok(body);
    }
    let mut decoded = Vec::new();
    flate2::read::GzDecoder::new(body.as_slice())
        .take(limit as u64 + 1)
        .read_to_end(&mut decoded)
        .map_err(|_| protocol("响应的 gzip 数据损坏，解压失败"))?;
    if decoded.len() > limit {
        return Err(protocol(oversized));
    }
    Ok(decoded)
}

pub fn check_encoding(response: &Response) -> Result<()> {
    if response
        .headers()
        .get_all(header::CONTENT_ENCODING)
        .iter()
        .any(|v| !v.as_bytes().eq_ignore_ascii_case(b"identity"))
    {
        return Err(protocol("线路压缩了下载内容，无法保证字节范围正确"));
    }
    Ok(())
}

fn retry_after(value: &str) -> Option<Duration> {
    let value = value.trim();
    let delay = value
        .parse::<u64>()
        .ok()
        .map(Duration::from_secs)
        .or_else(|| {
            httpdate::parse_http_date(value)
                .ok()?
                .duration_since(SystemTime::now())
                .ok()
        })?;
    Some(delay.min(MAX_COOLDOWN))
}

pub fn check_status(response: &Response) -> Result<()> {
    let status = response.status();
    if matches!(status, StatusCode::OK | StatusCode::PARTIAL_CONTENT) {
        return Ok(());
    }
    let retryable = status.is_server_error()
        || matches!(
            status,
            StatusCode::TOO_MANY_REQUESTS | StatusCode::REQUEST_TIMEOUT
        );
    let mut error = DownloadError::new(
        if retryable {
            ErrorKind::Network
        } else if status == StatusCode::NOT_FOUND {
            ErrorKind::NotFound
        } else {
            ErrorKind::Protocol
        },
        format!(
            "下载服务返回 HTTP {}{}",
            status.as_u16(),
            if status == StatusCode::NOT_FOUND {
                "，附件不存在或不可公开访问"
            } else {
                ""
            }
        ),
    );
    error.retry_after = response
        .headers()
        .get(header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(retry_after);
    Err(error)
}

pub fn is_html_type(response: &Response) -> bool {
    response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.to_ascii_lowercase().contains("text/html"))
}

pub fn reject_error_page(bytes: &[u8], html_type: bool, filename: &str) -> Result<()> {
    let filename = filename.to_ascii_lowercase();
    if filename.ends_with(".html") || filename.ends_with(".htm") {
        return Ok(());
    }
    let prefix = String::from_utf8_lossy(&bytes[..bytes.len().min(512)])
        .trim_start_matches('\u{feff}')
        .trim_start()
        .to_ascii_lowercase();
    if html_type || prefix.starts_with("<!doctype html") || prefix.starts_with("<html") {
        return Err(protocol("线路返回了网页而非附件，已拒绝保存"));
    }
    Ok(())
}

pub fn protocol(message: impl Into<String>) -> DownloadError {
    DownloadError::new(ErrorKind::Protocol, message)
}

#[cfg(test)]
mod checksum_tests {
    use super::*;

    #[test]
    fn checksum_names_bom_and_mirror_ports() {
        let hash = "a".repeat(64);
        assert_eq!(
            parse_checksum_file(
                &format!("\u{feff}SHA256 (dir/a.zip) = {hash}"),
                "a.zip",
                false
            ),
            Some(hash)
        );
        assert!(is_checksum_asset("repo_checksums.txt", "a.zip"));
        assert!(is_single_file_checksum("a.zip.sha256.txt", "a.zip"));
        let settings = crate::network_settings::NetworkSettings {
            mirrors: vec!["https://a.example:8443/".into()],
            ..Default::default()
        };
        let routes = settings.mirror_routes();
        assert_eq!(routes[0].0, "mirror:a.example:8443");
        let hosts = [routes[0].1.clone()];
        assert!(redirect_allowed_with(
            &Url::parse("https://a.example:8443/file").unwrap(),
            1,
            &hosts
        ));
        assert!(!redirect_allowed_with(
            &Url::parse("https://a.example/file").unwrap(),
            1,
            &hosts
        ));
    }
    #[test]
    fn caps_excessive_retry_after() {
        for header in [" 8640000 ", "Thu, 01 Jan 2099 00:00:00 GMT"] {
            assert_eq!(retry_after(header), Some(MAX_COOLDOWN));
        }
    }

    #[tokio::test]
    async fn checksum_timeout_preserves_release_asset_metadata() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let source = crate::source::parse_release_url(
            "https://github.com/test/repo/releases/download/v1/file.zip",
        )
        .unwrap();
        let body = serde_json::json!({"assets": [
            {"id": 17, "size": 1024, "name": "file.zip", "browser_download_url": source.url.as_str()},
            {"id": 18, "size": 256, "name": "SHA256SUMS",
             "browser_download_url": "https://github.com/test/repo/releases/download/v1/SHA256SUMS"}
        ]}).to_string();
        let (proxy_requested, mut proxy_request) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (mut api, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(&mut api);
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
            }
            api.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();
            drop(api);
            let (proxy, _) = listener.accept().await.unwrap();
            let mut request = String::new();
            let mut reader = BufReader::new(proxy);
            reader.read_line(&mut request).await.unwrap();
            assert!(request.starts_with("CONNECT github.com:443 "));
            proxy_requested.send(()).unwrap();
            // 保持代理连接打开，但不回复校验和请求。
            std::future::pending::<()>().await;
            drop(reader);
        });
        let network = Network {
            client: Client::builder()
                .no_proxy()
                .proxy(reqwest::Proxy::https(&endpoint).unwrap())
                .build()
                .unwrap(),
            api_base: endpoint,
            probe_timeout: Duration::from_millis(750),
            ..Network::production().unwrap()
        };
        let metadata = network
            .metadata(&source, &CancellationToken::new())
            .await
            .unwrap();
        proxy_request.try_recv().unwrap();
        assert_eq!(metadata.asset_id, Some(17));
        assert_eq!(metadata.size, 1024);
        assert!(metadata.sha256.is_none());
        server.abort();
    }

    #[test]
    fn parses_common_release_checksum_formats() {
        let hex = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let upper = hex.to_ascii_uppercase();
        let sums = format!("# comment\n{upper}  *dist/app-x64.exe\nSHA256 (other.zip) = {hex}\n");
        assert_eq!(
            parse_checksum_file(&sums, "app-x64.exe", false).as_deref(),
            Some(hex)
        );
        assert_eq!(
            parse_checksum_file(&sums, "other.zip", false).as_deref(),
            Some(hex)
        );
        assert_eq!(parse_checksum_file(&sums, "missing.zip", false), None);
        assert_eq!(
            parse_checksum_file(&format!("{upper}\n"), "app-x64.exe", true).as_deref(),
            Some(hex)
        );
        assert_eq!(
            parse_checksum_file(&format!("{upper}\n"), "app-x64.exe", false),
            None
        );
    }
}
