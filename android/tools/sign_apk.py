#!/usr/bin/env python3
"""APK に署名する(APK Signature Scheme v2、RSA 2048 以上 + SHA-256)

使い方: sign_apk.py <未署名.apk> <鍵.p12> <パスワード> <出力.apk>
Android の公式ツール(apksigner)を使えない環境向け。Python の cryptography だけで動く。
"""
import hashlib, struct, sys, zipfile, io
from cryptography.hazmat.primitives.serialization import pkcs12, Encoding, PublicFormat
from cryptography.hazmat.primitives.asymmetric import padding
from cryptography.hazmat.primitives import hashes

SIG_RSA_PKCS1_SHA256 = 0x0103
V2_ID = 0x7109871A
MAGIC = b"APK Sig Block 42"

def lp(b: bytes) -> bytes:
    return struct.pack("<I", len(b)) + b

def find_eocd(data: bytes) -> int:
    i = data.rfind(b"PK\x05\x06", max(0, len(data) - 65557))
    if i < 0:
        raise SystemExit("ZIP の終わりが見つかりません")
    return i

def strip_old(data: bytes) -> bytes:
    """古い署名(META-INF の署名ファイルと署名ブロック)を外す"""
    eocd = find_eocd(data)
    cd_off = struct.unpack_from("<I", data, eocd + 16)[0]
    if data[cd_off - 16:cd_off] == MAGIC:
        raise SystemExit("すでに署名ブロックがあります。未署名の APK を渡してください")
    zin = zipfile.ZipFile(io.BytesIO(data))
    names = [n for n in zin.namelist() if n.upper().startswith("META-INF/") and n.upper().rsplit(".", 1)[-1] in ("SF", "RSA", "DSA", "EC")]
    if not names and "META-INF/MANIFEST.MF" not in zin.namelist():
        return data
    raise SystemExit("v1 の署名が入っています。未署名の APK を渡してください")

def chunk_digest(parts) -> bytes:
    digests = []
    for p in parts:
        for i in range(0, len(p), 1 << 20):
            c = p[i:i + (1 << 20)]
            digests.append(hashlib.sha256(b"\xa5" + struct.pack("<I", len(c)) + c).digest())
    return hashlib.sha256(b"\x5a" + struct.pack("<I", len(digests)) + b"".join(digests)).digest()

def main():
    src, p12, pw, out = sys.argv[1:5]
    data = strip_old(open(src, "rb").read())
    key, cert, _ = pkcs12.load_key_and_certificates(open(p12, "rb").read(), pw.encode())
    eocd = find_eocd(data)
    cd_off = struct.unpack_from("<I", data, eocd + 16)[0]
    entries, cd, end = data[:cd_off], data[cd_off:eocd], data[eocd:]
    digest = chunk_digest([entries, cd, end])

    cert_der = cert.public_bytes(Encoding.DER)
    signed_data = (
        lp(lp(struct.pack("<I", SIG_RSA_PKCS1_SHA256) + lp(digest)))  # digests
        + lp(lp(cert_der))                                            # certificates
        + lp(b"")                                                     # additional attributes
    )
    sig = key.sign(signed_data, padding.PKCS1v15(), hashes.SHA256())
    pub = key.public_key().public_bytes(Encoding.DER, PublicFormat.SubjectPublicKeyInfo)
    signer = lp(signed_data) + lp(lp(struct.pack("<I", SIG_RSA_PKCS1_SHA256) + lp(sig))) + lp(pub)
    value = lp(lp(signer))
    pair = struct.pack("<Q", 4 + len(value)) + struct.pack("<I", V2_ID) + value
    size = len(pair) + 8 + 16
    block = struct.pack("<Q", size) + pair + struct.pack("<Q", size) + MAGIC

    new_end = bytearray(end)
    struct.pack_into("<I", new_end, 16, cd_off + len(block))
    open(out, "wb").write(entries + block + cd + bytes(new_end))
    print(f"署名しました: {out}({len(entries) + len(block) + len(cd) + len(end)} バイト)")

if __name__ == "__main__":
    main()
