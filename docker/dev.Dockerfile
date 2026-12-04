# Ambiente de desenvolvimento do laravel-rust-ptah: Rust + Node + o CLI `laravel`.
# Nada e instalado no Windows; tudo roda aqui (decisao de 02/12/2026).
FROM rust:1-bookworm

RUN apt-get update \
    && apt-get install -y --no-install-recommends curl ca-certificates git postgresql-client \
    && curl -fsSL https://deb.nodesource.com/setup_22.x | bash - \
    && apt-get install -y --no-install-recommends nodejs \
    && rm -rf /var/lib/apt/lists/*

# O CLI oficial do Laravel (instala em ~/.laravel/bin).
RUN curl -fsSL https://laravel.com/install.sh | sh
ENV PATH="/root/.laravel/bin:${PATH}"

WORKDIR /work
