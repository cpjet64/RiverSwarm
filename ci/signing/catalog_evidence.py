"""Read the certificate order in a returned PKCS#7 catalog for diagnostics."""

import hashlib
import sys
from pathlib import Path


SIGNED_DATA = bytes.fromhex("2A864886F70D010702")
MICROSOFT_CTL = bytes.fromhex("2B0601040182370A01")


def field(data, pos, limit, tag):
    """Return the start and end of one definite-length DER field."""
    if pos + 2 > limit or data[pos] != tag:
        raise ValueError("unexpected ASN.1 field")
    size = data[pos + 1]
    start = pos + 2
    if size >= 128:
        count = size & 127
        if count not in range(1, 5) or start + count > limit or not data[start]:
            raise ValueError("invalid ASN.1 length")
        size = int.from_bytes(data[start : start + count], "big")
        if size < 128:
            raise ValueError("nonminimal ASN.1 length")
        start += count
    if size > limit - start:
        raise ValueError("truncated ASN.1 field")
    return start, start + size


def certificate_bag(data):
    pos, end = field(data, 0, len(data), 0x30)
    oid, pos = field(data, pos, end, 0x06)
    if data[oid:pos] != SIGNED_DATA or end != len(data):
        raise ValueError("expected one PKCS#7 SignedData")
    pos, wrapper_end = field(data, pos, end, 0xA0)
    pos, signed_end = field(data, pos, wrapper_end, 0x30)
    if signed_end != end or wrapper_end != end:
        raise ValueError("unexpected SignedData wrapper")
    _, pos = field(data, pos, end, 0x02)  # version
    _, pos = field(data, pos, end, 0x31)  # digestAlgorithms
    content, pos = field(data, pos, end, 0x30)
    oid, oid_end = field(data, content, pos, 0x06)
    if data[oid:oid_end] != MICROSOFT_CTL:
        raise ValueError("unexpected encapsulated content type")
    begin, finish = field(data, pos, end, 0xA0)  # certificates [0] IMPLICIT
    certificates = []
    pos = begin
    while pos < finish:
        if len(certificates) >= 32:
            raise ValueError("certificate limit exceeded")
        _, next_pos = field(data, pos, finish, 0x30)
        certificates.append(data[pos:next_pos])
        pos = next_pos
    if not certificates:
        raise ValueError("empty certificate bag")
    return certificates


def main(path):
    with path.open("rb") as stream:
        data = stream.read(4 * 1024 * 1024 + 1)
    if len(data) > 4 * 1024 * 1024:
        raise ValueError("diagnostic size limit exceeded")
    certificates = certificate_bag(data)
    digests = ",".join(hashlib.sha256(cert).hexdigest() for cert in certificates)
    order = certificates == sorted(certificates)
    print(f"Catalog certificates={len(certificates)} DER-ordered={order} SHA256=[{digests}]")


if __name__ == "__main__":
    try:
        main(Path(sys.argv[1]))
    except (ValueError, OSError) as error:
        print(f"Catalog certificate-order evidence unavailable ({type(error).__name__}).")
        sys.exit(1)
