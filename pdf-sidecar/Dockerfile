# Report fonts: downloaded once at build time, pinned by commit and verified by SHA-256 (fonts.lock).
FROM python:3.12-slim-bookworm AS fonts
COPY pdf-sidecar/fonts.lock pdf-sidecar/fetch_fonts.py /build/
RUN python /build/fetch_fonts.py /build/fonts.lock /fonts

FROM python:3.12-slim-bookworm
ARG AXIOM_VERSION=dev
LABEL org.opencontainers.image.title="AXIOM PDF service" \
      org.opencontainers.image.description="The PDF service of AXIOM" \
      org.opencontainers.image.version="${AXIOM_VERSION}" \
      org.opencontainers.image.source="https://github.com/SECURITY-BUFFOR/AXIOM" \
      org.opencontainers.image.licenses="AGPL-3.0-or-later"
ENV PYTHONUNBUFFERED=1 PIP_NO_CACHE_DIR=1 XDG_CACHE_HOME=/tmp/cache
# A new value gets the packages anew. Otherwise Docker keeps those of the first build.
ARG SYSTEM_PACKAGES=
RUN apt-get update && apt-get install -y --no-install-recommends \
        libpango-1.0-0 libpangoft2-1.0-0 libharfbuzz-subset0 libffi8 libjpeg62-turbo libopenjp2-7 \
        fonts-noto fonts-noto-color-emoji fonts-noto-cjk fonts-noto-mono fontconfig \
    && rm -rf /var/lib/apt/lists/* \
    && rm -rf /usr/share/fonts/truetype/dejavu /etc/fonts/conf.d/*dejavu* \
    && useradd --uid 1000 --create-home --shell /usr/sbin/nologin axiom
COPY --from=fonts /fonts/*.ttf /usr/share/fonts/truetype/axiom/
COPY --from=fonts /fonts/*.txt /usr/share/doc/axiom-fonts/
# Loaded first so its defaults and substitutions win over the distribution's.
COPY pdf-sidecar/fonts.conf /etc/fonts/conf.d/00-axiom-fonts.conf
RUN fc-cache -f
WORKDIR /app
# Built from the repository root (shares the global report assets with the renderer).
COPY pdf-sidecar/requirements.txt ./
RUN pip install -r requirements.txt
COPY pdf-sidecar/server.py ./
COPY crates/axiom-render/assets/global ./global_assets
USER axiom
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s CMD python -c "import urllib.request; urllib.request.urlopen('http://127.0.0.1:8080/healthz')"
CMD ["python", "server.py"]
