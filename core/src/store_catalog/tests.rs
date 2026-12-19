use super::*;
use crate::{model::StoreSettings, network::Network, network_settings::NetworkSettings};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

#[test]
fn bundled_matches_protocol_and_search() {
    let index = bundled().index;
    validate_index(&index).unwrap();
    assert_eq!(
        serde_json::to_value(&index).unwrap(),
        serde_json::from_str::<serde_json::Value>(BUNDLED).unwrap()
    );
    assert!(index.apps.len() >= 40);
    assert!(index.apps.iter().filter(|a| a.category == "ai").count() >= 10);
    assert_eq!(
        find_by_repository(&index, "CHERRYHQ/Cherry-Studio")
            .unwrap()
            .id,
        "cherry-studio"
    );
    assert!(find_by_id(&index, "jan").is_some());
    assert_eq!(
        recommend_alternatives(&index, "org/Open-WebUI", 1)[0].id,
        "cherry-studio"
    );
    assert!(recommend_alternatives(&index, "chatbot", 1).len() == 1);
    assert!(recommend_alternatives(&index, "", 3).is_empty());
}
#[test]
fn rejects_malformed_and_unknown_fields() {
    let mut index = serde_json::to_value(bundled().index).unwrap();
    for (pointer, bad) in [
        ("/schemaVersion", serde_json::json!(2)),
        ("/categories/0/highlight", false.into()),
        ("/apps/0/homepage", "https://localhost".into()),
        ("/apps/0/homepage", serde_json::Value::Null),
        (
            "/apps/0/installStrategy/assetPatterns/installerX64",
            "../bad.exe".into(),
        ),
        ("/apps/0/latestSnapshot/tag", "../bad".into()),
        ("/apps/0/tags/0", "\u{202e}evil".into()),
        ("/apps/0/repository", "JANHQ/JAN".into()),
        ("/collections/0/appIds/0", "missing".into()),
    ] {
        let mut bad_index = index.clone();
        *bad_index.pointer_mut(pointer).unwrap() = bad;
        assert!(
            !serde_json::from_value::<StoreIndex>(bad_index)
                .is_ok_and(|i| validate_index(&i).is_ok()),
            "{pointer}"
        );
    }
    index["apps"][0]["command"] = "run".into();
    assert!(serde_json::from_value::<StoreIndex>(index).is_err());
}

#[tokio::test]
async fn remote_index_accepts_gzip_and_limits_decoded_size() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/index.json", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let mut index = BUNDLED.as_bytes().to_vec();
        for size in [index.len(), MAX_BYTES + 1] {
            index.resize(size, b' ');
            let body = crate::tests_v2::gzip(&index);
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut raw = [0u8; 4096];
            let n = stream.read(&mut raw).await.unwrap();
            assert!(String::from_utf8_lossy(&raw[..n])
                .to_ascii_lowercase()
                .contains("accept-encoding: gzip\r\n"));
            let headers = format!("HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            stream.write_all(headers.as_bytes()).await.unwrap();
            stream.write_all(&body).await.unwrap();
        }
    });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let cache = fetch(&client, &url, &url, None).await.unwrap();
    assert_eq!(cache.index.apps.len(), bundled().index.apps.len());
    let error = fetch(&client, &url, &url, None).await.err().unwrap();
    assert_eq!(error.kind, ErrorKind::Protocol);
    assert!(error.message.contains("4 MiB"));
    server.await.unwrap();
}

#[tokio::test]
async fn mock_refresh_mirror_etag_and_fallback() {
    let tmp = tempfile::tempdir().unwrap();
    let store = StoreCatalog::new(tmp.path());
    fs::write(&store.path, b"broken").unwrap();
    assert_eq!(store.load_cached_or_bundled().source, "bundled");
    let net = Network::production_with(&NetworkSettings {
        mirrors: vec!["https://mirror.example/p/".into()],
        ..Default::default()
    })
    .unwrap();
    let url = StoreSettings::default().catalog_url;
    let endpoints = StoreCatalog::endpoints(&net, &validate_catalog_url(&url).unwrap(), &url);
    assert_eq!(
        endpoints,
        [url.clone(), format!("https://mirror.example/p/{url}")]
    );
    let custom = "https://github.com.example/index.json";
    assert_eq!(
        StoreCatalog::endpoints(&net, &validate_catalog_url(custom).unwrap(), custom),
        [custom]
    );
    let shared = SharedNetwork::new(net);
    for bad in [
        "http://127.0.0.1/",
        "https://a:b@bad.com",
        "https://a/?key",
        "https://a/#f",
    ] {
        assert!(store
            .refresh(&shared, bad, true)
            .await
            .refresh_error
            .is_some())
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        for (i, (status, body)) in [
            ("502 Bad Gateway", ""),
            ("200 OK", BUNDLED),
            ("304 Not Modified", ""),
            ("200 OK", "{}"),
            ("200 OK", ""),
        ]
        .into_iter()
        .enumerate()
        {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut raw = [0u8; 4096];
            let n = stream.read(&mut raw).await.unwrap();
            let request = String::from_utf8_lossy(&raw[..n]).to_ascii_lowercase();
            assert_eq!(request.contains("if-none-match: \"a\""), i >= 2);
            assert!(!request.contains("authorization:"));
            let size = if i == 4 { MAX_BYTES + 1 } else { body.len() };
            let response=format!("HTTP/1.1 {status}\r\nETag: \"a\"\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n{body}");
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });
    // 仅在测试中把两个已校验的 HTTPS 端点映射到本地 HTTP 服务。
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let mirror = format!("{local}/p/{url}");
    let first = store
        .refresh_from(
            &client,
            &url,
            true,
            vec![format!("{local}/direct"), mirror.clone()],
        )
        .await;
    assert_eq!(first.source, "remote", "{:?}", first.refresh_error);
    let mut cache = store.cache().unwrap();
    cache.fetched_at = 1;
    store.save(&cache).unwrap();
    let second = store
        .refresh_from(&client, &url, true, vec![mirror.clone()])
        .await;
    assert!(second.refresh_error.is_none() && second.fetched_at > 1);
    assert_eq!(store.refresh(&shared, &url, false).await.source, "cache");
    let saved = fs::read(&store.path).unwrap();
    for _ in 0..2 {
        let failed = store
            .refresh_from(&client, &url, true, vec![mirror.clone()])
            .await;
        assert!(failed.refresh_error.is_some());
        assert_eq!(failed.source, "cache");
        assert_eq!(fs::read(&store.path).unwrap(), saved);
    }
    server.await.unwrap();
}
