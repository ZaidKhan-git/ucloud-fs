use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dashmap::DashMap;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use ucloud_fs::network::client::{
    BackoffConfig, GoogleChangeItem, GoogleChangesList, GoogleDriveClient, GoogleFileMetadata,
};
use ucloud_fs::network::limiter::{MultiTierLimiter, OpKind, ProviderRateProfile, QuotaCost};
use ucloud_fs::network::provider::ProviderClient;
use ucloud_fs::network::s3::{S3Client, S3Config};
use ucloud_fs::routing::inode::{NewFileParams, StorageLocation};
use ucloud_fs::routing::placement::{PlacementDecision, PlacementEngine, RoutingMode};
use ucloud_fs::routing::sync::DeltaSyncEngine;
use ucloud_fs::routing::InMemoryRoutingTable;
use ucloud_fs::security::session::SessionController;
use ucloud_fs::stream::backpressure::MemoryBackpressureValve;
use ucloud_fs::vfs::driver::{DriverDependencies, UcloudFsDriver};
use ucloud_fs::vfs::notify::MockShellNotifier;
use ucloud_fs::vfs::prompt::AutoAcceptPrompter;

fn make_driver(
    client: ProviderClient,
    routing_table: Arc<InMemoryRoutingTable>,
    placement_engine: Arc<PlacementEngine>,
    sync_engine: Arc<DeltaSyncEngine>,
) -> Arc<UcloudFsDriver> {
    let session = Arc::new(SessionController::new());
    let notifier = Arc::new(MockShellNotifier::new());
    let prompter = Arc::new(AutoAcceptPrompter);
    let valve = Arc::new(MemoryBackpressureValve::new());
    let driver = Arc::new(UcloudFsDriver::new(DriverDependencies {
        routing_table,
        placement_engine,
        session,
        client,
        sync_engine,
        notifier,
        prompter,
        valve,
        rt_handle: tokio::runtime::Handle::current(),
        volume_label: None,
    }));
    driver.set_account_token("acc_a", "tok_a");
    driver.set_account_token("acc_s3", "tok_s3");
    driver
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_deferred_single_shot_and_delete_on_close_zero_calls() {
    let server = MockServer::start().await;
    let upload_hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = Arc::clone(&upload_hits);

    Mock::given(method("POST"))
        .and(path("/upload/drive/v3/files"))
        .respond_with(move |_req: &Request| {
            let n = hits_clone.fetch_add(1, Ordering::SeqCst) + 1;
            ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": format!("gd_file_{n}")
            }))
        })
        .mount(&server)
        .await;

    let limiter = Arc::new(MultiTierLimiter::new());
    let gd = Arc::new(
        GoogleDriveClient::with_endpoints(
            limiter,
            server.uri(),
            server.uri(),
            BackoffConfig::default(),
        )
        .expect("client"),
    );
    let client = ProviderClient::from(gd);
    let rt = Arc::new(InMemoryRoutingTable::new());
    let pe = Arc::new(PlacementEngine::with_safety_margin(0));
    pe.register_account("acc_a", 1024 * 1024 * 1024, 0);
    let sess = Arc::new(SessionController::new());
    let notif = Arc::new(MockShellNotifier::new());
    let sync = Arc::new(DeltaSyncEngine::new(
        client.clone(),
        Arc::clone(&rt),
        Arc::clone(&pe),
        sess,
        notif,
    ));
    let driver = make_driver(client, Arc::clone(&rt), pe, sync);

    // 1. Deferred create -> set_file_size -> write -> cleanup => exactly 1 HTTP request
    let fh1 = driver.create("/small.txt").expect("create");
    driver.set_file_size(fh1, 11).expect("set_file_size");
    driver.write(fh1, 0, b"hello world").expect("write");
    driver.cleanup(fh1).expect("cleanup");
    driver.close(fh1).expect("close");

    // 2. create -> write -> delete_on_close -> cleanup => 0 HTTP requests
    let fh2 = driver.create("/temp.tmp").expect("create tmp");
    driver.write(fh2, 0, b"ephemeral").expect("write tmp");
    assert!(driver.mark_delete_on_close(fh2));
    driver.cleanup(fh2).expect("cleanup tmp");
    driver.close(fh2).expect("close tmp");

    driver.flush_coalescer().await;
    assert_eq!(upload_hits.load(Ordering::SeqCst), 1);
    assert!(rt.lookup(InMemoryRoutingTable::ROOT_INO, "small.txt").is_some());
    assert!(rt.lookup(InMemoryRoutingTable::ROOT_INO, "temp.tmp").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_folder_collapse_drive_and_pooled_s3() {
    let gd_server = MockServer::start().await;
    let s3_server = MockServer::start().await;

    let gd_batch_bodies = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let gd_bodies_ref = Arc::clone(&gd_batch_bodies);
    Mock::given(method("POST"))
        .and(path("/batch/drive/v3"))
        .respond_with(move |req: &Request| {
            let body = String::from_utf8_lossy(&req.body).to_string();
            let count = body.matches("DELETE /drive/v3/files/").count();
            gd_bodies_ref.lock().expect("lock").push(body);
            let mut resp = String::new();
            for i in 0..count {
                resp.push_str(&format!(
                    "--resp_b\r\nContent-Type: application/http\r\nContent-ID: <response-item-{i}>\r\n\r\nHTTP/1.1 204 No Content\r\n\r\n"
                ));
            }
            resp.push_str("--resp_b--\r\n");
            ResponseTemplate::new(200).set_body_raw(
                resp.into_bytes(),
                "multipart/mixed; boundary=resp_b",
            )
        })
        .mount(&gd_server)
        .await;

    let s3_delete_hits = Arc::new(AtomicUsize::new(0));
    let s3_hits_ref = Arc::clone(&s3_delete_hits);
    Mock::given(method("POST"))
        .and(query_param("delete", ""))
        .respond_with(move |_req: &Request| {
            s3_hits_ref.fetch_add(1, Ordering::SeqCst);
            ResponseTemplate::new(200).set_body_string("<DeleteResult></DeleteResult>")
        })
        .mount(&s3_server)
        .await;

    let limiter = Arc::new(MultiTierLimiter::new());
    let gd = Arc::new(
        GoogleDriveClient::with_endpoints(
            Arc::clone(&limiter),
            gd_server.uri(),
            gd_server.uri(),
            BackoffConfig::default(),
        )
        .expect("gd"),
    );
    let s3 = Arc::new(
        S3Client::new(
            S3Config {
                account_id: "acc_s3".to_string(),
                bucket: "bkt".to_string(),
                region: "us-east-1".to_string(),
                endpoint: Some(s3_server.uri()),
                access_key_id: "AK".to_string(),
                secret_access_key: "SK".to_string(),
                prefix: String::new(),
                quota_bytes: 10 * 1024 * 1024 * 1024,
                force_path_style: true,
            },
            Arc::clone(&limiter),
        )
        .expect("s3"),
    );

    let map = Arc::new(DashMap::new());
    map.insert("acc_a".to_string(), ProviderClient::from(gd));
    map.insert("acc_s3".to_string(), ProviderClient::from(s3));
    let client = ProviderClient::Multi(map);

    let rt = Arc::new(InMemoryRoutingTable::new());
    let dir_ino = rt
        .insert_or_merge_directory(
            InMemoryRoutingTable::ROOT_INO,
            "BigFolder",
            Some("acc_a"),
            Some("gd_folder_1"),
        )
        .expect("dir");

    for i in 0..100 {
        rt.insert_file(NewFileParams {
            parent_ino: dir_ino,
            name: &format!("gd_{i}.txt"),
            size: 10,
            mime_type: "text/plain",
            modified_time: 1,
            created_time: 1,
            location: StorageLocation::SingleAccount {
                account_id: "acc_a".to_string(),
                google_file_id: format!("gd_f_{i}"),
            },
            web_view_link: None,
        })
        .expect("insert gd");
    }
    rt.insert_file(NewFileParams {
        parent_ino: dir_ino,
        name: "s3_obj.bin",
        size: 10,
        mime_type: "application/octet-stream",
        modified_time: 1,
        created_time: 1,
        location: StorageLocation::SingleAccount {
            account_id: "acc_s3".to_string(),
            google_file_id: "BigFolder/s3_obj.bin".to_string(),
        },
        web_view_link: None,
    })
    .expect("insert s3");

    let pe = Arc::new(PlacementEngine::with_safety_margin(0));
    pe.register_account("acc_a", 1024 * 1024 * 1024, 0);
    pe.register_account("acc_s3", 1024 * 1024 * 1024, 0);
    let sess = Arc::new(SessionController::new());
    let notif = Arc::new(MockShellNotifier::new());
    let sync = Arc::new(DeltaSyncEngine::new(
        client.clone(),
        Arc::clone(&rt),
        Arc::clone(&pe),
        sess,
        notif,
    ));
    let driver = make_driver(client, Arc::clone(&rt), pe, sync);

    for i in 0..100 {
        driver
            .delete(&format!("/BigFolder/gd_{i}.txt"))
            .expect("del gd");
    }
    driver.delete("/BigFolder/s3_obj.bin").expect("del s3");
    driver.delete("/BigFolder").expect("del folder");

    driver.flush_coalescer().await;

    let bodies = gd_batch_bodies.lock().expect("lock");
    assert_eq!(bodies.len(), 1);
    let delete_count = bodies[0].matches("DELETE /drive/v3/files/").count();
    assert_eq!(delete_count, 1, "Expected 100 child deletes to collapse into 1 folder DELETE");
    assert!(bodies[0].contains("DELETE /drive/v3/files/gd_folder_1 "));
    assert_eq!(s3_delete_hits.load(Ordering::SeqCst), 1);
}

struct PartialRetryResponder {
    call_count: AtomicUsize,
}

impl Respond for PartialRetryResponder {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let call = self.call_count.fetch_add(1, Ordering::SeqCst) + 1;
        let body = String::from_utf8_lossy(&req.body);
        let mut resp = String::new();
        let mut idx = 0usize;
        for line in body.lines() {
            if let Some(rest) = line.strip_prefix("DELETE /drive/v3/files/") {
                let fid = rest.split_whitespace().next().unwrap_or("");
                let fail_first = call == 1 && matches!(fid, "f_10" | "f_20" | "f_30");
                let status_line = if fail_first {
                    "HTTP/1.1 429 Too Many Requests"
                } else {
                    "HTTP/1.1 204 No Content"
                };
                resp.push_str(&format!(
                    "--rb\r\nContent-Type: application/http\r\nContent-ID: <response-item-{idx}>\r\n\r\n{status_line}\r\n\r\n"
                ));
                idx += 1;
            }
        }
        resp.push_str("--rb--\r\n");
        ResponseTemplate::new(200)
            .set_body_raw(resp.into_bytes(), "multipart/mixed; boundary=rb")
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_batch_delete_chunking_150_and_partial_retry() {
    let server = MockServer::start().await;
    let total_batches = Arc::new(AtomicUsize::new(0));
    let item_counts = Arc::new(std::sync::Mutex::new(Vec::<usize>::new()));
    let responder = PartialRetryResponder {
        call_count: AtomicUsize::new(0),
    };
    let batches_ref = Arc::clone(&total_batches);
    let counts_ref = Arc::clone(&item_counts);

    Mock::given(method("POST"))
        .and(path("/batch/drive/v3"))
        .respond_with(move |req: &Request| {
            batches_ref.fetch_add(1, Ordering::SeqCst);
            let n = String::from_utf8_lossy(&req.body)
                .matches("DELETE /drive/v3/files/")
                .count();
            counts_ref.lock().expect("lock").push(n);
            responder.respond(req)
        })
        .mount(&server)
        .await;

    let limiter = Arc::new(MultiTierLimiter::new());
    let gd = Arc::new(
        GoogleDriveClient::with_endpoints(
            limiter,
            server.uri(),
            server.uri(),
            BackoffConfig::default(),
        )
        .expect("gd"),
    );
    let client = ProviderClient::from(gd);
    let rt = Arc::new(InMemoryRoutingTable::new());
    for i in 0..150 {
        rt.insert_file(NewFileParams {
            parent_ino: InMemoryRoutingTable::ROOT_INO,
            name: &format!("file_{i}.txt"),
            size: 5,
            mime_type: "text/plain",
            modified_time: 1,
            created_time: 1,
            location: StorageLocation::SingleAccount {
                account_id: "acc_a".to_string(),
                google_file_id: format!("f_{i}"),
            },
            web_view_link: None,
        })
        .expect("insert");
    }

    let pe = Arc::new(PlacementEngine::with_safety_margin(0));
    pe.register_account("acc_a", 1024 * 1024 * 1024, 0);
    let sess = Arc::new(SessionController::new());
    let notif = Arc::new(MockShellNotifier::new());
    let sync = Arc::new(DeltaSyncEngine::new(
        client.clone(),
        Arc::clone(&rt),
        Arc::clone(&pe),
        sess,
        notif,
    ));
    let driver = make_driver(client, Arc::clone(&rt), pe, sync);

    for i in 0..150 {
        driver.delete(&format!("/file_{i}.txt")).expect("delete");
    }
    driver.flush_coalescer().await;

    let counts = item_counts.lock().expect("lock");
    // 100 + 50 from initial batch chunking, plus 1 retry batch of the 3 failed items.
    assert!(counts.contains(&100), "actual counts: {counts:?}");
    assert!(counts.contains(&50), "actual counts: {counts:?}");
    assert!(counts.contains(&3), "actual counts: {counts:?}");
}

#[tokio::test]
async fn test_aimd_403_halves_rate_and_does_not_starve_reads() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/drive/v3/files/bad_id"))
        .respond_with(
            ResponseTemplate::new(403)
                .insert_header("Retry-After", "1")
                .set_body_json(serde_json::json!({
                    "error": {
                        "code": 403,
                        "errors": [{ "reason": "userRateLimitExceeded", "domain": "usageLimits" }]
                    }
                })),
        )
        .mount(&server)
        .await;

    let limiter = Arc::new(MultiTierLimiter::new());
    let gd = Arc::new(
        GoogleDriveClient::with_endpoints(
            Arc::clone(&limiter),
            server.uri(),
            server.uri(),
            BackoffConfig {
                base_ms: 50,
                max_backoff_ms: 200,
                max_attempts: 1,
            },
        )
        .expect("gd"),
    );

    let before_rate = limiter
        .get_or_create_account_with_profile("acc_aimd", ProviderRateProfile::GoogleDrive)
        .current_mutation_rate_ops();

    let gd_clone = Arc::clone(&gd);
    let del_handle = tokio::spawn(async move { gd_clone.delete_file("acc_aimd", "tok", "bad_id").await });

    // Wait briefly for the first 403 to trip AIMD + shared cooldown
    tokio::time::sleep(Duration::from_millis(120)).await;
    let after_rate = limiter
        .get_or_create_account_with_profile("acc_aimd", ProviderRateProfile::GoogleDrive)
        .current_mutation_rate_ops();

    assert!(after_rate < before_rate, "Expected AIMD to halve rate ({before_rate} -> {after_rate})");
    assert!(limiter.is_cooling_down("acc_aimd"));

    // Concurrent Read must NOT be starved by mutation cooldown
    let start = Instant::now();
    let read_guard = limiter
        .acquire_budget_for(
            "acc_aimd",
            QuotaCost::FilesGet,
            OpKind::Read,
            ProviderRateProfile::GoogleDrive,
        )
        .await;
    assert!(read_guard.is_ok());
    assert!(start.elapsed() < Duration::from_millis(50));
    let _ = del_handle.await;
}

#[tokio::test]
async fn test_placement_spillover_on_cooldown() {
    let limiter = Arc::new(MultiTierLimiter::new());
    let pe = PlacementEngine::with_safety_margin(0);
    pe.set_limiter(Arc::clone(&limiter));
    pe.set_routing_mode(RoutingMode::MostAvailable);
    pe.register_account("acc_a", 100 * 1024 * 1024, 0);
    pe.register_account("acc_b", 50 * 1024 * 1024, 0);

    // Put acc_a (which has more free space) into mutation cooldown
    limiter.record_mutation_throttle(
        "acc_a",
        ProviderRateProfile::GoogleDrive,
        Some(Duration::from_secs(10)),
    );

    let decision = pe
        .resolve_placement_with_affinity(1024, "doc.txt", &AutoAcceptPrompter, Some("acc_a"))
        .await
        .expect("placement");

    match decision {
        PlacementDecision::SingleAccount(guard) => {
            assert_eq!(guard.account_id, "acc_b", "Expected spillover to healthy acc_b");
        }
        PlacementDecision::StripedManifest(_) => panic!("unexpected striping"),
    }
}

#[tokio::test]
async fn test_deltasync_tombstone_prevents_resurrection() {
    let server = MockServer::start().await;
    let limiter = Arc::new(MultiTierLimiter::new());
    let gd = Arc::new(
        GoogleDriveClient::with_endpoints(
            limiter,
            server.uri(),
            server.uri(),
            BackoffConfig::default(),
        )
        .expect("gd"),
    );
    let client = ProviderClient::from(gd);
    let rt = Arc::new(InMemoryRoutingTable::new());
    let pe = Arc::new(PlacementEngine::with_safety_margin(0));
    let sess = Arc::new(SessionController::new());
    let notif = Arc::new(MockShellNotifier::new());
    let sync = DeltaSyncEngine::new(
        client,
        Arc::clone(&rt),
        pe,
        sess,
        notif,
    );

    // Simulate local delete during debounce window
    sync.record_local_mutation("acc_a", "fid_123");

    let changes = GoogleChangesList {
        next_page_token: None,
        new_start_page_token: Some("tok_2".to_string()),
        changes: vec![GoogleChangeItem {
            file_id: "fid_123".to_string(),
            removed: Some(false),
            file: Some(GoogleFileMetadata {
                id: "fid_123".to_string(),
                name: "ghost.txt".to_string(),
                mime_type: "text/plain".to_string(),
                size: Some("42".to_string()),
                parents: None,
                modified_time: None,
                trashed: Some(false),
                app_properties: None,
                web_view_link: None,
            }),
        }],
    };
    let stats = sync
        .apply_changes("acc_a", &changes, "tok")
        .await
        .expect("apply");
    assert_eq!(stats.created, 0);
    assert_eq!(stats.updated, 0);
    assert!(rt.lookup(InMemoryRoutingTable::ROOT_INO, "ghost.txt").is_none());
}
