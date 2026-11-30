# Worker image for jazari: one container per product, with the repo mounted at its host path.
# Common toolchains are included, so workers can build and test without asking anyone. Anything
# else they install in user space (pip --user, a venv, npm in the project).
FROM node:22-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      git ca-certificates curl xz-utils jq ripgrep make build-essential pkg-config sqlite3 shellcheck \
      python3 python3-venv python3-pip python-is-python3 \
 && rm -rf /var/lib/apt/lists/*
USER node
# Rust with clippy and rustfmt, for products whose checks run cargo. The proxy blocks
# static.rust-lang.org while a task runs, so a worker cannot install Rust by itself.
# rustup-init is checked against its sha256 file before it runs.
ARG RUST_TOOLCHAIN=1.100.1
RUN f=/tmp/rustup-init \
 && url="https://static.rust-lang.org/rustup/dist/$(uname -m)-unknown-linux-gnu/rustup-init" \
 && curl -fsSLo "$f" "$url" \
 && echo "$(curl -fsSL "$url.sha256" | cut -d' ' -f1)  $f" | sha256sum -c - \
 && chmod +x "$f" \
 && "$f" -y --no-modify-path --profile minimal --default-toolchain "$RUST_TOOLCHAIN" --component clippy,rustfmt \
 && rm "$f" \
 && /home/node/.cargo/bin/cargo --version
USER root
ARG CLAUDE_CODE_VERSION=2.1.332
RUN npm install -g @anthropic-ai/claude-code@${CLAUDE_CODE_VERSION} && npm cache clean --force
# jazari's risk check, which a PreToolUse hook runs before each tool call of a worker. It comes from
# the jazari release with the supervisor's own version, checked against the release's sha256 file.
# Without JAZARI_VERSION (a jazari version with no release), the image has no check.
ARG JAZARI_VERSION
RUN if [ -n "$JAZARI_VERSION" ]; then \
      f="jazari-$(uname -m)-unknown-linux-gnu" \
      && url="https://github.com/forhad-h/jazari/releases/download/v${JAZARI_VERSION}/$f.tar.xz" \
      && cd /tmp && curl -fsSLO "$url" && curl -fsSLO "$url.sha256" && sha256sum -c "$f.tar.xz.sha256" \
      && tar -xJf "$f.tar.xz" && install -m 0755 "$f/jazari" /usr/local/bin/jazari && rm -rf /tmp/jazari-* \
      && jazari --version; \
    fi
USER node
ENV PATH=/home/node/.cargo/bin:/home/node/.local/bin:$PATH \
    PIP_BREAK_SYSTEM_PACKAGES=1 \
    PIP_DISABLE_PIP_VERSION_CHECK=1
WORKDIR /home/node
ENTRYPOINT ["sleep", "infinity"]
