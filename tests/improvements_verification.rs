use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ucloud_fs::error::VfsError;
use ucloud_fs::network::client::{
    BackoffConfig, GoogleDriveClient, GoogleFileMetadata, HydratedAccountData,
};
use ucloud_fs::network::limiter::MultiTierLimiter;
use ucloud_fs::routing::inode::{NewFileParams, StorageLocation};
use ucloud_fs::routing::placement::PlacementEngine;
use ucloud_fs::routing::sync::DeltaSyncEngine;
use ucloud_fs::routing::InMemoryRoutingTable;
use ucloud_fs::security::oauth::AccountTokenManager;
use ucloud_fs::security::session::SessionController;
use ucloud_fs::security::vault::AccountCredentials;
use ucloud_fs::stream::backpressure::MemoryBackpressureValve;
use ucloud_fs::vfs::driver::{DriverDependencies, UcloudFsDriver};
use ucloud_fs::vfs::notify::{MockShellNotifier, ShellNotifier};
use ucloud_fs::vfs::prompt::{AutoAcceptPrompter, ChunkPrompter};
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const MB: u64 = 1024 * 1024;

struct StrictMockCloud {
    files: Mutex<HashMap<String, Vec<u8>>>,
    sessions: Mutex<HashMap<String, Vec<u8>>>,
    deleted: Mutex<Vec<String>>,
    get_requests: AtomicUsize,
    next_id: AtomicU64,
    fail_patch: AtomicBool,
    fail_upload_init: AtomicBool,
}

impl StrictMockCloud {
    fn new() -> Self {
        Self {
            files: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
            deleted: Mutex::new(Vec::new()),
            get_requests: AtomicUsize::new(0),
            next_id: AtomicU64::new(100),
            fail_patch: AtomicBool::new(false),
            fail_upload_init: AtomicBool::new(false),
        }
    }
}

