use super::*;
use axum::routing::post;

#[tokio::test]
async fn image_generation_and_edits_preserve_request_and_response_formats() {
    let json_image = r#"{"data":[{"b64_json":"iVBORw=="}]}"#;
    let streamed_image = concat!(
        "event: image_generation.partial_image\n",
        "data: {\"type\":\"image_generation.partial_image\",\"b64_json\":\"iVBORw==\",\"partial_image_index\":0}\n\n",
        "event: image_generation.completed\n",
        "data: {\"type\":\"image_generation.completed\",\"b64_json\":\"iVBORw==\"}\n\n"
    );
    let multipart_edit = b"--image-boundary\r\n\
Content-Disposition: form-data; name=\"model\"\r\n\r\n\
gpt-image-2.6-flare\r\n\
--image-boundary\r\n\
Content-Disposition: form-data; name=\"prompt\"\r\n\r\n\
Draw a postcard\r\n\
--image-boundary\r\n\
Content-Disposition: form-data; name=\"image[]\"; filename=\"input.png\"\r\n\
Content-Type: image/png\r\n\r\n\
\x89PNG\r\n\x1a\n\x00\xff\r\n\
--image-boundary--\r\n";

    for (path, input_type, input, output_type, output) in [
        (
            "/v1/images/generations",
            "application/json",
            &br#"{"model":"gpt-image-2.6-sunburst","prompt":"Draw a postcard","stream":true,"partial_images":1}"#[..],
            "text/event-stream",
            streamed_image,
        ),
        (
            "/v1/images/edits",
            "application/json",
            &br#"{"model":"gpt-image-2.6-flare","images":[{"file_id":"file-123"}],"prompt":"Draw a postcard","complexity":"medium"}"#[..],
            "application/json",
            json_image,
        ),
        (
            "/v1/images/edits",
            "multipart/form-data; boundary=image-boundary",
            &multipart_edit[..],
            "application/json",
            json_image,
        ),
    ] {
        let upstream = Router::new().route(
            path,
            post(move |headers: HeaderMap, body: Bytes| async move {
                assert_eq!(headers[header::CONTENT_TYPE], input_type);
                assert_eq!(body.as_ref(), input);
                ([(header::CONTENT_TYPE, output_type)], output)
            }),
        );
        let state = AppState::new(ProxyConfig::new(spawn_server(upstream).await).unwrap()).unwrap();
        let response = app(state)
            .oneshot(
                Request::post(path)
                    .header(header::CONTENT_TYPE, input_type)
                    .body(Body::from(input))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], output_type);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(body.as_ref(), output.as_bytes());
    }
}
