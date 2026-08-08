#!/usr/bin/env python3
"""Static analysis of a .wasm module — no wabt, no external deps.

There is no wasm runtime on the usual dev box here, so this is how the browser
build gets inspected at all: section breakdown, function sizes, which post-MVP
features the codegen actually used, and an opcode histogram for a named
function (the emulator's hot loop, normally).

    python3 tools/wasmstat.py web/baomulator.wasm
    python3 tools/wasmstat.py web/baomulator.wasm --top 25
    python3 tools/wasmstat.py web/baomulator.wasm --func emu_run
    python3 tools/wasmstat.py old.wasm --diff web/baomulator.wasm
"""

import argparse
import collections
import sys

SECTIONS = {0: "custom", 1: "type", 2: "import", 3: "function", 4: "table",
            5: "memory", 6: "global", 7: "export", 8: "start", 9: "elem",
            10: "code", 11: "data", 12: "datacount"}

EXTERNKIND = ["func", "table", "mem", "global", "tag"]


class Reader:
    def __init__(self, data, pos=0):
        self.d = data
        self.p = pos

    def u8(self):
        v = self.d[self.p]
        self.p += 1
        return v

    def uleb(self):
        r = s = 0
        while True:
            b = self.d[self.p]
            self.p += 1
            r |= (b & 0x7F) << s
            if not b & 0x80:
                return r
            s += 7

    def sleb(self):
        r = s = 0
        while True:
            b = self.d[self.p]
            self.p += 1
            r |= (b & 0x7F) << s
            s += 7
            if not b & 0x80:
                if b & 0x40 and s < 64:
                    r -= 1 << s
                return r

    def bytes(self, n):
        v = self.d[self.p:self.p + n]
        self.p += n
        return v

    def name(self):
        return self.bytes(self.uleb()).decode("utf-8", "replace")


class Module:
    def __init__(self, data):
        assert data[:4] == b"\0asm", "not a wasm module"
        self.data = data
        self.sections = []          # (id, name, size, body_start, body_end)
        self.imports = []           # (module, field, kind)
        self.exports = []           # (name, kind, index)
        self.func_bodies = []       # (func_index, start, end)
        self.names = {}             # func index -> name
        self.mem = None             # (initial_pages, max_pages or None)
        self.data_bytes = 0
        self.data_segs = 0
        self.globals = 0
        self.types = 0
        self.elem_entries = 0
        self._parse()

    def _parse(self):
        d = self.data
        r = Reader(d, 8)
        while r.p < len(d):
            sid = r.u8()
            size = r.uleb()
            start = r.p
            end = start + size
            nm = SECTIONS.get(sid, f"?{sid}")
            if sid == 0:
                cr = Reader(d, start)
                nm = "custom:" + cr.name()
                if nm == "custom:name":
                    self._parse_names(cr, end)
            self.sections.append((sid, nm, size, start, end))
            body = Reader(d, start)
            try:
                if sid == 1:
                    self.types = body.uleb()
                elif sid == 2:
                    for _ in range(body.uleb()):
                        m, f = body.name(), body.name()
                        k = body.u8()
                        self.imports.append((m, f, EXTERNKIND[k] if k < 5 else k))
                        if k == 0:
                            body.uleb()
                        elif k == 1:
                            body.u8()
                            lim = body.u8()
                            body.uleb()
                            if lim:
                                body.uleb()
                        elif k == 2:
                            lim = body.u8()
                            body.uleb()
                            if lim:
                                body.uleb()
                        elif k == 3:
                            body.u8()
                            body.u8()
                elif sid == 5:
                    for _ in range(body.uleb()):
                        lim = body.u8()
                        init = body.uleb()
                        mx = body.uleb() if lim & 1 else None
                        self.mem = (init, mx)
                elif sid == 6:
                    self.globals = body.uleb()
                elif sid == 7:
                    for _ in range(body.uleb()):
                        n = body.name()
                        k = body.u8()
                        self.exports.append((n, EXTERNKIND[k] if k < 5 else k,
                                             body.uleb()))
                elif sid == 9:
                    self.elem_entries = body.uleb()
                elif sid == 10:
                    n = body.uleb()
                    nimp = sum(1 for i in self.imports if i[2] == "func")
                    for i in range(n):
                        sz = body.uleb()
                        self.func_bodies.append((nimp + i, body.p, body.p + sz))
                        body.p += sz
                elif sid == 11:
                    self.data_segs = body.uleb()
                    for _ in range(self.data_segs):
                        flags = body.uleb()
                        if flags == 2:
                            body.uleb()
                        if flags != 1:
                            while body.u8() != 0x0B:   # skip init expr
                                pass
                        ln = body.uleb()
                        self.data_bytes += ln
                        body.p += ln
            except Exception as e:
                print(f"  (warn: section {nm} parse stopped: {e})",
                      file=sys.stderr)
            r.p = end

    def _parse_names(self, r, end):
        while r.p < end:
            sub = r.u8()
            sz = r.uleb()
            stop = r.p + sz
            if sub == 1:
                for _ in range(r.uleb()):
                    idx = r.uleb()
                    self.names[idx] = r.name()
            r.p = stop

    def func_name(self, idx):
        if idx in self.names:
            return self.names[idx]
        for n, k, i in self.exports:
            if k == "func" and i == idx:
                return n + " (export)"
        return f"func[{idx}]"


