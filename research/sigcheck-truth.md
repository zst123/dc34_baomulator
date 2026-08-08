# Kernel sigcheck ground truth (2026-08-07, sigcheck agent)

## Result: the signature IS valid — key slot 2 (`beta`) verifies.

An earlier pure-Python check failed because it (a) used the ed25519ph (dom2) flavor and
(b) hashed the image through EOF instead of `signed_len`. Both were wrong.

## Exact construction (matches bao1x-hal sigcheck.rs `validate_image`, aad_len > 0 path)

From `web/fw/xous.0.bin` (file offsets):
- sig      = xous[0x04:0x44]      (64-byte ed25519 signature)
- aad_len  = u32le @ 0x44 = 37    (>0 → FIDO2/WebAuthn flavor, NOT ed25519ph)
- aad      = xous[0x48:0x48+37]   = e30610e8a162115960fe1ec223e6529c9f4b6e80200dcb5e5c321c8af1e2b1bf0500000d53
- SealedFields header @ 0x84: version=0x100, magic="yumyBao3" (@0x88),
  **signed_len = u32le @ 0x90 = 0x30727c**, function_code @ 0x94 = 0x100 (Kernel), anti_rollback = 1
- image    = xous[0x84 : 0x84+signed_len]   (ends @ 0x307300; the LAST 0x1000 bytes of the
  0x308300-byte file are NOT covered by the signature)

Message (FIDO2):
- h512 = SHA-512(image) = 838dc265bf62fe4cecf7922d084019ab17880471fd38decb04edf1d19d9683fc
                           3004d6cef2bc7428ada6837a4e096c59186724dffc90e9cd53065f1a8d9820d5
- h256 = SHA-256(h512)
- msg  = aad || h256   (69 bytes)
- Standard RFC 8032 ed25519 verify (no dom2): k = SHA-512(R || A || msg) mod q,
  check s·B == R + k·A.

Pubkeys (from loader.0.bin sigblock @ 0xbc, 4× {pk[32], tag[4]}, stride 36):
- bao1: a87a5f98daabfb512fc3c2e5749b3beb192388d20160a7dd5888fb9da409523a → FAIL
- bao2: 79135dc667aff4f7d352b90328788ebf92c786782138b377370b15194e312888 → FAIL
- beta: 80979929edd04e40124b52cae9ae54b24bdff72a7b8a004c41065bd1402078a7 → **PASS**
- dev : 1c9beae32aeac87507c18094387eff1c74614282affd8152d871352edf3f58bb → FAIL

Script: /tmp/sigcheck_truth.py (pure-Python RFC 8032; EC code self-checked against
RFC 8032 test vector 1 — passes).

## Consequences for the emulator

1. The sigcheck is PASSABLE in emulation. Key slot 2 (`beta`) must pass; slots 0/1/3
   correctly fail. Note sigcheck.rs checks keys in ascending order and uses the FIRST
   passing key — emulation must not revoke slot 2 (one-way counter slots 124–127 must
   read 0 for valid keys) and the anti-rollback path must tolerate anti_rollback=1.
2. **combohash SHA-512 long-chain is EXONERATED**: the emulator's 6203-kick digest
   838dc265bf62fe4c… matches hashlib.sha512(xous[0x84:0x84+0x30727c]) exactly.
   The earlier "mismatch" vs d6e9e7cd5547cd7c… was an artifact of hashing through EOF
   (0x30827c bytes) instead of signed_len (0x30727c). Kick count ~6203 vs ~6210 is
   likewise explained (d6e9… was simply the wrong reference value).
3. The emulator-side failure is therefore downstream of the image SHA-512: the
   SHA-256(h512) step, the FIDO2 msg assembly, the ed25519-dalek verify_strict path
   (internal SHA-512(R||A||msg) — 133 bytes, 1 full block + 5-byte partial + padding —
   a prime suspect if it also rides combohash), or the fiat-curve25519 field arithmetic
   executing on the CPU (compressed-instruction decoder not covered by rv32diff).

---

# Root cause of the emulator-side failure (same day, confirmed)

**CPU JAL decode bug**: `src/cpu.rs:710` masked the JAL immediate with `0x7e0`
(correct for branches, imm[10:5]) instead of `0x7fe` (JAL imm[10:1] =
instr[30:21]). Any 32-bit `jal` with imm[4:1] != 0 jumped up to ±30 bytes off.
The loader booted anyway because its toolchain relaxed nearly all jumps to
c.j/c.jal — only 5 32-bit JALs execute per boot; 2 are misaligned:
0x6006733c (inside validate_image → corrupts verify-result handling → all 4
keys "fail") and 0x6006ac70 (the "memcmp16 die" patch site — the "junk die
address" was just the misdecoded target). tools/rvdis.py shared the bug
(it printed the same wrong targets as the emulator executed).

Evidence chain:
1. combohash full-kick transcript (CHLOG=1): every digest in the chain —
   4× image SHA-512, SHA-256(h512), and all four ed25519-internal
   SHA-512(R‖A‖msg) — matches hashlib exactly. Device and msg assembly
   exonerated.
2. Standalone RV32 KAT (kat/ crate, fiat u32 backend, same features as the
   loader build) on the emulator: with the JAL fix, the beta double-scalar
   verify equation `vartime_double_scalar_mul_basepoint(k, -A, s)` returns
   exactly R (= sig[0:32]). Bit-exact vs Python RFC 8032.
3. Full boot with the fix and with ALL THREE sigcheck-area lib.rs patches
   disabled: loader prints "*** Kernel signature check by key @ 1/1(    ) pq
   No PQ sig OK ***" and proceeds to swap init. The patches (incl.
   fido2-verify-force-ok, whose comment claimed the check "can never pass in
   emulation") were papering over JAL-bug corruption.

Fix: `src/cpu.rs:710` `(instr >> 20 & 0x7e0)` → `(instr >> 20 & 0x7fe)`
(one token; pinned by tests/cpu_smoke.rs::jal_low_imm_bits). Left to the
worktree owner to apply per the coordination rule; rvdis.py already fixed.
