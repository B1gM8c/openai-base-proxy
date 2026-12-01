# OpenAI Base Proxy

[English](../README.md) | [简体中文](README.zh-CN.md) | [日本語](README.ja.md) | [Español](README.es.md)

OpenAI Base Proxy es un pequeño proxy transparente escrito con Rust y Axum para APIs compatibles con OpenAI. Está diseñado para despliegues donde los clientes necesitan un `base_url` estable, cercano y compatible con OpenAI, preservando la semántica de la API de OpenAI: el proxy no valida, reescribe ni limita los campos de la solicitud.

El upstream predeterminado es `https://api.openai.com`.

## Por Qué Existe

En algunas regiones, redes o entornos de producción, el acceso directo a la API de OpenAI puede tener mucha latencia o ser poco fiable. Este proxy permite colocar un servicio ligero más cerca de tus usuarios o infraestructura, manteniendo el comportamiento del cliente lo más parecido posible a llamar directamente a OpenAI.

La regla central de diseño es simple:

> Si el cliente envía una solicitud de la API de OpenAI, el proxy la reenvía al upstream sin entender ni restringir campos específicos de OpenAI.

Eso significa que futuros parámetros de solicitud de OpenAI, opciones específicas de modelos, cargas multipart, flujos SSE, eventos WebSocket y respuestas binarias siguen siendo compatibles por paso transparente.

## Funciones

- Reenvío BYOK transparente: el `Authorization: Bearer ...` del cliente se envía al API upstream.
- Reenvío HTTP transparente para endpoints `/v1/...` compatibles con OpenAI.
- Cuerpos de solicitud en streaming: las cargas se reenvían como streams en lugar de almacenarse completas primero.
- Cuerpos de respuesta en streaming: SSE, descargas binarias, audio y contenido de archivos se devuelven al cliente como stream.
- Proxy WebSocket para solicitudes OpenAI `/v1/...` con upgrade, incluyendo Realtime, Realtime translation, sideband/server controls y Responses WebSocket mode.
- Soporte para endpoints de configuración WebRTC mediante reenvío HTTP normal, incluyendo cuerpos SDP.
- Conserva códigos de estado, cuerpos de respuesta y headers end-to-end del upstream como `x-request-id`, rate-limit headers, `retry-after`, `location`, `content-range` y `content-encoding`.
- Filtra hop-by-hop headers, `Host`, `Content-Length` y headers de autenticación exclusivos del proxy.
- Token opcional del lado del proxy mediante `x-proxy-token`.
- Referencia de API Scalar integrada en `/docs`.
- Health check en `/__healthz`.

## Fuera de Alcance

Este proyecto intencionalmente no:

- analiza ni valida campos JSON de solicitudes OpenAI;
- reescribe nombres de modelos;
- inyecta una clave OpenAI propiedad del servidor;
- cachea respuestas;
- implementa rate limiting por defecto;
- termina ni retransmite tráfico de medios WebRTC;
- implementa manejo de medios telefónicos SIP/TLS;
- recibe ni verifica webhooks de OpenAI;
- reimplementa el comportamiento de los SDK de OpenAI.

Estas decisiones mantienen el proxy delgado y compatible.

## Arquitectura

```mermaid
flowchart LR
    Client["Cliente / SDK"] --> Proxy["OpenAI Base Proxy"]
    Proxy --> OpenAI["Upstream compatible con OpenAI"]

    subgraph ProxyInternals["Internos del proxy"]
        Router["Router Axum"]
        Http["Forwarder HTTP en streaming"]
        Ws["Túnel WebSocket"]
        Docs["Docs Scalar + OpenAPI JSON"]
        Health["Comprobación de salud"]
    end

    Proxy --> Router
    Router --> Http
    Router --> Ws
    Router --> Docs
    Router --> Health
```

### Flujo de Datos HTTP

1. El cliente llama a este proxy con una ruta compatible con OpenAI, como `/v1/responses`.
2. El proxy añade la ruta y los parámetros de consulta a la URL base del servidor. Si ambos comparten el segmento `/v1` en el punto de unión, lo incluye una sola vez.
3. Se eliminan hop-by-hop headers, `Host`, `Content-Length` y `x-proxy-token`.
4. El cuerpo de la solicitud se envía al upstream como stream usando `reqwest::Body::wrap_stream`.
5. El estado, los headers y el stream del cuerpo de la respuesta upstream se devuelven al cliente.

