ENV DEBIAN_FRONTEND=noninteractive
RUN ["apt-get", "update"]
RUN ["apt-get", "install", "-y", "--no-install-recommends", "build-essential", "ca-certificates", "curl", "fonts-liberation", "git", "iproute2", "libasound2t64", "libgbm1", "libgtk-3-0t64", "libnss3", "libssl-dev", "libx11-xcb1", "libxcomposite1", "libxdamage1", "libxfixes3", "libxrandr2", "nodejs", "pkg-config", "postgresql-16", "procps", "python3", "sudo", "xdg-utils"]
RUN ["apt-get", "clean"]
RUN ["ln", "-s", "/opt/google/chrome/google-chrome", "/usr/bin/google-chrome"]
COPY --from=docker.io/library/nats@sha256:558394a23dd3c36f2d3a64b51865fd09908010e80a542cea5e75c2af543ed62a /usr/local/bin/nats-server /usr/local/bin/nats-server
COPY --from=docker.io/alpine/helm@sha256:a3b9d617c0c30a6c488cebb429c4ba83995a26dc2184599af5fd408a361b2e67 /usr/bin/helm /usr/bin/helm
COPY --from=coverage-tools --chmod=0555 /coverage-tools/bin/cargo-llvm-cov /usr/local/libexec/forge-ci-tools/cargo-llvm-cov
RUN ["/usr/local/libexec/forge-ci-tools/cargo-llvm-cov", "llvm-cov", "--version"]