# ---- opcode tables (enough to classify, not to disassemble faithfully) ----

FEATURE_OPS = {
    0xC0: "sign-ext (i32.extend8_s)", 0xC1: "sign-ext (i32.extend16_s)",
    0xC2: "sign-ext (i64.extend8_s)", 0xC3: "sign-ext (i64.extend16_s)",
    0xC4: "sign-ext (i64.extend32_s)",
}
FC_OPS = {0: "sat-trunc", 1: "sat-trunc", 2: "sat-trunc", 3: "sat-trunc",
          4: "sat-trunc", 5: "sat-trunc", 6: "sat-trunc", 7: "sat-trunc",
          8: "bulk-memory (memory.init)", 9: "bulk-memory (data.drop)",
          10: "bulk-memory (memory.copy)", 11: "bulk-memory (memory.fill)",
          12: "bulk-memory (table.init)", 13: "bulk-memory (elem.drop)",
          14: "bulk-memory (table.copy)", 15: "reference-types (table.grow)",
          16: "reference-types (table.size)", 17: "reference-types (table.fill)"}

# opcode -> mnemonic, for the histogram. Only the common integer/control/memory
# space; anything unlisted is reported by its hex byte.
MNEM = {
    0x00: "unreachable", 0x01: "nop", 0x02: "block", 0x03: "loop", 0x04: "if",
    0x05: "else", 0x0B: "end", 0x0C: "br", 0x0D: "br_if", 0x0E: "br_table",
    0x0F: "return", 0x10: "call", 0x11: "call_indirect", 0x1A: "drop",
    0x1B: "select", 0x20: "local.get", 0x21: "local.set", 0x22: "local.tee",
    0x23: "global.get", 0x24: "global.set",
    0x28: "i32.load", 0x29: "i64.load", 0x2C: "i32.load8_s",
    0x2D: "i32.load8_u", 0x2E: "i32.load16_s", 0x2F: "i32.load16_u",
    0x36: "i32.store", 0x37: "i64.store", 0x3A: "i32.store8",
    0x3B: "i32.store16", 0x3F: "memory.size", 0x40: "memory.grow",
    0x41: "i32.const", 0x42: "i64.const",
    0x45: "i32.eqz", 0x46: "i32.eq", 0x47: "i32.ne", 0x48: "i32.lt_s",
    0x49: "i32.lt_u", 0x4A: "i32.gt_s", 0x4B: "i32.gt_u", 0x4C: "i32.le_s",
    0x4D: "i32.le_u", 0x4E: "i32.ge_s", 0x4F: "i32.ge_u",
    0x50: "i64.eqz", 0x51: "i64.eq", 0x52: "i64.ne",
    0x67: "i32.clz", 0x68: "i32.ctz", 0x69: "i32.popcnt", 0x6A: "i32.add",
    0x6B: "i32.sub", 0x6C: "i32.mul", 0x6D: "i32.div_s", 0x6E: "i32.div_u",
    0x6F: "i32.rem_s", 0x70: "i32.rem_u", 0x71: "i32.and", 0x72: "i32.or",
    0x73: "i32.xor", 0x74: "i32.shl", 0x75: "i32.shr_s", 0x76: "i32.shr_u",
    0x77: "i32.rotl", 0x78: "i32.rotr",
    0x7C: "i64.add", 0x7D: "i64.sub", 0x7E: "i64.mul",
    0xA7: "i32.wrap_i64", 0xAC: "i64.extend_i32_s", 0xAD: "i64.extend_i32_u",
}

