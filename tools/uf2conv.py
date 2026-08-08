#!/usr/bin/env python3
"""Convert UF2 firmware images to flat binary chunks + JSON manifest for the
browser emulator. Usage: uf2conv.py <out_dir> <in.uf2> [in2.uf2 ...]"""
import json
import struct
import sys
import os

UF2_MAGIC_START0 = 0x0A324655
UF2_MAGIC_START1 = 0x9E5D5157
UF2_MAGIC_END = 0x0AB16F30


def parse_uf2(path):
    chunks = {}  # base_addr -> bytearray
    with open(path, "rb") as f:
        data = f.read()
    assert len(data) % 512 == 0, f"{path}: not a multiple of 512"
    for off in range(0, len(data), 512):
        (m0, m1, flags, addr, size, _blk, _nblk, _fam) = struct.unpack(
            "<IIIIIIII", data[off : off + 32]
        )
        assert m0 == UF2_MAGIC_START0 and m1 == UF2_MAGIC_START1, f"{path}: bad magic"
        payload = data[off + 32 : off + 32 + size]
        # merge into contiguous chunk map
        placed = False
        for base in list(chunks):
            c = chunks[base]
            if addr == base + len(c):
                c.extend(payload)
                placed = True
                break
            if addr + size == base:
                chunks[addr] = bytearray(payload) + c
                del chunks[base]
                placed = True
                break
        if not placed:
            chunks[addr] = bytearray(payload)
    return chunks


def main():
    out_dir = sys.argv[1]
    os.makedirs(out_dir, exist_ok=True)
    manifest = {"images": []}
    for path in sys.argv[2:]:
        name = os.path.splitext(os.path.basename(path))[0]
        chunks = parse_uf2(path)
        files = []
        for i, (base, data) in enumerate(sorted(chunks.items())):
            fname = f"{name}.{i}.bin"
            with open(os.path.join(out_dir, fname), "wb") as f:
                f.write(data)
            files.append({"addr": base, "file": fname, "len": len(data)})
            print(f"{path}: chunk 0x{base:08x} +{len(data)} bytes -> {fname}")
        manifest["images"].append({"name": name, "chunks": files})
    with open(os.path.join(out_dir, "manifest.json"), "w") as f:
        json.dump(manifest, f, indent=2)


if __name__ == "__main__":
    main()
