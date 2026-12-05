#!/bin/sh
# Idempotent startup hook for osbx-code-agent inside an osbx microVM sandbox.
set -eu

ARG_SERVER_URL=""
ARG_ENROLL_TOKEN=""
ARG_PROJECT_HINT=""
ARG_MCP_PORT=""

while [ "$#" -gt 0 ]; do
    case "$1" in
        --server-url)
            ARG_SERVER_URL="${2:-}"
            shift 2
            ;;
        --enroll-token)
            ARG_ENROLL_TOKEN="${2:-}"
            shift 2
            ;;
        --project-hint)
            ARG_PROJECT_HINT="${2:-}"
            shift 2
            ;;
        --mcp-port)
            ARG_MCP_PORT="${2:-}"
            shift 2
            ;;
        *)
            shift
            ;;
    esac
done

AGENT_USER="${OSBX_CODE_AGENT_USER:-agent}"
AGENT_HOME="/home/${AGENT_USER}"
STATE_DIR="${OSBX_CODE_STATE_DIR:-${AGENT_HOME}/.osbx-code}"
PID_FILE="${STATE_DIR}/daemon.pid"
LOG_FILE="${STATE_DIR}/agent.log"
AGENT_BIN="${OSBX_CODE_AGENT_BIN:-/usr/local/bin/osbx-code-agent}"

if [ ! -x "${AGENT_BIN}" ]; then
    echo "osbx-code-agent-startup: binary not found at ${AGENT_BIN}" >&2
    exit 0
fi

# Ensure state directory exists with secure permissions (0700) owned by agent user.
mkdir -p "${STATE_DIR}"
if id -u "${AGENT_USER}" >/dev/null 2>&1; then
    chown -R "${AGENT_USER}:${AGENT_USER}" "${STATE_DIR}"
fi
chmod 0700 "${STATE_DIR}"

# Prepend installed harness directories (/opt/harnesses/*/bin and node_modules/.bin) to PATH.
HARNESS_PATHS=""
for dir in /opt/harnesses/*/bin /opt/harnesses/*/node_modules/.bin; do
    if [ -d "${dir}" ]; then
        HARNESS_PATHS="${HARNESS_PATHS:+${HARNESS_PATHS}:}${dir}"
    fi
done

BASE_PATH="${PATH:-/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin}"
if [ -n "${HARNESS_PATHS}" ]; then
    NEW_PATH="${HARNESS_PATHS}:${BASE_PATH}"
else
    NEW_PATH="${BASE_PATH}"
fi

# Idempotency check: exit cleanly if daemon is already running.
if [ -f "${PID_FILE}" ]; then
    OLD_PID="$(cat "${PID_FILE}" 2>/dev/null || true)"
    if [ -n "${OLD_PID}" ] && kill -0 "${OLD_PID}" 2>/dev/null; then
        exit 0
    fi
    rm -f "${PID_FILE}"
fi

if command -v pgrep >/dev/null 2>&1; then
    if pgrep -f "${AGENT_BIN} daemon" >/dev/null 2>&1; then
        exit 0
    fi
fi

# Resolve runtime configuration (environment overrides kit args).
SERVER_URL="${OSBX_CODE_SERVER_URL:-${ARG_SERVER_URL:-http://127.0.0.1:4100}}"
ENROLL_TOKEN="${OSBX_CODE_ENROLL_TOKEN:-${ARG_ENROLL_TOKEN:-}}"
PROJECT_HINT="${OSBX_CODE_PROJECT_HINT:-${ARG_PROJECT_HINT:-}}"
MCP_PORT="${OSBX_CODE_MCP_PORT:-${ARG_MCP_PORT:-7420}}"
PROXY_URL="${OSBX_CODE_PROXY:-${HTTP_PROXY:-http://127.0.0.1:3128}}"
WORKSPACE_DIR_VAL="${OSBX_CODE_WORKSPACE_DIR:-${WORKSPACE_DIR:-/workspace}}"
SANDBOX_NAME_VAL="${SANDBOX_NAME:-$(hostname 2>/dev/null || echo sandbox)}"

