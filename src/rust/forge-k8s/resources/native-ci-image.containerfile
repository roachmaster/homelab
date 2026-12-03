ENV DEBIAN_FRONTEND=noninteractive
RUN ["apt-get", "update"]
RUN ["apt-get", "install", "-y", "--no-install-recommends", "build-essential", "ca-certificates", "curl", "fonts-liberation", "git", "iproute2", "libasound2t64", "libgbm1", "libgtk-3-0t64", "libnss3", "libssl-dev", "libx11-xcb1", "libxcomposite1", "libxdamage1", "libxfixes3", "libxrandr2", "nodejs", "pkg-config", "postgresql-16", "procps", "python3", "sudo", "xdg-utils"]
RUN ["apt-get", "clean"]
RUN ["ln", "-s", "/opt/google/chrome/google-chrome", "/usr/bin/google-chrome"]
