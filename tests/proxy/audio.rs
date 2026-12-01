use super::*;
use axum::routing::{get, post};
use tokio_tungstenite::connect_async_with_config;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

#[tokio::test]
async fn websocket_forwards_large_single_frame_in_both_directions() {
    // A 12 MiB audio chunk occupies 16 MiB in Base64, before the JSON envelope.
    let event = format!(
        r#"{{"type":"input_audio_buffer.append","audio":"{}"}}"#,
        "A".repeat(16 << 20)
    );
    let frame_size = event.len();
    let path = "/v1/realtime";
    let upstream = Router::new().route(
        path,
        get(move |ws: WebSocketUpgrade| async move {
            ws.max_frame_size(frame_size)
                .on_upgrade(|mut socket| async move {
                    if let Some(Ok(message)) = socket.recv().await {
                        socket.send(message).await.unwrap();
                    }
                })
        }),
    );
    let upstream_url = spawn_server(upstream).await;
    let proxy_url = spawn_server(app(
        AppState::new(ProxyConfig::new(upstream_url).unwrap()).unwrap()
    ))
    .await;
    let url = proxy_url.replacen("http://", "ws://", 1) + path;
    let config = WebSocketConfig::default().max_frame_size(Some(frame_size));
    let (mut client, _) = connect_async_with_config(url, Some(config), false)
        .await
        .unwrap();
    let message = TungsteniteMessage::Text(event.into());
    client.send(message.clone()).await.unwrap();
    let echoed = timeout(Duration::from_secs(10), client.next())
        .await
        .expect("the proxy should relay the large frame")
        .unwrap()
        .unwrap();
    assert!(echoed == message);
}

#[tokio::test]
async fn live_sessions_accepts_http_setup_and_websocket_events_on_the_same_path() {
    const PATH: &str = "/v1/live/sessions";
    const OFFER: &str = r#"{"session":{"model":"gpt-live-1.1","delegation":{"type":"client"}},"transport":{"type":"webrtc","sdp":"v=0\r\n"}}"#;
    const ANSWER: &str =
        r#"{"session":{"id":"live_test"},"transport":{"type":"webrtc","sdp":"v=0\r\n"}}"#;
    const START: &str = r#"{"type":"session.start","session":{"model":"gpt-live-1.1","delegation":{"type":"client"}}}"#;
    const STARTED: &str = r#"{"type":"session.started","session":{"id":"live_test"}}"#;

    let upstream = Router::new().route(
        PATH,
        get(|uri: Uri, ws: WebSocketUpgrade| async move {
            assert_eq!(uri.query(), None);
            ws.on_upgrade(|mut socket| async move {
                assert_eq!(
                    socket.recv().await.unwrap().unwrap(),
                    AxumWsMessage::Text(START.into())
                );
                socket
                    .send(AxumWsMessage::Text(STARTED.into()))
                    .await
                    .unwrap();
            })
        })
        .post(|headers: HeaderMap, body: Bytes| async move {
            assert_eq!(headers[header::CONTENT_TYPE], "application/json");
            assert_eq!(body.as_ref(), OFFER.as_bytes());
            (
                StatusCode::CREATED,
                [(header::CONTENT_TYPE, "application/json")],
                ANSWER,
            )
        }),
    );
    let upstream_url = spawn_server(upstream).await;
    let router = app(AppState::new(ProxyConfig::new(upstream_url).unwrap()).unwrap());
    let request = Request::post(PATH)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(OFFER))
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        ANSWER
    );

    let proxy_url = spawn_server(router).await;
    let ws_url = proxy_url.replacen("http://", "ws://", 1) + PATH;
    let (mut socket, _) = connect_async(ws_url).await.unwrap();
    socket
        .send(TungsteniteMessage::Text(START.into()))
        .await
        .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(3), socket.next())
            .await
            .expect("the proxy should forward the session.start event before any server event")
            .unwrap()
            .unwrap(),
        TungsteniteMessage::Text(STARTED.into())
    );
}

#[tokio::test]
async fn transcriptions_preserve_multipart_audio_and_upstream_transcript_events() {
    const CONTENT_TYPE: &str = "multipart/form-data; boundary=audio";
    const UPLOAD: &[u8] =
        b"--audio\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\ngpt-transcribe\r\n\
--audio\r\nContent-Disposition: form-data; name=\"stream\"\r\n\r\ntrue\r\n\
--audio\r\nContent-Disposition: form-data; name=\"languages[]\"\r\n\r\nen\r\n\
--audio\r\nContent-Disposition: form-data; name=\"languages[]\"\r\n\r\nfr\r\n\
--audio\r\nContent-Disposition: form-data; name=\"file\"; filename=\"test.wav\"\r\n\
Content-Type: audio/wav\r\n\r\nRIFF\x00\xff\r\n--audio--\r\n";
    const EVENTS: &str = "data: {\"type\":\"transcript.text.delta\",\"delta\":\"bonjour\"}\n\n\
data: {\"type\":\"transcript.text.done\",\"text\":\"bonjour\",\"languages\":[{\"code\":\"fr\"}]}\n\n";
    let path = "/v1/audio/transcriptions";
    let upstream = Router::new().route(
        path,
        post(|headers: HeaderMap, body: Bytes| async move {
            assert_eq!(headers[header::CONTENT_TYPE], CONTENT_TYPE);
            assert_eq!(body.as_ref(), UPLOAD);
            ([(header::CONTENT_TYPE, "text/event-stream")], EVENTS)
        }),
    );
    let upstream_url = spawn_server(upstream).await;
    let router = app(AppState::new(ProxyConfig::new(upstream_url).unwrap()).unwrap());
    let request = Request::post(path)
        .header(header::CONTENT_TYPE, CONTENT_TYPE)
        .body(Body::from(UPLOAD))
        .unwrap();
    let response = router.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/event-stream"
    );
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        EVENTS
    );
}
