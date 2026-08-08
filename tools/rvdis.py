#!/usr/bin/env python3
"""Minimal RV32IMA+C disassembler, sufficient for loader/kernel debugging."""
import struct, sys

R = ["zero","ra","sp","gp","tp","t0","t1","t2","s0","s1","a0","a1","a2","a3","a4","a5",
     "a6","a7","s2","s3","s4","s5","s6","s7","s8","s9","s10","s11","t3","t4","t5","t6"]
RP = R[8:16]

def sext(v, bits):
    v &= (1 << bits) - 1
    return v - (1 << bits) if v & (1 << (bits - 1)) else v

def d16(cu, pc):
    op = cu & 3; f3 = (cu >> 13) & 7
    if op == 0:
        if f3 == 0:  # c.addi4spn
            imm = ((cu>>1)&0x3c0)|((cu>>7)&0x30)|((cu>>2)&8)|((cu>>4)&4)
            return f"c.addi4spn {RP[(cu>>2)&7]}, sp, {imm:#x}"
        if f3 == 2:  # c.lw
            imm = ((cu<<1)&0x40)|((cu>>7)&0x38)|((cu>>4)&4)
            return f"c.lw {RP[(cu>>2)&7]}, {imm:#x}({RP[(cu>>7)&7]})"
        if f3 == 6:
            imm = ((cu<<1)&0x40)|((cu>>7)&0x38)|((cu>>4)&4)
            return f"c.sw {RP[(cu>>2)&7]}, {imm:#x}({RP[(cu>>7)&7]})"
    if op == 1:
        imm = sext(((cu>>2)&0x1f)|((cu>>7)&0x20), 6)
        rd = (cu>>7)&31
        if f3 == 0: return f"c.addi {R[rd]}, {imm}"
        if f3 == 1 or f3 == 5:
            v=((cu>>1)&0x800)|((cu>>7)&0x10)|((cu>>1)&0x300)|((cu<<2)&0x400)|((cu>>1)&0x40)|((cu<<1)&0x80)|((cu>>2)&0xe)|((cu<<3)&0x20)
            t = pc + sext(v, 12)
            return f"{'c.jal' if f3==1 else 'c.j'} {t:#x}"
        if f3 == 2: return f"c.li {R[rd]}, {imm}"
        if f3 == 3:
            if rd == 2:
                v=((cu>>3)&0x200)|((cu>>2)&0x10)|((cu<<1)&0x40)|((cu<<4)&0x180)|((cu<<3)&0x20)
                return f"c.addi16sp sp, {sext(v,10)}"
            return f"c.lui {R[rd]}, {imm:#x}"
        if f3 == 4:
            f2=(cu>>10)&3
            if f2==0: return f"c.srli {RP[(cu>>7)&7]}, {((cu>>2)&0x1f)|((cu>>7)&0x20)}"
            if f2==1: return f"c.srai {RP[(cu>>7)&7]}, {((cu>>2)&0x1f)|((cu>>7)&0x20)}"
            if f2==2: return f"c.andi {RP[(cu>>7)&7]}, {imm}"
            f=(cu>>10)&0x3f; b=(cu>>5)&3
            if f==0x23:
                op4=["c.sub","c.xor","c.or","c.and"][b]
                return f"{op4} {RP[(cu>>7)&7]}, {RP[(cu>>2)&7]}"
        if f3 in (6,7):
            v=((cu>>4)&0x100)|((cu>>7)&0x18)|((cu<<1)&0xc0)|((cu>>2)&6)|((cu<<3)&0x20)
            t = pc + sext(v, 9)
            return f"{'c.beqz' if f3==6 else 'c.bnez'} {RP[(cu>>7)&7]}, {t:#x}"
    if op == 2:
        rd=(cu>>7)&31; rs2=(cu>>2)&31; b12=(cu>>12)&1
        if f3==0: return f"c.slli {R[rd]}, {rs2|b12<<5}"
        if f3==2:
            imm=((cu<<4)&0xc0)|((cu>>7)&0x20)|((cu>>2)&0x1c)
            return f"c.lwsp {R[rd]}, {imm:#x}(sp)"
        if f3==4:
            if b12==0 and rs2==0 and rd!=0: return f"c.jr {R[rd]}"
            if b12==0 and rs2!=0: return f"c.mv {R[rd]}, {R[rs2]}"
            if b12==1 and rd==0 and rs2==0: return "c.ebreak"
            if b12==1 and rs2==0 and rd!=0: return f"c.jalr {R[rd]}"
            if b12==1 and rs2!=0: return f"c.add {R[rd]}, {R[rs2]}"
        if f3==6:
            imm=((cu>>7)&0x3c)|((cu>>1)&0xc0)
            return f"c.swsp {R[rs2]}, {imm:#x}(sp)"
    return f"c.? {cu:#x}"

