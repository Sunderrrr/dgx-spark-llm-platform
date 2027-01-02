# Releases and published images

Versioning, the Docker Hub publication workflow, and how to consume a release.
For installing a release on a host, see [deployment](deployment.md); for
upgrading and rolling back, [upgrade](upgrade.md).

## Versioning

The platform version is the one in `dgx-portal-frontend/package.json`. A release
is a `vX.Y.Z` tag whose version matches that file, the `package-lock.json` root
entry and the newest `CHANGELOG.md` section. `scripts/release.sh` is the single
path: it checks or creates the commit and the annotated tag, and the Release
workflow publishes the GitHub Release from the same notes.

```bash
./scripts/release.sh --check v1.0.0     # what CI and the publish workflow run
./scripts/release.sh --notes v1.0.0     # release body extracted from CHANGELOG.md
```

A release must be merged to `master` before tagging. The tag is the only thing
that publishes: nothing is pushed by a pull request.

## Images

| Image | Contents | Platforms | Published |
|---|---|---|---|
| `dgx-portal-rs` | Rust portal backend (`Dockerfile.portal-rs`) | `linux/arm64` (Docker Hub), `linux/amd64` built in CI | yes, Docker Hub |
| `dgx-portal-frontend` | Next.js portal UI (`dgx-portal-frontend/Dockerfile`) | `linux/arm64` (Docker Hub), `linux/amd64` built in CI | yes, Docker Hub |
| `dgx-d1-decisions` | decisions service (`decisions-d1/Dockerfile`) | `linux/arm64` | no (local build) |
| `dgx-asr`, `dgx-voice-*`, `dgx-image-gen` | on-demand GPU sidecars | `linux/arm64` | no (local build) |

`images.yaml` is the canonical catalogue (image, Dockerfile/context, platforms,
service/container, lifecycle, publish flag). The full stack stays arm64/CUDA
only (SearXNG/crawl4ai are pinned to arm64 manifests, the sidecars are GB10
images); only the two portal images are built for amd64, for development and CI.

The **exact Docker Hub namespace of a release is stated in that release's GitHub
notes**. The repository is deployer-neutral and does not hard-code an account.
The expected reference shape is:

```
docker.io/<dockerhub-account>/dgx-portal-rs:vX.Y.Z
docker.io/<dockerhub-account>/dgx-portal-frontend:vX.Y.Z
```

## Automated publication (GitHub Actions)

`.github/workflows/publish-images.yml` runs on a `v*` tag (or manually with a
tag input):

1. checks out the tag and runs `scripts/release.sh --check "$TAG"`;
2. builds each portal image natively on `ubuntu-24.04-arm` (GitHub's free arm64
   runner for public repositories), with `--sbom=true --provenance=mode=max` and
   an Actions layer cache;
3. pushes `vX.Y.Z`, `X.Y.Z` and `sha-<short>` per image, plus `latest` only
   when the published tag is the newest release tag (an older re-run leaves
   `latest` alone);
4. writes the tags/revision/attestations to the job summary.

`latest` is a convenience only: pin `vX.Y.Z` (or a digest) in production.

### Required repository secrets

| Secret | Value |
|---|---|
| `DOCKERHUB_USERNAME` | Docker Hub account that owns the namespace |
| `DOCKERHUB_TOKEN` | Docker Hub **access token** with read/write scope (not the account password) |

Create the token at Docker Hub → Account settings → Security → New access token,
then add both secrets in GitHub → Settings → Secrets and variables → Actions.
A tag can be created before the secrets exist: the workflow verifies the release
and skips publication with a notice instead of failing. Add the secrets and
re-run the workflow (or publish manually once).

Only tags from the repository are published; pull-request workflows never
receive the secrets.

### Manual publication (fallback)

The build host can publish the same arm64 images from a clean tag checkout with
its own `docker login` (no secret is copied into the repository):

```bash
git checkout v1.0.0
echo "<read/write token>" | docker login -u <dockerhub-account> --password-stdin
# The default builder cannot export SBOM/provenance attestations: use the same
# docker-container builder as the workflow (reuse it when it already exists).
docker buildx inspect publish >/dev/null 2>&1 || \
  docker buildx create --name publish --driver docker-container
docker buildx use publish
docker buildx inspect --bootstrap >/dev/null
SHORT=$(git rev-parse --short=7 HEAD)
# :latest moves only when this is the newest release tag, as in the workflow.
newest=$(git ls-remote --tags --refs origin 'refs/tags/v*' 2>/dev/null \
  | sed 's#.*refs/tags/##' \
  | grep -E '^v[0-9]+\.[0-9]+\.[0-9]+$' | sort -V | tail -n 1)
tags=(v1.0.0 1.0.0 "sha-$SHORT")
if [ "$newest" = "v1.0.0" ]; then tags+=(latest); fi
for spec in \
  "dgx-portal-rs|.|Dockerfile.portal-rs|" \
  "dgx-portal-frontend|dgx-portal-frontend|dgx-portal-frontend/Dockerfile|BACKEND_URL=http://portal-rs:5100"; do
  IFS='|' read -r image context file build_arg <<< "$spec"
  args=(--platform linux/arm64 -f "$file" --sbom=true --provenance=mode=max)
  for t in "${tags[@]}"; do
    args+=(-t "docker.io/<dockerhub-account>/${image}:${t}")
  done
  [ -n "$build_arg" ] && args+=(--build-arg "$build_arg")
  docker buildx build "${args[@]}" --push "$context"
done
```

Verify on a clean machine: `docker buildx imagetools inspect` shows the arm64
manifest with SBOM/provenance attestations, and `docker pull` succeeds for both
images. Do not push site-specific data: images contain code, never `.env`,
`runtime/`, `secrets/` or host paths.

## Consuming published images

```bash
export DGX_IMAGE_NAMESPACE=<dockerhub-account>
export DGX_IMAGE_TAG=v1.0.0
docker compose -f compose.yaml -f compose.release.yaml pull --ignore-buildable
docker compose -f compose.yaml -f compose.release.yaml up -d --wait
```

For the portal + API only:

```bash
docker compose -f compose.minimal.yaml -f compose.release.yaml pull --ignore-buildable
docker compose -f compose.minimal.yaml -f compose.release.yaml up -d --wait
```

`compose.release.yaml` removes `build:` for the two portal services and pins
their published references. The full stack still needs `dgx-d1-decisions`
locally (`docker compose build d1-decisions`) until that image is published:
`pull --ignore-buildable` skips services that Compose can build locally, so the
pull does not fail on that unpublished image — the minimal stack has no local
first-party build at all. Keep `-f compose.release.yaml` on every `up` command
as well: without it Compose falls back to the local `build:` sections. The
host-managed GPU runtime (`vllm-runner`, chat engine, ComfyUI, on-demand media
sidecars) is unchanged.

Pin a release by tag or digest in production; `latest` is for a quick trial. The
`sha-<short>` tag identifies the exact commit.

## What is not published (yet)

- GPU sidecars and `dgx-d1-decisions` (multi-GB arm64/CUDA images; slimming and
  GPU validation are tracked separately).
- Upstream images (`postgres`, `litellm`, `searxng`, `crawl4ai`, OCR vLLM): the
  Compose files keep their upstream digests; they are never re-hosted.
- Traefik or its dynamic configuration (operator-owned).

A registry mirror or GitHub Container Registry mirror can be added later without
changing the image names; the workflow publishes to Docker Hub first.