El proxy no deserializa el cuerpo de la solicitud OpenAI. JSON, multipart form data, SDP, texto, payloads binarios y futuras formas de solicitud comparten la misma ruta de reenvío.

### Flujo de Datos WebSocket

1. El cliente envía una solicitud WebSocket `Upgrade` bajo `/v1/...`.
2. El proxy mapea upstreams `https://` a `wss://` y upstreams loopback `http://` a `ws://`.
3. La conexión WebSocket upstream se establece antes de aceptar el upgrade del cliente.
4. Se conservan headers end-to-end como `Authorization`, `OpenAI-Safety-Identifier` y `Sec-WebSocket-Protocol`.
5. Cuando se acepta la conexión, el cliente recibe el subprotocolo elegido y las cabeceras de respuesta de extremo a extremo, incluidas `x-request-id` y `x-codex-turn-state` si el proveedor las envía. Si el proveedor rechaza la conexión mediante HTTP, se conservan el estado, las cabeceras de extremo a extremo y el cuerpo completo.
6. Los frames text, binary, ping, pong y close se reenvían en ambas direcciones.

En ambos sentidos, el límite es de 64 MiB por trama WebSocket y por mensaje reconstruido. Las cargas y descargas de archivos grandes por HTTP se transmiten en streaming.

Las rutas WebSocket no soportadas se dejan para que el API upstream las acepte o rechace, siempre que estén bajo `/v1/...`.

## Superficie de API OpenAI Soportada