async fn mount_strict_mock(server: &MockServer, cloud: Arc<StrictMockCloud>) {
    let uri = server.uri();
    let c_init = Arc::clone(&cloud);
    Mock::given(method("POST"))
        .and(path("/upload/drive/v3/files"))
        .respond_with(move |req: &Request| {
            if c_init.fail_upload_init.load(Ordering::SeqCst) {
                return ResponseTemplate::new(403)
                    .set_body_json(serde_json::json!({ "error": "forbidden" }));
            }
            if req.url.query().unwrap_or("").contains("uploadType=multipart") {
                let fid = format!("fid_ss_{}", c_init.next_id.fetch_add(1, Ordering::SeqCst));
                // Extract raw media bytes from the second multipart part
                let raw = &req.body;
                let payload = raw
                    .windows(4)
                    .enumerate()
                    .filter(|(_, w)| *w == b"\r\n\r\n")
                    .nth(1)
                    .map(|(idx, _)| {
                        let start = idx + 4;
                        let end = raw[start..]
                            .windows(4)
                            .position(|w| w == b"\r\n--")
                            .map(|p| start + p)
                            .unwrap_or(raw.len());
                        raw[start..end].to_vec()
                    })
                    .unwrap_or_default();
                c_init.files.lock().unwrap().insert(fid.clone(), payload);
                return ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "id": fid
                }));
            }
            let sid = format!("sess_{}", c_init.next_id.fetch_add(1, Ordering::SeqCst));
            c_init.sessions.lock().unwrap().insert(sid.clone(), Vec::new());
            ResponseTemplate::new(200)
                .insert_header("Location", format!("{uri}/session_{sid}").as_str())
        })
        .mount(server)
        .await;

    // Strict Content-Range responder: verifies exact body length vs Content-Range total!
    let c_put = Arc::clone(&cloud);
    Mock::given(method("PUT"))
        .respond_with(move |req: &Request| {
            let skey = req.url.path().trim_start_matches("/session_").to_string();
            let cr = req
                .headers
                .get(wiremock::http::HeaderName::from_static("content-range"))
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");

            let mut sessions = c_put.sessions.lock().unwrap();
            let buf = sessions.entry(skey.clone()).or_default();
            buf.extend_from_slice(&req.body);

            if cr == "bytes */0" {
                assert!(req.body.is_empty(), "0-byte commit must send empty body");
                let fid = format!("fid_{skey}_{}", c_put.next_id.fetch_add(1, Ordering::SeqCst));
                c_put.files.lock().unwrap().insert(fid.clone(), Vec::new());
                return ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "id": fid,
                    "name": skey,
                    "mimeType": "application/octet-stream",
                    "size": "0"
                }));
            }

            if cr.ends_with("/*") {
                let end = buf.len().saturating_sub(1);
                return ResponseTemplate::new(308)
                    .insert_header("Range", format!("bytes=0-{end}").as_str());
            }

            let total: usize = cr
                .split_once('/')
                .and_then(|(_, t)| t.parse::<usize>().ok())
                .expect("Valid Content-Range total");
            assert_eq!(
                buf.len(),
                total,
                "Uploaded bytes ({}) must match Content-Range total ({total}) for {cr}",
                buf.len()
            );
            let fid = format!("fid_{skey}_{}", c_put.next_id.fetch_add(1, Ordering::SeqCst));
            let data = std::mem::take(buf);
            c_put.files.lock().unwrap().insert(fid.clone(), data);
            ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": fid,
                "name": skey,
                "mimeType": "application/octet-stream",
                "size": total.to_string()
            }))
        })
        .mount(server)
        .await;

    let c_get = Arc::clone(&cloud);
    Mock::given(method("GET"))
        .and(path_regex("^/drive/v3/files/"))
        .respond_with(move |req: &Request| {
            if let Some(fid) = req.url.path().strip_prefix("/drive/v3/files/") {
                c_get.get_requests.fetch_add(1, Ordering::SeqCst);
                let files = c_get.files.lock().unwrap();
                if let Some(data) = files.get(fid) {
                    if let Some(range_hdr) = req
                        .headers
                        .get(wiremock::http::HeaderName::from_static("range"))
                        .and_then(|v| v.to_str().ok())
                        && let Some(spec) = range_hdr.strip_prefix("bytes=")
                        && let Some((s, e)) = spec.split_once('-')
                    {
                        let start = s.parse::<usize>().unwrap_or(0);
                        let end = e.parse::<usize>().unwrap_or(data.len().saturating_sub(1)).min(data.len().saturating_sub(1));
                        return ResponseTemplate::new(206)
                            .insert_header("Content-Range", format!("bytes {start}-{end}/{}", data.len()).as_str())
                            .set_body_bytes(data[start..=end].to_vec());
                    }
                    return ResponseTemplate::new(200).set_body_bytes(data.clone());
                }
                return ResponseTemplate::new(404);
            }
            ResponseTemplate::new(404)
        })
        .mount(server)
        .await;

    let c_del = Arc::clone(&cloud);
    Mock::given(method("DELETE"))
        .respond_with(move |req: &Request| {
            if let Some(fid) = req.url.path().strip_prefix("/drive/v3/files/") {
                c_del.deleted.lock().unwrap().push(fid.to_string());
            }
            ResponseTemplate::new(204)
        })
        .mount(server)
        .await;

    let c_batch_del = Arc::clone(&cloud);
    Mock::given(method("POST"))
        .and(path("/batch/drive/v3"))
        .respond_with(move |req: &Request| {
            let body = String::from_utf8_lossy(&req.body);
            let mut resp = String::new();
            let mut idx = 0usize;
            for line in body.lines() {
                if let Some(rest) = line.strip_prefix("DELETE /drive/v3/files/") {
                    if let Some(fid) = rest.split_whitespace().next() {
                        c_batch_del.deleted.lock().unwrap().push(fid.to_string());
                    }
                    resp.push_str(&format!(
                        "--rb\r\nContent-Type: application/http\r\nContent-ID: <response-item-{idx}>\r\n\r\nHTTP/1.1 204 No Content\r\n\r\n"
                    ));
                    idx += 1;
                }
            }
            resp.push_str("--rb--\r\n");
            ResponseTemplate::new(200)
                .set_body_raw(resp.into_bytes(), "multipart/mixed; boundary=rb")
        })
        .mount(server)
        .await;

    let c_patch = Arc::clone(&cloud);
    Mock::given(method("PATCH"))
        .respond_with(move |_: &Request| {
            if c_patch.fail_patch.load(Ordering::SeqCst) {
                ResponseTemplate::new(500)
            } else {
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "id": "patched",
                    "name": "renamed"
                }))
            }
        })
        .mount(server)
        .await;
}