# operand shapes: how many immediates and of what kind, so the scanner can walk
IMM_ULEB1 = {0x0C, 0x0D, 0x10, 0x20, 0x21, 0x22, 0x23, 0x24, 0xD0}
IMM_ULEB2 = {0x28, 0x29, 0x2A, 0x2B, 0x2C, 0x2D, 0x2E, 0x2F, 0x30, 0x31,
             0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x3B,
             0x3C, 0x3D, 0x3E, 0x11}
BLOCKTYPE = {0x02, 0x03, 0x04}


def scan_body(d, start, end, hist=None, feats=None):
    """Walk a code body counting opcodes. Best-effort: unknown opcodes with
    immediates would desync, so the tables above cover everything rustc emits
    for this crate (verified: the walk lands exactly on `end`)."""
    r = Reader(d, start)
    r.uleb()                       # local decl count
    r.p = start
    nlocal = r.uleb()
    for _ in range(nlocal):
        r.uleb()
        r.u8()
    while r.p < end:
        op = r.u8()
        if hist is not None:
            hist[MNEM.get(op, f"0x{op:02x}")] += 1
        if feats is not None and op in FEATURE_OPS:
            feats[FEATURE_OPS[op]] += 1
        if op in BLOCKTYPE:
            bt = r.u8()
            if bt not in (0x40, 0x7F, 0x7E, 0x7D, 0x7C, 0x70, 0x6F):
                r.p -= 1
                r.sleb()
        elif op in IMM_ULEB1:
            r.uleb()
        elif op in IMM_ULEB2:
            r.uleb()
            r.uleb()
        elif op == 0x0E:           # br_table
            n = r.uleb()
            for _ in range(n + 1):
                r.uleb()
        elif op == 0x41:
            r.sleb()
        elif op == 0x42:
            r.sleb()
        elif op in (0x43,):
            r.p += 4
        elif op in (0x44,):
            r.p += 8
        elif op in (0x3F, 0x40):
            r.u8()
        elif op == 0x1C:           # select t*
            for _ in range(r.uleb()):
                r.u8()
        elif op == 0xFC:
            sub = r.uleb()
            if feats is not None and sub in FC_OPS:
                feats[FC_OPS[sub]] += 1
            if hist is not None:
                hist[f"0xfc:{sub}"] += 1
            if sub in (8, 12):
                r.uleb()
                r.uleb()
            elif sub in (9, 11, 13, 15, 16, 17):
                r.uleb()
            elif sub in (10, 14):
                r.uleb()
                r.uleb()
        elif op == 0xFD:           # simd
            sub = r.uleb()
            if feats is not None:
                feats["simd128"] += 1
            if sub in range(0, 12):     # v128 loads/stores take memarg
                r.uleb()
                r.uleb()
            if sub == 12:
                r.p += 16
    return r.p == end


