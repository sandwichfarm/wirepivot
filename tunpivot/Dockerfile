# tun2proxy v0.8.8, pinned by index digest (linux/amd64 and linux/arm64).
FROM ghcr.io/tun2proxy/tun2proxy-alpine:v0.8.8@sha256:a9a64822d5de2b4beacd53af6f8075e8708c4409192f4b2f7005f7e9a856c6e6
LABEL org.opencontainers.image.source="https://github.com/sandwichfarm/wirepivot" \
      org.opencontainers.image.description="Send all TCP traffic of attached containers through a wirepivot gateway"
RUN apk add --no-cache dnsmasq iproute2 iptables ip6tables iptables-legacy && mkdir -p /run/tunpivot
COPY tunpivot.sh /usr/local/bin/tunpivot
HEALTHCHECK --interval=10s --timeout=5s --start-period=30s --retries=3 CMD ["/usr/local/bin/tunpivot", "health"]
ENTRYPOINT ["/usr/local/bin/tunpivot"]
