//! Synthetic encrypted profile. No running account, sockets or upstream transport.
use super::*;
use axum::body::Body;
use http_body_util::BodyExt;
use tower::ServiceExt;
use wechat_profile::{
    compressed_profile_field, MessageProjection, RawFields, SqlValue, WriteOptions,
};

const OWNER: &str = "0123456789abcdef0123456789abcdef";
const READER: &str = "abcdef0123456789abcdef0123456789";
const SOURCE: &str = "<msgsource><synthetic>private</synthetic></msgsource>";
const XML: &str = "<msg><img aeskey='synthetic-only'/></msg>";
const THREAD: &str = "threads/wxid_peer/messages";

fn fixture() -> (tempfile::TempDir, Router, Vec<String>) {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    store
        .issue_token(
            "reader",
            &format!("{:x}", Sha256::digest(READER.as_bytes())),
            &["one".into()],
            &["read".into()],
            None,
        )
        .unwrap();
    let core = Core::new(store, None).unwrap();
    let (location, keys) = test_accounts::profile(&core);
    let mut ids = vec![];
    for id in [101, 102] {
        let mut fields = RawFields::new();
        for (k, v) in [
            ("local_type", 3),
            ("sort_seq", 1_790_000_000_000i64 + id),
            ("create_time", 1_790_000_000 + id),
            ("status", 3),
            ("upload_status", 0),
            ("download_status", 0),
            ("server_seq", id),
            ("origin_source", 2),
            ("WCDB_CT_message_content", 4),
            ("WCDB_CT_source", 4),
        ] {
            fields.insert(k.into(), SqlValue::Integer(v.to_string()));
        }
        fields.insert(
            "message_content".into(),
            compressed_profile_field(XML.as_bytes()).unwrap(),
        );
        fields.insert(
            "source".into(),
            compressed_profile_field(SOURCE.as_bytes()).unwrap(),
        );
        fields.insert("compress_content".into(), SqlValue::Text(String::new()));
        let applied = wechat_profile::apply_message_projection(
            &location,
            &keys,
            &MessageProjection {
                peer: "wxid_peer".into(),
                sender: "wxid_peer".into(),
                from: "wxid_peer".into(),
                to: "profile".into(),
                server_message_id: id.to_string(),
                fields,
                packed_other_fields: vec![],
            },
            &WriteOptions {
                exclusive_ownership_confirmed: true,
                allow_plaintext: false,
                durable_intent_id: format!("raw-read-fixture-{id}"),
            },
        )
        .unwrap();
        ids.push(wechat_core::message_id(&applied.source_id).unwrap());
    }
    (temp, router(core, OWNER), ids)
}

async fn get(app: &Router, path: &str, bearer: &str, status: StatusCode) -> Value {
    let req = axum::http::Request::builder()
        .uri(format!("/v1/accounts/one/{path}"))
        .header("authorization", format!("Bearer {bearer}"))
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(req).await.unwrap();
    assert_eq!(response.status(), status);
    if path.contains("raw=true") && status == StatusCode::OK {
        assert_eq!(response.headers()["cache-control"], "private, no-store");
    }
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

fn assert_raw(row: &Value, id: &str) {
    assert_eq!(row["id"], id);
    assert_eq!(
        row["source"],
        json!({"text":SOURCE, "state":"zstd", "compressionFlag":4})
    );
    assert_eq!(
        row["content"],
        json!({"text":XML, "state":"zstd", "compressionFlag":4})
    );
    assert!(row.get("rawFields").is_none());
}

#[tokio::test]
async fn online_raw_messages_are_opt_in_and_paginated() {
    let (_temp, app, ids) = fixture();
    let path = format!("messages/{}", ids[1]);
    let msg = get(&app, &format!("{path}?raw=true"), OWNER, StatusCode::OK).await;
    assert_raw(&msg, &ids[1]);
    let page = get(
        &app,
        &format!("{THREAD}?limit=1&raw=true"),
        OWNER,
        StatusCode::OK,
    )
    .await;
    assert_raw(&page["items"][0], &ids[1]);
    let cursor = page["nextCursor"].as_str().unwrap();
    let next = get(
        &app,
        &format!("{THREAD}?limit=1&cursor={cursor}&raw=true"),
        OWNER,
        StatusCode::OK,
    )
    .await;
    assert_raw(&next["items"][0], &ids[0]);
    for route in [path.as_str(), THREAD] {
        let plain = get(&app, route, READER, StatusCode::OK).await;
        let item = if route == THREAD {
            &plain["items"][0]
        } else {
            &plain
        };
        assert!(item.get("source").is_none() && item.get("content").is_none());
        let off = get(&app, &format!("{route}?raw=false"), OWNER, StatusCode::OK).await;
        assert!(!off.to_string().contains("synthetic-only"));
        get(
            &app,
            &format!("{route}?raw=true"),
            READER,
            StatusCode::FORBIDDEN,
        )
        .await;
    }
}
