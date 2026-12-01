# OpenAI Base Proxy

[English](../README.md) | [简体中文](README.zh-CN.md) | [日本語](README.ja.md) | [Español](README.es.md)

OpenAI Base Proxy は、OpenAI 互換 API のための小さな Rust/Axum 製透明プロキシです。クライアントに安定した近距離の OpenAI 互換 `base_url` を提供しつつ、OpenAI API の意味論を保つように設計されています。プロキシはリクエストフィールドを検証、書き換え、または制限しません。

デフォルトの上流は `https://api.openai.com` です。

## このプロジェクトの目的

一部の地域、ネットワーク、または本番環境では、OpenAI API への直接アクセスが遅かったり不安定だったりします。このプロキシをユーザーやインフラの近くに配置することで、クライアントの挙動を OpenAI へ直接呼び出す場合にできるだけ近づけられます。

中心となる設計ルールは単純です。

> クライアントが OpenAI API リクエストを送った場合、プロキシは OpenAI 固有のフィールドを理解したり制限したりせず、そのまま上流 API に転送します。

これにより、将来追加される OpenAI のリクエストパラメータ、モデル固有オプション、multipart アップロード、SSE ストリーム、WebSocket イベント、バイナリレスポンスも透過的に通せます。

## 機能

- 透過的な BYOK 転送: クライアントの `Authorization: Bearer ...` を上流 API に渡します。
- OpenAI 互換の `/v1/...` エンドポイントを透過的に HTTP 転送します。
- リクエストボディをストリーミング転送し、先に全体をバッファしません。
- レスポンスボディをストリーミング転送し、SSE、バイナリダウンロード、音声、ファイル内容をクライアントに返します。
- OpenAI `/v1/...` の WebSocket プロキシに対応し、Realtime、Realtime translation、sideband/server controls、Responses WebSocket mode を含みます。
- 通常の HTTP 転送により、SDP body を含む WebRTC セットアップエンドポイントに対応します。
- 上流のステータスコード、レスポンスボディ、`x-request-id`、rate-limit headers、`retry-after`、`location`、`content-range`、`content-encoding` などの end-to-end headers を保持します。
- hop-by-hop headers、`Host`、`Content-Length`、プロキシ専用の認証 header を除去します。
- `x-proxy-token` による任意のプロキシ側 token に対応します。
- `/docs` に組み込みの Scalar API reference UI を提供します。
- `/__healthz` にヘルスチェックを提供します。

## 対象外

このプロジェクトは意図的に以下を行いません。

- OpenAI JSON リクエストフィールドの解析または検証。
- モデル名の書き換え。
- サーバー所有の OpenAI key の注入。
- レスポンスのキャッシュ。
- デフォルトのレート制限。
- WebRTC メディアトラフィックの終端または中継。
- SIP/TLS 電話メディア処理の実装。
- OpenAI webhooks の受信または検証。
- OpenAI SDK 挙動の再実装。

これらの選択により、プロキシを薄く互換性の高いものにしています。

## アーキテクチャ

```mermaid
flowchart LR
    Client["クライアント / SDK"] --> Proxy["OpenAI Base Proxy"]
    Proxy --> OpenAI["OpenAI 互換上流"]

    subgraph ProxyInternals["プロキシ内部"]
        Router["Axum ルーター"]
        Http["HTTP ストリーミングフォワーダー"]
        Ws["WebSocket トンネル"]
        Docs["Scalar ドキュメント + OpenAPI JSON"]
        Health["ヘルスチェック"]
    end

    Proxy --> Router
    Router --> Http
    Router --> Ws
    Router --> Docs
    Router --> Health
```

### HTTP データフロー

1. クライアントは `/v1/responses` のような OpenAI 互換パスでこのプロキシを呼び出します。
2. プロキシはリクエストのパスとクエリを上流のベース URL に連結します。連結部分で `/v1` が重なる場合は一つにまとめます。
3. hop-by-hop headers、`Host`、`Content-Length`、`x-proxy-token` を削除します。
4. `reqwest::Body::wrap_stream` を使ってリクエストボディを上流へストリーミングします。
5. 上流レスポンスのステータス、headers、body stream をクライアントへ返します。