fn build_driver(
    server: &MockServer,
    accounts: &[(&str, u64, u64)],
    valve: Arc<MemoryBackpressureValve>,
) -> (
    Arc<UcloudFsDriver>,
    Arc<InMemoryRoutingTable>,
    Arc<SessionController>,
    Arc<DeltaSyncEngine>,
) {
    let limiter = Arc::new(MultiTierLimiter::with_config(
        100_000,
        200_000,
        24,
        Duration::from_secs(10),
    ));
    let client = Arc::new(
        GoogleDriveClient::with_endpoints(
            limiter,
            server.uri(),
            server.uri(),
            BackoffConfig {
                base_ms: 1,
                max_backoff_ms: 5,
                max_attempts: 1,
            },
        )
        .expect("client"),
    );
    let routing_table = Arc::new(InMemoryRoutingTable::new());
    let placement = Arc::new(PlacementEngine::with_safety_margin(MB));
    placement.set_striping_enabled(true);
    for (acc, limit, used) in accounts {
        placement.register_account(acc, *limit, *used);
    }
    let session = Arc::new(SessionController::new());
    let notifier = Arc::new(MockShellNotifier::new()) as Arc<dyn ShellNotifier>;
    let sync_engine = Arc::new(DeltaSyncEngine::new(
        Arc::clone(&client),
        Arc::clone(&routing_table),
        Arc::clone(&placement),
        Arc::clone(&session),
        Arc::clone(&notifier),
    ));
    let driver = Arc::new(UcloudFsDriver::new(DriverDependencies {
        routing_table: Arc::clone(&routing_table),
        placement_engine: Arc::clone(&placement),
        session: Arc::clone(&session),
        client: client.into(),
        sync_engine: Arc::clone(&sync_engine),
        notifier,
        prompter: Arc::new(AutoAcceptPrompter) as Arc<dyn ChunkPrompter>,
        valve,
        rt_handle: tokio::runtime::Handle::current(),
        volume_label: Some("ucloud".to_string()),
    }));
    for (acc, _, _) in accounts {
        driver.set_account_token(acc, &format!("tok_{acc}"));
    }
    (driver, routing_table, session, sync_engine)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_token_auto_refresh_and_fail_fast_upload_init() {
    let server = MockServer::start().await;
    let cloud = Arc::new(StrictMockCloud::new());
    mount_strict_mock(&server, Arc::clone(&cloud)).await;

    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "fresh_refreshed_tok",
            "expires_in": 3600,
            "token_type": "Bearer"
        })))
        .mount(&server)
        .await;

    let valve = Arc::new(MemoryBackpressureValve::new());
    let (driver, routing_table, session, _) =
        build_driver(&server, &[("acc1", 100 * MB, 0)], valve);

    // Seed an expired AccountTokenManager (expires_at_unix = 0)
    let mgr = Arc::new(AccountTokenManager::new(
        "acc1".to_string(),
        "cid".to_string(),
        "csec".to_string(),
        format!("{}/token", server.uri()),
        AccountCredentials {
            account_id: "acc1".to_string(),
            refresh_token: "ref_tok".to_string(),
            access_token: "stale_tok".to_string(),
            expires_at_unix: 0,
            client_id: None,
            client_secret: None,
            provider: Default::default(),
            s3_endpoint: None,
            s3_region: None,
            s3_bucket: None,
            s3_prefix: None,
            s3_quota_bytes: None,
            s3_force_path_style: false,
            s3_access_key_id: None,
            s3_secret_access_key: None,
        },
        reqwest::Client::new(),
    ));
    session.add_account(mgr).await;

    // Upload works using transparently refreshed token
    let fh = driver.create("/ok.txt").unwrap();
    driver.set_file_size(fh, 5).unwrap();
    driver.write(fh, 0, b"hello").unwrap();
    driver.cleanup(fh).unwrap();
    driver.close(fh).unwrap();
    driver.flush_coalescer().await;
    assert!(routing_table.resolve_path("/ok.txt").is_ok());

    // Failure during initiate_resumable_upload (> 4 MB) must propagate Err instead of falling back to 127.0.0.1:0
    cloud.fail_upload_init.store(true, Ordering::SeqCst);
    let fh2 = driver.create("/fail.txt").unwrap();
    let err = driver.set_file_size(fh2, 5 * 1024 * 1024).unwrap_err();
    assert!(matches!(err, VfsError::PermissionDenied(_)));
    driver.close(fh2).unwrap();

    // Unmount clears session and caches
    driver.unmount().unwrap();
    assert!(!session.is_unlocked());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_zero_byte_commit_and_overwrite_and_rename_rollback() {
    let server = MockServer::start().await;
    let cloud = Arc::new(StrictMockCloud::new());
    mount_strict_mock(&server, Arc::clone(&cloud)).await;

    let valve = Arc::new(MemoryBackpressureValve::new());
    let (driver, routing_table, _, _) = build_driver(&server, &[("acc1", 100 * MB, 0)], valve);

    // 1. 0-byte create + commit sends `bytes */0`
    let fh0 = driver.create("/empty.txt").unwrap();
    driver.cleanup(fh0).unwrap();
    driver.close(fh0).unwrap();
    driver.flush_coalescer().await;
    let ino0 = routing_table.resolve_path("/empty.txt").unwrap();
    assert_eq!(routing_table.get_inode(ino0).unwrap().size, 0);

    // 2. Open existing file and overwrite (TRUNCATE_EXISTING / CREATE_ALWAYS flow)
    let fh_open = driver.open("/empty.txt").unwrap();
    driver.overwrite(fh_open, 7).unwrap();
    driver.write(fh_open, 0, b"updated").unwrap();
    driver.cleanup(fh_open).unwrap();
    driver.close(fh_open).unwrap();
    driver.flush_coalescer().await;
    let ino_updated = routing_table.resolve_path("/empty.txt").unwrap();
    assert_eq!(routing_table.get_inode(ino_updated).unwrap().size, 7);

    // 3. Rename collision & rollback when Drive PATCH fails
    let fh_other = driver.create("/other.txt").unwrap();
    driver.set_file_size(fh_other, 3).unwrap();
    driver.write(fh_other, 0, b"abc").unwrap();
    driver.cleanup(fh_other).unwrap();
    driver.close(fh_other).unwrap();

    assert!(driver.rename_with_replace("/empty.txt", "/other.txt", false).is_err());

    cloud.fail_patch.store(true, Ordering::SeqCst);
    assert!(driver.rename_with_replace("/empty.txt", "/other.txt", true).is_err());
    assert!(routing_table.resolve_path("/empty.txt").is_ok());
    assert!(routing_table.resolve_path("/other.txt").is_ok());

    cloud.fail_patch.store(false, Ordering::SeqCst);
    driver.rename_with_replace("/empty.txt", "/other.txt", true).unwrap();
    assert!(routing_table.resolve_path("/empty.txt").is_err());
    assert_eq!(routing_table.get_inode(routing_table.resolve_path("/other.txt").unwrap()).unwrap().size, 7);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_streaming_striped_upload_rehydration_and_full_delete() {
    let server = MockServer::start().await;
    let cloud = Arc::new(StrictMockCloud::new());
    mount_strict_mock(&server, Arc::clone(&cloud)).await;

    let valve = Arc::new(MemoryBackpressureValve::with_ceiling(32 * MB as usize));
    let (driver, routing_table, _, _) = build_driver(
        &server,
        &[("acc_a", 25 * MB, 0), ("acc_b", 25 * MB, 0)],
        Arc::clone(&valve),
    );

    // 35 MB file exceeds each 25 MB account -> streams 16 MB + 16 MB + 3 MB chunks!
    let total_size = 35 * MB;
    let fh = driver.create("/huge.bin").unwrap();
    driver.set_file_size(fh, total_size).unwrap();

    let chunk_4mb = vec![0xABu8; 4 * MB as usize];
    let mut off = 0u64;
    while off < total_size {
        let len = ((total_size - off) as usize).min(chunk_4mb.len());
        driver.write(fh, off, &chunk_4mb[..len]).unwrap();
        off += len as u64;
        assert!(
            valve.current_usage() <= ucloud_fs::routing::CHUNK_SIZE as usize,
            "Streaming striped upload must stay bounded to <= CHUNK_SIZE"
        );
    }
    driver.cleanup(fh).unwrap();
    driver.close(fh).unwrap();

    let striped_ino = routing_table.resolve_path("/huge.bin").unwrap();
    assert!(
        !driver.read_directory("/").unwrap().iter().any(|e| e.name == ".ucloud-fs"),
        ".ucloud-fs manifest folder must be hidden from root directory listing"
    );
    let striped_node = routing_table.get_inode(striped_ino).unwrap();
    assert_eq!(striped_node.size, total_size);
    let (m_acc, m_fid) = match &striped_node.location {
        StorageLocation::StripedManifest {
            manifest_account_id,
            manifest_google_file_id,
            ..
        } => (manifest_account_id.clone(), manifest_google_file_id.clone()),
        _ => panic!("Expected StripedManifest"),
    };

    // Simulate restart/remount: hydrate manifest + raw chunk metadata into fresh table
    let (driver2, rt2, _, _) = build_driver(
        &server,
        &[("acc_a", 25 * MB, 0), ("acc_b", 25 * MB, 0)],
        Arc::new(MemoryBackpressureValve::new()),
    );
    let mut props_chunk = HashMap::new();
    props_chunk.insert("ucloud_chunk".to_string(), "true".to_string());
    rt2.hydrate_account_data(&HydratedAccountData {
        account_id: m_acc.clone(),
        user_email: None,
        storage_limit_bytes: 25 * MB,
        storage_used_bytes: 0,
        start_page_token: "t1".to_string(),
        files: vec![
            GoogleFileMetadata {
                id: "ignored_chunk_id".to_string(),
                name: ".ucloud_chunk_00000".to_string(),
                mime_type: "application/octet-stream".to_string(),
                size: Some("16777216".to_string()),
                modified_time: None,
                parents: None,
                trashed: None,
                app_properties: Some(props_chunk),
                web_view_link: None,
            },
            GoogleFileMetadata {
                id: m_fid.clone(),
                name: "huge.bin.ucloud_manifest.json".to_string(),
                mime_type: "application/json".to_string(),
                size: Some("512".to_string()),
                modified_time: Some("2026-11-27T10:00:00Z".to_string()),
                parents: None,
                trashed: None,
                app_properties: None,
                web_view_link: None,
            },
        ],
    })
    .unwrap();
    assert!(rt2.resolve_path("/.ucloud_chunk_00000").is_err(), "Raw chunk must stay hidden");
    assert_eq!(driver2.hydrate_striped_manifests().await.unwrap(), 1);
    assert!(rt2.resolve_path("/huge.bin").is_ok());
    assert!(rt2.resolve_path("/huge.bin.CANNOT_ACCESS_WITHOUT_DOWNLOADING.txt").is_ok());

    // Unlinking a chunk account must fail fast on open() naming the missing account
    driver.remove_account_token("acc_b");
    let open_err = driver.open("/huge.bin").unwrap_err();
    assert!(
        matches!(&open_err, ucloud_fs::error::VfsError::PermissionDenied(msg) if msg.contains("acc_b")),
        "Expected PermissionDenied naming missing account acc_b, got: {open_err:?}"
    );
    driver.set_account_token("acc_b", "tok_acc_b");

    // Delete removes manifest + ALL 2 chunks + warning note
    driver.delete("/huge.bin").unwrap();
    driver.flush_coalescer().await;
    assert!(routing_table.resolve_path("/huge.bin").is_err());
    assert!(
        routing_table
            .resolve_path("/huge.bin.CANNOT_ACCESS_WITHOUT_DOWNLOADING.txt")
            .is_err()
    );
    let deleted = cloud.deleted.lock().unwrap();
    assert_eq!(deleted.len(), 3, "Manifest + 2 chunks must all be deleted: {:?}", *deleted);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_workspace_url_shortcut_and_lazy_open_and_multipage_sync() {
    let server = MockServer::start().await;
    let cloud = Arc::new(StrictMockCloud::new());
    mount_strict_mock(&server, Arc::clone(&cloud)).await;

    // Multi-page changes.list mock
    Mock::given(method("GET"))
        .and(path("/drive/v3/changes"))
        .respond_with(|req: &Request| {
            let page_tok = req
                .url
                .query_pairs()
                .find(|(k, _)| k == "pageToken")
                .map(|(_, v)| v.into_owned())
                .unwrap_or_default();
            if page_tok == "p1" {
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "nextPageToken": "p2",
                    "changes": [{
                        "fileId": "doc_1",
                        "removed": false,
                        "file": {
                            "id": "doc_1",
                            "name": "Roadmap",
                            "mimeType": "application/vnd.google-apps.document",
                            "modifiedTime": "2026-11-27T12:00:00Z",
                            "webViewLink": "https://docs.google.com/document/d/doc_1/edit"
                        }
                    }]
                }))
            } else {
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "newStartPageToken": "p3",
                    "changes": [{
                        "fileId": "bin_1",
                        "removed": false,
                        "file": {
                            "id": "bin_1",
                            "name": "clip.mp4",
                            "mimeType": "video/mp4",
                            "size": "1048576"
                        }
                    }]
                }))
            }
        })
        .mount(&server)
        .await;

    cloud.files.lock().unwrap().insert("bin_1".to_string(), vec![0x42u8; 1024 * 1024]);

    let valve = Arc::new(MemoryBackpressureValve::with_ceiling(2 * MB as usize));
    let (driver, routing_table, _, sync_engine) =
        build_driver(&server, &[("acc1", 100 * MB, 0)], Arc::clone(&valve));

    sync_engine.set_start_page_token("acc1", "p1".to_string());
    let stats = sync_engine.poll_account("acc1", "tok_acc1").await.unwrap();
    assert_eq!(stats.created, 2);

    // 1. Workspace doc exposed as read-only .url shortcut with 0 media GETs
    let doc_ino = routing_table.resolve_path("/Roadmap.url").unwrap();
    assert!(routing_table.get_inode(doc_ino).unwrap().is_workspace_doc);
    let gets_before = cloud.get_requests.load(Ordering::SeqCst);
    let fh_doc = driver.open("/Roadmap.url").unwrap();
    let mut buf = [0u8; 256];
    let n = driver.read(fh_doc, 0, &mut buf).unwrap();
    driver.close(fh_doc).unwrap();
    assert_eq!(cloud.get_requests.load(Ordering::SeqCst), gets_before);
    assert_eq!(
        std::str::from_utf8(&buf[..n]).unwrap(),
        "[InternetShortcut]\r\nURL=https://docs.google.com/document/d/doc_1/edit\r\n"
    );

    // 2. open() on binary file triggers 0 eager GETs before first read()
    let fh_bin = driver.open("/clip.mp4").unwrap();
    assert_eq!(cloud.get_requests.load(Ordering::SeqCst), gets_before);
    let mut read_buf = [0u8; 4096];
    let read_n = driver.read(fh_bin, 0, &mut read_buf).unwrap();
    assert_eq!(read_n, 4096);
    assert!(read_buf.iter().all(|&b| b == 0x42));
    assert!(valve.current_usage() <= valve.ceiling());
    driver.close(fh_bin).unwrap();

    // 3. Removing one colliding file cleans collided_files
    let f_a = routing_table
        .insert_file(NewFileParams {
            parent_ino: InMemoryRoutingTable::ROOT_INO,
            name: "dup.txt",
            size: 10,
            mime_type: "text/plain",
            modified_time: 1,
            created_time: 1,
            location: StorageLocation::SingleAccount {
                account_id: "acc_a".to_string(),
                google_file_id: "ga".to_string(),
            },
            web_view_link: None,
        })
        .unwrap();
    let _f_b = routing_table
        .insert_file(NewFileParams {
            parent_ino: InMemoryRoutingTable::ROOT_INO,
            name: "dup.txt",
            size: 10,
            mime_type: "text/plain",
            modified_time: 1,
            created_time: 1,
            location: StorageLocation::SingleAccount {
                account_id: "acc_b".to_string(),
                google_file_id: "gb".to_string(),
            },
            web_view_link: None,
        })
        .unwrap();
    let _ = f_a;
    routing_table.remove(1, "dup (acc_a).txt").unwrap();
    routing_table.remove(1, "dup (acc_b).txt").unwrap();
    let f_new = routing_table
        .insert_file(NewFileParams {
            parent_ino: InMemoryRoutingTable::ROOT_INO,
            name: "dup.txt",
            size: 10,
            mime_type: "text/plain",
            modified_time: 1,
            created_time: 1,
            location: StorageLocation::SingleAccount {
                account_id: "acc_c".to_string(),
                google_file_id: "gc".to_string(),
            },
            web_view_link: None,
        })
        .unwrap();
    assert_eq!(routing_table.get_inode(f_new).unwrap().name, "dup.txt");
}
