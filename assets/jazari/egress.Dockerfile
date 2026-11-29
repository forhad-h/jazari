# The egress proxy for jazari's worker containers: tinyproxy, with the allow list and its config
# mounted read-only at /etc/jazari-egress. It builds from the worker image's base, so it pulls nothing
# new.
FROM node:22-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends tinyproxy \
 && rm -rf /var/lib/apt/lists/*
USER nobody
ENTRYPOINT ["tinyproxy", "-d", "-c", "/etc/jazari-egress/tinyproxy.conf"]
