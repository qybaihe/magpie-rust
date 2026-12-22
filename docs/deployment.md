# Deployment

## Install from source

With stable Rust and Cargo, run from a checkout.

```sh
cargo build --release --locked
./target/release/kestrel --version
./target/release/kestrel serve --help
```

On Windows, the executable is `target\release\kestrel.exe`.

## Install a GitHub Release

Once a version is available under [GitHub Releases](https://github.com/wnzai/magpie-rust/releases),
run `curl -fsSL https://raw.githubusercontent.com/wnzai/magpie-rust/main/scripts/install.sh | sh`
(or `sh scripts/install.sh` from a checkout) on Linux x86_64 or macOS arm64.
Pass a release tag to select a version, or let the script use the latest
published version. It checks the downloaded archive against its matching
`.sha256` file before installing to `~/.local/bin/kestrel`. Set
`KESTREL_INSTALL_DIR` to change the destination. The checksum and archive
both come from the same GitHub Release over HTTPS.

On Windows x86_64, download the versioned ZIP and its `.sha256` file from the
same release. In PowerShell, run `Get-FileHash -Algorithm SHA256 .\<archive>.zip`
with the downloaded filename. Compare its hash with the first field in the
checksum file before extracting with `Expand-Archive` and running
`.\kestrel.exe --version` from the extraction directory.

## Run locally

This example assumes a mock upstream listening on port 8080.

```sh
kestrel init --upstream http://127.0.0.1:8080
kestrel serve
curl --fail http://127.0.0.1:8787/healthz
```

Point the client at `http://127.0.0.1:8787`. For proxy requests the client
supplies any authorization required by the configured upstream.
`GET /healthz` returns HTTP 200 with `ok` when the gateway responds. It
doesn't confirm upstream reachability or authorization.

## Run in a container

Set `KESTREL_UPSTREAM` to an HTTP(S) URL reachable from inside the container.
This example uses a reserved placeholder that you must replace. The health
check still works with the placeholder because it runs locally.

```sh
KESTREL_UPSTREAM=http://upstream.example.invalid:8080 docker compose up --build
curl --fail http://127.0.0.1:8787/healthz
```

Compose publishes the gateway on host loopback only. The process listens on
all interfaces inside its container, so peers on the same container network
can reach it. Kestrel has no built-in client authentication or listener TLS.
If exposing it beyond localhost, put authentication and TLS in front of it
and restrict direct access to the container port.

## Build and publish release artifacts

`Release` workflow dispatch builds artifacts without publishing. Pushing a
stable `vMAJOR.MINOR.PATCH` tag that matches `Cargo.toml` runs the release
matrix. Each job runs mock tests, checks the release CLI, and uploads a
versioned archive and its checksum. The publishing job waits for all three
targets and verifies the checksums before creating the GitHub Release.
Workflow artifacts and a passing CI run are both separate from publication.

## Host the static site

Publish the contents of `site/` as the hosting root or a subdirectory.
`index.html` is self-contained (inline CSS and SVG) and needs no build step or runtime. The `Pages` workflow deploys `site/` plus `assets/social-preview.png` when GitHub Pages is set to use GitHub Actions. To preview
locally, run `python3 -m http.server --bind 127.0.0.1 --directory site 8000`.
