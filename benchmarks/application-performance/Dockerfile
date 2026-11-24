FROM toolchain AS build
WORKDIR /src
COPY nginx/ ./
RUN --mount=type=cache,target=/ccache \
    export CCACHE_DIR=/ccache && ccache --zero-stats && \
    ./configure --prefix=/opt/nginx --error-log-path=stderr --with-cc="ccache cc" --with-ld-opt=-static \
        --without-http_rewrite_module --without-http_gzip_module && \
    make -j4 && make install DESTDIR=/rootfs && ccache --show-stats && \
    mkdir -p /rootfs/etc /rootfs/tmp && chmod 1777 /rootfs/tmp && \
    printf 'nobody:x:65534:65534:Nobody:/:/bin/false\n' >/rootfs/etc/passwd && \
    printf 'nogroup:x:65534:\n' >/rootfs/etc/group
FROM scratch
COPY --from=build /rootfs/ /
COPY nginx.conf /opt/nginx/conf/nginx.conf
USER 65534:65534
ENTRYPOINT ["/opt/nginx/sbin/nginx", "-g", "daemon off;"]