def d32(w, pc):
    op = w & 0x7f; rd=(w>>7)&31; f3=(w>>12)&7; rs1=(w>>15)&31; rs2=(w>>20)&31; f7=w>>25
    if op==0x37: return f"lui {R[rd]}, {w>>12:#x}"
    if op==0x17: return f"auipc {R[rd]}, {w>>12:#x}"
    if op==0x6f:
        imm=sext(((w>>20)&0x7fe)|((w>>9)&0x800)|(w&0xff000)|((w>>11)&0x100000),21)
        return f"jal {R[rd]}, {pc+imm:#x}"
    if op==0x67: return f"jalr {R[rd]}, {R[rs1]}, {sext(w>>20,12)}"
    if op==0x63:
        imm=sext(((w>>20)&0x7e0)|((w>>7)&0x1e)|((w<<4)&0x800)|((w>>19)&0x1000),13)
        m=["beq","bne","?","?","blt","bge","bltu","bgeu"][f3]
        return f"{m} {R[rs1]}, {R[rs2]}, {pc+imm:#x}"
    if op==0x03:
        m=["lb","lh","lw","?","lbu","lhu","?","?"][f3]
        return f"{m} {R[rd]}, {sext(w>>20,12)}({R[rs1]})"
    if op==0x23:
        imm=sext(((w>>25)<<5)|((w>>7)&31),12)
        m=["sb","sh","sw","?","?","?","?","?"][f3]
        return f"{m} {R[rs2]}, {imm}({R[rs1]})"
    if op==0x13:
        imm=sext(w>>20,12)
        if f3==0: return f"addi {R[rd]}, {R[rs1]}, {imm}"
        if f3==1: return f"slli {R[rd]}, {R[rs1]}, {(w>>20)&31}"
        if f3==2: return f"slti {R[rd]}, {R[rs1]}, {imm}"
        if f3==3: return f"sltiu {R[rd]}, {R[rs1]}, {imm}"
        if f3==4: return f"xori {R[rd]}, {R[rs1]}, {imm}"
        if f3==5: return f"{'srai' if f7==0x20 else 'srli'} {R[rd]}, {R[rs1]}, {(w>>20)&31}"
        if f3==6: return f"ori {R[rd]}, {R[rs1]}, {imm}"
        if f3==7: return f"andi {R[rd]}, {R[rs1]}, {imm}"
    if op==0x33:
        if f7==1:
            m=["mul","mulh","mulhsu","mulhu","div","divu","rem","remu"][f3]
        elif f7==0:
            m=["add","sll","slt","sltu","xor","srl","or","and"][f3]
        elif f7==0x20:
            m=["sub","?","?","?","?","sra","?","?"][f3]
        elif f7 in (0x11,0x13,0x15,0x17):
            n={0x11:"aes32esi",0x13:"aes32esmi",0x15:"aes32dsi",0x17:"aes32dsmi"}[f7]
            return f"{n} {R[rd]}, {R[rs1]}, {rs2}"
        else:
            return f"op? {w:#x}"
        return f"{m} {R[rd]}, {R[rs1]}, {R[rs2]}"
    if op==0x0f:
        if w==0x0000500f: return "fence.dc (vex custom)"
        return f"fence{'i' if f3==1 else ''}"
    if op==0x2f:
        f5=f7>>2
        if f5==2: return f"lr.w {R[rd]}, ({R[rs1]})"
        if f5==3: return f"sc.w {R[rd]}, {R[rs2]}, ({R[rs1]})"
        m={0:"amoadd",1:"amoswap",4:"amoxor",8:"amoor",0xc:"amoand",0x10:"amomin",0x14:"amomax",0x18:"amominu",0x1c:"amomaxu"}.get(f5,"amo?")
        return f"{m}.w {R[rd]}, {R[rs2]}, ({R[rs1]})"
    if op==0x73:
        if f3==0:
            m={0:"ecall",1:"ebreak",0x102:"sret",0x302:"mret",0x105:"wfi",0x120:"sfence.vma"}
            return m.get(w>>20, f"sys {w>>20:#x}")
        m={1:"csrrw",2:"csrrs",3:"csrrc",5:"csrrwi",6:"csrrsi",7:"csrrci"}[f3]
        return f"{m} {R[rd]}, {w>>20:#x}, {R[rs1] if f3<5 else rs1}"
    return f".word {w:#x}"

def disasm(data, base, start, end):
    pc = base + start
    off = start
    while off < end:
        w16 = struct.unpack('<H', data[off:off+2])[0]
        if w16 & 3 == 3:
            w = struct.unpack('<I', data[off:off+4])[0]
            print(f"{pc:#010x}: {d32(w, pc)}")
            off += 4; pc += 4
        else:
            print(f"{pc:#010x}: {d16(w16, pc)}")
            off += 2; pc += 2

if __name__ == "__main__":
    path = sys.argv[1]; base = int(sys.argv[2], 16)
    start = int(sys.argv[3], 16) - base
    end = int(sys.argv[4], 16) - base
    disasm(open(path, "rb").read(), base, start, end)
