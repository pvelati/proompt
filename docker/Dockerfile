# Container image that packages Proompt's prebuilt standalone binary.
#
# The binary is built and verified statically linked by the `standalone` CI job
# (musl on Linux). This Dockerfile only packages it into an OCI image; it does
# not compile Rust. The build context must contain the binary named `proompt`.
#
# The release workflow stages it for you. To build locally, copy a binary from a
# GitHub Release into this directory first:
#
#   cp /path/to/proompt . && docker build -f docker/Dockerfile -t proompt .
FROM scratch

LABEL org.opencontainers.image.title="proompt"
LABEL org.opencontainers.image.description="Local-first Rust CLI for model-aware AI instruction engineering and token-efficient prompt optimization."
LABEL org.opencontainers.image.licenses="Apache-2.0"
LABEL org.opencontainers.image.source="https://github.com/pvelati/proompt"

COPY proompt /usr/local/bin/proompt

ENTRYPOINT ["/usr/local/bin/proompt"]