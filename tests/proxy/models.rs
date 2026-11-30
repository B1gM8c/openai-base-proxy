use super::*;

#[tokio::test]
async fn model_discovery_preserves_project_scope_and_upstream_metadata() {
    const CATALOG: &str = r#"{"object":"list","data":[{"id":"project-model","object":"model","created":123,"owned_by":"example","shutdown_date":null,"upstream_metadata":{"preview":true}}]}"#;
    let upstream = Router::new().route(
        "/v1/models",
        axum::routing::get(|headers: HeaderMap| async move {
            assert_eq!(headers[header::AUTHORIZATION], "Bearer project-key");
            assert_eq!(headers["openai-organization"], "org-example");
            assert_eq!(headers["openai-project"], "proj-example");
            ([(header::CONTENT_TYPE, "application/json")], CATALOG)
        }),
    );
    let state = AppState::new(ProxyConfig::new(spawn_server(upstream).await).unwrap()).unwrap();
    let response = app(state)
        .oneshot(
            Request::get("/v1/models")
                .header(header::AUTHORIZATION, "Bearer project-key")
                .header("openai-organization", "org-example")
                .header("openai-project", "proj-example")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        CATALOG
    );
}

#[tokio::test]
async fn decisions_forwards_nested_questions_and_upstream_model_errors() {
    const QUESTION: &str = r#"{"model":"gpt-6-luna","input":"The screen is broken.","questions":[{"type":"predicate","name":"damage","instructions":"Is damage reported?"}]}"#;
    const ERROR: &str =
        r#"{"error":{"code":"model_not_found","message":"Model unavailable to this project."}}"#;
    let upstream = Router::new().route(
        "/v1/decisions",
        axum::routing::post(|headers: HeaderMap, body: Bytes| async move {
            assert_eq!(headers[header::CONTENT_TYPE], "application/json");
            assert_eq!(body, QUESTION);
            (
                StatusCode::NOT_FOUND,
                [("x-request-id", "req-decisions")],
                ERROR,
            )
        }),
    );
    let state = AppState::new(ProxyConfig::new(spawn_server(upstream).await).unwrap()).unwrap();
    let response = app(state)
        .oneshot(
            Request::post("/v1/decisions")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(QUESTION))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(response.headers()["x-request-id"], "req-decisions");
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        ERROR
    );
}
