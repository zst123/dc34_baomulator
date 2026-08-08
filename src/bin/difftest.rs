//! Differential test runner: reads cases from tools/rv32diff.py on stdin,
//! executes each on the emulated CPU, compares against EXPECT lines.

use baomulator::bus::Machine;
use baomulator::cpu::Cpu;
use std::io::{BufRead, BufReader};

const RAM: u32 = 0x1000_0000;

fn r(op: u32, rd: u32, f3: u32, rs1: u32, rs2: u32, f7: u32) -> u32 {
    f7 << 25 | rs2 << 20 | rs1 << 15 | f3 << 12 | rd << 7 | op
}
fn i(op: u32, rd: u32, f3: u32, rs1: u32, imm: i32) -> u32 {
    ((imm as u32) & 0xfff) << 20 | rs1 << 15 | f3 << 12 | rd << 7 | op
}

fn encode(name: &str, rd: u32, a: u32, b: u32) -> u32 {
    match name {
        "add" => r(0x33, rd, 0, a, b, 0),
        "sub" => r(0x33, rd, 0, a, b, 0x20),
        "sll" => r(0x33, rd, 1, a, b, 0),
        "slt" => r(0x33, rd, 2, a, b, 0),
        "sltu" => r(0x33, rd, 3, a, b, 0),
        "xor" => r(0x33, rd, 4, a, b, 0),
        "srl" => r(0x33, rd, 5, a, b, 0),
        "sra" => r(0x33, rd, 5, a, b, 0x20),
        "or" => r(0x33, rd, 6, a, b, 0),
        "and" => r(0x33, rd, 7, a, b, 0),
        "mul" => r(0x33, rd, 0, a, b, 1),
        "mulh" => r(0x33, rd, 1, a, b, 1),
        "mulhsu" => r(0x33, rd, 2, a, b, 1),
        "mulhu" => r(0x33, rd, 3, a, b, 1),
        "div" => r(0x33, rd, 4, a, b, 1),
        "divu" => r(0x33, rd, 5, a, b, 1),
        "rem" => r(0x33, rd, 6, a, b, 1),
        "remu" => r(0x33, rd, 7, a, b, 1),
        "addi" => i(0x13, rd, 0, a, b as i32),
        "slti" => i(0x13, rd, 2, a, b as i32),
        "sltiu" => i(0x13, rd, 3, a, b as i32),
        "xori" => i(0x13, rd, 4, a, b as i32),
        "ori" => i(0x13, rd, 6, a, b as i32),
        "andi" => i(0x13, rd, 7, a, b as i32),
        "slli" => i(0x13, rd, 1, a, b as i32),
        "srli" => i(0x13, rd, 5, a, b as i32),
        "srai" => i(0x13, rd, 5, a, (b as i32) | 0x400),
        _ => panic!("bad op {name}"),
    }
}

fn main() {
    let stdin = BufReader::new(std::io::stdin());
    let mut mach = Machine::new();
    mach.add_region(RAM, 0x10000, true);
    let mut cpu = Cpu::new(RAM);
    let mut case = 0u32;
    let mut fails = 0u32;
    let mut init: Vec<(u32, u32)> = Vec::new();
    let mut prog: Vec<u32> = Vec::new();
    let mut expect: Vec<(u32, u32)> = Vec::new();
    let mut cur_expect: Vec<(u32, u32)> = Vec::new();

    for line in stdin.lines() {
        let line = line.unwrap();
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.is_empty() {
            continue;
        }
        match parts[0] {
            "CASE" => {
                init.clear();
                prog.clear();
                cur_expect.clear();
            }
            "INIT" if false => {}
            "INIT" => init.push((parts[1].parse().unwrap(), u32::from_str_radix(parts[2].trim_start_matches("0x"), 16).unwrap())),
            "INS" => {
                let (rd, a, b) = (
                    parts[2].parse().unwrap(),
                    parts[3].parse().unwrap(),
                    if parts[4].starts_with("0x") {
                        u32::from_str_radix(parts[4].trim_start_matches("0x"), 16).unwrap()
                    } else {
                        parts[4].parse::<i32>().unwrap() as u32
                    },
                );
                prog.push(encode(parts[1], rd, a, b));
            }
            "EXPECT" => cur_expect.push((parts[1].parse().unwrap(), u32::from_str_radix(parts[2].trim_start_matches("0x"), 16).unwrap())),
            "STEP" => {
                case += 1;
                if prog.len() == 1 {
                    // first instruction of a new case: reset CPU and load state
                    cpu = Cpu::new(RAM);
                    for (r, v) in &init {
                        cpu.x[*r as usize] = *v;
                    }
                    for (i, w) in prog.iter().enumerate() {
                        mach.write32_phys(RAM + 4 * i as u32, *w);
                    }
                } else {
                    mach.write32_phys(RAM + 4 * (prog.len() as u32 - 1), *prog.last().unwrap());
                }
                cpu.step(&mut mach, 0);
                for (r, v) in &cur_expect {
                    let got = cpu.x[*r as usize];
                    if got != *v {
                        if fails < 20 {
                            println!("case {case}: after {:?}: x{r} = {got:#x}, expected {v:#x}", prog.last());
                        }
                        fails += 1;
                    }
                }
                cur_expect.clear();
            }
            _ => {}
        }
    }
    println!("{case} cases, {fails} mismatches");
}