def report(m, path, top, funcname):
    total = len(m.data)
    print(f"== {path} — {total:,} bytes ==")
    print()
    print(f"{'section':<24}{'bytes':>10}  {'%':>6}")
    for sid, nm, size, s, e in m.sections:
        print(f"{nm:<24}{size:>10,}  {100*size/total:>5.1f}%")
    print()
    nimp = sum(1 for i in m.imports if i[2] == "func")
    print(f"imports           {len(m.imports)} ({nimp} functions)")
    for mo, f, k in m.imports[:10]:
        print(f"    {k:<7} {mo}.{f}")
    print(f"types             {m.types}")
    print(f"functions         {len(m.func_bodies)} defined")
    print(f"exports           {len(m.exports)} "
          f"({sum(1 for e in m.exports if e[1]=='func')} functions)")
    print(f"globals           {m.globals}")
    print(f"elem entries      {m.elem_entries} (indirect-call table)")
    print(f"data              {m.data_bytes:,} bytes in {m.data_segs} segments")
    if m.mem:
        init, mx = m.mem
        print(f"memory            initial {init} pages = "
              f"{init*64} KiB, max {mx if mx is not None else 'unbounded'}")
    print()

    sizes = sorted(((e - s, i) for i, s, e in m.func_bodies), reverse=True)
    code = sum(sz for sz, _ in sizes)
    print(f"code bodies       {code:,} bytes total, "
          f"median {sizes[len(sizes)//2][0]:,}, largest {sizes[0][0]:,}")
    print()
    print(f"top {top} functions by code size:")
    for sz, idx in sizes[:top]:
        print(f"  {sz:>7,}  {100*sz/code:>5.1f}%  {m.func_name(idx)}")
    print()

    feats = collections.Counter()
    ok = True
    for i, s, e in m.func_bodies:
        ok &= scan_body(m.data, s, e, None, feats)
    print("post-MVP features actually emitted:")
    if feats:
        for k, v in feats.most_common():
            print(f"  {k}: {v}")
    else:
        print("  none — pure MVP wasm (no sign-ext, no bulk-memory, no SIMD)")
    if not ok:
        print("  (note: opcode walk desynced in at least one body; "
              "feature counts are a lower bound)")
    print()

    if funcname:
        want = [i for i, s, e in m.func_bodies
                if funcname in m.func_name(i)]
        for idx in want[:4]:
            s, e = next((s, e) for i, s, e in m.func_bodies if i == idx)
            hist = collections.Counter()
            exact = scan_body(m.data, s, e, hist, None)
            n = sum(hist.values())
            print(f"-- {m.func_name(idx)}: {e-s:,} bytes, {n:,} instructions"
                  f"{'' if exact else '  (WALK DESYNCED)'}")
            for k, v in hist.most_common(22):
                print(f"     {v:>6}  {100*v/n:>5.1f}%  {k}")
            print()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("wasm")
    ap.add_argument("--top", type=int, default=20)
    ap.add_argument("--func", default="", help="opcode histogram for functions "
                                               "whose name contains this")
    ap.add_argument("--diff", default="", help="second module to compare against")
    args = ap.parse_args()

    a = Module(open(args.wasm, "rb").read())
    report(a, args.wasm, args.top, args.func)

    if args.diff:
        b = Module(open(args.diff, "rb").read())
        report(b, args.diff, args.top, args.func)
        print("== delta ==")
        print(f"{'section':<24}{'A':>10}{'B':>10}{'delta':>10}")
        sa = {n: s for _, n, s, _, _ in a.sections}
        sb = {n: s for _, n, s, _, _ in b.sections}
        for n in sorted(set(sa) | set(sb)):
            x, y = sa.get(n, 0), sb.get(n, 0)
            print(f"{n:<24}{x:>10,}{y:>10,}{y-x:>+10,}")
        print(f"{'TOTAL':<24}{len(a.data):>10,}{len(b.data):>10,}"
              f"{len(b.data)-len(a.data):>+10,}")
        print(f"{'functions':<24}{len(a.func_bodies):>10,}"
              f"{len(b.func_bodies):>10,}"
              f"{len(b.func_bodies)-len(a.func_bodies):>+10,}")


if __name__ == "__main__":
    main()
