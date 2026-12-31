#!/usr/bin/env bash
# Checks the OCI image: its wye runs without a warning from the dynamic
# loader, and the gateway starts with an [auth] config, becomes healthy,
# answers /readyz, rejects an unauthenticated request before any upstream
# contact (no provider call is made), and follows a change to the config in
# the mounted folder, up to a certificate for HTTPS. Without a config it serves
# its own network alone, as in a pod.
#
#   scripts/image-smoke.sh                     builds wye:smoke from this checkout
#   WYE_IMAGE=<image> scripts/image-smoke.sh   checks that image, pulled if not
#                                              local, without building
#
# WYE_SMOKE_PORT overrides the host port (18080).
set -euo pipefail
cd "$(dirname "$0")/.."

image=${WYE_IMAGE:-}
port=${WYE_SMOKE_PORT:-18080}
# Under the checkout: Docker Desktop shares the home directory, not /var/folders.
mkdir -p target
work=$(mktemp -d "$PWD/target/image-smoke.XXXXXX")
name="wye-smoke-$$"
cleanup() { docker rm -f "$name" "$name-pod" >/dev/null 2>&1 || true; command rm -rf "$work"; }
trap cleanup EXIT

if [ -z "$image" ]; then
    image=wye:smoke
    docker build -t "$image" .
elif ! docker image inspect "$image" >/dev/null 2>&1; then
    docker pull "$image"
fi
docker image inspect "$image" --format 'image size: {{.Size}} bytes'

# A binary built against a newer glibc than the image's still starts when
# the newer symbols it uses are weak, but the loader warns on every run
# ("version `GLIBC_2.39' not found"); a release binary must not.
warnings=$(docker run --rm "$image" --version 2>&1 >/dev/null)
[ -z "$warnings" ] || { echo "wye --version wrote to stderr: $warnings"; exit 1; }

# The hash is of a token that nobody has.
mkdir -m 755 "$work/wye"
cat > "$work/wye/wye.toml" <<TOML
[server]
listen = "0.0.0.0:8080"

[[upstreams]]
provider = "anthropic"
provider_key = { env = "ANTHROPIC_API_KEY" }

[[auth.tokens]]
name = "smoke"
sha256 = "737ce7490c073a21cfaf7e2d43bbda5713e5d5de5e45aae527c3da8e9e8d5c31"
TOML

docker run -d --name "$name" -p "127.0.0.1:$port:8080" \
    -v "$work/wye:/etc/wye:ro" -e ANTHROPIC_API_KEY=sk-unused "$image" >/dev/null

for _ in $(seq 1 30); do
    status=$(docker inspect -f '{{.State.Health.Status}}' "$name")
    [ "$status" = healthy ] && break
    sleep 1
done
[ "$status" = healthy ] || { docker logs "$name"; echo "not healthy: $status"; exit 1; }

code=$(curl -s --max-time 10 -o /dev/null -w '%{http_code}' "http://127.0.0.1:$port/readyz")
[ "$code" = 200 ] || { echo "/readyz: $code"; exit 1; }
code=$(curl -s --max-time 10 -o /dev/null -w '%{http_code}' -X POST "http://127.0.0.1:$port/v1/messages" -d '{}')
[ "$code" = 401 ] || { echo "unauthenticated request: $code"; exit 1; }

# A token gets a 401 until it's in the config.
with_token() {
    curl -s --max-time 10 -o /dev/null -w '%{http_code}' -H 'x-api-key: wye_a' \
        "http://127.0.0.1:$port/healthz"
}
code=$(with_token)
[ "$code" = 401 ] || { echo "an unknown token: $code"; exit 1; }
# A new file in the old one's place, as many editors save it.
cp "$work/wye/wye.toml" "$work/wye/new"
cat >> "$work/wye/new" <<TOML

[[auth.tokens]]
name = "a"
sha256 = "af51bdb2629cd43623d80da34ac57d5c64d37821a7d3158b3d29404e23a54e03"
TOML
mv "$work/wye/new" "$work/wye/wye.toml"
for _ in $(seq 1 10); do
    code=$(with_token)
    [ "$code" = 200 ] && break
    sleep 1
done
[ "$code" = 200 ] || { docker logs "$name"; echo "the token in the config: $code"; exit 1; }
# With a certificate it speaks HTTPS, and refuses plain HTTP from this machine,
# which is another one to the container. The key is open to all, since the
# container's user isn't the one here.
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes \
    -days 2 -subj /CN=wye -addext subjectAltName=IP:127.0.0.1 \
    -keyout "$work/wye/key.pem" -out "$work/wye/cert.pem" 2>/dev/null
chmod 644 "$work/wye/key.pem"
awk '{ print } /^listen/ { print "cert_file = \"cert.pem\"\nkey_file = \"key.pem\"" }' \
    "$work/wye/wye.toml" > "$work/wye/new"
mv "$work/wye/new" "$work/wye/wye.toml"
readyz() {
    curl -s --max-time 10 --cacert "$work/wye/cert.pem" -o /dev/null -w '%{http_code}' \
        "$1://127.0.0.1:$port/readyz" || true
}
for _ in $(seq 1 10); do
    code=$(readyz https)
    [ "$code" = 200 ] && break
    sleep 1
done
[ "$code" = 200 ] || { docker logs "$name"; echo "/readyz over HTTPS: $code"; exit 1; }
code=$(readyz http)
[ "$code" = 400 ] || { echo "/readyz over HTTP, with a certificate: $code"; exit 1; }
docker exec "$name" wye status

# The commands of the documentation find the config by themselves.
docker exec "$name" wye check --offline
docker logs "$name" 2>/dev/null | docker exec -i "$name" wye report - >/dev/null
docker stop -t 10 "$name" >/dev/null

docker run -d --name "$name-pod" "$image" serve --usage-log - >/dev/null
for _ in $(seq 1 10); do
    docker exec "$name-pod" wye status >/dev/null 2>&1 && break
    sleep 1
done
docker exec "$name-pod" wye status || { docker logs "$name-pod"; exit 1; }
echo "image smoke test passed"
