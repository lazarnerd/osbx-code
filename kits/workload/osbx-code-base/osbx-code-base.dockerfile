# syntax=docker/dockerfile:1.7
# Optional minimal Ubuntu 24.04 development workload kit for osbx-code.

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

# Create unprivileged agent user (uid 1000 if unused, otherwise next available).
RUN set -eux; \
    if id -u ubuntu >/dev/null 2>&1; then \
        userdel -r ubuntu || true; \
    fi; \
    if ! id -u agent >/dev/null 2>&1; then \
        groupadd -g 1000 agent 2>/dev/null || groupadd agent; \
        useradd -m -s /bin/bash -g agent -u 1000 agent 2>/dev/null || useradd -m -s /bin/bash -g agent agent; \
    fi; \
    mkdir -p /workspace /home/agent/.osbx-code; \
    chown -R agent:agent /workspace /home/agent

WORKDIR /workspace
USER agent
CMD ["/bin/bash"]
