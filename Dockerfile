# Package verified release binaries. No Rust compilation is needed for an image-only change.
FROM gcr.io/distroless/static-debian12@sha256:afa5c872c891853ca7fcf1f12c3edb23f7eeef36189728842dd51042ff57f7ab
ARG TARGETARCH
LABEL org.opencontainers.image.source="https://github.com/sandwichfarm/wirepivot"
COPY packages/${TARGETARCH}/wirepivot packages/${TARGETARCH}/wireproxy /usr/local/bin/
COPY examples/WIREPROXY-LICENSE /usr/share/doc/wireproxy/LICENSE
USER 65532:65532
EXPOSE 1080
ENTRYPOINT ["/usr/local/bin/wirepivot"]
CMD ["serve", "/etc/wirepivot/gateway.toml"]
