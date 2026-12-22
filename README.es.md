<div align="center">

<img src="assets/logo-mark.svg" width="96" alt="Magpie-Rust" />

# Magpie-Rust

### One Binary → Two Protocols → Zero Runaway Bills.

**Deja de permitir que un bucle de Claude Code, Codex u OpenCode queme tu factura de API.**<br/>
Tomamos Magpie, le quitamos todo lo sobrante y lo forjamos en Rust puro: un único binario de 3.90 MiB que bloquea bucles en local en microsegundos, traduce OpenAI ↔ Anthropic en ambos sentidos, conecta y restaura tus clientes con un comando y se detiene en seco cuando tocas el móvil.

[![GitHub Stars](https://img.shields.io/github/stars/wnzai/magpie-rust?style=for-the-badge&logo=github&color=E23D2B&labelColor=14110E)](https://github.com/wnzai/magpie-rust/stargazers) [![Release](https://img.shields.io/github/v/release/wnzai/magpie-rust?style=for-the-badge&color=F4EFE6&labelColor=14110E)](https://github.com/wnzai/magpie-rust/releases/tag/v0.6.0) [![CI](https://img.shields.io/github/actions/workflow/status/wnzai/magpie-rust/ci.yml?branch=main&style=for-the-badge&label=CI&labelColor=14110E)](https://github.com/wnzai/magpie-rust/actions/workflows/ci.yml) [![Pure Rust](https://img.shields.io/badge/pure-Rust-E23D2B?style=for-the-badge&logo=rust&labelColor=14110E)](Cargo.toml) [![License MIT](https://img.shields.io/badge/license-MIT-F4EFE6?style=for-the-badge&labelColor=14110E)](LICENSE)

**[🌐 Web](https://wnzai.github.io/magpie-rust/?lang=es)** · **[🕹️ Consola en vivo](https://wnzai.github.io/magpie-rust/?lang=es#live-demo)** · **[⬇️ macOS](https://github.com/wnzai/magpie-rust/releases/download/v0.6.0/kestrel-desktop-macos-arm64.dmg)** · **[⬇️ Windows](https://github.com/wnzai/magpie-rust/releases/download/v0.6.0/kestrel-desktop-windows-x64.msi)** · **[⬇️ Linux](https://github.com/wnzai/magpie-rust/releases/download/v0.6.0/kestrel-desktop-linux-x64.AppImage)** · **[⬇️ Android](https://github.com/wnzai/magpie-rust/releases/download/v0.6.0/kestrel-android-v0.6.0-vc9-release.apk)** · [Notas de la versión](docs/releases/v0.6.0.md)

[English](README.md) · [简体中文](README.zh-CN.md) · [繁體中文](README.zh-TW.md) · [日本語](README.ja.md) · [한국어](README.ko.md) · **Español** · [Deutsch](README.de.md) · [Français](README.fr.md)

```sh
curl -fsSL https://raw.githubusercontent.com/wnzai/magpie-rust/v0.6.0/scripts/install.sh | sh -s -- v0.6.0
```

<table><tr>
<td width="78%"><picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/app-dashboard-dark.png" />
  <img src="docs/screenshots/app-dashboard-light.png" alt="Magpie-Rust Desktop v0.6.0, interfaz real renderizada con datos de estado simulados (no es una ejecución de pago): conexión reversible de clientes, historial de conmutación, presupuestos por tarea y solicitudes bloqueadas en local." width="100%" />
</picture></td>
<td width="22%"><picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/phone-dark.png" />
  <img src="docs/screenshots/phone-light.png" alt="Phone breaker: pause new requests from your phone (mock.local)" width="100%" />
</picture></td>
</tr></table>

<sub>Magpie-Rust Desktop v0.6.0, interfaz real renderizada con datos de estado simulados (no es una ejecución de pago): conexión reversible de clientes, historial de conmutación, presupuestos por tarea y solicitudes bloqueadas en local.</sub>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/showcase-dark.svg" />
  <img src="assets/showcase-light.svg" alt="Arquitectura: agentes → Magpie-Rust en 127.0.0.1:8787 → upstream, con el corte móvil al lado." width="960" />
</picture>

</div>

### Por qué se nota la diferencia

| 😵 Llamadas directas / proxies pesados | 🛡️ Protección en un clic | 🦀 Un binario en Rust puro |
| :--- | :--- | :--- |
| Un agente en bucle factura hasta que alguien lo nota | **Presupuestos de solicitudes y bytes por tarea, bloqueo de bucles por ventana de duplicados (`HTTP 400`) antes del upstream** | Binario de `3.90 MiB` · `3.8 MiB` de RAM en reposo · JSON `+61 µs` / SSE `+91 µs` p50 |
| Cada cliente atado a su API nativa | **Puentes OpenAI ↔ Anthropic (`/bridge/v1/*`), cierre seguro, claves aisladas, conmutación `503` protegida por idempotencia** | Reenvía los ID de modelo y `/v1/models` sin cambios: no hay catálogo que se desfase |
| Tres configuraciones a mano; pilas pesadas que mantener | **`kestrel connect` conecta Claude Code, Codex y OpenCode; bandeja + corte móvil pausan solicitudes nuevas (`HTTP 503`)** | Copias `.kestrel.bak` sin pérdidas, `kestrel disconnect` byte a byte, cero telemetría |

### Instala en una línea

```sh
curl -fsSL https://raw.githubusercontent.com/wnzai/magpie-rust/v0.6.0/scripts/install.sh | sh -s -- v0.6.0
kestrel init --upstream https://api.anthropic.com && kestrel up
kestrel connect all && kestrel doctor      # undo: kestrel disconnect all && kestrel down
```

macOS arm64 / Linux x86_64. El script verifica el `.sha256` antes de instalar en `~/.local/bin`. En Windows, descarga el `.zip` de Releases.

### 🤖 O deja que tu agente lo haga

> Instala Magpie-Rust desde github.com/wnzai/magpie-rust, verifica el checksum de la versión, pregúntame mi upstream y mi cliente, ejecuta `kestrel init` y `kestrel up`, conecta el cliente cerrado y luego comprueba `/healthz` y `kestrel doctor` sin hacer ninguna solicitud de pago.

### Descargas (v0.6.0)

| macOS | Windows | Linux | Corte en Android |
| :---: | :---: | :---: | :---: |
| [`.dmg` arm64](https://github.com/wnzai/magpie-rust/releases/download/v0.6.0/kestrel-desktop-macos-arm64.dmg) | [`.msi`](https://github.com/wnzai/magpie-rust/releases/download/v0.6.0/kestrel-desktop-windows-x64.msi) · [`.exe`](https://github.com/wnzai/magpie-rust/releases/download/v0.6.0/kestrel-desktop-windows-x64.exe) | [`.AppImage`](https://github.com/wnzai/magpie-rust/releases/download/v0.6.0/kestrel-desktop-linux-x64.AppImage) · [`.deb`](https://github.com/wnzai/magpie-rust/releases/download/v0.6.0/kestrel-desktop-linux-x64.deb) | [`.apk`](https://github.com/wnzai/magpie-rust/releases/download/v0.6.0/kestrel-android-v0.6.0-vc9-release.apk) |
| [CLI `.tar.gz`](https://github.com/wnzai/magpie-rust/releases/download/v0.6.0/macos-arm64.tar.gz) | [CLI `.zip`](https://github.com/wnzai/magpie-rust/releases/download/v0.6.0/windows-x86_64.zip) | [CLI `.tar.gz`](https://github.com/wnzai/magpie-rust/releases/download/v0.6.0/linux-x86_64.tar.gz) | [`SHA256SUMS.txt`](https://github.com/wnzai/magpie-rust/releases/download/v0.6.0/SHA256SUMS.txt) |

> [!NOTE]
> **Letra pequeña honesta:** la consola de la web y las capturas usan datos simulados y nunca tocan tu equipo. Las cifras de sobrecarga son la referencia local simulada de v0.5.0. El binario CLI, el directorio de configuración y el sufijo de copia mantienen el nombre `kestrel` por compatibilidad.

## Por qué un alcance menor que [Magpie](https://github.com/yetone/magpie)

Magpie-Rust transmite sin cambios los nombres de modelos y /v1/models. Prescinde de un catálogo que pueda quedar desfasado, mercado de complementos, MCP Hub y clasificación automática. Basta una API salvo que prefieras separar protocolos.

La aplicación y la CLI comparten la configuración. Cierra los clientes antes de conectar. Se crean una copia .kestrel.bak y una marca .kestrel.json por archivo. Al desconectar se restaura el original exacto o se elimina el archivo nuevo. Integra a mano los cambios posteriores. doctor comprueba el puerto, la latencia TCP y los clientes. Usa --home DIR para aislar la prueba.

```sh
kestrel init --upstream http://127.0.0.1:8080
kestrel connect all
kestrel doctor
kestrel serve --anthropic-upstream http://127.0.0.1:8081 --openai-upstream http://127.0.0.1:8082 --fallback http://127.0.0.1:8083,http://127.0.0.1:8084
```

`kestrel connect <claude|codex|opencode|all>` · `kestrel disconnect <claude|codex|opencode|all>` · `kestrel doctor --home DIR`

| CLI | Variable de entorno | API |
| --- | --- | --- |
| `--anthropic-upstream` | `KESTREL_ANTHROPIC_UPSTREAM` | /v1/messages |
| `--openai-upstream` | `KESTREL_OPENAI_UPSTREAM` | /v1/responses · /v1/responses/* · /v1/chat/completions · /v1/models |
| `--fallback` | `KESTREL_FALLBACK_UPSTREAMS` | URL,URL |
| `--anthropic-api-key` | `KESTREL_ANTHROPIC_API_KEY` | Clave independiente solo para Anthropic (CLI/entorno, nunca en `kestrel.env`) |
| `--openai-api-key` | `KESTREL_OPENAI_API_KEY` | Clave independiente solo para OpenAI (CLI/entorno, nunca en `kestrel.env`) |
| `--shared-idempotency` | `KESTREL_SHARED_IDEMPOTENCY` | Permite conmutación de POST con `Idempotency-Key` no vacío |

Solo se cambia en orden por fallo de conexión, tiempo agotado, HTTP 429/5xx o cuota agotada explícita (402/422). Nunca tras iniciar el flujo ni con un HTTP 200 vacío. Un servidor puede haber procesado la solicitud aunque expire el plazo. **Usa solo destinos de confianza. Cada servidor al que se intenta conectar recibe el cuerpo original y Authorization o x-api-key. Sin telemetría.** Tras enviar un POST se requiere --shared-idempotency y deduplicación por Idempotency-Key entre destinos de confianza.

`GET /kestrel/status` → `upstreams`, `current_upstream`, `failover_count`, `failovers` · [CLI / Desktop](docs/architecture.md) · [Notas de versión v0.6.0](docs/releases/v0.6.0.md) (puentes bidireccionales Chat ↔ Messages y Responses sin estado, verificación SSE, conmutación 503 segura y APK Android firmado)


- **Límites de uso** — Limita los bytes del cuerpo por solicitud y el total de bytes y solicitudes por X-Kestrel-Task-Id. La respuesta HTTP 400 indica en error.message qué opción ajustar e incluye reason, estimate y limit.
- **Bloqueo de duplicados** — Si se supera el límite del intervalo, se bloquean antes del envío las solicitudes con el mismo método, ruta, consulta, credenciales, tarea y cuerpo (duplicate_request).
- **JSON / SSE** — JSON y SSE conservan el orden de los bytes. Si tool_calls termina sin datos incrementales de herramientas o se corta la conexión, el flujo termina con un error. No se reintenta un flujo iniciado.

> Los límites cuentan solicitudes y bytes del cuerpo. Los bytes de salida y los tokens declarados solo sirven para estadísticas. Las estimaciones no indican importes facturados ni ahorros. La memoria se borra al reiniciar. Máximo de 4096 tareas y 4096 resúmenes activos. Sin autenticación integrada ni balanceo.



<a id="start"></a>

## Inicio rápido

### 1. Instalar

Linux x86_64 · macOS arm64 — El instalador verifica la última versión con .sha256 y la instala en ~/.local/bin.

```sh
curl -fsSL https://raw.githubusercontent.com/wnzai/magpie-rust/main/scripts/install.sh | sh
kestrel --version
```

Si hace falta, añade `~/.local/bin` con el `export PATH=...` indicado. Para fijar la versión usa `... | sh -s -- v0.6.0`

Windows x86_64 — Descarga el ZIP y .sha256 y verifica con Get-FileHash. [Despliegue](docs/deployment.md#install-a-github-release)

Compilar con Rust estable y Cargo — `cargo install --locked --git https://github.com/wnzai/magpie-rust`

### 2. Configurar e iniciar

```sh
kestrel init --upstream https://api.anthropic.com   # or https://api.openai.com, or http://127.0.0.1:8080
kestrel serve
```

`kestrel init` escribe `~/.config/kestrel/kestrel.env`, el perfil de Codex y la configuración de OpenCode en el mismo directorio e indica los pasos siguientes. Omite `/v1` en la URL base porque los clientes ya envían `/v1/...`. `kestrel serve` registra una línea JSON en stderr por solicitud.

`http://127.0.0.1:8787` · `curl http://127.0.0.1:8787/healthz` — GET /healthz devuelve 200 ok si la pasarela funciona. No comprueba el servidor de destino ni las credenciales.

Magpie-Rust transmite sin cambios los nombres de modelos y /v1/models. Prescinde de un catálogo que pueda quedar desfasado, mercado de complementos, MCP Hub y clasificación automática. Basta una API salvo que prefieras separar protocolos.



### 3. Conectar clientes

Usa solo destinos de confianza. Cada servidor al que se intenta conectar recibe el cuerpo original y Authorization o x-api-key. Sin telemetría.

**Claude Code** (Anthropic Messages API, `x-api-key`)

```sh
export ANTHROPIC_BASE_URL=http://127.0.0.1:8787
export ANTHROPIC_API_KEY=sk-ant-...        # sent as x-api-key
claude
```

**Codex** (OpenAI Responses API, `Authorization: Bearer`)

Copia el perfil generado en el directorio de configuración de Codex.

```sh
cp ~/.config/kestrel/codex.config.toml "${CODEX_HOME:-$HOME/.codex}/kestrel.config.toml"
export OPENAI_API_KEY=sk-...
codex --profile kestrel
```

`codex.config.toml`

```toml
model = "gpt-5.5"
model_provider = "kestrel"

[model_providers.kestrel]
name = "Magpie-Rust"
base_url = "http://127.0.0.1:8787/v1"
env_key = "OPENAI_API_KEY"
wire_api = "responses"
```

**OpenCode** (OpenAI Chat Completions, `Authorization: Bearer`)

```sh
export OPENAI_API_KEY=sk-...
OPENCODE_CONFIG=~/.config/kestrel/opencode.json opencode
```

También puedes integrar `provider.kestrel` en el archivo `opencode.json` del proyecto.

```json
{
  "$schema": "https://opencode.ai/config.json",
  "provider": {
    "kestrel": {
      "npm": "@ai-sdk/openai-compatible",
      "name": "Magpie-Rust",
      "options": { "baseURL": "http://127.0.0.1:8787/v1", "apiKey": "{env:OPENAI_API_KEY}" },
      "models": { "gpt-5.5": { "name": "gpt-5.5" } }
    }
  },
  "model": "kestrel/gpt-5.5"
}
```

Con `kestrel init --model <name>` elige un modelo disponible en el destino para Codex y OpenCode. Se verificó un turno en streaming con llamada a herramienta por cliente contra un servidor simulado local.

2026-12-22 · Claude Code 2.1.332 · codex-cli 0.179.0 · opencode 1.19.6 · [`tests/clients.rs`](tests/clients.rs)

### Límites por tarea

`X-Kestrel-Task-Id` · 1–64 · `A-Za-z0-9._-` — El ID y las credenciales aíslan cada tarea. Sin ID siguen vigentes el límite individual y el bloqueo de duplicados. Envía la cabecera una sola vez.

| CLI | X-Kestrel-Task-Id |
| --- | --- |
| Claude Code | `export ANTHROPIC_CUSTOM_HEADERS='X-Kestrel-Task-Id: refactor-42'` |
| Codex | `[model_providers.kestrel]`: `http_headers = { "X-Kestrel-Task-Id" = "refactor-42" }` |
| OpenCode | `provider.kestrel.options`: `"headers": { "X-Kestrel-Task-Id": "refactor-42" }` |

### Docker

Compose solo publica en la interfaz local del host (127.0.0.1:8787). Elige un destino accesible desde el contenedor. Añade autenticación y TLS antes de exponer la pasarela al exterior.

```sh
git clone https://github.com/wnzai/magpie-rust.git && cd kestrel
KESTREL_UPSTREAM=https://api.anthropic.com docker compose up --build
curl --fail http://127.0.0.1:8787/healthz
```

[Despliegue](docs/deployment.md) · [Plataformas compatibles](docs/support-matrix.md) · [Arquitectura](docs/architecture.md)

<a id="desktop"></a>

## Magpie-Rust Desktop

[`app/`](app/) — La aplicación Tauri 2 inicia y detiene el mismo binario kestrel, configura como kestrel init, permite copiar comandos y ajustar límites e intervalos de detección. Cada segundo, el panel consulta GET /kestrel/status para mostrar cuotas, conectividad, latencia p50/p99 y solicitudes recientes. Las bloqueadas aparecen en rojo con el motivo. Sigue el tema del sistema y ofrece ocho idiomas en la barra superior.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/app-dashboard-dark.png" />
  <img src="docs/screenshots/app-dashboard-light.png" alt="Magpie-Rust Desktop · Panel" width="900" />
</picture>

[Magpie-Rust Desktop v0.6.0](https://github.com/wnzai/magpie-rust/releases/tag/v0.6.0) · macOS arm64 (`.dmg`) · Windows x64 (`.msi`, `.exe`) · Linux x64 (`.AppImage`, `.deb`)

Los instaladores no están firmados. macOS Gatekeeper y Windows SmartScreen pueden mostrar advertencias.

### Compilación local

```sh
cargo build --release --locked
mkdir -p app/src-tauri/binaries
cp target/release/kestrel "app/src-tauri/binaries/kestrel-$(rustc -vV | sed -n 's/host: //p')"
cd app && npm ci && npx tauri build
```

`npm test` (Vitest) · `npm run screenshots` — Prueban la interfaz sin abrir ventanas, con Chrome sin interfaz y datos simulados para las capturas. En `app/src-tauri`, `cargo test` comprueba inicialización, arranque, estado y parada del binario real.

### `GET /kestrel/status`

Tanto el cliente como `Host` deben ser de bucle local. En caso contrario devuelve `403` para evitar la revinculación DNS. Excluye claves, cuerpos, consultas y texto del modelo. Sondeo TCP cada 10 s, latencia solo de solicitudes reenviadas e historial de las últimas 200.

- `version`, `uptime_s`, `config` (`listen`, `upstream`, Límites de uso)
- `upstream` → `reachable`, `target`, `connect_ms`, `error`
- `latency` → `samples`, `p50_ms`, `p99_ms`
- `tasks` → ID → `requests`, `input_bytes` (`used` / `limit` / `remaining`), `output_bytes`, `model_tokens`
- `recent_requests` → `method`, `path`, `status`, `duration_ms`, `blocked`, `reason`, `task`

<a id="help"></a>

## Solución de problemas

Se usa 400 porque los clientes interpretan 429 como limitación de frecuencia y reintentan u ocultan el motivo. `x-should-retry: false` · HTTP 400 / 502

| stderr / HTTP | Causa y solución |
| --- | --- |
| `kestrel: no upstream configured. Run kestrel init --upstream <URL> ...` | Falta la configuración. `kestrel init --upstream <URL>` · `KESTREL_UPSTREAM` |
| `kestrel: 127.0.0.1:8787 is already in use, probably by another kestrel ...` | Puerto ocupado. Detén el otro proceso o cambia el puerto y la URL del cliente. `--listen 127.0.0.1:<port>` |
| `drop the trailing /v1: clients already send /v1/... paths` | Quita el sufijo `/v1`. `--upstream` |
| `upstream_unreachable` · stderr → `502 Magpie-Rust: could not connect to the upstream ...` | Inicia el servidor o corrige su URL. Para reintentar `--upstream` · `--retries 2 --max-attempts 3` |
| `400 Magpie-Rust: request body is N bytes, over the per-request limit of 1048576 ...` | Resume la conversación o eleva el límite (primer turno de Claude Code ≈ 90 KB). `--max-request-bytes` ≤ 64 MiB |
| `400 Magpie-Rust: this task already used its 32 requests ...` / `... over its limit of ...` | Cuota agotada. Usa un ID nuevo o aumenta los límites. `X-Kestrel-Task-Id` · `--max-task-requests` / `--max-task-input-bytes` |
| `400 Magpie-Rust: identical request #4 inside the duplicate window ...` | Cuatro envíos idénticos en 2 s. Revisa el bucle de reintentos, aumenta el límite o desactiva la detección. `--max-identical-requests` / `--duplicate-window-ms 0` |
| `400 Magpie-Rust: X-Kestrel-Task-Id must be sent once, as 1-64 characters ...` | Corrige el valor y evita repetir la cabecera. `X-Kestrel-Task-Id` · 1–64 · `A-Za-z0-9._-` |

<a id="performance"></a>

## Rendimiento

Apple M5 con respuesta simulada local inmediata. Se excluye el tiempo del modelo. El diagrama es ilustrativo. Mediana de tres ejecuciones en modo release, con acceso directo o mediante Magpie-Rust al simulador en el mismo proceso. Un bloque por evento SSE.

Apple M5 (10 núcleos) · macOS 26.5 · 4 KiB + `x-api-key` · 22 × Anthropic SSE

**v0.4.x · 2026-12-22** · [v0.6.0 ↗](docs/releases/v0.6.0.md#local-verification)

| API | p50 Directo | p50 Magpie-Rust | p99 Directo | p99 Magpie-Rust | Rendimiento (Directo) | Rendimiento (Magpie-Rust) |
| --- | --- | --- | --- | --- | --- | --- |
| JSON | 35 µs | 87 µs (+51 µs) | 67 µs | 108 µs (+41 µs) | 39,300 req/s | 15,300 req/s |
| SSE | 201 µs | 285 µs (+82 µs) | 258 µs | 329 µs (+69 µs) | 23,000 req/s | 7,400 req/s |

Con valores predeterminados, 200 solicitudes de calentamiento y 2000 secuenciales. Para el rendimiento, 32 conexiones simultáneas durante 5 s sin detección de duplicados porque el límite es de 4096 cuerpos distintos en 2 s (unos 2000/s). `--duplicate-window-ms 0` · `duplicate_tracker_capacity`

v0.4.x · JSON +51 µs p50 · SSE +82 µs p50 · 15.3k / 7.4k req/s · RSS 3.6 → 5.8 MiB

```sh
cargo build --release --locked
cargo run --release --locked --example overhead -- target/release/kestrel
```

## Ajustes

Prioridad de mayor a menor — CLI → `KESTREL_*` → `$KESTREL_CONFIG` (`~/.config/kestrel/kestrel.env`, `KEY=VALUE`) · `kestrel serve --help`

| Opción | Variable de entorno | Valor predeterminado |
| --- | --- | --- |
| `--listen` | `KESTREL_LISTEN` | `127.0.0.1:8787` |
| `--upstream` | `KESTREL_UPSTREAM` | obligatoria |
| `--max-request-bytes` | `KESTREL_MAX_REQUEST_BYTES` | 1,048,576 |
| `--max-task-requests` | `KESTREL_MAX_TASK_REQUESTS` | 32 |
| `--max-task-input-bytes` | `KESTREL_MAX_TASK_INPUT_BYTES` | 8,388,608 |
| `--duplicate-window-ms` | `KESTREL_DUPLICATE_WINDOW_MS` | 2,000 (0 desactiva) |
| `--max-identical-requests` | `KESTREL_MAX_IDENTICAL_REQUESTS` | 3 |
| `--max-attempts` | `KESTREL_MAX_ATTEMPTS` | 1 |
| `--retries` | `KESTREL_RETRIES` | 0 |

## Privacidad y límites

- Los registros JSON de stderr (request, response_usage) omiten consultas, cuerpos, instrucciones, texto del modelo, credenciales e identificadores originales de tarea.
- Solo se cambia en orden por fallo de conexión, tiempo agotado, HTTP 429/5xx o cuota agotada explícita (402/422). Nunca tras iniciar el flujo ni con un HTTP 200 vacío. Un servidor puede haber procesado la solicitud aunque expire el plazo. Tras enviar un POST se requiere --shared-idempotency y deduplicación por Idempotency-Key entre destinos de confianza.
- Se analiza hasta 1 MiB de JSON sin comprimir para medir el uso. Cada evento SSE admite hasta 1 MiB. El SSE comprimido devuelve unsupported_sse_encoding.
- HTTP → `x-kestrel-estimate-bytes`, `x-kestrel-limit-bytes` · `X-Kestrel-Task-Id` → `x-kestrel-task-requests`, `x-kestrel-task-input-bytes`
- HTTP 400 → `request_bytes_exceeded`, `task_requests_exceeded`, `task_input_bytes_exceeded`, `duplicate_request`, `duplicate_tracker_capacity`
- [简体中文](README.zh-CN.md)

## Pruebas

```sh
cargo test --offline --locked
```

Una vez instaladas las dependencias, las pruebas locales reproducen solicitudes reales sin modelo ni conexión a internet. [`tests/gateway.rs`](tests/gateway.rs) · [`tests/clients.rs`](tests/clients.rs)

## Sitio estático y regeneración de recursos

[`site/`](site/index.html) · [`languages.js`](site/languages.js) · [GitHub Pages](.github/workflows/pages.yml) · [`assets/`](assets) · [`social-preview.png`](assets/social-preview.png)

Sin fuentes externas, scripts de terceros ni rastreadores.

[Image 2.5](assets) · `icon.png` · `hero-light.webp` · `hero-dark.webp` · `social-preview.png` · `desktop-demo.gif`

- `python3 scripts/brand/hero.py`
- `sh scripts/brand/export.sh` (Chrome)
- `python3 -I scripts/brand/demo.py target/release/kestrel assets/demo.svg`

[MIT](LICENSE)
