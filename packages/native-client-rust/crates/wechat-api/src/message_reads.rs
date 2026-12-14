//! Online message reads use one existing authenticated snapshot per request.
use super::*;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct MessageQuery {
    /// Include private saved source and content. Requires both read and media scopes.
    #[serde(default)]
    raw: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct MessagePageQuery {
    /// Items per page, from 1 to 200.
    limit: Option<usize>,
    /// Continue from a previous page.
    cursor: Option<String>,
    /// Search normalized messages. Incompatible with raw.
    #[serde(alias = "query")]
    search: Option<String>,
    /// Chat kind filter. Incompatible with raw.
    kind: Option<String>,
    /// Include private saved source and content. Requires both read and media scopes.
    #[serde(default)]
    raw: bool,
}

fn authorize(c: &Claims, account: &str, raw: bool) -> ApiResult<()> {
    c.require(Some(account), "read")?;
    if raw {
        // Image XML may carry media decryption keys and signed CDN locations.
        c.require(Some(account), "media")?;
    }
    Ok(())
}

fn protect(mut response: Response, raw: bool) -> Response {
    if raw {
        response.headers_mut().insert(
            "cache-control",
            axum::http::HeaderValue::from_static("private, no-store"),
        );
    }
    response
}

pub(super) async fn messages(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, thread)): Path<(String, String)>,
    Query(q): Query<MessagePageQuery>,
) -> ApiResult<Response> {
    authorize(&c, &a, q.raw)?;
    let raw = q.raw;
    let q = PageQuery {
        limit: q.limit,
        cursor: q.cursor,
        search: q.search,
        kind: q.kind,
        blocked: None,
        folded: None,
        relation: None,
    }
    .catalog()?;
    let (value, timing) = app
        .core
        .read_timed(&a.clone(), move |core| {
            core.thread_message_page(&a, &thread, &q, raw)
        })
        .await
        .map_err(ApiError::from)?;
    Ok(protect(
        timed_response(
            checked::<contracts::NativePage<contracts::NativeMessage>>(value)?,
            timing,
        ),
        raw,
    ))
}
pub(super) async fn message(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    Query(q): Query<MessageQuery>,
) -> ApiResult<Response> {
    let raw = q.raw;
    authorize(&c, &a, raw)?;
    let value = app
        .core
        .read(&a.clone(), move |core| {
            core.message_with_fields(&a, &id, raw)
        })
        .await
        .map_err(ApiError::from)?;
    Ok(protect(
        checked::<contracts::NativeMessage>(value)?.into_response(),
        raw,
    ))
}

#[cfg(test)]
#[path = "message_reads_tests.rs"]
mod tests;
