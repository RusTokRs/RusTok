#!/usr/bin/env bash
# ============================================================================
# RusToK Development Stack Startup Script
# ============================================================================
# The default profile serves the embedded Leptos admin and storefront from
# the RusToK server. Run with --help to see the additional client profiles.

set -e

# Colors for output
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BLUE='\033[0;34m'
NC='\033[0m' # No Color

# Project root directory
PROJECT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$PROJECT_ROOT"
DEFAULT_PROFILE=server

# ============================================================================
# Helper functions
# ============================================================================

print_header() {
    echo -e "${BLUE}============================================================================${NC}"
    echo -e "${BLUE}$1${NC}"
    echo -e "${BLUE}============================================================================${NC}"
}

print_success() {
    echo -e "${GREEN}✓ $1${NC}"
}

print_error() {
    echo -e "${RED}✗ $1${NC}"
}

print_warning() {
    echo -e "${YELLOW}⚠ $1${NC}"
}

print_info() {
    echo -e "${BLUE}ℹ $1${NC}"
}

# Check if .env.dev exists, if not create from example
check_env() {
    if [ ! -f .env.dev ]; then
        print_warning ".env.dev not found, creating from .env.dev.example..."
        cp .env.dev.example .env.dev
        print_success "Created .env.dev - please review and adjust if needed"
    fi
}

# Require an already-provisioned file before Compose can start migrations.
# This command is not a provisioner, rotation tool or recovery mechanism.
check_jwt_keyring() {
    local directory="${RUSTOK_DEV_JWT_KEYRING_DIR:-${HOME:?HOME must be set}/.local/share/rustok-dev}"
    if [ ! -d "$directory" ] || [ ! -f "$directory/jwt.json" ] || [ -L "$directory/jwt.json" ] || [ ! -r "$directory/jwt.json" ]; then
        print_error "Missing readable dev JWT keyring (jwt.json in a dedicated private directory)."
        print_info "For a fresh isolated store, follow the explicit RSA provisioning instructions in README.md."
        print_info "For an existing enrolled store, restore its authorized keyring; do not generate a replacement."
        return 1
    fi
    directory="$(cd "$directory" && pwd -P)" || return 1
    case "$directory/" in
        "$PROJECT_ROOT/"*)
            print_error "Keep the private JWT keyring directory outside the repository."
            return 1
            ;;
    esac
    if ! python3 - "$directory" "$PROJECT_ROOT" <<'PY'
import os
import stat
import sys
from pathlib import Path

directory = Path(sys.argv[1])
repository = Path(sys.argv[2])
# Do not mount a broad ancestor (including HOME) into the container.
if directory == Path.home().resolve() or directory in repository.parents:
    sys.exit(1)
try:
    parent = directory.stat()
    file = (directory / "jwt.json").lstat()
except OSError:
    sys.exit(1)
if not (
    stat.S_ISDIR(parent.st_mode)
    and stat.S_ISREG(file.st_mode)
    and parent.st_uid == file.st_uid == os.getuid()
    and not (stat.S_IMODE(parent.st_mode) & 0o077)
    and not (stat.S_IMODE(file.st_mode) & 0o077)
):
    sys.exit(1)
PY
    then
        print_error "Use a dedicated private JWT directory and file owned by the caller (0700/0600), not HOME or a repository ancestor. Python 3 is required."
        return 1
    fi
    export RUSTOK_DEV_JWT_KEYRING_DIR="$directory"
}

validate_profile() {
    case "$1" in
        server|full-dev|admin|storefront) return 0 ;;
        *)
            print_error "Unknown development profile '$1'. Use server, full-dev, admin, or storefront." >&2
            return 1
            ;;
    esac
}

start_services() {
    local profile=${1:-$DEFAULT_PROFILE}
    local services=()
    validate_profile "$profile" || return 1
    if ! command -v curl > /dev/null; then
        print_error "curl is required to check server readiness." >&2
        return 1
    fi

    if [ "$profile" = server ]; then
        services=(server)
    fi

    print_header "Starting RusToK Development Stack (profile: $profile)"
    
    check_jwt_keyring || return 1
    check_env
    
    print_info "Starting services with Docker Compose..."
    docker compose \
        --env-file .env.dev \
        -f docker-compose.yml \
        -f docker-compose.full-dev.yml \
        --profile "$profile" \
        up -d --build "${services[@]}"
    
    wait_for_health || return 1
    print_success "Services started!"
    print_service_urls "$profile"
}

# Stop services
stop_services() {
    print_header "Stopping RusToK Development Stack"
    
    docker compose \
        -f docker-compose.yml \
        -f docker-compose.full-dev.yml \
        --profile full-dev \
        down
    
    print_success "Development services stopped"
}

# Restart services
restart_services() {
    local profile=${1:-$DEFAULT_PROFILE}
    validate_profile "$profile" || return 1
    check_jwt_keyring || return 1
    stop_services
    sleep 2
    start_services "$profile"
}

