#!/usr/bin/env python3
"""Differential test: random RV32IM instruction streams, Python model vs
emulator trace output. Usage: rv32diff.py > /tmp/cases.txt; then the
`difftest` Rust bin executes them and compares."""
import random

random.seed(42)

OPS = ["add", "sub", "mul", "mulh", "mulhsu", "mulhu", "div", "divu", "rem", "remu",
       "and", "or", "xor", "sll", "srl", "sra", "slt", "sltu",
       "addi", "andi", "ori", "xori", "slli", "srli", "srai", "slti", "sltiu"]

def rand_reg():
    return random.randint(1, 15)

def rand_val():
    choice = random.random()
    if choice < 0.3:
        return random.randint(-10, 10)
    if choice < 0.6:
        return random.randint(0, 0xffffffff)
    return random.choice([0, 1, 0x7fffffff, 0x80000000, 0xffffffff, 0xfffffffe, 0x40000000])

def gen_case(n):
    """Emit: initial reg values, instruction list, expected finals (python model)."""
    regs = [0] * 32
    init = {}
    for r in range(1, 16):
        v = rand_val() & 0xffffffff
        regs[r] = v
        init[r] = v
    instrs = []
    snaps = []
    for _ in range(n):
        op = random.choice(OPS)
        rd, rs1, rs2 = rand_reg(), rand_reg(), rand_reg()
        if op in ("addi","andi","ori","xori","slli","srli","srai","slti","sltiu"):
            imm = random.randint(0, 31) if op in ("slli", "srli", "srai") else (rand_val() & 0xfff)
            instrs.append((op, rd, rs1, imm))
            a = regs[rs1]
            simm = imm if imm < 0x800 else imm - 0x1000  # hardware sign-extends imm12
            uimm = simm & 0xffffffff
            if op == "addi":
                regs[rd] = (a + simm) & 0xffffffff
            elif op == "andi":
                regs[rd] = a & uimm
            elif op == "ori":
                regs[rd] = a | uimm
            elif op == "xori":
                regs[rd] = a ^ uimm
            elif op == "slli":
                regs[rd] = (a << (imm & 31)) & 0xffffffff
            elif op == "srli":
                regs[rd] = (a >> (imm & 31)) & 0xffffffff
            elif op == "srai":
                regs[rd] = (((a ^ 0x80000000) - 0x80000000) >> (imm & 31)) & 0xffffffff
            elif op == "slti":
                sa = ((a ^ 0x80000000) - 0x80000000)
                regs[rd] = 1 if sa < simm else 0
            elif op == "sltiu":
                regs[rd] = 1 if a < uimm else 0
        else:
            instrs.append((op, rd, rs1, rs2))
            a, b = regs[rs1], regs[rs2]
            sa = ((a ^ 0x80000000) - 0x80000000)
            sb = ((b ^ 0x80000000) - 0x80000000)
            if op == "add":
                regs[rd] = (a + b) & 0xffffffff
            elif op == "sub":
                regs[rd] = (a - b) & 0xffffffff
            elif op == "mul":
                regs[rd] = (a * b) & 0xffffffff
            elif op == "mulh":
                regs[rd] = ((sa * sb) >> 32) & 0xffffffff
            elif op == "mulhsu":
                regs[rd] = ((sa * b) >> 32) & 0xffffffff
            elif op == "mulhu":
                regs[rd] = ((a * b) >> 32) & 0xffffffff
            elif op == "div":
                if b == 0:
                    regs[rd] = 0xffffffff
                elif a == 0x80000000 and b == 0xffffffff:
                    regs[rd] = a
                else:
                    regs[rd] = (abs(sa) // abs(sb) * (1 if (sa >= 0) == (sb >= 0) else -1)) & 0xffffffff
            elif op == "divu":
                regs[rd] = 0xffffffff if b == 0 else (a // b) & 0xffffffff
            elif op == "rem":
                if b == 0:
                    regs[rd] = a
                elif a == 0x80000000 and b == 0xffffffff:
                    regs[rd] = 0
                else:
                    regs[rd] = (abs(sa) % abs(sb) * (1 if sa >= 0 else -1)) & 0xffffffff
            elif op == "remu":
                regs[rd] = a if b == 0 else (a % b) & 0xffffffff
            elif op == "and":
                regs[rd] = a & b
            elif op == "or":
                regs[rd] = a | b
            elif op == "xor":
                regs[rd] = a ^ b
            elif op == "sll":
                regs[rd] = (a << (b & 31)) & 0xffffffff
            elif op == "srl":
                regs[rd] = (a >> (b & 31)) & 0xffffffff
            elif op == "sra":
                regs[rd] = (sa >> (b & 31)) & 0xffffffff
            elif op == "slt":
                regs[rd] = 1 if sa < sb else 0
            elif op == "sltu":
                regs[rd] = 1 if a < b else 0
        snaps.append(list(regs))
    # emit
    print("CASE")
    for r, v in sorted(init.items()):
        print(f"INIT {r} {v:#x}")
    for ins, snap in zip(instrs, snaps):
        print("INS", *ins)
        for r in range(1, 16):
            print(f"EXPECT {r} {snap[r] & 0xffffffff:#x}")
        print("STEP")
    print("ENDCASE")

for _ in range(200):
    gen_case(40)
