//! Experimental self-only profile avatar routes. Upload is disabled by default.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};

const MAX_BASE64: usize = Core::MAX_OWN_AVATAR_BYTES.div_ceil(3) * 4;

pub(super) fn routes() -> Router<App> {
    Router::new().api_route(
        "/v1/accounts/{a}/profile/avatar",
        get(backup)
            .post(update)
            .layer(DefaultBodyLimit::max(MAX_BASE64 + 1024)),
    )
}

#[cfg(test)]
use crate::http_route_table::{Body, Idempotency, Route, Scope};
#[cfg(test)]
pub(crate) const ROUTES: &[Route] = &[
    Route {
        method: "GET",
        path: "/v1/accounts/{a}/profile/avatar",
        id: "getOwnAvatar",
        tag: "accounts",
        scope: Scope::One("admin"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::None,
        response: Body::Bytes("application/octet-stream"),
        status: 200,
        sdk: &[],
        summary: "Fetch the signed-in account's large avatar from WeChat without changing the contact cache.",
    },
    Route {
        method: "POST",
        path: "/v1/accounts/{a}/profile/avatar",
        id: "setOwnAvatar",
        tag: "accounts",
        scope: Scope::One("admin"),
        idempotency: Idempotency::No,
        request: Body::Type("OwnAvatarRequest"),
        query: Body::None,
        response: Body::Untyped,
        status: 200,
        sdk: &[],
        summary: "Try one explicitly enabled self-avatar update. Never retry an unconfirmed write.",
    },
];

async fn backup(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<Response> {
    c.require(Some(&a), "admin")?;
    let bytes = app.core.own_avatar(&a).await?;
    Ok((
        [
            ("content-type", "application/octet-stream"),
            ("cache-control", "private, no-store"),
        ],
        bytes,
    )
        .into_response())
}

/// A single opt-in profile update for the currently authenticated account.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct OwnAvatarRequest {
    /// Square JPEG as standard base64, at most 256 KiB decoded.
    jpeg: String,
    /// Lowercase SHA-256 of the saved large avatar.
    backup_sha256: String,
}

fn allowed(a: &str, bytes: &[u8], account: Option<&str>, digest: Option<&str>) -> bool {
    !a.is_empty()
        && account == Some(a)
        && digest.is_some_and(|d| d == format!("{:x}", Sha256::digest(bytes)))
}

async fn update(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Json(input): Json<OwnAvatarRequest>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "admin")?;
    let invalid = || ApiError::new(StatusCode::BAD_REQUEST, "invalid_avatar_request");
    if input.jpeg.len() > MAX_BASE64
        || input.backup_sha256.len() != 64
        || !input
            .backup_sha256
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err(invalid());
    }
    let bytes = STANDARD.decode(input.jpeg).map_err(|_| invalid())?;
    if !allowed(
        &a,
        &bytes,
        std::env::var("WX_AVATAR_LAB_ACCOUNT").ok().as_deref(),
        std::env::var("WX_AVATAR_LAB_SHA256").ok().as_deref(),
    ) {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "forbidden"));
    }
    if !Core::valid_trial_avatar(&bytes) {
        return Err(invalid());
    }
    app.core
        .try_own_avatar(&a, bytes, &input.backup_sha256)
        .await?;
    Ok(Json(json!({"accepted":true})))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn own_avatar_routes_reject_other_accounts_and_read_grants() {
        use axum::{body::Body, http::Request};
        use tower::ServiceExt;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("db")).unwrap());
        store.create_account("one").unwrap();
        store.create_account("two").unwrap();
        let core = Core::new(store, None).unwrap();
        let router = router(core.clone(), "0123456789abcdef0123456789abcdef");
        for (role, account, token) in [
            ("read", "one", "a".repeat(32)),
            ("admin", "two", "b".repeat(32)),
        ] {
            core.store
                .issue_token(
                    role,
                    &format!("{:x}", Sha256::digest(token.as_bytes())),
                    &[account.into()],
                    &[role.into()],
                    None,
                )
                .unwrap();
            for method in ["GET", "POST"] {
                let req = Request::builder()
                    .method(method)
                    .uri("/v1/accounts/one/profile/avatar")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"jpeg":"","backupSha256":""}"#))
                    .unwrap();
                assert_eq!(
                    router.clone().oneshot(req).await.unwrap().status(),
                    StatusCode::FORBIDDEN
                );
            }
        }
    }

    #[tokio::test]
    async fn own_avatar_body_allows_hd_but_still_has_a_limit() {
        use axum::{body::Body, http::Request};
        use tower::ServiceExt;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("db")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store, None).unwrap();
        let router = router(core, "0123456789abcdef0123456789abcdef");
        for (len, expected) in [
            (239_236, StatusCode::BAD_REQUEST),
            (300_000, StatusCode::PAYLOAD_TOO_LARGE),
        ] {
            // An invalid digest keeps this entirely local, even with an enabled daemon.
            let body = json!({"jpeg":STANDARD.encode(vec![0; len]), "backupSha256":"bad"});
            let req = Request::builder()
                .method("POST")
                .uri("/v1/accounts/one/profile/avatar")
                .header("authorization", "Bearer 0123456789abcdef0123456789abcdef")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap();
            assert_eq!(
                router.clone().oneshot(req).await.unwrap().status(),
                expected
            );
        }
    }

    #[test]
    fn own_avatar_is_off_by_default_and_bound_to_exact_bytes() {
        let digest = format!("{:x}", Sha256::digest(b"new"));
        assert!(!allowed("one", b"new", None, None));
        assert!(!allowed("two", b"new", Some("one"), Some(&digest)));
        assert!(!allowed("one", b"other", Some("one"), Some(&digest)));
        assert!(allowed("one", b"new", Some("one"), Some(&digest)));
        assert!(serde_json::from_value::<OwnAvatarRequest>(
            json!({"jpeg":"", "backupSha256":"", "userName":"other"})
        )
        .is_err());
    }
}
