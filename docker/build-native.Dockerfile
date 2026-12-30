# Build environment, native on an Apple-silicon Mac (arm64): the same Ubuntu 24.04 packages as docker/build.Dockerfile (x86-64),
# without Rosetta. Same cross-compiler versions; the outputs are compared byte for byte with the x86-64 build.
# Build: docker build -f docker/build-native.Dockerfile -t rcd330-build-native .  (see docs/building.md)
# Pinned: the base image by digest, every apt package (and build-all.sh's source packages) by one Ubuntu archive
# snapshot, the cross compilers and Rust by version, pip by hash (docker/requirements.txt). The snapshot must not be
# older than the base image; move both together (docs/building.md).
FROM --platform=linux/arm64 ubuntu:24.04@sha256:541f4bc68ba6724c7bbf055e3f8e9fd1be134f690a5521a22e7904249ed82f09

ENV DEBIAN_FRONTEND=noninteractive
ARG UBUNTU_SNAPSHOT=20261218T000000Z
# snapshot.ubuntu.com is https only and the base image has no CA certificates: the first update and ca-certificates
# skip the peer check (apt still checks the archive's signature and every file's hash).
RUN printf '%s\n' 'Types: deb deb-src' "URIs: https://snapshot.ubuntu.com/ubuntu/$UBUNTU_SNAPSHOT" \
      'Suites: noble noble-updates noble-security' 'Components: main restricted universe multiverse' \
      'Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg' > /etc/apt/sources.list.d/ubuntu.sources \
 && apt-get -o Acquire::https::Verify-Peer=false -o APT::Update::Error-Mode=any update \
 && apt-get -o Acquire::https::Verify-Peer=false install -y --no-install-recommends ca-certificates \
 && apt-get install -y --no-install-recommends \
      build-essential git curl wget python3 python3-pip python3-venv \
      gcc-9-arm-linux-gnueabi=9.5.0-6ubuntu2.1cross1 binutils-arm-linux-gnueabi=2.42-4ubuntu2.12 \
      bc bison flex libssl-dev libncurses-dev kmod cpio zstd xz-utils bzip2 file \
      rustc-1.91=1.91.1+dfsg~24.04-0ubuntu0.24.04.3 cargo-1.91=1.91.1+dfsg~24.04-0ubuntu0.24.04.3 \
      rust-1.91-src=1.91.1+dfsg~24.04-0ubuntu0.24.04.3 \
      dpkg-dev dosfstools mtools \
      ninja-build meson pkg-config libglib2.0-dev libpixman-1-dev libslirp-dev \
 && ln -s /usr/bin/arm-linux-gnueabi-gcc-9 /usr/local/bin/arm-linux-gnueabi-gcc \
 && rm -rf /var/lib/apt/lists/*

COPY docker/requirements.txt /tmp/requirements.txt
RUN pip3 install --break-system-packages --require-hashes --no-deps --only-binary=:all: -r /tmp/requirements.txt \
 && rm /tmp/requirements.txt

# Ubuntu's libnl3 patches touch Makefile.am, so its build reruns automake.
# The emulator's QEMU (arm target) needs libfdt; its build may not download it.
# The emulator's glibc-linked guest shims need the ARM C library headers.
# The flash footprint is counted at its LZO-compressed size (scripts/package_full.py): liblzo2.
RUN apt-get -o APT::Update::Error-Mode=any update \
 && apt-get install -y --no-install-recommends automake autoconf libtool libfdt-dev liblzo2-2 \
      libc6-dev-armel-cross=2.39-0ubuntu8cross1 \
 && rm -rf /var/lib/apt/lists/*

WORKDIR /work