プロキシは OpenAI リクエストボディをデシリアライズしません。JSON、multipart form data、SDP、テキスト、バイナリ payload、将来の新しいリクエスト形式はすべて同じ転送経路を使います。

### WebSocket データフロー

1. クライアントは `/v1/...` 配下に WebSocket `Upgrade` リクエストを送ります。
2. プロキシは `https://` の上流を `wss://` に、loopback の `http://` 上流を `ws://` に変換します。
3. クライアントの upgrade を受け入れる前に、上流 WebSocket 接続を確立します。
4. `Authorization`、`OpenAI-Safety-Identifier`、`Sec-WebSocket-Protocol` などの end-to-end headers を保持します。
5. アップグレードに成功すると、クライアントは選択されたサブプロトコルと上流のエンドツーエンドの応答ヘッダーを受け取ります。上流が返す `x-request-id` や `x-codex-turn-state` も含まれます。上流が HTTP でハンドシェイクを拒否した場合は、ステータス、エンドツーエンドのヘッダー、応答本文全体が転送されます。
6. text、binary、ping、pong、close frames を双方向に転送します。

どちらの方向も、WebSocket の各フレームと再構成後のメッセージの上限はそれぞれ 64 MiB です。HTTP による大容量ファイルの送受信にはストリーミングを使用します。

サポート外の WebSocket パスでも、`/v1/...` 配下であれば上流 API が受け入れるか拒否するかを判断します。

## 対応する OpenAI API 範囲

