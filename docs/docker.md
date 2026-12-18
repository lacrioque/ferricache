# FerriCache with Docker

The `markusfluer/ferricache` image supports `linux/amd64` and `linux/arm64`. It runs as an
unprivileged user, listens on container port `8080`, and starts with:

```sh
ferricache --config /etc/ferricache/ferricache.toml
```

The image contains the example `ferricache.toml` from this repository. Mount your own
configuration and content to use it in production.

## Run with Docker Compose

The commented [`compose.yaml`](../compose.yaml) in the repository root documents each setting.
From a checkout of this repository:

1. Create the content directory and add a file:

   ```sh
   mkdir -p public
   printf '<h1>Hello from FerriCache</h1>\n' > public/index.html
   ```

2. Review `ferricache.toml`. Its example folder uses `path = "./public"`, which resolves to
   `/data/public` in the container, and mounts that folder at `/assets`.

3. Pull and start the service:

   ```sh
   docker compose pull
   docker compose up -d
   ```

4. Verify the response and inspect the logs:

   ```sh
   curl http://localhost:8080/assets/index.html
   docker compose logs -f ferricache
   ```

Stop the service with `docker compose down`. To use a locally built image, uncomment `build: .`
in `compose.yaml` and run `docker compose up --build -d`.

The Compose example mounts the configuration and content read-only, makes the container root
filesystem read-only, and drops Linux capabilities. Ensure the host files are readable by the
container's unprivileged user.

## Run with Docker directly

From the repository root, with content in `./public`:

```sh
docker run --rm \
  --name ferricache \
  -p 8080:8080 \
  -v "$PWD/ferricache.toml:/etc/ferricache/ferricache.toml:ro" \
  -v "$PWD/public:/data/public:ro" \
  markusfluer/ferricache:latest
```

To serve a different host directory, change the source of the content volume and update the
corresponding `[[folders]]` `path` in the mounted configuration. Keep `server.host` set to
`0.0.0.0` so the server accepts connections through Docker's port forwarding.

## Build locally

```sh
docker build -t markusfluer/ferricache:local .
docker run --rm -p 8080:8080 \
  -v "$PWD/ferricache.toml:/etc/ferricache/ferricache.toml:ro" \
  -v "$PWD/public:/data/public:ro" \
  markusfluer/ferricache:local
```

## Publish from GitHub Actions

The [Docker workflow](../.github/workflows/docker.yml) publishes on version tags (`v*` or
`x.y.z`) and can also be started manually. Tagged runs push both the Git tag and `latest`;
manual runs update `latest`.

Configure these repository secrets under **Settings → Secrets and variables → Actions**:

| Secret | Value |
| --- | --- |
| `DOCKERHUB_USER` | Docker Hub username used to log in |
| `DOCKERHUB_TOKEN` | Docker Hub access token with push access to `markusfluer/ferricache` |

Use an access token rather than an account password. After pushing a tag such as `0.1.0`, the
resulting images are:

```text
markusfluer/ferricache:0.1.0
markusfluer/ferricache:latest
```

The workflow uses QEMU and Docker Buildx to build both architectures. GitHub must be able to
reach Docker Hub, and the token must have write permission on the repository.
