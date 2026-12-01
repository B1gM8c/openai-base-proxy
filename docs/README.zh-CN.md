# OpenAI Base Proxy

[English](../README.md) | [简体中文](README.zh-CN.md) | [日本語](README.ja.md) | [Español](README.es.md)

OpenAI Base Proxy 是一个小型 Rust/Axum 透明代理，面向 OpenAI 兼容 API。它适合部署在客户端附近，提供稳定的 OpenAI 兼容 `base_url`，同时保留 OpenAI API 语义：代理不会校验、改写或收窄请求字段。

默认上游是 `https://api.openai.com`。

## 为什么需要它

某些地区、网络或生产环境直接访问 OpenAI API 时延较高，或连接不够稳定。这个代理可以部署在更靠近用户或基础设施的位置，同时让客户端行为尽量接近直接调用 OpenAI。

核心设计规则很简单：

> 如果客户端发送的是 OpenAI API 请求，代理会把它转发给上游 API，而不会理解或限制 OpenAI 业务字段。

这意味着未来新增的 OpenAI 请求参数、模型专属选项、multipart 上传、SSE 流、WebSocket 事件和二进制响应，都可以保持透传兼容。

## 功能特性

- 透明 BYOK 转发：客户端的 `Authorization: Bearer ...` 会传给上游 API。
- 对 OpenAI 兼容的 `/v1/...` 端点做透明 HTTP 转发。
- 请求体流式转发：上传内容不会先被完整缓存。
- 响应体流式转发：SSE、二进制下载、音频和文件内容会流式返回客户端。
- 支持 OpenAI `/v1/...` WebSocket 代理，包括 Realtime、Realtime translation、sideband/server controls 和 Responses WebSocket mode。
- 通过普通 HTTP 转发支持 WebRTC 建连端点，包括 SDP body。
- 保留上游状态码、响应体，以及 `x-request-id`、rate-limit headers、`retry-after`、`location`、`content-range`、`content-encoding` 等端到端 header。
- 过滤 hop-by-hop headers、`Host`、`Content-Length` 和仅代理使用的认证 header。
- 可选通过 `x-proxy-token` 增加代理侧 token。
- 内置 Scalar API reference UI，路径为 `/docs`。
- 健康检查路径为 `/__healthz`。

## 非目标

本项目有意不做以下事情：

- 解析或校验 OpenAI JSON 请求字段；
- 改写模型名称；
- 注入服务端自有 OpenAI key；
- 缓存响应；
- 默认实现限流；
- 终止或中继 WebRTC 媒体流量；
- 实现 SIP/TLS 电话媒体处理；
- 接收或验证 OpenAI webhooks；
- 重新实现 OpenAI SDK 行为。

这些选择让代理保持轻量和兼容。

## 架构

```mermaid
flowchart LR
    Client["客户端 / SDK"] --> Proxy["OpenAI Base Proxy"]
    Proxy --> OpenAI["OpenAI 兼容上游"]

    subgraph ProxyInternals["代理内部"]
        Router["Axum router"]
        Http["HTTP 流式转发器"]
        Ws["WebSocket 隧道"]
        Docs["Scalar 文档 + OpenAPI JSON"]
        Health["健康检查"]
    end

    Proxy --> Router
    Router --> Http
    Router --> Ws
    Router --> Docs
    Router --> Health
```

### HTTP 数据流

1. 客户端使用 OpenAI 兼容路径调用代理，例如 `/v1/responses`。
2. 代理把请求路径和查询参数拼接到上游地址。如果上游地址以 `/v1` 结尾，请求路径也以 `/v1` 开头，拼接时只保留一份。
3. 移除 hop-by-hop headers、`Host`、`Content-Length` 和 `x-proxy-token`。
4. 使用 `reqwest::Body::wrap_stream` 将请求体流式发送给上游。
5. 将上游响应状态码、headers 和 body stream 返回给客户端。

代理不会反序列化 OpenAI 请求体。JSON、multipart form data、SDP、文本、二进制 payload 和未来新的请求形态都走同一条转发路径。