export PATH="${NEW_PATH}"
export OSBX_CODE_SERVER_URL="${SERVER_URL}"
export OSBX_CODE_ENROLL_TOKEN="${ENROLL_TOKEN}"
export OSBX_CODE_PROJECT_HINT="${PROJECT_HINT}"
export OSBX_CODE_MCP_PORT="${MCP_PORT}"
export OSBX_CODE_PROXY="${PROXY_URL}"
export OSBX_CODE_STATE_DIR="${STATE_DIR}"
export OSBX_CODE_WORKSPACE_DIR="${WORKSPACE_DIR_VAL}"
export WORKSPACE_DIR="${WORKSPACE_DIR_VAL}"
export SANDBOX_NAME="${SANDBOX_NAME_VAL}"

launch_daemon() {
    nohup "${AGENT_BIN}" daemon >>"${LOG_FILE}" 2>&1 </dev/null &
    DAEMON_PID=$!
    printf '%s\n' "${DAEMON_PID}" >"${PID_FILE}"
}

if [ "$(id -u)" -eq 0 ] && id -u "${AGENT_USER}" >/dev/null 2>&1; then
    if command -v runuser >/dev/null 2>&1; then
        runuser -u "${AGENT_USER}" -- env \
            HOME="${AGENT_HOME}" \
            USER="${AGENT_USER}" \
            PATH="${NEW_PATH}" \
            HTTP_PROXY="${HTTP_PROXY:-}" \
            HTTPS_PROXY="${HTTPS_PROXY:-}" \
            NO_PROXY="${NO_PROXY:-}" \
            WORKSPACE_DIR="${WORKSPACE_DIR_VAL}" \
            SANDBOX_NAME="${SANDBOX_NAME_VAL}" \
            OSBX_CODE_SERVER_URL="${SERVER_URL}" \
            OSBX_CODE_ENROLL_TOKEN="${ENROLL_TOKEN}" \
            OSBX_CODE_PROJECT_HINT="${PROJECT_HINT}" \
            OSBX_CODE_MCP_PORT="${MCP_PORT}" \
            OSBX_CODE_PROXY="${PROXY_URL}" \
            OSBX_CODE_STATE_DIR="${STATE_DIR}" \
            OSBX_CODE_WORKSPACE_DIR="${WORKSPACE_DIR_VAL}" \
            sh -c "nohup '${AGENT_BIN}' daemon >>'${LOG_FILE}' 2>&1 </dev/null & echo \$! >'${PID_FILE}'"
    elif command -v su >/dev/null 2>&1; then
        su -s /bin/sh "${AGENT_USER}" -c \
            "export HOME='${AGENT_HOME}' USER='${AGENT_USER}' PATH='${NEW_PATH}' HTTP_PROXY='${HTTP_PROXY:-}' HTTPS_PROXY='${HTTPS_PROXY:-}' NO_PROXY='${NO_PROXY:-}' WORKSPACE_DIR='${WORKSPACE_DIR_VAL}' SANDBOX_NAME='${SANDBOX_NAME_VAL}' OSBX_CODE_SERVER_URL='${SERVER_URL}' OSBX_CODE_ENROLL_TOKEN='${ENROLL_TOKEN}' OSBX_CODE_PROJECT_HINT='${PROJECT_HINT}' OSBX_CODE_MCP_PORT='${MCP_PORT}' OSBX_CODE_PROXY='${PROXY_URL}' OSBX_CODE_STATE_DIR='${STATE_DIR}' OSBX_CODE_WORKSPACE_DIR='${WORKSPACE_DIR_VAL}'; nohup '${AGENT_BIN}' daemon >>'${LOG_FILE}' 2>&1 </dev/null & echo \$! >'${PID_FILE}'"
    else
        launch_daemon
    fi
else
    launch_daemon
fi