El proxy envía la ruta, los parámetros de consulta y el cuerpo de las solicitudes de `/v1` al servidor configurado. Para consultar los modelos disponibles para tu proyecto, llama a `GET /v1/models` a través del proxy con la misma clave y las mismas cabeceras de proyecto que usa tu aplicación. La tabla describe el transporte. El acceso, los parámetros admitidos y las fechas de retirada dependen del proveedor. [OpenAI models](https://developers.openai.com/api/docs/models)

| Área | Estado | Notas |
| --- | --- | --- |
| Responses API | Soportado | HTTP, SSE y WebSocket en `/v1/responses`. Para llamar a herramientas con `gpt-6.2-sol` o `gpt-6.2-astra`, usa la API Responses. [OpenAI changelog](https://developers.openai.com/api/docs/changelog) |
| Agents (beta) | Soportado | Se reenvían las solicitudes a `/v1/agents/sessions` y la cabecera obligatoria `OpenAI-Beta: agents=v1`. [Agents API](https://developers.openai.com/api/docs/guides/agents-api/quickstart) |
| Decisions | Soportado | `POST /v1/decisions` acepta preguntas estructuradas para `gpt-6-luna`. [Decisions API](https://developers.openai.com/api/docs/guides/decisions) |
| Chat Completions | Soportado | HTTP y streaming responses se reenvían de forma transparente. |
| Embeddings | Soportado | Reenvío de solicitudes y respuestas JSON. |
| Images | Soportado | `POST /v1/images/generations` recibe JSON. `POST /v1/images/edits` recibe archivos multipart o referencias en JSON. Ambas rutas reenvían las opciones de GPT-Image-2.6 Sunburst y Flare, como el formato de salida y la complejidad. [Image API](https://developers.openai.com/api/docs/guides/image-generation) |
| Audio | Soportado | `POST /v1/audio/transcriptions` acepta grabaciones multipart para transcribirlas con `gpt-transcribe`. El proxy también reenvía audio binario o respuestas en streaming de la API Speech. |
| Files | Soportado | Se reenvían cargas y descargas de contenido de archivos, incluyendo respuestas binarias y de estilo range. |
| Uploads | Soportado | Las partes de multipart upload se reenvían sin reescribir boundaries ni campos repetidos. |
| Batches | Soportado | Se reenvían la creación de batches y la descarga de archivos de salida. |
| Fine-tuning | Soportado | La creación de trabajos está restringida. OpenAI prevé retirar la creación de trabajos de autoservicio el 2026-12-15. [OpenAI deprecations](https://developers.openai.com/api/docs/deprecations#update-to-openais-self-serve-fine-tuning) |
| Moderations | Soportado | Los endpoints HTTP se reenvían. |
| Models | Soportado | El listado y la consulta de un modelo devuelven los campos del proveedor, como la fecha de retirada opcional `shutdown_date`. [API](https://developers.openai.com/api/reference/resources/models/methods/list) |
| GPT-Live | Soportado | Abre un WebSocket en `/v1/live/sessions` y selecciona `gpt-live-1.1` en el primer evento `session.start`. Los clientes WebRTC intercambian SDP mediante HTTP POST en la misma ruta. El servidor de la aplicación puede acceder a una sesión WebRTC o SIP existente por WebSocket en `/v1/live/sessions/{session_id}/attach`. [GPT-Live](https://developers.openai.com/api/docs/guides/live) |
| Realtime WebSocket | Soportado | `/v1/realtime?model=...` y `/v1/realtime?call_id=...`. |
| Realtime translation WebSocket | Soportado | `/v1/realtime/translations?model=...`. |
| Realtime WebRTC setup | Soportado | Se reenvían endpoints HTTP de creación SDP/session. El medio WebRTC en sí no se proxifica. |
| Realtime SIP control plane | Soportado mediante reenvío HTTP/WS | SIP media y SIP/TLS trunking no se proxifican. |
| Webhooks | No es responsabilidad del proxy | OpenAI llama a tu aplicación. Este servicio no recibe ni verifica webhooks. |

OpenAI prevé retirar los modelos actuales de la API Speech el 2027-01-06. Para generar voz, migra a la API Realtime con `gpt-realtime-2.1-mini`. La traducción de archivos en `/v1/audio/translations` tiene prevista su retirada el 2027-02-26. [OpenAI deprecations](https://developers.openai.com/api/docs/deprecations)

## Documentación de API

El proxy sirve documentación local:

- `GET /docs` - UI de referencia API Scalar.
- `GET /scalar` - Alias de `/docs`.
- `GET /openapi.json` - Documento OpenAPI 3.1 usado por Scalar.

El documento OpenAPI describe la superficie del proxy y el comportamiento de transporte documentado. Intencionalmente no enumera schemas de solicitudes OpenAI, porque hacerlo haría que el proxy fuese menos compatible con cambios futuros.

## Configuración

| Variable de entorno | Predeterminado | Descripción |
| --- | --- | --- |
| `BIND_ADDR` | `0.0.0.0:3000` | Dirección en la que escucha el proxy. |
| `UPSTREAM_BASE_URL` | `https://api.openai.com` | Base URL del upstream compatible con OpenAI. |
| `OPENAI_BASE_URL` | sin definir | Alias usado cuando `UPSTREAM_BASE_URL` no está definido. |
| `PROXY_TOKEN` | sin definir | Token opcional del lado del proxy requerido en `x-proxy-token`. |
| `OPENAI_PROXY_TOKEN` | sin definir | Alias usado cuando `PROXY_TOKEN` no está definido. |
| `CONNECT_TIMEOUT_SECS` | `30` | Timeout de conexión TCP al upstream. Los streams largos no están limitados por un timeout total de solicitud. |

`UPSTREAM_BASE_URL` debe usar HTTPS, excepto que se permite HTTP loopback para pruebas y desarrollo local.

Puedes usar un origen como `https://api.openai.com` o una URL base de SDK terminada en `/v1`. Por ejemplo, con `https://gateway.example/openai/v1`, la ruta `/v1/models` se reenvía a `/openai/v1/models`. La misma regla se aplica a WebSocket.

Las solicitudes HTTP y los enlaces WebSocket utilizan las variables `HTTP_PROXY`, `HTTPS_PROXY` y `NO_PROXY` del proceso.

El proxy reenvía las credenciales Bearer estándar al proveedor configurado. Los proveedores que exigen TLS mutuo (mTLS) requieren un certificado de cliente que el proxy actualmente no permite configurar.

## Ejecución Local

```bash
cp -n .env.example .env
set -a
. ./.env
set +a
cargo run
```

Prueba el health check:

```bash
curl http://127.0.0.1:3000/__healthz
```

Llama a la API de OpenAI a través del proxy:

```bash
curl http://127.0.0.1:3000/v1/models \
  -H "Authorization: Bearer $OPENAI_API_KEY"
```

Con protección del lado del proxy habilitada:

```bash
PROXY_TOKEN=proxy-secret cargo run

curl http://127.0.0.1:3000/v1/models \
  -H "x-proxy-token: proxy-secret" \
  -H "Authorization: Bearer $OPENAI_API_KEY"
```

## Uso con SDKs de OpenAI

Apunta el `base_url` de tu SDK, o su opción equivalente, a este proxy.

Ejemplo:

```text
http://127.0.0.1:3000/v1
```

Los clientes deben seguir enviando su propia clave de API de OpenAI:

```text
Authorization: Bearer <your OpenAI API key>
```

Si `PROXY_TOKEN` está configurado, los clientes también necesitan:

```text
x-proxy-token: <proxy token>
```

## Generación de imágenes y transcripción de audio

Genera un PNG con GPT-Image-2.6 Flare. La API devuelve la imagen codificada en base64 dentro de la respuesta JSON. El ejemplo usa Python 3 para guardarla.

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

Sustituye `recording.wav` por tu archivo de audio. Si el proxy requiere un token, añade la cabecera `x-proxy-token` a ambos ejemplos.

```bash
curl --fail-with-body -sS http://127.0.0.1:3000/v1/audio/transcriptions \
  -H "Authorization: Bearer $OPENAI_API_KEY" \
  -F model=gpt-transcribe -F file=@recording.wav
```

### Límites de carga de imágenes

El proxy transmite el cuerpo de las solicitudes HTTP a medida que lo recibe, sin imponer un límite propio al tamaño total. El tamaño que se puede enviar también depende de los límites de la puerta de enlace y de la API de destino.

| Método de envío | Límites de tamaño y cantidad |
| --- | --- |
| Edición de imágenes por multipart | `/v1/images/edits` admite hasta 16 imágenes PNG, JPEG o WebP. La referencia oficial de multipart indica menos de 50 MB por imagen para los modelos GPT Image que enumera, hasta la versión 2.5. Hay ejemplos de carga para la versión 2.6, aunque no se especifica un límite de bytes por archivo propio de esa versión. [Referencia de multipart](https://developers.openai.com/api/reference/python/resources/images/methods/edit) · [API de edición](https://developers.openai.com/api/reference/resources/images/methods/edit) |
| Edición de imágenes por JSON | `image_url` admite hasta 20.971.520 caracteres. En una URL de datos en Base64 también cuenta el prefijo, por lo que la imagen original debe ocupar algo menos de 15 MiB. Para imágenes más grandes, usa multipart o indica el `file_id` de una imagen ya cargada. [API de edición](https://developers.openai.com/api/reference/resources/images/methods/edit) |
| Entrada visual en Responses por HTTP | Hasta 512 MB en total y 1.500 imágenes por solicitud. También se aplican los límites de procesamiento de imágenes y de contexto del modelo. [Requisitos de entrada visual](https://developers.openai.com/api/docs/guides/images-vision#image-input-requirements) |
| Mensaje WebSocket | El proxy admite hasta 64 MiB por trama y 64 MiB por mensaje reconstruido, en ambos sentidos. Una imagen de 48 MiB ya ocupa 64 MiB en Base64 y supera el límite al añadir el JSON. Dividirla en varias tramas mantiene el mismo límite por mensaje. |

## Ejemplos WebSocket

Si el proxy requiere un token, añade `-H "x-proxy-token: $PROXY_TOKEN"` a cada comando. La API WebSocket nativa del navegador no permite añadir esta cabecera. Inicia las conexiones protegidas por token desde el servidor de la aplicación.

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

## Despliegue con Docker

Construir:

```bash
docker build -t openai-base-proxy .
```

Ejecutar:

```bash
docker run --rm -p 3000:3000 \
  -e BIND_ADDR=0.0.0.0:3000 \
  -e PROXY_TOKEN=proxy-secret \
  openai-base-proxy
```

## Despliegue con Systemd

Unit de ejemplo:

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

Para despliegues públicos, coloca el servicio detrás de un proxy inverso TLS como Nginx, Caddy, Envoy o un balanceador de carga cloud.

## Carga de archivos grandes con Nginx

El valor predeterminado de `client_max_body_size` en Nginx es `1m`. Si el cuerpo de la solicitud supera el límite, Nginx devuelve HTTP 413. El valor `128m` del ejemplo se aplica al cuerpo completo, incluidas todas las imágenes, los campos del formulario y los delimitadores multipart. Es inferior a los 512 MB que admite Responses para entrada visual. Ajústalo al tamaño de las solicitudes que quieras permitir. [Límite del cuerpo en Nginx](https://nginx.org/en/docs/http/ngx_http_core_module.html#client_max_body_size)

Añade este `map` al bloque `http`.

```nginx
map $http_upgrade $connection_upgrade {
    default upgrade;
    ''      close;
}
```

Integra la siguiente configuración en la ubicación `/v1/` del bloque `server` que ya atiende las conexiones TLS.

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

La dirección de `proxy_pass` se escribe sin barra final para conservar `/v1/` en la ruta de destino. HTTP/1.1 y `proxy_request_buffering off` permiten reenviar la carga a medida que llega. Con `proxy_buffering off`, Nginx entrega los eventos SSE al cliente conforme los recibe. Valida la configuración con `nginx -t` y, si la comprobación termina correctamente, aplícala con `nginx -s reload`. [Búfer de solicitudes](https://nginx.org/en/docs/http/ngx_http_proxy_module.html#proxy_request_buffering) · [Búfer de respuestas](https://nginx.org/en/docs/http/ngx_http_proxy_module.html#proxy_buffering)

## Notas de Producción

- Configura `PROXY_TOKEN` al exponer el proxy fuera de localhost o de una red privada confiable.
- Termina TLS en un proxy inverso o balanceador de carga.
- Redacta `Authorization`, `x-proxy-token` y `Sec-WebSocket-Protocol` en los logs. Los ejemplos Realtime WebSocket de navegador pueden transportar API keys en valores de subprotocolo.
- Añade rate limits y límites de conexión a nivel de infraestructura para despliegues públicos.
- Mantén el proxy cerca de tus clientes o servidores para reducir la latencia.
- Evita registrar cuerpos de solicitud/respuesta. Los cuerpos de la API de OpenAI pueden contener datos de usuario, archivos, audio o secretos.

## Verificación

Ejecuta:

```bash
cargo fmt --check
cargo test
cargo clippy --all-targets --all-features -- -D warnings
cargo build --release
```

Las pruebas de integración cubren:

- Reenvío de HTTP method/path/query/header/body.
- Streaming de respuestas SSE.
- Preservación de multipart upload boundary y campos repetidos.
- Streaming del cuerpo de solicitud sin almacenamiento completo.
- Comportamiento de descarga de archivos binarios y de estilo range.
- Cumplimiento del token del lado del proxy.
- Reenvío Realtime WebSocket.
- Reenvío Realtime translation WebSocket.
- Responses WebSocket mode.
- Reenvío de subprotocolos WebSocket estilo navegador.
- Transparencia de errores de handshake WebSocket upstream.
- Reenvío HTTP de WebRTC SDP.
- Endpoints Scalar docs y OpenAPI JSON.

## Decisiones de Diseño

### ¿Por Qué No Validar Schemas de Solicitudes OpenAI?

La validación haría que el proxy fuese menos compatible con nuevos campos de OpenAI y parámetros específicos de modelos. La API upstream debe seguir siendo la fuente de verdad.

### ¿Por Qué Eliminar `Content-Length`?

El proxy transmite cuerpos de solicitud y respuesta como streams. Eliminar `Content-Length` permite que la pila HTTP elija un framing de transferencia seguro después de filtrar hop-by-hop headers.

### ¿Por Qué No Proxificar Medios WebRTC?

Los medios WebRTC no son tráfico HTTP o WebSocket ordinario. Retransmitir medios requeriría manejar TURN/SFU/ICE/DTLS/SRTP o actuar como un peer WebRTC, lo cual queda fuera del alcance de este proxy.

### ¿Por Qué Servir un Documento OpenAPI Simplificado?

El documento OpenAPI describe el proxy, no el schema completo de la API de OpenAI. El objetivo es aclarar el comportamiento operativo sin congelar los campos de solicitud del upstream.