### WebSocket 数据流

1. 客户端在 `/v1/...` 下发送 WebSocket `Upgrade` 请求。
2. 代理将 `https://` 上游映射为 `wss://`，将 loopback `http://` 上游映射为 `ws://`。
3. 在接受客户端 upgrade 之前，先建立上游 WebSocket 连接。
4. 保留 `Authorization`、`OpenAI-Safety-Identifier` 和 `Sec-WebSocket-Protocol` 等端到端 headers。
5. 升级成功后，客户端收到协商选定的子协议及上游端到端响应头，例如上游返回的 `x-request-id` 和 `x-codex-turn-state`。上游以 HTTP 响应拒绝握手时，代理保留原状态码、端到端响应头和完整响应体。
6. 双向转发 text、binary、ping、pong 和 close frames。

两个方向的 WebSocket 单帧和分片重组后的单条消息上限均为 64 MiB。通过 HTTP 上传或下载大文件时，数据仍按流传输。

只要路径位于 `/v1/...` 下，不支持的 WebSocket 路径会交给上游 API 自行接受或拒绝。

## 支持的 OpenAI API 范围

代理会把 `/v1` 请求的路径、查询参数和请求体转发给配置的上游。要查询当前项目可用的模型，请使用与应用相同的 API key 和项目请求头，通过代理调用 `GET /v1/models`。下表说明代理能转发哪些请求。模型权限、可用参数和下线时间由上游决定。 [OpenAI models](https://developers.openai.com/api/docs/models)

| 领域 | 状态 | 说明 |
| --- | --- | --- |
| Responses API | 支持 | `/v1/responses` 支持 HTTP、SSE 和 WebSocket。使用 `gpt-6.2-sol` 或 `gpt-6.2-astra` 调用工具时，走 Responses API。 [OpenAI changelog](https://developers.openai.com/api/docs/changelog) |
| Agents (beta) | 支持 | 转发 `/v1/agents/sessions` 以及该接口要求的 `OpenAI-Beta: agents=v1` 请求头。 [Agents API](https://developers.openai.com/api/docs/guides/agents-api/quickstart) |
| Decisions | 支持 | `POST /v1/decisions` 接收结构化问题，交由 `gpt-6-luna` 处理。 [Decisions API](https://developers.openai.com/api/docs/guides/decisions) |
| Chat Completions | 支持 | HTTP 和 streaming responses 都会透明转发。 |
| Embeddings | 支持 | 转发 JSON 请求和响应。 |
| Images | 支持 | `POST /v1/images/generations` 接收 JSON。`POST /v1/images/edits` 接收 multipart 文件或 JSON 图片引用。两条路径均透传 GPT-Image-2.6 Sunburst 和 Flare 的输出格式、复杂度等参数。 [Image API](https://developers.openai.com/api/docs/guides/image-generation) |
| Audio | 支持 | `POST /v1/audio/transcriptions` 以 multipart 上传录音，使用 `gpt-transcribe` 转写。代理也会转发 Speech API 的二进制音频或流式响应。 |
| Files | 支持 | 上传和文件内容下载会被转发，包括二进制和 range-style 响应。 |
| Uploads | 支持 | multipart upload parts 会被转发，不改写 boundaries 或重复字段。 |
| Batches | 支持 | Batch 创建和输出文件下载会被转发。 |
| Fine-tuning | 支持 | 新建任务受上游权限限制。OpenAI 计划于 2026-12-15 停止创建自助微调任务。 [OpenAI deprecations](https://developers.openai.com/api/docs/deprecations#update-to-openais-self-serve-fine-tuning) |
| Moderations | 支持 | HTTP 端点会被转发。 |
| Models | 支持 | 列表和单个模型查询均返回上游原始字段，包括可选的 `shutdown_date`（下线日期）。 [API](https://developers.openai.com/api/reference/resources/models/methods/list) |
| GPT-Live | 支持 | 在 `/v1/live/sessions` 建立 WebSocket，通过首个 `session.start` 事件选择 `gpt-live-1.1`。WebRTC 客户端在同一路径通过 HTTP POST 交换 SDP。后端可通过 `/v1/live/sessions/{session_id}/attach` 建立 WebSocket 连接，控制已有的 WebRTC 或 SIP 会话。 [GPT-Live](https://developers.openai.com/api/docs/guides/live) |
| Realtime WebSocket | 支持 | `/v1/realtime?model=...` 和 `/v1/realtime?call_id=...`。 |
| Realtime translation WebSocket | 支持 | `/v1/realtime/translations?model=...`。 |
| Realtime WebRTC setup | 支持 | HTTP SDP/session 创建端点会被转发。WebRTC 媒体本身不由本代理转发。 |
| Realtime SIP control plane | 通过 HTTP/WS 转发支持 | 不代理 SIP media 和 SIP/TLS trunking。 |
| Webhooks | 不属于代理职责 | OpenAI 会调用你的应用。本服务不接收或验证 webhooks。 |

OpenAI 计划于 2027-01-06 下线现有 Speech API 模型。需要语音输出的应用可迁移到 Realtime API 并使用 `gpt-realtime-2.1-mini`。文件翻译端点 `/v1/audio/translations` 计划于 2027-02-26 下线。 [OpenAI deprecations](https://developers.openai.com/api/docs/deprecations)

## API 文档

代理提供本地文档：

- `GET /docs` - Scalar API reference UI。
- `GET /scalar` - `/docs` 的别名。
- `GET /openapi.json` - Scalar 使用的 OpenAPI 3.1 文档。

OpenAPI 文档描述的是代理自身的接口面和已记录的传输行为。它有意不枚举 OpenAI 请求 schema，因为这样做会降低代理对未来接口的兼容性。

## 配置

| 环境变量 | 默认值 | 说明 |
| --- | --- | --- |
| `BIND_ADDR` | `0.0.0.0:3000` | 代理监听地址。 |
| `UPSTREAM_BASE_URL` | `https://api.openai.com` | OpenAI 兼容上游 base URL。 |
| `OPENAI_BASE_URL` | 未设置 | 当 `UPSTREAM_BASE_URL` 未设置时使用的别名。 |
| `PROXY_TOKEN` | 未设置 | 可选代理侧 token，要求客户端发送 `x-proxy-token`。 |
| `OPENAI_PROXY_TOKEN` | 未设置 | 当 `PROXY_TOKEN` 未设置时使用的别名。 |
| `CONNECT_TIMEOUT_SECS` | `30` | 上游 TCP 连接超时。长流式请求不受总请求超时限制。 |

`UPSTREAM_BASE_URL` 必须使用 HTTPS，但测试和本地开发允许使用 loopback HTTP。

上游地址可以填服务根地址（如 `https://api.openai.com`），也可以填 SDK 常用的以 `/v1` 结尾的地址。例如，上游为 `https://gateway.example/openai/v1` 时，`/v1/models` 会转发到 `/openai/v1/models`。WebSocket 使用相同规则。

HTTP 请求和 WebSocket 握手都遵循代理进程的 `HTTP_PROXY`、`HTTPS_PROXY` 和 `NO_PROXY` 设置。

代理会向配置的上游转发标准 Bearer 凭据。要求双向 TLS（mTLS）的上游还需要客户端证书，当前代理未提供证书配置项。

## 本地运行

```bash
cp -n .env.example .env
set -a
. ./.env
set +a
cargo run
```

尝试健康检查：

```bash
curl http://127.0.0.1:3000/__healthz
```

通过代理调用 OpenAI API：

```bash
curl http://127.0.0.1:3000/v1/models \
  -H "Authorization: Bearer $OPENAI_API_KEY"
```

启用代理侧保护：

```bash
PROXY_TOKEN=proxy-secret cargo run

curl http://127.0.0.1:3000/v1/models \
  -H "x-proxy-token: proxy-secret" \
  -H "Authorization: Bearer $OPENAI_API_KEY"
```

## OpenAI SDK 用法

将 SDK 的 `base_url` 或等价选项指向这个代理。

示例：

```text
http://127.0.0.1:3000/v1
```

客户端仍然应该发送自己的 OpenAI API key：

```text
Authorization: Bearer <your OpenAI API key>
```

如果配置了 `PROXY_TOKEN`，客户端还需要发送：

```text
x-proxy-token: <proxy token>
```

## 图片生成与录音转写

用 GPT-Image-2.6 Flare 生成 PNG。API 在 JSON 中返回 base64，下面用 Python 3 解码并保存图片。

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

将 `recording.wav` 替换为本地录音文件即可转写。如果代理设置了访问令牌，两个示例都需要添加 `x-proxy-token` 请求头。

```bash
curl --fail-with-body -sS http://127.0.0.1:3000/v1/audio/transcriptions \
  -H "Authorization: Bearer $OPENAI_API_KEY" \
  -F model=gpt-transcribe -F file=@recording.wav
```

### 图片上传大小限制

Rust 代理按流转发 HTTP 请求体，没有设置单张图片或整个上传请求的大小上限。部署入口和上游 API 都可以限制上传大小。

| 图片传法 | 限制怎么算 |
| --- | --- |
| 用 multipart 上传文件到 `POST /v1/images/edits` | 最多 **16 张输入图**。OpenAI 的 multipart 参考对列出的 GPT Image 模型（截至 2.5）要求每张 PNG、JPEG 或 WebP **小于 50 MB**。官方给出了 2.6 的上传示例，但未单独注明其单图字节上限。[multipart 字段参考](https://developers.openai.com/api/reference/python/resources/images/methods/edit) · [编辑示例](https://developers.openai.com/api/reference/resources/images/methods/edit) |
| 在 `POST /v1/images/edits` 的 JSON 中内嵌 Base64 | 每个 `images[].image_url` 最多 **20,971,520 个字符**，包含 `data:image/...;base64,` 前缀。换算后原图须**略小于 15 MiB**。更大的图片可用 multipart 上传，或先上传文件再传 `file_id`。[图片编辑 API](https://developers.openai.com/api/reference/resources/images/methods/edit) |
| 通过 HTTP 调 `POST /v1/responses` 看图 | OpenAI 列出的上限是**整次请求 512 MB、最多 1,500 张图**。图片尺寸、细节级别和模型上下文窗口还可能让请求更早达到限制。[视觉输入要求](https://developers.openai.com/api/docs/guides/images-vision#image-input-requirements) |
| 在 WebSocket 消息中内嵌图片 | 代理双向均限制为**单帧 64 MiB、完整消息 64 MiB**。48 MiB 的原图编码成 Base64 就已占满 64 MiB，加上 JSON 就会超限。拆成多帧仍受完整消息上限约束。 |

## WebSocket 示例

启用代理令牌后，每条命令都需添加 `-H "x-proxy-token: $PROXY_TOKEN"`。浏览器原生 WebSocket 无法设置这个请求头，可由应用后端发起需要代理令牌的握手。

Realtime：

```bash
websocat \
  -H "Authorization: Bearer $OPENAI_API_KEY" \
  "ws://127.0.0.1:3000/v1/realtime?model=gpt-realtime-2.1"
```

Realtime translation：

```bash
websocat \
  -H "Authorization: Bearer $OPENAI_API_KEY" \
  "ws://127.0.0.1:3000/v1/realtime/translations?model=gpt-realtime-translate"
```

Responses WebSocket mode：

```bash
websocat \
  -H "Authorization: Bearer $OPENAI_API_KEY" \
  "ws://127.0.0.1:3000/v1/responses"
```

## Docker 部署

构建：

```bash
docker build -t openai-base-proxy .
```

运行：

```bash
docker run --rm -p 3000:3000 \
  -e BIND_ADDR=0.0.0.0:3000 \
  -e PROXY_TOKEN=proxy-secret \
  openai-base-proxy
```

## Systemd 部署

示例 unit：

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

公网部署时，请将服务放在 Nginx、Caddy、Envoy 或云负载均衡等 TLS 反向代理之后。

## Nginx 大文件上传配置

Nginx 默认使用 `client_max_body_size 1m`，请求体超限时会返回 `413`。下面示例允许**整次请求最多 128 MiB**，多张图片、其他表单字段和 multipart 边界都算在内。按业务需要调整这个值。例如，200 MB 的视觉请求会被这个示例配置挡在 Rust 代理之前。[Nginx 请求体大小指令](https://nginx.org/en/docs/http/ngx_http_core_module.html#client_max_body_size)

将这段 `map` 放在 Nginx 的 `http` 块内，让普通 HTTP 请求和 WebSocket 升级共用同一个 location。

```nginx
map $http_upgrade $connection_upgrade {
    default upgrade;
    ''      close;
}
```

将下面的 location 加入现有 TLS `server` 块。如果已有 `/v1/` location，就把指令合并进去。将地址换成 Nginx 能访问到的 Rust 代理地址，并保留 `proxy_pass` 不带尾部斜杠的写法，以便向上游传递完整的 `/v1/` 路径。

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

`proxy_request_buffering off` 配合 HTTP/1.1，使分块上传也能边接收边转发。`proxy_buffering off` 则让 SSE 等响应及时返回客户端。修改后先执行 `nginx -t`，通过后再重载配置。[Nginx 代理模块](https://nginx.org/en/docs/http/ngx_http_proxy_module.html#proxy_request_buffering) · [WebSocket 转发](https://nginx.org/en/docs/http/websocket.html)

## 生产环境注意事项

- 当代理暴露到 localhost 或可信私有网络之外时，请设置 `PROXY_TOKEN`。
- 在反向代理或负载均衡处终止 TLS。
- 日志中应脱敏 `Authorization`、`x-proxy-token` 和 `Sec-WebSocket-Protocol`。浏览器 Realtime WebSocket 示例可能会把 API key 放在 subprotocol 值里。
- 公网部署时在基础设施层增加限流和连接数限制。
- 将代理部署在靠近客户端或服务器的位置，以降低时延。
- 避免记录请求体和响应体。OpenAI API body 可能包含用户数据、文件、音频或密钥。

## 验证

运行：

```bash
cargo fmt --check
cargo test
cargo clippy --all-targets --all-features -- -D warnings
cargo build --release
```

集成测试覆盖：

- HTTP method/path/query/header/body 转发。
- SSE 响应流式转发。
- multipart 上传 boundary 和重复字段保留。
- 请求体流式上传，不完整缓存。
- 二进制和 range-style 文件下载行为。
- 代理侧 token 校验。
- Realtime WebSocket 转发。
- Realtime translation WebSocket 转发。
- Responses WebSocket mode。
- 浏览器风格的 WebSocket subprotocol 转发。
- 上游 WebSocket handshake error 透明返回。
- WebRTC SDP HTTP 转发。
- Scalar docs 和 OpenAPI JSON 端点。

## 设计取舍

### 为什么不校验 OpenAI 请求 schema？

校验会降低代理对新 OpenAI 字段和模型专属参数的兼容性。上游 API 应该继续作为事实来源。

### 为什么移除 `Content-Length`？

代理会流式传输请求体和响应体。移除 `Content-Length` 后，HTTP stack 可以在 hop-by-hop 过滤之后选择安全的传输 framing。

### 为什么不代理 WebRTC 媒体？

WebRTC 媒体不是普通 HTTP 或 WebSocket 流量。中继媒体需要处理 TURN/SFU/ICE/DTLS/SRTP，或者让代理充当 WebRTC peer，这超出了本代理的范围。

### 为什么提供简化的 OpenAPI 文档？

OpenAPI 文档描述的是代理，而不是完整 OpenAI API schema。目标是说明运维和传输行为，而不是冻结上游请求字段。
