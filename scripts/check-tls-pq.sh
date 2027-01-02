#!/usr/bin/env bash
# What does the TLS stack actually negotiate, and is the key exchange hybrid?
#
# Read-only: opens a TLS connection, prints the group and the protocol version.
# No post-quantum group means an X25519/ECDHE handshake, which Shor breaks — the
# data is safe today and readable later by whoever keeps the transcript.
#
#   ./scripts/check-tls-pq.sh                 # the public origin (DGX_WEB)
#   ./scripts/check-tls-pq.sh 127.0.0.1 443   # any other endpoint
set -u

REPO_ROOT=$(cd "$(dirname "$0")/.." && pwd)
HOST=${1:-$(grep -E '^DGX_WEB=' "${DGX_ROOT:-$REPO_ROOT}/.env" 2>/dev/null | cut -d= -f2- | sed -E 's#^https?://##; s#/.*##')}
PORT=${2:-443}
[ -n "$HOST" ] || { echo "no host: pass one, or set DGX_WEB" >&2; exit 2; }

# A client that cannot OFFER a hybrid group always negotiates a classical one, so
# the verdict below only means something if this OpenSSL knows ML-KEM.
client_pq=no
if openssl list -tls1_3-groups 2>/dev/null | grep -qiE "mlkem|kyber"; then client_pq=yes; fi

echo "· endpoint: $HOST:$PORT"
echo "  local client: openssl $(openssl version | awk '{print $2}'), ML-KEM: $client_pq"
# A POSITIVE test first: ask for the hybrid group and nothing else. A server that
# supports it completes the handshake; one that does not fails it. This does not
# depend on how a particular OpenSSL words its "Server Temp Key" line, which TLS
# 1.3 makes optional.
if [ "$client_pq" = yes ] &&
   openssl s_client -connect "$HOST:$PORT" -servername "$HOST" -tls1_3 \
     -groups X25519MLKEM768 </dev/null >/dev/null 2>&1; then
  echo "  verdict: hybrid post-quantum key exchange (X25519MLKEM768 accepted)"
  exit 0
fi

out=$(openssl s_client -connect "$HOST:$PORT" -servername "$HOST" -tls1_3 </dev/null 2>/dev/null \
      | grep -E "^(New, |Protocol|Peer signature|Server Temp Key|Peer Temp Key)" )

proto=$(printf '%s\n' "$out" | sed -n 's/^Protocol *: *//p' | head -1)
group=$(printf '%s\n' "$out" | sed -n -e 's/^Server Temp Key: *//p' -e 's/^Peer Temp Key: *//p' | head -1)
echo "  protocol: ${proto:-?}"
echo "  key exchange: ${group:-?}"

case "$group" in
  *MLKEM*|*ML-KEM*|*Kyber*) echo "  verdict: hybrid post-quantum key exchange"; exit 0 ;;
  "") echo "  verdict: could not read the group (firewall, or an older openssl)" >&2; exit 2 ;;
  *)
    if [ "$client_pq" = no ]; then
      echo "  verdict: INCONCLUSIVE — this OpenSSL cannot offer ML-KEM, so a classical group is all it can get." >&2
      echo "           Test from a current browser (devtools → security) or an openssl 3.5+ build." >&2
      exit 2
    fi
    echo "  verdict: CLASSICAL key exchange — vulnerable to harvest-now-decrypt-later" >&2; exit 1 ;;
esac
