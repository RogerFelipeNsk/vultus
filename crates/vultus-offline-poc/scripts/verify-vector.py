#!/usr/bin/env python3
"""Independently reconstruct COSE Sig_structure and verify its public ES256 vector."""

from pathlib import Path
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[1]
VECTOR = ROOT / "vectors" / "es256-v1.txt"
SPKI_P256_PREFIX = bytes.fromhex(
    "3059301306072a8648ce3d020106082a8648ce3d030107034200"
)


def read_vector():
    values = {}
    for line in VECTOR.read_text(encoding="ascii").splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        key, value = line.split("=", 1)
        values[key] = bytes.fromhex(value) if key != "domain" else value
    return values


def cbor_head(major, length):
    if length < 24:
        return bytes([(major << 5) | length])
    if length <= 0xFF:
        return bytes([(major << 5) | 24, length])
    if length <= 0xFFFF:
        return bytes([(major << 5) | 25]) + length.to_bytes(2, "big")
    if length <= 0xFFFFFFFF:
        return bytes([(major << 5) | 26]) + length.to_bytes(4, "big")
    return bytes([(major << 5) | 27]) + length.to_bytes(8, "big")


def cbor_bytes(value):
    return cbor_head(2, len(value)) + value


def cbor_text(value):
    encoded = value.encode("ascii")
    return cbor_head(3, len(encoded)) + encoded


def cbor_array(values):
    return cbor_head(4, len(values)) + b"".join(values)


def der_integer(raw):
    value = raw.lstrip(b"\x00") or b"\x00"
    if value[0] & 0x80:
        value = b"\x00" + value
    return b"\x02" + bytes([len(value)]) + value


def der_signature(raw_signature):
    if len(raw_signature) != 64:
        raise ValueError("COSE ES256 signature must be exactly 64-byte r||s")
    r = der_integer(raw_signature[:32])
    s = der_integer(raw_signature[32:])
    body = r + s
    if len(body) >= 128:
        raise ValueError("unexpected long-form DER sequence")
    return b"\x30" + bytes([len(body)]) + body


def main():
    vector = read_vector()
    public_sec1 = vector["public_key_sec1"]
    if len(public_sec1) != 65 or public_sec1[0] != 4:
        raise ValueError("expected uncompressed P-256 public key")
    if len(vector["protected_header"]) == 0:
        raise ValueError("protected header cannot be empty")

    reconstructed = cbor_array(
        [
            cbor_text("Signature1"),
            cbor_bytes(vector["protected_header"]),
            cbor_bytes(vector["external_aad"]),
            cbor_bytes(vector["payload"]),
        ]
    )
    if reconstructed != vector["sig_structure"]:
        raise ValueError("stored Sig_structure differs from independently reconstructed bytes")

    with tempfile.TemporaryDirectory(prefix="vultus-es256-vector-") as temp_dir:
        temp = Path(temp_dir)
        public_der = temp / "public.der"
        signature_der = temp / "signature.der"
        message = temp / "sig-structure.bin"
        public_der.write_bytes(SPKI_P256_PREFIX + public_sec1)
        signature_der.write_bytes(der_signature(vector["signature_r_s"]))
        message.write_bytes(reconstructed)
        completed = subprocess.run(
            [
                "openssl",
                "dgst",
                "-sha256",
                "-verify",
                str(public_der),
                "-keyform",
                "DER",
                "-signature",
                str(signature_der),
                str(message),
            ],
            check=True,
            capture_output=True,
            text=True,
        )
        print(completed.stdout.strip())
        print("sig_structure=independently_reconstructed_and_exact")
        print("signature_conversion=COSE_raw_rs_to_DER_only")


if __name__ == "__main__":
    main()
