# Where the Linux packages of the Blood app are built: Ubuntu 22.04, the oldest release they run on.
# `just blood-package-docker` builds this image and runs scripts/package-linux.sh --blood in it.
FROM ubuntu:22.04
ENV HOME=/opt/termy DEBIAN_FRONTEND=noninteractive
RUN apt-get update -qq \
 && apt-get install -y -qq ca-certificates curl gnupg sudo git python3 ncurses-bin binutils dpkg-dev patchelf file >/dev/null
# 22.04 stops at clang 15, and the app's C needs 19.
RUN curl -fsSL https://apt.llvm.org/llvm-snapshot.gpg.key | gpg --dearmor -o /usr/share/keyrings/llvm.gpg \
 && echo 'deb [signed-by=/usr/share/keyrings/llvm.gpg] http://apt.llvm.org/jammy/ llvm-toolchain-jammy-19 main' >/etc/apt/sources.list.d/llvm.list
COPY setup.sh /tmp/setup.sh
RUN mkdir -p "$HOME" && sh /tmp/setup.sh && chmod -R a+rwX "$HOME"
ENV PATH=/opt/termy/.blood/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
