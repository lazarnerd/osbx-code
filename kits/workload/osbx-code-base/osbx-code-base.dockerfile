# syntax=docker/dockerfile:1.7
# Optional minimal Ubuntu 24.04 + Node.js 22 development workload kit for osbx-code.
# Build context must be the repository root:
#   docker build -f kits/workload/osbx-code-base/osbx-code-base.dockerfile .

# Bundle Node.js 22 runtime so Node-based harness mixins (e.g. claude) work out of the box.
FROM node:22-bookworm-slim AS node_runtime

FROM ubuntu:24.04

ENV DEBIAN_FRONTEND=noninteractive

RUN apt-get update && apt-get install -y --no-install-recommends \
        bash \
        build-essential \
        ca-certificates \
        curl \
        git \
        jq \
        openssh-client \
        procps \
        ripgrep \
        sudo \
        unzip \
    && rm -rf /var/lib/apt/lists/*

COPY --from=node_runtime /usr/local/bin/node /usr/local/bin/node
COPY --from=node_runtime /usr/local/lib/node_modules /usr/local/lib/node_modules
RUN ln -sf /usr/local/lib/node_modules/npm/bin/npm-cli.js /usr/local/bin/npm \
    && ln -sf /usr/local/lib/node_modules/npm/bin/npx-cli.js /usr/local/bin/npx

# Create unprivileged agent user (uid 1000 if unused, otherwise next available).
RUN set -eux; \
    if id -u ubuntu >/dev/null 2>&1; then \
        userdel -r ubuntu || true; \
    fi; \
    if ! id -u agent >/dev/null 2>&1; then \
        groupadd -g 1000 agent 2>/dev/null || groupadd agent; \
        useradd -m -s /bin/bash -g agent -u 1000 agent 2>/dev/null || useradd -m -s /bin/bash -g agent agent; \
    fi; \
    echo 'agent ALL=(ALL) NOPASSWD:ALL' > /etc/sudoers.d/agent; \
    chmod 0440 /etc/sudoers.d/agent; \
    mkdir -p /workspace /home/agent/.osbx-code; \
    chown -R agent:agent /workspace /home/agent

# Embed published Kit v3 descriptor for OCI pulls from GHCR.
COPY kits/workload/osbx-code-base/osbx-code-base.yaml /usr/share/sandbox/kit/osbx-code-base/kit.yaml

# Expose installed /opt/harnesses/* binaries on PATH for login and non-login shells.
RUN cat <<'EOF' > /etc/profile.d/osbx-harnesses.sh
for _d in /opt/harnesses/*/bin /opt/harnesses/*/node_modules/.bin; do
  if [ -d "$_d" ]; then
    case ":${PATH:-}:" in
      *":$_d:"*) ;;
      *) PATH="$_d${PATH:+:$PATH}" ;;
    esac
  fi
done
export PATH
EOF
RUN chmod 0644 /etc/profile.d/osbx-harnesses.sh

WORKDIR /workspace
USER agent
CMD ["/bin/bash"]