プロキシは `/v1` リクエストのパス、クエリ、本文を設定済みの上流に転送します。プロジェクトで利用できるモデルは、アプリと同じ API キーとプロジェクトヘッダーで、プロキシ経由の `GET /v1/models` を呼び出して確認してください。以下は転送できるリクエストの一覧です。利用権限、オプション、提供終了日は上流によって決まります。 [OpenAI models](https://developers.openai.com/api/docs/models)

| 領域 | 状態 | 備考 |
| --- | --- | --- |
| Responses API | 対応 | `/v1/responses` で HTTP、SSE、WebSocket に対応します。`gpt-6.2-sol` と `gpt-6.2-astra` のツール呼び出しには Responses API を使用します。 [OpenAI changelog](https://developers.openai.com/api/docs/changelog) |
| Agents (beta) | 対応 | `/v1/agents/sessions` への要求と必須の `OpenAI-Beta: agents=v1` ヘッダーを転送します。 [Agents API](https://developers.openai.com/api/docs/guides/agents-api/quickstart) |
| Decisions | 対応 | `POST /v1/decisions` で構造化された質問を `gpt-6-luna` に送信できます。 [Decisions API](https://developers.openai.com/api/docs/guides/decisions) |
| Chat Completions | 対応 | HTTP と streaming responses を透過的に転送します。 |
| Embeddings | 対応 | JSON リクエストとレスポンスを転送します。 |
| Images | 対応 | `POST /v1/images/generations` は JSON を受け取り、`POST /v1/images/edits` は multipart ファイルまたは JSON での画像参照を受け取ります。両方とも GPT-Image-2.6 Sunburst と Flare の出力形式や複雑度などの設定を転送します。 [Image API](https://developers.openai.com/api/docs/guides/image-generation) |
| Audio | 対応 | `POST /v1/audio/transcriptions` に multipart で録音を送ると `gpt-transcribe` が文字起こしします。Speech API のバイナリ音声やストリーミング応答も転送します。 |
| Files | 対応 | アップロードとファイル内容ダウンロードを転送します。バイナリおよび range-style レスポンスを含みます。 |
| Uploads | 対応 | multipart upload parts を boundary や重複フィールドを書き換えずに転送します。 |
| Batches | 対応 | Batch 作成と出力ファイルダウンロードを転送します。 |
| Fine-tuning | 対応 | ジョブを作成できる組織は限られています。OpenAI はセルフサービスでの新規ジョブ作成を 2026-12-15 に終了する予定です。 [OpenAI deprecations](https://developers.openai.com/api/docs/deprecations#update-to-openais-self-serve-fine-tuning) |
| Moderations | 対応 | HTTP エンドポイントを転送します。 |
| Models | 対応 | モデル一覧と個別モデルの応答は、提供終了日を示す任意項目 `shutdown_date` を含めて転送されます。 [API](https://developers.openai.com/api/reference/resources/models/methods/list) |
| GPT-Live | 対応 | `/v1/live/sessions` に WebSocket で接続し、最初の `session.start` イベントで `gpt-live-1.1` を指定します。WebRTC では同じパスへの HTTP POST で SDP を交換します。バックエンドは `/v1/live/sessions/{session_id}/attach` を使って、既存の WebRTC または SIP セッションに WebSocket で接続できます。 [GPT-Live](https://developers.openai.com/api/docs/guides/live) |
| Realtime WebSocket | 対応 | `/v1/realtime?model=...` と `/v1/realtime?call_id=...`。 |
| Realtime translation WebSocket | 対応 | `/v1/realtime/translations?model=...`。 |
| Realtime WebRTC setup | 対応 | HTTP SDP/session 作成エンドポイントを転送します。WebRTC メディア自体はプロキシしません。 |
| Realtime SIP control plane | HTTP/WS 転送で対応 | SIP media と SIP/TLS trunking はプロキシしません。 |
| Webhooks | プロキシの責務外 | OpenAI があなたのアプリケーションを呼び出します。このサービスは webhooks を受信または検証しません。 |

OpenAI は現行の Speech API モデルを 2027-01-06 に終了する予定です。音声出力には Realtime API の `gpt-realtime-2.1-mini` への移行が案内されています。ファイル翻訳用の `/v1/audio/translations` は 2027-02-26 に終了予定です。 [OpenAI deprecations](https://developers.openai.com/api/docs/deprecations)

## API ドキュメント

プロキシはローカルドキュメントを提供します。

- `GET /docs` - Scalar API reference UI。
- `GET /scalar` - `/docs` のエイリアス。
- `GET /openapi.json` - Scalar が使用する OpenAPI 3.1 ドキュメント。

OpenAPI ドキュメントは、プロキシの表面と文書化された転送挙動を説明します。OpenAI リクエスト schema は意図的に列挙しません。列挙すると、将来の互換性が低下するためです。

## 設定

| 環境変数 | デフォルト | 説明 |
| --- | --- | --- |
| `BIND_ADDR` | `0.0.0.0:3000` | プロキシが listen するアドレス。 |
| `UPSTREAM_BASE_URL` | `https://api.openai.com` | OpenAI 互換上流 base URL。 |
| `OPENAI_BASE_URL` | 未設定 | `UPSTREAM_BASE_URL` が未設定の場合に使われるエイリアス。 |
| `PROXY_TOKEN` | 未設定 | `x-proxy-token` で要求できる任意のプロキシ側 token。 |
| `OPENAI_PROXY_TOKEN` | 未設定 | `PROXY_TOKEN` が未設定の場合に使われるエイリアス。 |
| `CONNECT_TIMEOUT_SECS` | `30` | 上流 TCP 接続タイムアウト。長いストリームはリクエスト全体のタイムアウトでは制限されません。 |

`UPSTREAM_BASE_URL` は HTTPS である必要があります。ただし、テストとローカル開発では loopback HTTP が許可されます。

上流には `https://api.openai.com` のようなオリジン、または末尾が `/v1` の SDK 形式の URL を指定できます。たとえば `https://gateway.example/openai/v1` の場合、`/v1/models` は `/openai/v1/models` に転送されます。WebSocket にも同じ規則が適用されます。

HTTP リクエストと WebSocket ハンドシェイクの両方に、プロセスの `HTTP_PROXY`、`HTTPS_PROXY`、`NO_PROXY` の設定が適用されます。

プロキシは設定された上流に標準の Bearer 認証情報を転送します。相互 TLS（mTLS）が必須の上流ではクライアント証明書が必要ですが、このプロキシには現在、証明書の設定項目がありません。

## ローカル実行

```bash
cp -n .env.example .env
set -a
. ./.env
set +a
cargo run
```

ヘルスチェックを試します。

```bash
curl http://127.0.0.1:3000/__healthz
```

プロキシ経由で OpenAI API を呼び出します。

```bash
curl http://127.0.0.1:3000/v1/models \
  -H "Authorization: Bearer $OPENAI_API_KEY"
```

プロキシ側の保護を有効にする場合:

```bash
PROXY_TOKEN=proxy-secret cargo run

curl http://127.0.0.1:3000/v1/models \
  -H "x-proxy-token: proxy-secret" \
  -H "Authorization: Bearer $OPENAI_API_KEY"
```

## OpenAI SDK の使い方

SDK の `base_url` または同等のオプションをこのプロキシに向けます。

例:

```text
http://127.0.0.1:3000/v1
```

クライアントは引き続き自分の OpenAI API key を送信します。

```text
Authorization: Bearer <your OpenAI API key>
```

`PROXY_TOKEN` が設定されている場合、クライアントには次も必要です。

```text
x-proxy-token: <proxy token>
```

## 画像生成と録音の文字起こし

GPT-Image-2.6 Flare で PNG を生成します。画像は JSON 内の base64 として返るため、ここでは Python 3 で復号して保存します。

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

`recording.wav` を手元の録音ファイルに置き換えてください。プロキシにトークンを設定した場合は、どちらの例にも `x-proxy-token` ヘッダーを追加してください。

```bash
curl --fail-with-body -sS http://127.0.0.1:3000/v1/audio/transcriptions \
  -H "Authorization: Bearer $OPENAI_API_KEY" \
  -F model=gpt-transcribe -F file=@recording.wav
```

### 画像アップロードのサイズ制限

このプロキシは HTTP リクエストの本文をストリーミングで転送し、合計サイズに独自の上限を設けていません。実際に送信できるサイズは、手前のゲートウェイと上流 API の制限にも左右されます。

| 送信方法 | サイズと枚数の上限 |
| --- | --- |
| Images 編集 API の multipart | `/v1/images/edits` には PNG、JPEG、WebP を最大 16 枚送信できます。公式の multipart リファレンスでは、記載対象の GPT Image モデル（2.5 まで）は 1 枚あたり 50 MB 未満です。2.6 のアップロード例もありますが、2.6 固有のバイト上限は明記されていません。 [multipart リファレンス](https://developers.openai.com/api/reference/python/resources/images/methods/edit)・[画像編集 API](https://developers.openai.com/api/reference/resources/images/methods/edit) |
| Images 編集 API の JSON | `image_url` は最大 20,971,520 文字です。Base64 の data URL では接頭辞も含むため、元画像の上限は 15 MiB をわずかに下回ります。より大きい画像は multipart で送るか、アップロードした画像の `file_id` を指定してください。 [画像編集 API](https://developers.openai.com/api/reference/resources/images/methods/edit) |
| Responses API の画像入力（HTTP） | 1 リクエストの合計は最大 512 MB、画像は最大 1,500 枚です。モデルごとの画像処理とコンテキスト長の制限も適用されます。 [画像入力の要件](https://developers.openai.com/api/docs/guides/images-vision#image-input-requirements) |
| WebSocket メッセージ | このプロキシでは双方向とも 1 フレームあたり 64 MiB、再構成後のメッセージ全体で 64 MiB が上限です。48 MiB の画像は Base64 だけで 64 MiB に達し、JSON に入れると上限を超えます。フレームを分割してもメッセージ全体の上限は変わりません。 |

## WebSocket の例

プロキシにトークンを設定した場合は、各コマンドに `-H "x-proxy-token: $PROXY_TOKEN"` を追加してください。ブラウザーの標準 WebSocket API ではこのヘッダーを指定できないため、トークンが必要なハンドシェイクはアプリケーションのバックエンドから開始してください。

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

## Docker デプロイ

ビルド:

```bash
docker build -t openai-base-proxy .
```

実行:

```bash
docker run --rm -p 3000:3000 \
  -e BIND_ADDR=0.0.0.0:3000 \
  -e PROXY_TOKEN=proxy-secret \
  openai-base-proxy
```

## Systemd デプロイ

unit の例:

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

公開環境では、Nginx、Caddy、Envoy、クラウドロードバランサーなどの TLS リバースプロキシの背後に配置してください。

## Nginx で大容量ファイルをアップロードする

Nginx の `client_max_body_size` の既定値は `1m` です。リクエスト本文が上限を超えると Nginx は HTTP 413 を返します。以下の例の `128m` は、複数の画像、フォームの各フィールド、multipart の区切りを含む本文全体の上限です。Responses API の画像入力の上限 512 MB より小さいため、想定するリクエストに合わせて調整してください。 [Nginx の本文サイズ制限](https://nginx.org/en/docs/http/ngx_http_core_module.html#client_max_body_size)

`http` ブロックに以下の `map` を追加します。

```nginx
map $http_upgrade $connection_upgrade {
    default upgrade;
    ''      close;
}
```

既存の TLS 用 `server` ブロックで、`/v1/` の設定を以下の内容と統合してください。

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

`proxy_pass` の末尾にスラッシュを付けず、転送先でも `/v1/` を保持します。HTTP/1.1 と `proxy_request_buffering off` によりアップロードを受信しながら転送し、`proxy_buffering off` により SSE を受信しながらクライアントに届けます。`nginx -t` が成功したら `nginx -s reload` で設定を反映してください。 [リクエストのバッファリング](https://nginx.org/en/docs/http/ngx_http_proxy_module.html#proxy_request_buffering)・[レスポンスのバッファリング](https://nginx.org/en/docs/http/ngx_http_proxy_module.html#proxy_buffering)

## 本番運用メモ

- localhost または信頼済み private network の外に公開する場合は、`PROXY_TOKEN` を設定してください。
- TLS はリバースプロキシまたはロードバランサーで終端してください。
- ログでは `Authorization`、`x-proxy-token`、`Sec-WebSocket-Protocol` をマスクしてください。ブラウザの Realtime WebSocket 例では、API key が subprotocol 値に入ることがあります。
- 公開環境ではインフラ層でレート制限と接続数制限を追加してください。
- レイテンシを下げるため、プロキシはクライアントまたはサーバーの近くに配置してください。
- リクエスト/レスポンス body のログ出力は避けてください。OpenAI API body にはユーザーデータ、ファイル、音声、秘密情報が含まれる場合があります。

## 検証

実行:

```bash
cargo fmt --check
cargo test
cargo clippy --all-targets --all-features -- -D warnings
cargo build --release
```

統合テストは以下をカバーします。

- HTTP method/path/query/header/body 転送。
- SSE レスポンスストリーミング。
- multipart upload boundary と重複フィールドの保持。
- 全体をバッファしないリクエスト body ストリーミング。
- バイナリおよび range-style ファイルダウンロード挙動。
- プロキシ側 token の強制。
- Realtime WebSocket 転送。
- Realtime translation WebSocket 転送。
- Responses WebSocket mode。
- ブラウザ風 WebSocket subprotocol 転送。
- 上流 WebSocket handshake error の透過性。
- WebRTC SDP HTTP 転送。
- Scalar docs と OpenAPI JSON エンドポイント。

## 設計上のトレードオフ

### OpenAI リクエスト schema を検証しない理由

検証すると、新しい OpenAI フィールドやモデル固有パラメータとの互換性が下がります。上流 API が引き続き真実の情報源であるべきです。

### `Content-Length` を削除する理由

プロキシはリクエスト body とレスポンス body をストリーミングします。`Content-Length` を削除することで、hop-by-hop filtering の後に HTTP stack が安全な transfer framing を選べます。

### WebRTC メディアをプロキシしない理由

WebRTC メディアは通常の HTTP や WebSocket トラフィックではありません。メディアを中継するには TURN/SFU/ICE/DTLS/SRTP の処理、または WebRTC peer として振る舞う必要があり、このプロキシの範囲外です。

### 簡略化された OpenAPI ドキュメントを提供する理由

OpenAPI ドキュメントはプロキシを説明するものであり、OpenAI API schema 全体を説明するものではありません。目的は、上流のリクエストフィールドを固定することではなく、運用上の挙動を明確にすることです。