# Show logs
show_logs() {
    local service=${1:-}
    
    docker compose \
        -f docker-compose.yml \
        -f docker-compose.full-dev.yml \
        --profile full-dev \
        logs -f ${service:+"$service"}
}

# Print service URLs
print_service_urls() {
    local profile=$1
    echo ""
    print_header "Service URLs"
    echo -e "${GREEN}Backend:${NC}"
    echo -e "  Server API:        ${BLUE}http://localhost:5150${NC}"
    echo -e "  GraphQL Endpoint:  ${BLUE}http://localhost:5150/api/graphql${NC}"
    echo -e "  Health Check:      ${BLUE}http://localhost:5150/health${NC}"
    echo ""
    echo -e "${GREEN}Admin Panels:${NC}"
    echo -e "  Leptos Admin:      ${BLUE}http://localhost:5150/admin${NC}"
    case "$profile" in
        full-dev|admin)
            echo -e "  Next.js Admin:     ${BLUE}http://localhost:3000${NC}"
            echo -e "  Leptos Admin CSR:  ${BLUE}http://localhost:3001${NC}"
            ;;
    esac
    echo ""
    echo -e "${GREEN}Storefronts:${NC}"
    echo -e "  Leptos Storefront:  ${BLUE}http://localhost:5150${NC}"
    case "$profile" in
        full-dev|storefront)
            echo -e "  Next.js Storefront: ${BLUE}http://localhost:3100${NC}"
            ;;
    esac
    echo ""
    echo -e "${GREEN}Database:${NC}"
    echo -e "  PostgreSQL:        ${BLUE}localhost:5432${NC}"
    echo -e "  Database:          ${BLUE}rustok_dev${NC}"
    echo -e "  User:              ${BLUE}rustok${NC}"
    echo ""
    print_info "For a fresh database, see SUPERADMIN_EMAIL and SUPERADMIN_PASSWORD under server.environment in docker-compose.full-dev.yml."
    echo ""
}

# Wait for the server to be healthy
wait_for_health() {
    print_info "Waiting for the server health check. A first build can take several minutes."

    local deadline=$((SECONDS + 900))
    while [ "$SECONDS" -lt "$deadline" ]; do
        if curl --fail --silent --max-time 2 http://localhost:5150/health > /dev/null 2>&1; then
            return 0
        fi
        sleep 2
    done
    
    print_error "Server health check timeout. Check logs with: ./scripts/dev-start.sh --logs server"
    return 1
}

# Show status
show_status() {
    print_header "RusToK Development Stack Status"
    docker compose \
        -f docker-compose.yml \
        -f docker-compose.full-dev.yml \
        --profile full-dev \
        ps
}

# ============================================================================
# Main script
# ============================================================================

case "${1:-start}" in
    start)
        start_services "${2:-$DEFAULT_PROFILE}"
        ;;
    stop)
        stop_services
        ;;
    restart)
        restart_services "${2:-$DEFAULT_PROFILE}"
        ;;
    logs)
        show_logs "${2:-}"
        ;;
    status)
        show_status
        ;;
    --profile)
        if [ "$#" -ne 2 ] || [ -z "$2" ]; then
            print_error "--profile requires a development profile name." >&2
            exit 1
        fi
        start_services "$2"
        ;;
    --stop)
        stop_services
        ;;
    --restart)
        restart_services "${2:-$DEFAULT_PROFILE}"
        ;;
    --logs)
        show_logs "${2:-}"
        ;;
    --status)
        show_status
        ;;
    --help|-h)
        echo "Usage: $0 [command] [options]"
        echo ""
        echo "Commands:"
        echo "  start [profile]    Start the selected development profile (default: $DEFAULT_PROFILE)"
        echo "  stop               Stop all services"
        echo "  restart [profile]  Restart all services"
        echo "  logs [service]     Follow logs (all services or specific service)"
        echo "  status             Show service status"
        echo ""
        echo "Before start: provision or restore a complete JWT keyring as described in README.md."
        echo "Set RUSTOK_DEV_JWT_KEYRING_DIR in the shell for a non-default directory."
        echo ""
        echo "Profiles:"
        echo "  server             PostgreSQL and server with embedded Leptos UI"
        echo "  full-dev           Server profile plus standalone admin panels and Next.js storefront"
        echo "  admin              Server profile plus standalone admin panels"
        echo "  storefront         Server profile plus Next.js storefront"
        echo ""
        echo "Examples:"
        echo "  $0 start                  # Start with embedded Leptos UI"
        echo "  $0 start full-dev         # Start the additional clients too"
        echo "  $0 logs server            # Follow server logs"
        echo "  $0 restart                # Restart with embedded Leptos UI"
        echo "  $0 stop                   # Stop all services"
        ;;
    *)
        print_error "Unknown command: $1"
        echo "Run '$0 --help' for usage information"
        exit 1
        ;;
esac
