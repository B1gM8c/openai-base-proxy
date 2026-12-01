# OpenAI Base Proxy

[English](README.md) | [简体中文](docs/README.zh-CN.md) | [日本語](docs/README.ja.md) | [Español](docs/README.es.md)

OpenAI Base Proxy is a small Rust/Axum transparent proxy for OpenAI-compatible APIs. It is designed for deployments where clients need a stable, nearby, OpenAI-compatible `base_url` while preserving OpenAI API semantics: request fields are not validated, rewritten, or narrowed by the proxy.

The default upstream is `https://api.openai.com`.

## Why This Exists

Some regions, networks, or production environments have high latency or unreliable direct access to the OpenAI API. This proxy lets you place a lightweight service closer to your users or infrastructure while keeping client behavior as close as possible to calling OpenAI directly.

The core design rule is simple:

> If the client sends an OpenAI API request, the proxy forwards it to the upstream API without understanding or constraining OpenAI-specific fields.

That means future OpenAI request parameters, model-specific options, multipart uploads, SSE streams, WebSocket events, and binary responses remain pass-through compatible.

## Features

- Transparent BYOK forwarding: client `Authorization: Bearer ...` is passed to the upstream API.
- Transparent HTTP forwarding for OpenAI-compatible `/v1/...` endpoints.
- Streaming request bodies: uploads are forwarded as streams instead of being fully buffered first.
- Streaming response bodies: SSE, binary downloads, audio, and file content are streamed back to clients.
- WebSocket proxying for OpenAI `/v1/...` upgrade requests, including Realtime, Realtime translation, sideband/server controls, and Responses WebSocket mode.
- WebRTC setup endpoint support through normal HTTP forwarding, including SDP bodies.
- Preserves upstream status codes, response bodies, and end-to-end headers such as `x-request-id`, rate-limit headers, `retry-after`, `location`, `content-range`, and `content-encoding`.
- Filters hop-by-hop headers, `Host`, `Content-Length`, and proxy-only auth headers.
- Optional proxy-side token via `x-proxy-token`.
- Built-in Scalar API reference UI at `/docs`.
- Health check at `/__healthz`.

## Non-Goals

This project intentionally does not:

- parse or validate OpenAI JSON request fields;
- rewrite model names;
- inject a server-owned OpenAI key;
- cache responses;
- implement rate limiting by default;
- terminate or relay WebRTC media traffic;
- implement SIP/TLS phone media handling;
- receive or verify OpenAI webhooks;
- reimplement OpenAI SDK behavior.

Those choices keep the proxy thin and compatible.

## Architecture

```mermaid
flowchart LR
    Client["Client / SDK"] --> Proxy["OpenAI Base Proxy"]
    Proxy --> OpenAI["OpenAI-compatible upstream"]

    subgraph ProxyInternals["Proxy internals"]
        Router["Axum router"]
        Http["HTTP streaming forwarder"]
        Ws["WebSocket tunnel"]
        Docs["Scalar docs + OpenAPI JSON"]
        Health["Health check"]
    end

    Proxy --> Router
    Router --> Http
    Router --> Ws
    Router --> Docs
    Router --> Health
```

### HTTP Data Flow

1. The client calls this proxy with an OpenAI-compatible path such as `/v1/responses`.
2. The proxy appends the request path and query to the upstream base, using one `/v1` when both include that segment at the join.
3. Hop-by-hop headers, `Host`, `Content-Length`, and `x-proxy-token` are removed.
4. The request body is streamed to upstream using `reqwest::Body::wrap_stream`.
5. The upstream response status, headers, and body stream are returned to the client.

The proxy does not deserialize the OpenAI request body. JSON, multipart form data, SDP, text, binary payloads, and future request shapes all share the same forwarding path.

### WebSocket Data Flow

1. The client sends a WebSocket `Upgrade` request under `/v1/...`.
2. The proxy maps `https://` upstreams to `wss://` and `http://` loopback upstreams to `ws://`.
3. The upstream WebSocket connection is established before the client upgrade is accepted.
4. End-to-end headers such as `Authorization`, `OpenAI-Safety-Identifier`, and `Sec-WebSocket-Protocol` are preserved.
5. On a successful upgrade the client receives the selected subprotocol and end-to-end response headers, including `x-request-id` and `x-codex-turn-state` when supplied. An upstream HTTP rejection retains its status, end-to-end headers and full response body.
6. Text, binary, ping, pong, and close frames are forwarded in both directions.

Each WebSocket frame and each reassembled message can contain up to 64 MiB in either direction. Large HTTP uploads and downloads use separate streaming transfers.

Unsupported WebSocket paths are left for the upstream API to accept or reject, as long as they are under `/v1/...`.

## Supported OpenAI API Surface

