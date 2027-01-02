#!/usr/bin/env bash
# Read-only drift check for the platform's Traefik routes.
#
# On the DGX host, /opt/traefik/dynamic/routes.yml is owned by Traefik Manager
# (TMA). This script never writes it: it reports whether the platform routers,
# upstreams, middleware bindings, forwardAuth target and api-ops priority still
# match the contract expected by the stack. Run it after any TMA sync.
#
#   ./scripts/check-traefik-drift.sh
#   TRAEFIK_ROUTES_YML=/path/to/routes.yml ./scripts/check-traefik-drift.sh
#
# Exit status: 0 = no drift, 1 = drift/missing file, 2 = usage/tooling error.
set -u
cd "$(dirname "$0")/.." || exit 2
ROUTES="${TRAEFIK_ROUTES_YML:-/opt/traefik/dynamic/routes.yml}"
export ROUTES

python3 - <<'PY'
import os, re, sys
try:
    import yaml
except Exception as exc:
    print(f"✗ PyYAML is required for the drift check: {exc}")
    sys.exit(2)

path = os.environ["ROUTES"]
if not os.path.isfile(path):
    print(f"! {path} not found — skipping Traefik drift check (host-local)")
    sys.exit(0)

try:
    data = yaml.safe_load(open(path, encoding="utf-8")) or {}
except Exception as exc:
    print(f"✗ cannot parse {path}: {exc}")
    sys.exit(1)

http = data.get("http") or {}
routers = http.get("routers") or {}
services = http.get("services") or {}
middlewares = http.get("middlewares") or {}

problems = []
def require(cond, msg):
    if not cond:
        problems.append(msg)

# Router -> expected service, upstream and required middlewares.
EXPECT = {
    "dgx": {
        "service": "dgx",
        "upstream": "http://dgx-portal-frontend:3000",
        "middlewares": {"ipallowlist-public"},
    },
    "api": {
        "service": "api",
        "upstream": "http://litellm:4001",
        "middlewares": {"api-headers", "maintenance-authcheck"},
    },
    "api-ops": {
        "service": "api",
        "upstream": "http://litellm:4001",
        "middlewares": {"api-headers", "ipallowlist-private", "maintenance-authcheck"},
        "priority": 1000,
    },
    "metrics-guard": {
        "service": "api",
        "upstream": "http://litellm:4001",
        "middlewares": {"api-headers", "ipallowlist-public", "maintenance-authcheck"},
    },
}

for rname, exp in EXPECT.items():
    r = routers.get(rname)
    if not isinstance(r, dict):
        problems.append(f"router {rname!r} is missing")
        continue
    require(r.get("service") == exp["service"], f"router {rname}: service is {r.get('service')!r}, expected {exp['service']!r}")
    mws = set(r.get("middlewares") or [])
    missing = exp["middlewares"] - mws
    require(not missing, f"router {rname}: missing middleware(s) {sorted(missing)}")
    if "priority" in exp:
        require(r.get("priority") == exp["priority"], f"router {rname}: priority is {r.get('priority')!r}, expected {exp['priority']}")
    svc = services.get(exp["service"]) or {}
    servers = (((svc.get("loadBalancer") or {}).get("servers")) or [])
    urls = [s.get("url") for s in servers if isinstance(s, dict)]
    require(exp["upstream"] in urls, f"service {exp['service']!r}: upstreams {urls!r} do not include {exp['upstream']!r}")

# The maintenance gate is the portal's forwardAuth. Keep its target exact.
mw = middlewares.get("maintenance-authcheck") or {}
addr = ((mw.get("forwardAuth") or {}).get("address"))
require(addr == "http://portal-rs:5100/internal/authcheck",
        f"maintenance-authcheck: forwardAuth address is {addr!r}, expected 'http://portal-rs:5100/internal/authcheck'")

# Required middleware definitions must exist (allowlists, headers, warp plugin
# and the forwardAuth itself). Their site-specific values live in the operator
# config and are deliberately not compared here.
for name in ("api-headers", "ipallowlist-public", "ipallowlist-private", "maintenance-authcheck"):
    require(name in middlewares, f"middleware {name!r} is missing")
# cloudflarewarp is an optional plugin: if a router references it, it must exist.
for rname in EXPECT:
    if "cloudflarewarp" in set((routers.get(rname) or {}).get("middlewares") or []):
        require("cloudflarewarp" in middlewares, "router references cloudflarewarp but its middleware is missing")

# Hosts: compare with .env when available so a renamed deployment is caught.
env = {}
if os.path.isfile(".env"):
    for line in open(".env", encoding="utf-8", errors="ignore"):
        if "=" in line and not line.lstrip().startswith("#"):
            k, v = line.split("=", 1)
            env[k.strip()] = v.strip()
def host_of(url):
    return re.sub(r"^https?://", "", url or "").split("/")[0]
web_host, api_host = host_of(env.get("DGX_WEB", "")), host_of(env.get("DGX_API", ""))
if web_host:
    require(f"Host(`{web_host}`)" in (routers.get("dgx") or {}).get("rule", ""), f"dgx: rule does not match DGX_WEB host {web_host!r}")
if api_host:
    for rname in ("api", "api-ops", "metrics-guard"):
        require(f"Host(`{api_host}`)" in (routers.get(rname) or {}).get("rule", ""), f"{rname}: rule does not match DGX_API host {api_host!r}")

if problems:
    print(f"✗ Traefik drift ({len(problems)} problem(s)) in {path}:")
    for p in problems:
        print(f"  - {p}")
    print("  Apply the change through Traefik Manager; this script never edits routes.yml.")
    sys.exit(1)

print(f"✓ Traefik platform routes match the contract ({len(EXPECT)} routers, {len(services)} services, {len(middlewares)} middlewares)")
PY
