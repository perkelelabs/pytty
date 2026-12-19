# BASE with the certificates of PYTTY_EXTRA_CA_CERTS (extra-ca.pem in the build context) in its
# trust store, for base_image of scripts/ci/lib.sh. Fedora reads the ca-trust anchors. The
# Ubuntu base images have no CA bundle: the file is the bundle until a later `apt-get install
# ca-certificates` makes the bundle, which then contains the file of /usr/local/share.
ARG BASE
FROM ${BASE}
COPY extra-ca.pem /tmp/
RUN if [ -d /etc/pki/ca-trust/source/anchors ]; then \
        cp /tmp/extra-ca.pem /etc/pki/ca-trust/source/anchors/pytty-extra-ca.pem && update-ca-trust; \
    else \
        mkdir -p /usr/local/share/ca-certificates /etc/ssl/certs \
        && cp /tmp/extra-ca.pem /usr/local/share/ca-certificates/pytty-extra-ca.crt \
        && cp /tmp/extra-ca.pem /etc/ssl/certs/ca-certificates.crt; \
    fi \
    && rm /tmp/extra-ca.pem
