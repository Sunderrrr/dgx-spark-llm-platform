# Thin operator facade over Docker Compose and scripts/.
#
# Full stack (default):  make up
# Minimal stack:         make up-minimal
# The full stack adds web search (SearXNG + crawl4ai) and the decisions
# service (d1-decisions). Host-managed pieces (vllm-runner, chat engine,
# ComfyUI, on-demand media sidecars) are not started by Compose.
COMPOSE ?= docker compose
COMPOSE_MIN = $(COMPOSE) -f compose.minimal.yaml

.PHONY: help up up-minimal stop down destroy ps logs pull pull-minimal build \
        smoke doctor release-check

help:
	@printf '%s\n' \
	  'make up             Start the full stack and wait for health' \
	  'make up-minimal     Start the minimal stack (portal + API)' \
	  'make stop           Stop the stack, keep containers/networks/volumes' \
	  'make destroy        Remove the stack containers (networks/volumes kept)' \
	  'make ps             Show service status' \
	  'make logs           Follow the full stack logs' \
	  'make pull           Pull the full stack images' \
	  'make pull-minimal   Pull the minimal stack images' \
	  'make build          Build first-party images (portal, frontend, decisions)' \
	  'make smoke          Run scripts/smoke.sh against the deployed service' \
	  'make doctor         Run read-only preflight/health checks' \
	  'make release-check  Check package.json <-> CHANGELOG coherence'

up:
	$(COMPOSE) up -d --wait

up-minimal:
	$(COMPOSE_MIN) up -d --wait

stop:
	$(COMPOSE) stop

# --remove-orphans also removes containers whose service left the file. The
# project network is declared by compose and may still be attached to Traefik;
# if Docker refuses to remove it, the containers are gone and the network stays
# (harmless). Volumes are NEVER removed here (no -v).
destroy:
	$(COMPOSE) down --remove-orphans

ps:
	$(COMPOSE) ps

logs:
	$(COMPOSE) logs -f --tail=200

pull:
	$(COMPOSE) pull

pull-minimal:
	$(COMPOSE_MIN) pull

build:
	$(COMPOSE) build

smoke:
	./scripts/smoke.sh

doctor:
	./scripts/doctor.sh

release-check:
	./scripts/release.sh --check
