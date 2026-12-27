# The media tools a space's Worker runs in a Cloudflare Container (docs/plan.md, transcode).
# Tools only: the Durable Object starts each one with `exec` and holds every key. The container
# is started with no internet; it reads its source from, and puts its output to, a host name
# that only the Worker answers.
#
# amd64 only: another architecture, or another build of ffmpeg or x264, gives other bytes. The
# image's digest is therefore part of a rendition's recipe.
FROM --platform=linux/amd64 debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979

# Debian's archive as it stood on this day, so a rebuild installs the same packages. The
# packages are signed; `Check-Valid-Until` is off because a dated archive's signature expires.
ARG SNAPSHOT=20261220T000000Z
RUN printf 'Types: deb\nURIs: %s\nSuites: %s\nComponents: main\nSigned-By: /usr/share/keyrings/debian-archive-keyring.gpg\nCheck-Valid-Until: no\n\n' \
      "http://snapshot.debian.org/archive/debian/$SNAPSHOT" "trixie trixie-updates" \
      "http://snapshot.debian.org/archive/debian-security/$SNAPSHOT" "trixie-security" \
      > /etc/apt/sources.list.d/debian.sources \
 && apt-get update \
 && apt-get install -y --no-install-recommends ffmpeg libvips-tools \
 && dpkg-query -W -f '${Package} ${Version}\n' | sort > /etc/pigeon-media-versions \
 && rm -rf /var/lib/apt/lists/* /var/cache/apt /var/log/apt /var/log/dpkg.log

USER nobody
WORKDIR /tmp
# Up and idle until the Durable Object runs a tool or stops it.
ENTRYPOINT ["/bin/sh", "-c", "trap 'exit 0' TERM; while :; do sleep 3600 & wait $!; done"]