For requests under `/v1`, the proxy forwards the path, query and body to the configured upstream. To see which models your project can use, call `GET /v1/models` through the proxy with the same API key and project headers as your application. The table describes transport compatibility. Model access, supported options and retirement dates depend on the upstream. [OpenAI models](https://developers.openai.com/api/docs/models)

| Area | Status | Notes |
| --- | --- | --- |
| Responses API | Supported | HTTP, SSE and WebSocket at `/v1/responses`. Use Responses for tool calls with `gpt-6.2-sol` or `gpt-6.2-astra`. [OpenAI changelog](https://developers.openai.com/api/docs/changelog) |
| Agents (beta) | Supported | Forward `/v1/agents/sessions` and the required `OpenAI-Beta: agents=v1` header. [Agents API](https://developers.openai.com/api/docs/guides/agents-api/quickstart) |
| Decisions | Supported | `POST /v1/decisions` accepts structured questions for `gpt-6-luna`. [Decisions API](https://developers.openai.com/api/docs/guides/decisions) |
| Chat Completions | Supported | HTTP and streaming responses are forwarded transparently. |
| Embeddings | Supported | JSON request and response forwarding. |
| Images | Supported | `POST /v1/images/generations` accepts JSON. `POST /v1/images/edits` accepts multipart uploads or JSON references. Both forward GPT-Image-2.6 Sunburst and Flare requests, including output format and complexity. [Image API](https://developers.openai.com/api/docs/guides/image-generation) |
| Audio | Supported | `POST /v1/audio/transcriptions` accepts multipart recordings for `gpt-transcribe`. The proxy also forwards binary or streaming Speech API responses. |
| Files | Supported | Uploads and file content downloads are forwarded, including binary and range-style responses. |
| Uploads | Supported | Multipart upload parts are forwarded without rewriting boundaries or repeated fields. |
| Batches | Supported | Batch creation and output file download are forwarded. |
| Fine-tuning | Supported | Job creation is restricted. OpenAI will end self-serve job creation on 2026-12-15. [OpenAI deprecations](https://developers.openai.com/api/docs/deprecations#update-to-openais-self-serve-fine-tuning) |
| Moderations | Supported | HTTP endpoints are forwarded. |
| Models | Supported | Model lists and individual model records include upstream fields such as the optional `shutdown_date`. [API](https://developers.openai.com/api/reference/resources/models/methods/list) |
| GPT-Live | Supported | Open a WebSocket at `/v1/live/sessions` and select `gpt-live-1.1` in the initial `session.start` event. WebRTC clients exchange SDP via HTTP POST on the same path. A backend can attach to an existing WebRTC or SIP session over WebSocket at `/v1/live/sessions/{session_id}/attach`. [GPT-Live](https://developers.openai.com/api/docs/guides/live) |
| Realtime WebSocket | Supported | `/v1/realtime?model=...` and `/v1/realtime?call_id=...`. |
| Realtime translation WebSocket | Supported | `/v1/realtime/translations?model=...`. |
| Realtime WebRTC setup | Supported | HTTP SDP/session creation endpoints are forwarded. WebRTC media itself is not proxied. |
| Realtime SIP control plane | Supported through HTTP/WS forwarding | SIP media and SIP/TLS trunking are not proxied. |
| Webhooks | Not a proxy responsibility | OpenAI calls your application. This service does not receive or verify webhooks. |

OpenAI has scheduled the existing Speech API models to shut down on 2027-01-06. For speech output, migrate to the Realtime API with `gpt-realtime-2.1-mini`. File translation at `/v1/audio/translations` is scheduled to shut down on 2027-02-26. [OpenAI deprecations](https://developers.openai.com/api/docs/deprecations)

## API Documentation

The proxy serves local documentation:

- `GET /docs` - Scalar API reference UI.
- `GET /scalar` - Alias for `/docs`.
- `GET /openapi.json` - OpenAPI 3.1 document used by Scalar.

The OpenAPI document describes the proxy surface and documented transport behavior. It intentionally does not enumerate OpenAI request schemas, because doing so would make the proxy less future-compatible.

## Configuration

| Environment variable | Default | Description |
| --- | --- | --- |
| `BIND_ADDR` | `0.0.0.0:3000` | Address the proxy listens on. |
| `UPSTREAM_BASE_URL` | `https://api.openai.com` | OpenAI-compatible upstream base URL. |
| `OPENAI_BASE_URL` | unset | Alias used when `UPSTREAM_BASE_URL` is unset. |
| `PROXY_TOKEN` | unset | Optional proxy-side token required in `x-proxy-token`. |
| `OPENAI_PROXY_TOKEN` | unset | Alias used when `PROXY_TOKEN` is unset. |
| `CONNECT_TIMEOUT_SECS` | `30` | Upstream TCP connect timeout. Long streams are not bounded by a total request timeout. |

`UPSTREAM_BASE_URL` must use HTTPS, except loopback HTTP is allowed for tests and local development.

Use an upstream origin (e.g. `https://api.openai.com`) or an SDK-style base ending in `/v1`. For example, `https://gateway.example/openai/v1` forwards `/v1/models` to `/openai/v1/models`. This also applies to WebSocket connections.

HTTP requests and WebSocket handshakes both use the process’s `HTTP_PROXY`, `HTTPS_PROXY` and `NO_PROXY` settings.

The proxy forwards standard Bearer credentials to the configured upstream. Upstreams requiring mutual TLS (mTLS) need a client certificate, which this proxy cannot currently configure.

## Running Locally

```bash
cp -n .env.example .env
set -a
. ./.env
set +a
cargo run
```

Try the health check:

```bash
curl http://127.0.0.1:3000/__healthz
```

Call the OpenAI API through the proxy:

```bash
curl http://127.0.0.1:3000/v1/models \
  -H "Authorization: Bearer $OPENAI_API_KEY"
```

With proxy-side protection enabled:

```bash
PROXY_TOKEN=proxy-secret cargo run

curl http://127.0.0.1:3000/v1/models \
  -H "x-proxy-token: proxy-secret" \
  -H "Authorization: Bearer $OPENAI_API_KEY"
```

## OpenAI SDK Usage

Point your SDK `base_url` or equivalent option at this proxy.

Example:

```text
http://127.0.0.1:3000/v1
```

Clients should still send their own OpenAI API key:

```text
Authorization: Bearer <your OpenAI API key>
```

If `PROXY_TOKEN` is configured, clients also need:

```text
x-proxy-token: <proxy token>
```

## Image generation and audio transcription

Generate a PNG with GPT-Image-2.6 Flare. The API returns base64 in JSON. This example uses Python 3 to save the image.

```bash
curl --fail -sS http://127.0.0.1:3000/v1/images/generations \
  -H "Authorization: Bearer $OPENAI_API_KEY" \
  -H 'Content-Type: application/json' \
  -d '{"model":"gpt-image-2.6-flare","prompt":"A watercolor fox","output_format":"png"}' | python3 -c '
import base64, json, sys
from pathlib import Path
image = json.load(sys.stdin)["data"][0]["b64_json"]
Path("fox.png").write_bytes(base64.b64decode(image))
'
```

Transcribe a local recording. Replace `recording.wav` with your audio file. In both examples, add the `x-proxy-token` header if your proxy requires it.

```bash
curl --fail-with-body -sS http://127.0.0.1:3000/v1/audio/transcriptions \
  -H "Authorization: Bearer $OPENAI_API_KEY" \
  -F model=gpt-transcribe -F file=@recording.wav
```

### Image upload limits

The Rust proxy streams HTTP request bodies without setting a per-image or total upload size limit. The entry gateway and the upstream API can each enforce their own limits.

| How you send the image | What counts toward the limit |
| --- | --- |
| Multipart files to `POST /v1/images/edits` | Up to **16 input images**. OpenAI specifies **under 50 MB per PNG, JPEG or WebP file** for the models listed through GPT Image 2.5. Its GPT Image 2.6 example uses the same endpoint, but the reference does not give a separate per-file byte limit for 2.6. [Multipart reference](https://developers.openai.com/api/reference/python/resources/images/methods/edit) · [Edit examples](https://developers.openai.com/api/reference/resources/images/methods/edit) |
| Base64 in JSON to `POST /v1/images/edits` | Each `images[].image_url` allows **20,971,520 characters**, including the data URL prefix. That leaves room for **just under 15 MiB** of original image bytes. For a larger file, send multipart or upload it first and pass its `file_id`. [Edit API](https://developers.openai.com/api/reference/resources/images/methods/edit) |
| Vision input over HTTP to `POST /v1/responses` | OpenAI lists **512 MB total payload** and **1,500 images per request**. Image dimensions, detail level and the model’s context window can impose a lower practical limit. [Vision input requirements](https://developers.openai.com/api/docs/guides/images-vision#image-input-requirements) |
| Inline image in a WebSocket message | The proxy allows **64 MiB per frame and per complete message**, in either direction. A 48 MiB file already occupies 64 MiB in Base64 before the JSON envelope. Fragmented frames still share the complete-message limit. |

## WebSocket Examples

If the proxy requires a token, add `-H "x-proxy-token: $PROXY_TOKEN"` to each command. Native browser WebSockets cannot set this header. Use your application backend for a token-protected handshake.

Realtime:

```bash
websocat \
  -H "Authorization: Bearer $OPENAI_API_KEY" \
  "ws://127.0.0.1:3000/v1/realtime?model=gpt-realtime-2.1"
```

Realtime translation:

```bash
websocat \
  -H "Authorization: Bearer $OPENAI_API_KEY" \
  "ws://127.0.0.1:3000/v1/realtime/translations?model=gpt-realtime-translate"
```

Responses WebSocket mode:

```bash
websocat \
  -H "Authorization: Bearer $OPENAI_API_KEY" \
  "ws://127.0.0.1:3000/v1/responses"
```

## Docker Deployment

Build:

```bash
docker build -t openai-base-proxy .
```

Run:

```bash
docker run --rm -p 3000:3000 \
  -e BIND_ADDR=0.0.0.0:3000 \
  -e PROXY_TOKEN=proxy-secret \
  openai-base-proxy
```

## Systemd Deployment

Example unit:

```ini
[Unit]
Description=OpenAI Base Proxy
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
WorkingDirectory=/opt/openai-base-proxy
Environment=BIND_ADDR=127.0.0.1:3000
Environment=UPSTREAM_BASE_URL=https://api.openai.com
Environment=PROXY_TOKEN=change-me
ExecStart=/opt/openai-base-proxy/openai-base-proxy
Restart=always
RestartSec=3

[Install]
WantedBy=multi-user.target
```

For public deployments, place the service behind a TLS reverse proxy such as Nginx, Caddy, Envoy, or a cloud load balancer.

## Nginx configuration for large uploads

Nginx defaults to `client_max_body_size 1m` and returns `413` when the request body exceeds the configured limit. The example allows **128 MiB for the whole request**, including all files and multipart overhead. Choose a value for the requests you intend to accept. For example, this setting rejects a 200 MB vision request before it reaches the Rust proxy. [Nginx request body limit](https://nginx.org/en/docs/http/ngx_http_core_module.html#client_max_body_size)

Place this map in the `http` block so ordinary HTTP requests and WebSocket upgrades can share the same location.

```nginx
map $http_upgrade $connection_upgrade {
    default upgrade;
    ''      close;
}
```

Add the following location to your existing TLS `server` block, or merge the directives into its existing `/v1/` location. Set the address to the Rust proxy as reachable from Nginx. Keep `proxy_pass` without a trailing slash to preserve the `/v1/` path.

```nginx
location /v1/ {
    client_max_body_size 128m;
    proxy_pass http://127.0.0.1:3000;
    proxy_http_version 1.1;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection $connection_upgrade;
    proxy_request_buffering off;
    proxy_buffering off;
}
```

HTTP/1.1 and `proxy_request_buffering off` let Nginx forward even chunked uploads as they arrive. The separate `proxy_buffering off` streams upstream responses such as SSE. Run `nginx -t` before reloading the configuration. [Nginx proxy module](https://nginx.org/en/docs/http/ngx_http_proxy_module.html#proxy_request_buffering) · [WebSocket proxying](https://nginx.org/en/docs/http/websocket.html)

## Production Notes

- Set `PROXY_TOKEN` when exposing the proxy outside localhost or a trusted private network.
- Terminate TLS at a reverse proxy or load balancer.
- Redact `Authorization`, `x-proxy-token`, and `Sec-WebSocket-Protocol` from logs. Browser Realtime WebSocket examples can carry API keys in subprotocol values.
- Add infrastructure-level rate limits and connection limits for public deployments.
- Keep the proxy close to your clients or servers to reduce latency.
- Avoid request/response body logging. OpenAI API bodies may contain user data, files, audio, or secrets.

## Verification

Run:

```bash
cargo fmt --check
cargo test
cargo clippy --all-targets --all-features -- -D warnings
cargo build --release
```

The integration tests cover:

- HTTP method/path/query/header/body forwarding.
- SSE response streaming.
- multipart upload boundary and repeated-field preservation.
- request body streaming without full buffering.
- binary and range-style file download behavior.
- proxy-side token enforcement.
- Realtime WebSocket forwarding.
- Realtime translation WebSocket forwarding.
- Responses WebSocket mode.
- browser-style WebSocket subprotocol forwarding.
- upstream WebSocket handshake error transparency.
- WebRTC SDP HTTP forwarding.
- Scalar docs and OpenAPI JSON endpoints.

## Design Tradeoffs

### Why not validate OpenAI request schemas?

Validation would make the proxy less compatible with new OpenAI fields and model-specific parameters. The upstream API should remain the source of truth.

### Why remove `Content-Length`?

The proxy streams request and response bodies. Removing `Content-Length` lets the HTTP stack choose safe transfer framing after hop-by-hop filtering.

### Why not proxy WebRTC media?

WebRTC media is not ordinary HTTP or WebSocket traffic. Relaying media would require TURN/SFU/ICE/DTLS/SRTP handling or acting as a WebRTC peer, which is outside this proxy's scope.

### Why serve a simplified OpenAPI document?

The OpenAPI document documents the proxy, not the full OpenAI API schema. The goal is to make operational behavior clear without freezing upstream request fields.
