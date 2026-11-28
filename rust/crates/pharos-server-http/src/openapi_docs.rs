//! Serve the Server OpenAPI document at `/openapi.json` (and optional `/docs` stub).
use axum::{Json, Router, response::Html, routing::get};
use pharos_api::server_openapi_json;

/// Mount on the Server host router (alongside `/health`).
pub fn openapi_docs_router() -> Router {
    Router::new()
        .route("/openapi.json", get(server_openapi))
        .route("/docs", get(docs_page))
}

async fn server_openapi() -> Json<serde_json::Value> {
    Json(server_openapi_json())
}

async fn docs_page() -> Html<&'static str> {
    // Lightweight Scalar CDN embed pointing at same-origin /openapi.json.
    Html(
        r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8"/>
  <meta name="viewport" content="width=device-width, initial-scale=1"/>
  <title>Pharos Server API</title>
</head>
<body>
  <script id="api-reference" data-url="/openapi.json"></script>
  <script src="https://cdn.jsdelivr.net/npm/@scalar/api-reference"></script>
</body>
</html>"#,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    #[tokio::test]
    async fn openapi_json_is_server_role() {
        let app = openapi_docs_router();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/openapi.json")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["x-pharos-role"], "server");
        assert_eq!(json["openapi"], "3.1.0");
    }
}
