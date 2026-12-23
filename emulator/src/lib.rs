//! A small user-mode x86-64 Linux interpreter for the instruction forms that the baseline code
//! generator and the runtime of the Rattle compiler emit. It runs a static ELF executable with
//! one thread, a byte string as standard input, and collects standard output. It is written for
//! a 32-bit zkVM guest: no_std, no 128-bit arithmetic on the common paths, no host calls.

#![no_std]
extern crate alloc;

use alloc::vec;
use alloc::vec::Vec;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// How a run ended.
pub enum Exit {
    /// The program called `exit` or `exit_group` with this status.
    Code(u8),
    /// A trap instruction (`ud2`, `int3`) at this address.
    Trap(u64),
    /// An access outside the mapped memory: the instruction's address, then the address accessed.
    Fault(u64, u64),
    /// An instruction that the emulator does not implement: its address, then its first bytes.
    Unsupported(u64, u64),
    /// The instruction limit was reached.
    Limit,
    /// The file is not a static x86-64 ELF executable that fits the emulator's memory.
    BadElf,
}

/// What a run did.
pub struct Outcome {
    pub exit: Exit,
    /// The bytes written to file 1.
    pub stdout: Vec<u8>,
    /// The bytes written to file 2.
    pub stderr: Vec<u8>,
    /// The number of x86 instructions executed.
    pub insns: u64,
    /// The number of system calls made.
    pub syscalls: u64,
    /// The bytes handed out by `mmap` and `mremap`.
    pub mapped_bytes: u64,
    /// The numbers of the system calls that were answered with `ENOSYS`.
    pub unknown_syscalls: Vec<u64>,
    /// After a trap or a fault: the words on the stack that point into the image, with its base first.
    pub stack: Vec<u64>,
}

type R<T> = Result<T, Exit>;

/// The values of `Cpu::pending`.
const EXACT: u8 = 0;
const ADDED: u8 = 1;
const SUBTRACTED: u8 = 2;
const BITWISE: u8 = 3;

const STACK_SIZE: u64 = 1 << 20;
/// One block holds the image, the mappings and the stack, so that an address needs one range check.
const ARENA: u64 = 1 << 29;
const SLACK: usize = 32;

/// A large block from the zkVM's allocator is new memory, which the proof starts at zero.
fn fresh(len: usize) -> Vec<u8> {
    #[cfg(target_os = "zkvm")]
    {
        let mut v = Vec::with_capacity(len);
        unsafe { v.set_len(len) };
        v
    }
    #[cfg(not(target_os = "zkvm"))]
    {
        vec![0u8; len]
    }
}

/// `len` zero words, in the same way.
fn fresh_words(len: usize) -> Vec<u32> {
    #[cfg(target_os = "zkvm")]
    {
        let mut v = Vec::with_capacity(len);
        unsafe { v.set_len(len) };
        v
    }
    #[cfg(not(target_os = "zkvm"))]
    {
        vec![0u32; len]
    }
}

struct Region {
    base: u64,
    len: u64,
    data: Vec<u8>,
}

struct Mem {
    regions: Vec<Region>,
    last: usize,
    /// The first region, which is the only one: its base, its length and its bytes. Before the
    /// image is loaded there are no bytes, and nothing may read or write.
    base: u64,
    len: u32,
    data: *mut u8,
    /// The offset in the region of the first byte that the program may write. Below it are the
    /// image's read-only and executable segments.
    writable: u32,
}

impl Mem {
    /// Where the `len` bytes at `addr` are, for `len` up to 8.
    #[inline(always)]
    fn ptr(&mut self, addr: u64, len: usize) -> R<*mut u8> {
        let off = addr.wrapping_sub(self.base);
        if off >> 32 == 0 && off as u32 <= self.len - len as u32 {
            return Ok(unsafe { self.data.add(off as u32 as usize) });
        }
        self.ptr_slow(addr, len)
    }

    #[inline(never)]
    fn ptr_slow(&mut self, addr: u64, len: usize) -> R<*mut u8> {
        let (i, o) = self.locate_slow(addr, len)?;
        Ok(unsafe { self.regions[i].data.as_mut_ptr().add(o) })
    }

    fn locate(&mut self, addr: u64, len: usize) -> R<(usize, usize)> {
        self.locate_slow(addr, len)
    }

    #[inline(never)]
    fn locate_slow(&mut self, addr: u64, len: usize) -> R<(usize, usize)> {
        for (i, r) in self.regions.iter().enumerate() {
            let off = addr.wrapping_sub(r.base);
            if off < r.len && r.len - off >= len as u64 {
                self.last = i;
                return Ok((i, off as usize));
            }
        }
        Err(Exit::Fault(addr, len as u64))
    }

    #[inline(always)]
    fn read(&mut self, addr: u64, size: usize) -> R<u64> {
        let p = self.ptr(addr, size)?;
        Ok(unsafe {
            match size {
                1 => *p as u64,
                2 => u16::from_le((p as *const u16).read_unaligned()) as u64,
                4 => u32::from_le((p as *const u32).read_unaligned()) as u64,
                _ => {
                    let lo = u32::from_le((p as *const u32).read_unaligned()) as u64;
                    let hi = u32::from_le((p.add(4) as *const u32).read_unaligned()) as u64;
                    lo | (hi << 32)
                }
            }
        })
    }

    #[inline(always)]
    fn write(&mut self, addr: u64, size: usize, v: u64) -> R<()> {
        let off = addr.wrapping_sub(self.base);
        if off >> 32 != 0 || off as u32 > self.len - size as u32 || (off as u32) < self.writable {
            return Err(Exit::Fault(addr, size as u64));
        }
        let p = unsafe { self.data.add(off as u32 as usize) };
        unsafe {
            match size {
                1 => *p = v as u8,
                2 => (p as *mut u16).write_unaligned((v as u16).to_le()),
                4 => (p as *mut u32).write_unaligned((v as u32).to_le()),
                _ => {
                    (p as *mut u32).write_unaligned((v as u32).to_le());
                    (p.add(4) as *mut u32).write_unaligned(((v >> 32) as u32).to_le());
                }
            }
        }
        Ok(())
    }

    /// The `len` bytes at `addr`, to write.
    fn bytes(&mut self, addr: u64, len: usize) -> R<&mut [u8]> {
        let (i, o) = self.locate(addr, len)?;
        if o < self.writable as usize {
            return Err(Exit::Fault(addr, len as u64));
        }
        Ok(&mut self.regions[i].data[o..o + len])
    }

    fn add(&mut self, base: u64, len: u64) {
        self.regions.push(Region { base, len, data: fresh(len as usize + SLACK) });
        if self.regions.len() == 1 {
            self.base = base;
            self.len = len as u32;
            self.data = self.regions[0].data.as_mut_ptr();
        }
    }
}

struct Cpu<'a> {
    r: [u64; 16],
    rip: u64,
    /// The address of the executable segment's first byte. A decoded form's instruction is at `lo + pc`.
    lo: u64,
    /// `rip` holds the next instruction's address, which no `pc` can say.
    far: bool,
    cf: bool,
    zf: bool,
    sf: bool,
    of: bool,
    pf_src: u8,
    /// Not `EXACT`: the five flags above are stale, and are those of the operation `pending` on
    /// `fa` and `fb`, both `fw` bytes wide, whose result is `fr`.
    pending: u8,
    fw: u8,
    fa: u64,
    fb: u64,
    fr: u64,
    v: [[u64; 4]; 16],
    mem: Mem,
    code_ptr: *const u8,
    code_base: u64,
    code_len: u64,
    input: &'a [u8],
    in_pos: usize,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    next_map: u64,
    map_end: u64,
    mapped: u64,
    insns: u64,
    /// The instructions that the loop may still start before it counts again, the size of that
    /// allowance, and the instructions counted before it.
    left: u32,
    chunk: u32,
    done: u64,
    /// Why the loop has to end, when a form returned `STOP`.
    err: Option<Exit>,
    /// The loops that have a form of their own. A form's `imm` is its loop's place here.
    loops: Vec<MultiplyAdd>,
    syscalls: u64,
    unknown: Vec<u64>,
}

#[inline(always)]
fn mask(w: usize) -> u64 {
    match w {
        1 => 0xFF,
        2 => 0xFFFF,
        4 => 0xFFFF_FFFF,
        _ => !0,
    }
}

#[inline(always)]
fn neg(v: u64, w: usize) -> bool {
    match w {
        1 => (v as i8) < 0,
        2 => (v as i16) < 0,
        4 => (v as i32) < 0,
        _ => (v as i64) < 0,
    }
}

#[inline(always)]
fn sx(v: u64, w: usize) -> u64 {
    match w {
        1 => v as u8 as i8 as i64 as u64,
        2 => v as u16 as i16 as i64 as u64,
        4 => v as u32 as i32 as i64 as u64,
        _ => v,
    }
}

#[inline(always)]
unsafe fn rd32(p: *const u8, pos: &mut usize) -> u32 {
    let q = p.add(*pos);
    *pos += 4;
    u32::from_le((q as *const u32).read_unaligned())
}

fn le64(b: &[u8]) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[..8]);
    u64::from_le_bytes(a)
}

impl<'a> Cpu<'a> {
    #[inline(always)]
    fn getr(&self, i: usize, w: usize) -> u64 {
        match w {
            8 => self.r[i],
            4 => self.r[i] as u32 as u64,
            2 => self.r[i] as u16 as u64,
            _ => self.r[i] as u8 as u64,
        }
    }

    #[inline(always)]
    fn setr(&mut self, i: usize, w: usize, v: u64) {
        match w {
            8 => self.r[i] = v,
            4 => self.r[i] = v as u32 as u64,
            2 => self.r[i] = (self.r[i] & !0xFFFF) | (v & 0xFFFF),
            _ => self.r[i] = (self.r[i] & !0xFF) | (v & 0xFF),
        }
    }

    #[inline(always)]
    fn rm_get(&mut self, isreg: bool, rm: usize, addr: u64, w: usize) -> R<u64> {
        if isreg {
            Ok(self.getr(rm, w))
        } else {
            self.mem.read(addr, w)
        }
    }

    #[inline(always)]
    fn rm_set(&mut self, isreg: bool, rm: usize, addr: u64, w: usize, v: u64) -> R<()> {
        if isreg {
            self.setr(rm, w, v);
            Ok(())
        } else {
            self.mem.write(addr, w, v)
        }
    }

    #[inline(always)]
    unsafe fn modrm(&self, p: *const u8, pos: &mut usize, rex: u8, tail: usize) -> (bool, usize, usize, u64) {
        let m = *p.add(*pos);
        *pos += 1;
        let md = m >> 6;
        let reg = ((m >> 3) & 7) as usize | ((rex as usize & 4) << 1);
        let rm = (m & 7) as usize;
        let rexb = (rex as usize & 1) << 3;
        if md == 3 {
            return (true, reg, rm | rexb, 0);
        }
        let mut addr: u64;
        if rm == 4 {
            let sib = *p.add(*pos);
            *pos += 1;
            let scale = sib >> 6;
            let idx = ((sib >> 3) & 7) as usize | ((rex as usize & 2) << 2);
            let base = (sib & 7) as usize;
            addr = if base == 5 && md == 0 {
                rd32(p, pos) as i32 as i64 as u64
            } else {
                self.r[base | rexb]
            };
            if idx != 4 {
                addr = addr.wrapping_add(match scale {
                    0 => self.r[idx],
                    1 => self.r[idx] << 1,
                    2 => self.r[idx] << 2,
                    _ => self.r[idx] << 3,
                });
            }
        } else if rm == 5 && md == 0 {
            let d = rd32(p, pos) as i32 as i64 as u64;
            return (false, reg, 0, self.rip.wrapping_add((*pos + tail) as u64).wrapping_add(d));
        } else {
            addr = self.r[rm | rexb];
        }
        if md == 1 {
            addr = addr.wrapping_add(*p.add(*pos) as i8 as i64 as u64);
            *pos += 1;
        } else if md == 2 {
            addr = addr.wrapping_add(rd32(p, pos) as i32 as i64 as u64);
        }
        (false, reg, 0, addr)
    }

    #[inline(always)]
    fn szp(&mut self, res: u64, w: usize) {
        let r = res & mask(w);
        self.zf = r == 0;
        self.sf = neg(r, w);
        self.pf_src = r as u8;
    }

    #[inline(always)]
    fn alu(&mut self, k: u8, a: u64, b: u64, w: usize) -> u64 {
        let m = mask(w);
        let a = a & m;
        let b = b & m;
        match k {
            0 | 2 => {
                let c = (k == 2 && self.cf) as u64;
                let r0 = a.wrapping_add(b).wrapping_add(c);
                let r = r0 & m;
                self.flags_add(a, b, c, r0, w);
                r
            }
            3 | 5 | 7 => {
                let c = (k == 3 && self.cf) as u64;
                let r = a.wrapping_sub(b).wrapping_sub(c) & m;
                self.flags_sub(a, b, c, r, w);
                r
            }
            _ => {
                let r = match k {
                    1 => a | b,
                    4 => a & b,
                    _ => a ^ b,
                };
                self.flags_logic(r, w);
                r
            }
        }
    }

    /// Does what `alu` does for an operation that takes no carry (`k` is not 2 or 3), and leaves
    /// the flags pending.
    #[inline(always)]
    fn alu_later(&mut self, k: u8, a: u64, b: u64, w: usize) -> u64 {
        let m = mask(w);
        let a = a & m;
        let b = b & m;
        let (r, pending) = match k {
            0 => (a.wrapping_add(b) & m, ADDED),
            5 | 7 => (a.wrapping_sub(b) & m, SUBTRACTED),
            1 => (a | b, BITWISE),
            4 => (a & b, BITWISE),
            _ => (a ^ b, BITWISE),
        };
        self.pending = pending;
        self.fw = w as u8;
        self.fa = a;
        self.fb = b;
        self.fr = r;
        r
    }

    /// `alu` for a decoded form.
    #[inline(always)]
    fn alu_form(&mut self, k: u8, a: u64, b: u64, w: usize) -> u64 {
        if k == 2 || k == 3 {
            self.settle();
            self.alu(k, a, b, w)
        } else {
            self.alu_later(k, a, b, w)
        }
    }

    /// Computes the flags of a pending operation. Everything that reads a flag field, or writes
    /// only some of them, comes after this.
    #[inline(never)]
    fn settle(&mut self) {
        let (pending, w, a, b, r) = (self.pending, self.fw as usize, self.fa, self.fb, self.fr);
        self.pending = EXACT;
        match pending {
            EXACT => {}
            ADDED => {
                self.cf = r < a;
                self.of = neg((a ^ r) & (b ^ r), w);
                self.szp(r, w);
            }
            SUBTRACTED => self.flags_sub(a, b, 0, r, w),
            _ => self.flags_logic(r, w),
        }
    }

    /// The flags of `a + b + c`, whose sum before truncation to `w` bytes is `r0`.
    #[inline(always)]
    fn flags_add(&mut self, a: u64, b: u64, c: u64, r0: u64, w: usize) {
        let m = mask(w);
        self.cf = if w == 8 { r0 < a || (c == 1 && r0 == a) } else { r0 > m };
        let r = r0 & m;
        self.of = neg((a ^ r) & (b ^ r), w);
        self.szp(r, w);
    }

    /// The flags of `a - b - c`, which is `r` in `w` bytes.
    #[inline(always)]
    fn flags_sub(&mut self, a: u64, b: u64, c: u64, r: u64, w: usize) {
        self.cf = a < b || (c == 1 && a == b);
        self.of = neg((a ^ b) & (a ^ r), w);
        self.szp(r, w);
    }

    /// The flags of a bitwise result `r`.
    #[inline(always)]
    fn flags_logic(&mut self, r: u64, w: usize) {
        self.cf = false;
        self.of = false;
        self.szp(r, w);
    }

    /// Whether condition `c` holds. After a comparison or a test most conditions follow from the
    /// operands, without the flags.
    #[inline(always)]
    fn cond(&mut self, c: u8) -> bool {
        let test = (c >> 1) & 7;
        let (w, a, b, r) = (self.fw as usize, self.fa, self.fb, self.fr);
        let holds = match (self.pending, test) {
            (SUBTRACTED, 1) => a < b,
            (SUBTRACTED, 2) => a == b,
            (SUBTRACTED, 3) => a <= b,
            (SUBTRACTED, 6) => (sx(a, w) as i64) < (sx(b, w) as i64),
            (SUBTRACTED, 7) => (sx(a, w) as i64) <= (sx(b, w) as i64),
            (BITWISE, 0) | (BITWISE, 1) => false,
            (BITWISE, 2) | (BITWISE, 3) => r == 0,
            (BITWISE, 4) | (BITWISE, 6) => neg(r, w),
            (BITWISE, 7) => r == 0 || neg(r, w),
            _ => {
                self.settle();
                return self.cond_exact(c);
            }
        };
        holds ^ (c & 1 == 1)
    }

    #[inline(always)]
    fn cond_exact(&self, c: u8) -> bool {
        let r = match (c >> 1) & 7 {
            0 => self.of,
            1 => self.cf,
            2 => self.zf,
            3 => self.cf || self.zf,
            4 => self.sf,
            5 => self.pf_src.count_ones() & 1 == 0,
            6 => self.sf != self.of,
            _ => self.zf || (self.sf != self.of),
        };
        r ^ (c & 1 == 1)
    }

    fn shift(&mut self, k: u8, a: u64, count: u8, w: usize) -> u64 {
        let bits = (w * 8) as u32;
        let m = mask(w);
        let a = a & m;
        let n = (count as u32) & if w == 8 { 63 } else { 31 };
        if n == 0 {
            return a;
        }
        match k {
            0 => {
                let n = n % bits;
                let r = if n == 0 { a } else { ((a << n) | (a >> (bits - n))) & m };
                self.cf = r & 1 == 1;
                self.of = ((r >> (bits - 1)) & 1 == 1) != self.cf;
                r
            }
            1 => {
                let n = n % bits;
                let r = if n == 0 { a } else { ((a >> n) | (a << (bits - n))) & m };
                self.cf = (r >> (bits - 1)) & 1 == 1;
                self.of = ((r >> (bits - 1)) ^ (r >> (bits - 2))) & 1 == 1;
                r
            }
            4 | 6 => {
                let r = if n >= bits { 0 } else { (a << n) & m };
                self.cf = n <= bits && (a >> (bits - n)) & 1 == 1;
                self.of = ((r >> (bits - 1)) & 1 == 1) != self.cf;
                self.szp(r, w);
                r
            }
            5 => {
                let r = if n >= bits { 0 } else { a >> n };
                self.cf = n <= bits && (a >> (n - 1)) & 1 == 1;
                self.of = (a >> (bits - 1)) & 1 == 1;
                self.szp(r, w);
                r
            }
            _ => {
                let s = sx(a, w) as i64;
                let n2 = if n >= bits { bits - 1 } else { n };
                let r = (s >> n2) as u64 & m;
                self.cf = (s >> (n2 - (n < bits) as u32).min(63)) & 1 == 1;
                self.of = false;
                self.szp(r, w);
                r
            }
        }
    }

    #[inline(always)]
    fn push(&mut self, v: u64) -> R<()> {
        self.r[4] = self.r[4].wrapping_sub(8);
        self.mem.write(self.r[4], 8, v)
    }

    #[inline(always)]
    fn pop(&mut self) -> R<u64> {
        let v = self.mem.read(self.r[4], 8)?;
        self.r[4] = self.r[4].wrapping_add(8);
        Ok(v)
    }

    #[inline(never)]
    fn refill_code(&mut self) -> R<()> {
        let (i, _) = self.mem.locate_slow(self.rip, 1)?;
        let r = &self.mem.regions[i];
        self.code_ptr = r.data.as_ptr();
        self.code_base = r.base;
        self.code_len = r.len;
        Ok(())
    }

    fn fget(&self, x: usize, double: bool) -> f64 {
        if double {
            f64::from_bits(self.v[x][0])
        } else {
            f32::from_bits(self.v[x][0] as u32) as f64
        }
    }

    fn xm_get(&mut self, isreg: bool, rm: usize, addr: u64, w: usize) -> R<u64> {
        if isreg {
            Ok(self.v[rm][0] & mask(w))
        } else {
            self.mem.read(addr, w)
        }
    }

    fn fset_bits(&mut self, x: usize, double: bool, bits: u64) {
        if double {
            self.v[x][0] = bits;
        } else {
            self.v[x][0] = (self.v[x][0] & !0xFFFF_FFFF) | (bits & 0xFFFF_FFFF);
        }
    }

    fn ucomis(&mut self, a: f64, b: f64) {
        self.of = false;
        self.sf = false;
        if a.is_nan() || b.is_nan() {
            self.zf = true;
            self.cf = true;
            self.pf_src = 0;
        } else {
            self.zf = a == b;
            self.cf = a < b;
            self.pf_src = 1;
        }
    }

    fn to_int(x: f64) -> u64 {
        if x >= -9223372036854775808.0 && x < 9223372036854775808.0 {
            x as i64 as u64
        } else {
            1u64 << 63
        }
    }

    #[inline(always)]
    fn step(&mut self) -> R<()> {
        self.settle();
        let mut off = self.rip.wrapping_sub(self.code_base);
        if off >= self.code_len {
            self.refill_code()?;
            off = self.rip.wrapping_sub(self.code_base);
        }
        let p = unsafe { self.code_ptr.add(off as usize) };
        let mut pos = 0usize;
        let mut p66 = false;
        let mut rep = 0u8;
        let mut rex = 0u8;
        let mut op;
        loop {
            op = unsafe { *p.add(pos) };
            pos += 1;
            match op {
                0x66 => p66 = true,
                0xF2 | 0xF3 => rep = op,
                0xF0 | 0x2E | 0x3E => {}
                _ => break,
            }
        }
        if op & 0xF0 == 0x40 {
            rex = op;
            op = unsafe { *p.add(pos) };
            pos += 1;
        }
        let w: usize = if rex & 8 != 0 {
            8
        } else if p66 {
            2
        } else {
            4
        };
        let rip0 = self.rip;
        macro_rules! bad {
            () => {
                Exit::Unsupported(rip0, unsafe { rd32(p, &mut 0usize) } as u64)
            };
        }
        macro_rules! imm8 {
            () => {{
                let x = unsafe { *p.add(pos) };
                pos += 1;
                x
            }};
        }
        macro_rules! imm32 {
            () => {
                unsafe { rd32(p, &mut pos) }
            };
        }
        macro_rules! immz {
            ($w:expr) => {
                if $w == 2 {
                    let lo = imm8!() as u64;
                    let hi = imm8!() as u64;
                    sx(lo | (hi << 8), 2)
                } else if $w == 1 {
                    imm8!() as i8 as i64 as u64
                } else {
                    imm32!() as i32 as i64 as u64
                }
            };
        }
        macro_rules! next {
            () => {
                self.rip = self.rip.wrapping_add(pos as u64)
            };
        }
        match op {
            0x00..=0x3F if (op & 7) < 6 => {
                let k = op >> 3;
                let form = op & 7;
                let ww = if form & 1 == 0 { 1 } else { w };
                if form < 4 {
                    let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                    let a_rm = self.rm_get(isreg, rm, addr, ww)?;
                    let a_r = self.getr(reg, ww);
                    if form < 2 {
                        let res = self.alu(k, a_rm, a_r, ww);
                        if k != 7 {
                            self.rm_set(isreg, rm, addr, ww, res)?;
                        }
                    } else {
                        let res = self.alu(k, a_r, a_rm, ww);
                        if k != 7 {
                            self.setr(reg, ww, res);
                        }
                    }
                } else {
                    let b = immz!(ww);
                    let a = self.getr(0, ww);
                    let res = self.alu(k, a, b, ww);
                    if k != 7 {
                        self.setr(0, ww, res);
                    }
                }
                next!();
            }
            0x50..=0x57 => {
                let v = self.r[(op & 7) as usize | ((rex as usize & 1) << 3)];
                self.push(v)?;
                next!();
            }
            0x58..=0x5F => {
                let v = self.pop()?;
                self.r[(op & 7) as usize | ((rex as usize & 1) << 3)] = v;
                next!();
            }
            0x63 => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let v = self.rm_get(isreg, rm, addr, 4)?;
                self.setr(reg, w, sx(v, 4));
                next!();
            }
            0x69 | 0x6B => {
                let tail = if op == 0x6B { 1 } else if w == 2 { 2 } else { 4 };
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, tail) };
                let a = sx(self.rm_get(isreg, rm, addr, w)?, w) as i64;
                let b = (if op == 0x6B { immz!(1) } else { immz!(w) }) as i64;
                let (r, o) = if a as i32 as i64 == a && b as i32 as i64 == b {
                    ((a as i32 as i64).wrapping_mul(b as i32 as i64), false)
                } else {
                    a.overflowing_mul(b)
                };
                let o = o || sx(r as u64, w) as i64 != r;
                self.cf = o;
                self.of = o;
                self.setr(reg, w, r as u64);
                next!();
            }
            0x70..=0x7F => {
                let d = imm8!() as i8 as i64 as u64;
                next!();
                if self.cond(op & 15) {
                    self.rip = self.rip.wrapping_add(d);
                }
            }
            0x80 | 0x81 | 0x83 => {
                let ww = if op == 0x80 { 1 } else { w };
                let tail = if op == 0x81 { if w == 2 { 2 } else { 4 } } else { 1 };
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, tail) };
                let b = if op == 0x81 { immz!(w) } else { immz!(1) };
                let a = self.rm_get(isreg, rm, addr, ww)?;
                let k = (reg & 7) as u8;
                let res = self.alu(k, a, b, ww);
                if k != 7 {
                    self.rm_set(isreg, rm, addr, ww, res)?;
                }
                next!();
            }
            0x84 | 0x85 => {
                let ww = if op == 0x84 { 1 } else { w };
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let a = self.rm_get(isreg, rm, addr, ww)?;
                let b = self.getr(reg, ww);
                self.alu(4, a, b, ww);
                next!();
            }
            0x86 | 0x87 => {
                let ww = if op == 0x86 { 1 } else { w };
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let a = self.rm_get(isreg, rm, addr, ww)?;
                let b = self.getr(reg, ww);
                self.rm_set(isreg, rm, addr, ww, b)?;
                self.setr(reg, ww, a);
                next!();
            }
            0x88 | 0x89 => {
                let ww = if op == 0x88 { 1 } else { w };
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let v = self.getr(reg, ww);
                self.rm_set(isreg, rm, addr, ww, v)?;
                next!();
            }
            0x8A | 0x8B => {
                let ww = if op == 0x8A { 1 } else { w };
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let v = self.rm_get(isreg, rm, addr, ww)?;
                self.setr(reg, ww, v);
                next!();
            }
            0x8D => {
                let (_, reg, _, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                self.setr(reg, w, addr);
                next!();
            }
            0x90 => next!(),
            0x98 => {
                let v = if w == 8 { sx(self.r[0], 4) } else { sx(self.r[0], 2) };
                self.setr(0, w, v);
                next!();
            }
            0x99 => {
                let v = if (sx(self.getr(0, w), w) as i64) < 0 { !0u64 } else { 0 };
                self.setr(2, w, v);
                next!();
            }
            0xA8 | 0xA9 => {
                let ww = if op == 0xA8 { 1 } else { w };
                let b = immz!(ww);
                let a = self.getr(0, ww);
                self.alu(4, a, b, ww);
                next!();
            }
            0xB0..=0xB7 => {
                let v = imm8!() as u64;
                self.setr((op & 7) as usize | ((rex as usize & 1) << 3), 1, v);
                next!();
            }
            0xB8..=0xBF => {
                let i = (op & 7) as usize | ((rex as usize & 1) << 3);
                if w == 8 {
                    let lo = imm32!() as u64;
                    let hi = imm32!() as u64;
                    self.r[i] = lo | (hi << 32);
                } else {
                    self.r[i] = imm32!() as u64;
                }
                next!();
            }
            0xC0 | 0xC1 | 0xD0 | 0xD1 | 0xD2 | 0xD3 => {
                let ww = if op & 1 == 0 { 1 } else { w };
                let tail = (op < 0xD0) as usize;
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, tail) };
                let count = if op < 0xD0 {
                    imm8!()
                } else if op < 0xD2 {
                    1
                } else {
                    self.r[1] as u8
                };
                let k = (reg & 7) as u8;
                if k == 2 || k == 3 {
                    return Err(bad!());
                }
                let a = self.rm_get(isreg, rm, addr, ww)?;
                let res = self.shift(k, a, count, ww);
                self.rm_set(isreg, rm, addr, ww, res)?;
                next!();
            }
            0xC3 => {
                self.rip = self.pop()?;
            }
            0xC6 | 0xC7 => {
                let ww = if op == 0xC6 { 1 } else { w };
                let tail = if ww == 8 { 4 } else { ww };
                let (isreg, _, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, tail) };
                let v = immz!(ww);
                self.rm_set(isreg, rm, addr, ww, v)?;
                next!();
            }
            0xCC => return Err(Exit::Trap(self.rip)),
            0xE8 => {
                let d = imm32!() as i32 as i64 as u64;
                next!();
                let ret = self.rip;
                self.push(ret)?;
                self.rip = self.rip.wrapping_add(d);
            }
            0xE9 => {
                let d = imm32!() as i32 as i64 as u64;
                next!();
                self.rip = self.rip.wrapping_add(d);
            }
            0xEB => {
                let d = imm8!() as i8 as i64 as u64;
                next!();
                self.rip = self.rip.wrapping_add(d);
            }
            0xF6 | 0xF7 => {
                let ww = if op == 0xF6 { 1 } else { w };
                let m = unsafe { *p.add(pos) };
                let k = (m >> 3) & 7;
                let tail = if k < 2 { if ww == 8 { 4 } else { ww } } else { 0 };
                let (isreg, _, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, tail) };
                let a = self.rm_get(isreg, rm, addr, ww)?;
                match k {
                    0 | 1 => {
                        let b = immz!(ww);
                        self.alu(4, a, b, ww);
                    }
                    2 => self.rm_set(isreg, rm, addr, ww, !a)?,
                    3 => {
                        let r = self.alu(5, 0, a, ww);
                        self.rm_set(isreg, rm, addr, ww, r)?;
                    }
                    _ => self.muldiv(k, a, ww)?,
                }
                next!();
            }
            0xFE | 0xFF => {
                let ww = if op == 0xFE { 1 } else { w };
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                match reg & 7 {
                    0 | 1 => {
                        let a = self.rm_get(isreg, rm, addr, ww)?;
                        let c = self.cf;
                        let r = self.alu(if reg & 7 == 0 { 0 } else { 5 }, a, 1, ww);
                        self.cf = c;
                        self.rm_set(isreg, rm, addr, ww, r)?;
                        next!();
                    }
                    2 => {
                        let t = self.rm_get(isreg, rm, addr, 8)?;
                        next!();
                        let ret = self.rip;
                        self.push(ret)?;
                        self.rip = t;
                    }
                    4 => {
                        self.rip = self.rm_get(isreg, rm, addr, 8)?;
                    }
                    6 => {
                        let t = self.rm_get(isreg, rm, addr, 8)?;
                        self.push(t)?;
                        next!();
                    }
                    _ => return Err(bad!()),
                }
            }
            0x0F => {
                let op2 = imm8!();
                self.two_byte(op2, p, pos, rex, p66, rep, w)?;
            }
            0xC4 | 0xC5 => self.vex(op, p, pos)?,
            _ => return Err(bad!()),
        }
        Ok(())
    }

    #[inline(never)]
    fn muldiv(&mut self, k: u8, a: u64, w: usize) -> R<()> {
        let bad = Exit::Unsupported(self.rip, 0xF7);
        if w != 8 && w != 4 {
            return Err(bad);
        }
        let bits = (w * 8) as u32;
        match k {
            4 => {
                let (lo, hi) = if w == 8 {
                    let r = (self.r[0] as u128) * (a as u128);
                    (r as u64, (r >> 64) as u64)
                } else {
                    let r = self.getr(0, 4) * a;
                    (r & 0xFFFF_FFFF, r >> 32)
                };
                self.setr(0, w, lo);
                self.setr(2, w, hi);
                self.cf = hi != 0;
                self.of = hi != 0;
            }
            5 => {
                let (lo, hi) = if w == 8 {
                    let r = (self.r[0] as i64 as i128) * (a as i64 as i128);
                    (r as u64, (r >> 64) as u64)
                } else {
                    let r = (sx(self.r[0], 4) as i64) * (sx(a, 4) as i64);
                    (r as u64 & 0xFFFF_FFFF, (r as u64) >> 32)
                };
                self.setr(0, w, lo);
                self.setr(2, w, hi);
                let o = sx(hi, w) != if (sx(lo, w) as i64) < 0 { !0u64 } else { 0 };
                self.cf = o;
                self.of = o;
            }
            6 => {
                if a == 0 {
                    return Err(Exit::Trap(self.rip));
                }
                let hi = self.getr(2, w);
                let lo = self.getr(0, w);
                if w == 8 {
                    if hi == 0 {
                        self.r[0] = lo / a;
                        self.r[2] = lo % a;
                    } else {
                        if hi >= a {
                            return Err(Exit::Trap(self.rip));
                        }
                        let n = ((hi as u128) << 64) | lo as u128;
                        self.r[0] = (n / a as u128) as u64;
                        self.r[2] = (n % a as u128) as u64;
                    }
                } else {
                    let n = (hi << bits) | lo;
                    let q = n / a;
                    if q > 0xFFFF_FFFF {
                        return Err(Exit::Trap(self.rip));
                    }
                    self.setr(0, 4, q);
                    self.setr(2, 4, n % a);
                }
            }
            _ => {
                let d = sx(a, w) as i64;
                if d == 0 {
                    return Err(Exit::Trap(self.rip));
                }
                let hi = self.getr(2, w);
                let lo = self.getr(0, w);
                if w == 8 {
                    let ext = if (lo as i64) < 0 { !0u64 } else { 0 };
                    if hi == ext {
                        let n = lo as i64;
                        if n == i64::MIN && d == -1 {
                            return Err(Exit::Trap(self.rip));
                        }
                        self.r[0] = (n / d) as u64;
                        self.r[2] = (n % d) as u64;
                    } else {
                        let n = (((hi as u128) << 64) | lo as u128) as i128;
                        let q = n / d as i128;
                        if q > i64::MAX as i128 || q < i64::MIN as i128 {
                            return Err(Exit::Trap(self.rip));
                        }
                        self.r[0] = q as u64;
                        self.r[2] = (n % d as i128) as u64;
                    }
                } else {
                    let n = ((hi << bits) | lo) as i64;
                    let q = n / d;
                    if q > i32::MAX as i64 || q < i32::MIN as i64 {
                        return Err(Exit::Trap(self.rip));
                    }
                    self.setr(0, 4, q as u64);
                    self.setr(2, 4, (n % d) as u64);
                }
            }
        }
        Ok(())
    }

    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn two_byte(&mut self, op: u8, p: *const u8, mut pos: usize, rex: u8, p66: bool, rep: u8, w: usize) -> R<()> {
        let bad = Exit::Unsupported(self.rip, 0x0F00 | op as u64);
        macro_rules! next {
            () => {
                self.rip = self.rip.wrapping_add(pos as u64)
            };
        }
        match op {
            0x05 => {
                next!();
                self.syscall()?;
            }
            0x0B => return Err(Exit::Trap(self.rip)),
            0x1E | 0x1F => {
                let _ = unsafe { self.modrm(p, &mut pos, rex, 0) };
                next!();
            }
            0x40..=0x4F => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let v = self.rm_get(isreg, rm, addr, w)?;
                if self.cond(op & 15) {
                    self.setr(reg, w, v);
                } else if w == 4 {
                    self.r[reg] = self.r[reg] as u32 as u64;
                }
                next!();
            }
            0x80..=0x8F => {
                let d = unsafe { rd32(p, &mut pos) } as i32 as i64 as u64;
                next!();
                if self.cond(op & 15) {
                    self.rip = self.rip.wrapping_add(d);
                }
            }
            0x90..=0x9F => {
                let (isreg, _, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let v = self.cond(op & 15) as u64;
                self.rm_set(isreg, rm, addr, 1, v)?;
                next!();
            }
            0xAF => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let a = sx(self.rm_get(isreg, rm, addr, w)?, w) as i64;
                let b = sx(self.getr(reg, w), w) as i64;
                let (r, o) = if a as i32 as i64 == a && b as i32 as i64 == b {
                    ((a as i32 as i64).wrapping_mul(b as i32 as i64), false)
                } else {
                    a.overflowing_mul(b)
                };
                let o = o || sx(r as u64, w) as i64 != r;
                self.cf = o;
                self.of = o;
                self.setr(reg, w, r as u64);
                next!();
            }
            0xB0 | 0xB1 => {
                let ww = if op == 0xB0 { 1 } else { w };
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let cur = self.rm_get(isreg, rm, addr, ww)?;
                let acc = self.getr(0, ww);
                self.alu(7, acc, cur, ww);
                if self.zf {
                    let v = self.getr(reg, ww);
                    self.rm_set(isreg, rm, addr, ww, v)?;
                } else {
                    self.setr(0, ww, cur);
                }
                next!();
            }
            0xB6 | 0xB7 | 0xBE | 0xBF => {
                let from = if op & 1 == 0 { 1 } else { 2 };
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let v = self.rm_get(isreg, rm, addr, from)?;
                self.setr(reg, w, if op < 0xBE { v } else { sx(v, from) });
                next!();
            }
            0xB8 | 0xBC | 0xBD if rep == 0xF3 => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let v = self.rm_get(isreg, rm, addr, w)?;
                let bits = (w * 8) as u32;
                let r = match op {
                    0xB8 => v.count_ones(),
                    0xBC => {
                        if v == 0 {
                            bits
                        } else {
                            v.trailing_zeros()
                        }
                    }
                    _ => {
                        if v == 0 {
                            bits
                        } else {
                            v.leading_zeros() - (64 - bits)
                        }
                    }
                } as u64;
                self.cf = if op == 0xB8 { false } else { v == 0 };
                self.zf = r == 0;
                self.of = false;
                self.sf = false;
                self.setr(reg, w, r);
                next!();
            }
            0xC0 | 0xC1 => {
                let ww = if op == 0xC0 { 1 } else { w };
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let a = self.rm_get(isreg, rm, addr, ww)?;
                let b = self.getr(reg, ww);
                let r = self.alu(0, a, b, ww);
                self.setr(reg, ww, a);
                self.rm_set(isreg, rm, addr, ww, r)?;
                next!();
            }
            0x10 | 0x11 | 0x28 | 0x29 | 0x6F | 0x7F if op >= 0x28 || rep == 0 => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let load = op == 0x10 || op == 0x28 || op == 0x6F;
                if load {
                    if isreg {
                        self.v[reg][0] = self.v[rm][0];
                        self.v[reg][1] = self.v[rm][1];
                    } else {
                        self.v[reg][0] = self.mem.read(addr, 8)?;
                        self.v[reg][1] = self.mem.read(addr.wrapping_add(8), 8)?;
                    }
                } else if isreg {
                    self.v[rm][0] = self.v[reg][0];
                    self.v[rm][1] = self.v[reg][1];
                } else {
                    self.mem.write(addr, 8, self.v[reg][0])?;
                    self.mem.write(addr.wrapping_add(8), 8, self.v[reg][1])?;
                }
                next!();
            }
            0x10 | 0x11 => {
                let double = rep == 0xF2;
                let n = if double { 8 } else { 4 };
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                if op == 0x10 {
                    if isreg {
                        let b = self.v[rm][0];
                        self.fset_bits(reg, double, b);
                    } else {
                        self.v[reg][0] = self.mem.read(addr, n)?;
                        self.v[reg][1] = 0;
                    }
                } else if isreg {
                    let b = self.v[reg][0];
                    self.fset_bits(rm, double, b);
                } else {
                    self.mem.write(addr, n, self.v[reg][0])?;
                }
                next!();
            }
            0x6E if p66 => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let v = self.rm_get(isreg, rm, addr, w)?;
                self.v[reg][0] = v;
                self.v[reg][1] = 0;
                next!();
            }
            0x7E if p66 => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let v = self.v[reg][0];
                self.rm_set(isreg, rm, addr, w, v)?;
                next!();
            }
            0x7E if rep == 0xF3 => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                self.v[reg][0] = self.xm_get(isreg, rm, addr, 8)?;
                self.v[reg][1] = 0;
                next!();
            }
            0xD6 if p66 => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                if isreg {
                    self.v[rm][0] = self.v[reg][0];
                    self.v[rm][1] = 0;
                } else {
                    self.mem.write(addr, 8, self.v[reg][0])?;
                }
                next!();
            }
            0x2A if rep != 0 => {
                let double = rep == 0xF2;
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let v = sx(self.rm_get(isreg, rm, addr, w)?, w) as i64;
                let bits = if double { (v as f64).to_bits() } else { (v as f32).to_bits() as u64 };
                self.fset_bits(reg, double, bits);
                next!();
            }
            0x2C if rep != 0 => {
                let double = rep == 0xF2;
                let n = if double { 8 } else { 4 };
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let b = self.xm_get(isreg, rm, addr, n)?;
                let x = if double { f64::from_bits(b) } else { f32::from_bits(b as u32) as f64 };
                let r = if w == 8 {
                    Self::to_int(x)
                } else if x >= -2147483648.0 && x < 2147483648.0 {
                    x as i32 as u32 as u64
                } else {
                    0x8000_0000
                };
                self.setr(reg, w, r);
                next!();
            }
            0x2E | 0x2F => {
                let double = p66;
                let n = if double { 8 } else { 4 };
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let b = self.xm_get(isreg, rm, addr, n)?;
                let y = if double { f64::from_bits(b) } else { f32::from_bits(b as u32) as f64 };
                let x = self.fget(reg, double);
                self.ucomis(x, y);
                next!();
            }
            0x51 | 0x58 | 0x59 | 0x5C | 0x5E | 0x5A if rep != 0 => {
                let double = rep == 0xF2;
                let n = if double { 8 } else { 4 };
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let b = self.xm_get(isreg, rm, addr, n)?;
                if op == 0x5A {
                    if double {
                        let r = (f64::from_bits(b) as f32).to_bits() as u64;
                        self.fset_bits(reg, false, r);
                    } else {
                        let r = (f32::from_bits(b as u32) as f64).to_bits();
                        self.fset_bits(reg, true, r);
                    }
                } else if double {
                    let y = f64::from_bits(b);
                    let x = f64::from_bits(self.v[reg][0]);
                    let r = match op {
                        0x51 => libm::sqrt(y),
                        0x58 => x + y,
                        0x59 => x * y,
                        0x5C => x - y,
                        _ => x / y,
                    };
                    self.fset_bits(reg, true, r.to_bits());
                } else {
                    let y = f32::from_bits(b as u32);
                    let x = f32::from_bits(self.v[reg][0] as u32);
                    let r = match op {
                        0x51 => libm::sqrtf(y),
                        0x58 => x + y,
                        0x59 => x * y,
                        0x5C => x - y,
                        _ => x / y,
                    };
                    self.fset_bits(reg, false, r.to_bits() as u64);
                }
                next!();
            }
            0x3A if p66 => {
                let op3 = unsafe { *p.add(pos) };
                pos += 1;
                if op3 != 0x0A && op3 != 0x0B {
                    return Err(bad);
                }
                let double = op3 == 0x0B;
                let n = if double { 8 } else { 4 };
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 1) };
                let mode = unsafe { *p.add(pos) } & 3;
                pos += 1;
                let b = self.xm_get(isreg, rm, addr, n)?;
                if double {
                    let y = f64::from_bits(b);
                    let r = match mode {
                        0 => libm::rint(y),
                        1 => libm::floor(y),
                        2 => libm::ceil(y),
                        _ => libm::trunc(y),
                    };
                    self.fset_bits(reg, true, r.to_bits());
                } else {
                    let y = f32::from_bits(b as u32);
                    let r = match mode {
                        0 => libm::rintf(y),
                        1 => libm::floorf(y),
                        2 => libm::ceilf(y),
                        _ => libm::truncf(y),
                    };
                    self.fset_bits(reg, false, r.to_bits() as u64);
                }
                next!();
            }
            _ => return Err(bad),
        }
        Ok(())
    }

    #[inline(never)]
    fn vex(&mut self, first: u8, p: *const u8, mut pos: usize) -> R<()> {
        let bad = Exit::Unsupported(self.rip, unsafe { rd32(p, &mut 0usize) } as u64);
        let b1 = unsafe { *p.add(pos) };
        pos += 1;
        let (rex, map, b2) = if first == 0xC5 {
            ((((!b1) >> 7) & 1) << 2, 1u8, b1 & 0x7F)
        } else {
            let b2 = unsafe { *p.add(pos) };
            pos += 1;
            ((((!b1) >> 5) & 7) | ((b2 >> 7) << 3), b1 & 0x1F, b2 & 0x7F)
        };
        let vvvv = ((!b2 >> 3) & 15) as usize;
        let l = (b2 >> 2) & 1 == 1;
        let pp = b2 & 3;
        let op = unsafe { *p.add(pos) };
        pos += 1;
        let n = if l { 4 } else { 2 };
        match (map, pp, op) {
            (1, 0, 0x77) => {
                for x in self.v.iter_mut() {
                    x[2] = 0;
                    x[3] = 0;
                }
            }
            (3, 3, 0xF0) => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 1) };
                let w = if rex & 8 != 0 { 8 } else { 4 };
                let c = unsafe { *p.add(pos) } as u32;
                pos += 1;
                let a = self.rm_get(isreg, rm, addr, w)?;
                let r = if w == 8 { a.rotate_right(c & 63) } else { (a as u32).rotate_right(c & 31) as u64 };
                self.setr(reg, w, r);
            }
            (2, 1, 0xB9) => {
                let double = rex & 8 != 0;
                let sz = if double { 8 } else { 4 };
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let b = self.xm_get(isreg, rm, addr, sz)?;
                if double {
                    let r = libm::fma(f64::from_bits(self.v[vvvv][0]), f64::from_bits(b), f64::from_bits(self.v[reg][0]));
                    self.v[reg][0] = r.to_bits();
                } else {
                    let r = libm::fmaf(
                        f32::from_bits(self.v[vvvv][0] as u32),
                        f32::from_bits(b as u32),
                        f32::from_bits(self.v[reg][0] as u32),
                    );
                    self.v[reg][0] = (self.v[reg][0] & !0xFFFF_FFFF) | r.to_bits() as u64;
                }
                self.v[reg][2] = 0;
                self.v[reg][3] = 0;
            }
            (1, 0, 0x10) | (1, 0, 0x11) | (1, 1, 0x6F) | (1, 2, 0x6F) | (1, 1, 0x7F) | (1, 2, 0x7F) => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let load = op == 0x10 || op == 0x6F;
                if load {
                    let mut t = [0u64; 4];
                    for (i, x) in t.iter_mut().enumerate().take(n) {
                        *x = if isreg { self.v[rm][i] } else { self.mem.read(addr.wrapping_add(8 * i as u64), 8)? };
                    }
                    self.v[reg] = t;
                } else {
                    for i in 0..n {
                        if isreg {
                            self.v[rm][i] = self.v[reg][i];
                        } else {
                            self.mem.write(addr.wrapping_add(8 * i as u64), 8, self.v[reg][i])?;
                        }
                    }
                }
            }
            (2, 1, 0x29) => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let mut t = [0u64; 4];
                for (i, x) in t.iter_mut().enumerate().take(n) {
                    let b = if isreg { self.v[rm][i] } else { self.mem.read(addr.wrapping_add(8 * i as u64), 8)? };
                    *x = if self.v[vvvv][i] == b { !0 } else { 0 };
                }
                self.v[reg] = t;
            }
            (1, 1, 0x50) => {
                let (isreg, reg, rm, _) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                if !isreg {
                    return Err(bad);
                }
                let mut r = 0u64;
                for i in 0..n {
                    r |= (self.v[rm][i] >> 63) << i;
                }
                self.r[reg] = r;
            }
            (1, 0, 0x57) | (1, 1, 0x57) | (1, 1, 0xEF) => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let mut t = [0u64; 4];
                for (i, x) in t.iter_mut().enumerate().take(n) {
                    let b = if isreg { self.v[rm][i] } else { self.mem.read(addr.wrapping_add(8 * i as u64), 8)? };
                    *x = self.v[vvvv][i] ^ b;
                }
                self.v[reg] = t;
            }
            (1, 1, 0x70) => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 1) };
                let order = unsafe { *p.add(pos) };
                pos += 1;
                let mut t = [0u64; 4];
                for lane in 0..n / 2 {
                    let mut src = [0u64; 2];
                    for (i, x) in src.iter_mut().enumerate() {
                        let at = 2 * lane + i;
                        *x = if isreg { self.v[rm][at] } else { self.mem.read(addr.wrapping_add(8 * at as u64), 8)? };
                    }
                    for i in 0..4 {
                        let pick = ((order >> (2 * i)) & 3) as usize;
                        let word = (src[pick / 2] >> (32 * (pick % 2))) & 0xFFFF_FFFF;
                        t[2 * lane + i / 2] |= word << (32 * (i % 2));
                    }
                }
                self.v[reg] = t;
            }
            (1, 3, 0x10) | (1, 3, 0x11) => {
                let (isreg, reg, _, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                if isreg {
                    return Err(bad);
                }
                if op == 0x10 {
                    self.v[reg] = [self.mem.read(addr, 8)?, 0, 0, 0];
                } else {
                    self.mem.write(addr, 8, self.v[reg][0])?;
                }
            }
            (2, 3, 0xF6) => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let w = if rex & 8 != 0 { 8 } else { 4 };
                let a = self.getr(2, w);
                let b = self.rm_get(isreg, rm, addr, w)?;
                let (lo, hi) = if w == 8 {
                    let wide = (a as u128) * (b as u128);
                    (wide as u64, (wide >> 64) as u64)
                } else {
                    let wide = a * b;
                    (wide & 0xFFFF_FFFF, wide >> 32)
                };
                self.setr(vvvv, w, lo);
                self.setr(reg, w, hi);
            }
            (2, 1, 0x59) => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let b = self.xm_get(isreg, rm, addr, 8)?;
                let mut t = [0u64; 4];
                for x in t.iter_mut().take(n) {
                    *x = b;
                }
                self.v[reg] = t;
            }
            (1, 1, 0xF4) | (1, 1, 0xD4) | (1, 1, 0x6C) | (1, 1, 0x62) => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let a = self.v[vvvv];
                let mut b = [0u64; 4];
                for (i, x) in b.iter_mut().enumerate().take(n) {
                    *x = if isreg { self.v[rm][i] } else { self.mem.read(addr.wrapping_add(8 * i as u64), 8)? };
                }
                let low = 0xFFFF_FFFFu64;
                let mut t = [0u64; 4];
                for i in 0..n {
                    let even = i & !1;
                    t[i] = match (op, i % 2) {
                        (0xF4, _) => (a[i] & low) * (b[i] & low),
                        (0xD4, _) => a[i].wrapping_add(b[i]),
                        (0x6C, 0) => a[even],
                        (0x6C, _) => b[even],
                        (_, 0) => (a[even] & low) | ((b[even] & low) << 32),
                        _ => (a[even] >> 32) | ((b[even] >> 32) << 32),
                    };
                }
                self.v[reg] = t;
            }
            (1, 1, 0x73) => {
                let (isreg, kind, rm, _) = unsafe { self.modrm(p, &mut pos, 0, 1) };
                let rm = rm | ((rex as usize & 1) << 3);
                let count = unsafe { *p.add(pos) } as u32;
                pos += 1;
                if !isreg || (kind != 2 && kind != 6) {
                    return Err(bad);
                }
                let mut t = [0u64; 4];
                for (i, x) in t.iter_mut().enumerate().take(n) {
                    let a = self.v[rm][i];
                    *x = if count > 63 {
                        0
                    } else if kind == 2 {
                        a >> count
                    } else {
                        a << count
                    };
                }
                self.v[vvvv] = t;
            }
            (2, 1, 0x21) | (2, 1, 0x25) => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let mut src = [0u64; 2];
                if isreg {
                    src = [self.v[rm][0], self.v[rm][1]];
                } else if op == 0x21 {
                    src[0] = self.mem.read(addr, 2 * n)?;
                } else {
                    src[0] = self.mem.read(addr, 8)?;
                    if l {
                        src[1] = self.mem.read(addr.wrapping_add(8), 8)?;
                    }
                }
                let mut t = [0u64; 4];
                if op == 0x21 {
                    for j in 0..2 * n {
                        let wide = (src[0] >> (8 * j)) as u8 as i8 as i32 as u32 as u64;
                        t[j / 2] |= wide << (32 * (j % 2));
                    }
                } else {
                    for (j, x) in t.iter_mut().enumerate().take(n) {
                        *x = (src[j / 2] >> (32 * (j % 2))) as u32 as i32 as i64 as u64;
                    }
                }
                self.v[reg] = t;
            }
            (3, 1, 0x39) => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 1) };
                let lane = 2 * (unsafe { *p.add(pos) } as usize & 1);
                pos += 1;
                if !l {
                    return Err(bad);
                }
                let (lo, hi) = (self.v[reg][lane], self.v[reg][lane + 1]);
                if isreg {
                    self.v[rm] = [lo, hi, 0, 0];
                } else {
                    self.mem.write(addr, 8, lo)?;
                    self.mem.write(addr.wrapping_add(8), 8, hi)?;
                }
            }
            (3, 1, 0x00) => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 1) };
                let order = unsafe { *p.add(pos) } as usize;
                pos += 1;
                if !l || rex & 8 == 0 {
                    return Err(bad);
                }
                let mut src = [0u64; 4];
                for (i, x) in src.iter_mut().enumerate() {
                    *x = if isreg { self.v[rm][i] } else { self.mem.read(addr.wrapping_add(8 * i as u64), 8)? };
                }
                let mut t = [0u64; 4];
                for (i, x) in t.iter_mut().enumerate() {
                    *x = src[(order >> (2 * i)) & 3];
                }
                self.v[reg] = t;
            }
            (2, 1, 0xF7) | (2, 2, 0xF7) | (2, 3, 0xF7) => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let w = if rex & 8 != 0 { 8 } else { 4 };
                let a = self.rm_get(isreg, rm, addr, w)?;
                let count = (self.r[vvvv] & (8 * w as u64 - 1)) as u32;
                let r = match pp {
                    1 => a << count,
                    2 => ((sx(a, w) as i64) >> count) as u64,
                    _ => a >> count,
                };
                self.setr(reg, w, r);
            }
            (2, 0, 0xF2) | (2, 0, 0xF3) => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let w = if rex & 8 != 0 { 8 } else { 4 };
                let b = self.rm_get(isreg, rm, addr, w)?;
                self.settle();
                if op == 0xF2 {
                    let r = !self.getr(vvvv, w) & b & mask(w);
                    self.flags_logic(r, w);
                    self.setr(reg, w, r);
                } else if reg & 7 == 1 {
                    let r = b.wrapping_sub(1) & b;
                    self.flags_logic(r, w);
                    self.cf = b == 0;
                    self.setr(vvvv, w, r);
                } else {
                    return Err(bad);
                }
            }
            (2, 1, 0x30) => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let mut src = [0u64; 2];
                if isreg {
                    src = [self.v[rm][0], self.v[rm][1]];
                } else {
                    src[0] = self.mem.read(addr, 8)?;
                    if l {
                        src[1] = self.mem.read(addr.wrapping_add(8), 8)?;
                    }
                }
                let mut t = [0u64; 4];
                for j in 0..4 * n {
                    let byte = (src[j / 8] >> (8 * (j % 8))) & 0xFF;
                    t[j / 4] |= byte << (16 * (j % 4));
                }
                self.v[reg] = t;
            }
            (1, 1, 0xF5) | (1, 0, 0x54) | (1, 1, 0x54) | (1, 1, 0xDB) => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let a = self.v[vvvv];
                let mut t = [0u64; 4];
                for (i, x) in t.iter_mut().enumerate().take(n) {
                    let b = if isreg { self.v[rm][i] } else { self.mem.read(addr.wrapping_add(8 * i as u64), 8)? };
                    *x = if op == 0xF5 {
                        let word = |v: u64, j: usize| (v >> (16 * j)) as u16 as i16 as i32;
                        let pair = |j: usize| {
                            word(a[i], j).wrapping_mul(word(b, j)).wrapping_add(word(a[i], j + 1).wrapping_mul(word(b, j + 1))) as u32 as u64
                        };
                        pair(0) | (pair(2) << 32)
                    } else {
                        a[i] & b
                    };
                }
                self.v[reg] = t;
            }
            (3, 1, 0x38) => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 1) };
                let lane = 2 * (unsafe { *p.add(pos) } as usize & 1);
                pos += 1;
                if !l {
                    return Err(bad);
                }
                let (lo, hi) = if isreg {
                    (self.v[rm][0], self.v[rm][1])
                } else {
                    (self.mem.read(addr, 8)?, self.mem.read(addr.wrapping_add(8), 8)?)
                };
                let mut t = self.v[vvvv];
                t[lane] = lo;
                t[lane + 1] = hi;
                self.v[reg] = t;
            }
            (1, 1, 0x6E) | (1, 1, 0x7E) => {
                let (isreg, reg, rm, addr) = unsafe { self.modrm(p, &mut pos, rex, 0) };
                let w = if rex & 8 != 0 { 8 } else { 4 };
                if l {
                    return Err(bad);
                }
                if op == 0x6E {
                    self.v[reg] = [self.rm_get(isreg, rm, addr, w)?, 0, 0, 0];
                } else {
                    self.rm_set(isreg, rm, addr, w, self.v[reg][0] & mask(w))?;
                }
            }
            _ => return Err(bad),
        }
        self.rip = self.rip.wrapping_add(pos as u64);
        Ok(())
    }

    fn iov(&mut self, write: bool, fd: u64, iov: u64, cnt: u64) -> R<u64> {
        let mut total = 0u64;
        for i in 0..cnt {
            let base = self.mem.read(iov + 16 * i, 8)?;
            let len = self.mem.read(iov + 16 * i + 8, 8)?;
            let n = if write { self.sys_write(fd, base, len)? } else { self.sys_read(fd, base, len)? };
            if (n as i64) < 0 {
                return Ok(if total == 0 { n } else { total });
            }
            total += n;
            if n < len {
                break;
            }
        }
        Ok(total)
    }

    fn sys_write(&mut self, fd: u64, buf: u64, len: u64) -> R<u64> {
        if fd != 1 && fd != 2 {
            return Ok(-9i64 as u64);
        }
        if len == 0 {
            return Ok(0);
        }
        let (i, o) = self.mem.locate(buf, len as usize)?;
        let d = &self.mem.regions[i].data[o..o + len as usize];
        if fd == 1 {
            self.stdout.extend_from_slice(d);
        } else {
            self.stderr.extend_from_slice(d);
        }
        Ok(len)
    }

    fn sys_read(&mut self, fd: u64, buf: u64, len: u64) -> R<u64> {
        if fd != 0 {
            return Ok(-9i64 as u64);
        }
        let n = (self.input.len() - self.in_pos).min(len as usize);
        if n == 0 {
            return Ok(0);
        }
        let src = &self.input[self.in_pos..self.in_pos + n];
        self.mem.bytes(buf, n)?.copy_from_slice(src);
        self.in_pos += n;
        Ok(n as u64)
    }

    fn map(&mut self, len: u64) -> u64 {
        let len = (len + 4095) & !4095;
        let align = if len >= (1 << 21) { 1u64 << 21 } else { 4096 };
        let base = (self.next_map + align - 1) & !(align - 1);
        if len == 0 || len > ARENA || base + len > self.map_end {
            return -12i64 as u64;
        }
        self.next_map = base + len + 4096;
        self.mapped += len;
        base
    }

    #[inline(never)]
    fn syscall(&mut self) -> R<()> {
        self.syscalls += 1;
        let nr = self.r[0];
        let (a0, a1, a2, a3, a4) = (self.r[7], self.r[6], self.r[2], self.r[10], self.r[8]);
        self.r[1] = self.rip;
        let ret: u64 = match nr {
            0 => self.sys_read(a0, a1, a2)?,
            1 => self.sys_write(a0, a1, a2)?,
            19 | 327 => self.iov(false, a0, a1, a2)?,
            20 | 328 => self.iov(true, a0, a1, a2)?,
            9 => {
                if a3 & 0x10 != 0 {
                    match self.mem.bytes(a0, a1 as usize) {
                        Ok(b) => {
                            b.fill(0);
                            a0
                        }
                        Err(_) => -12i64 as u64,
                    }
                } else if (a4 as i64) >= 0 && a3 & 0x20 == 0 {
                    -19i64 as u64
                } else {
                    self.map(a1)
                }
            }
            11 => {
                0
            }
            25 => {
                let new_len = (a2 + 4095) & !4095;
                let old_len = (a1 + 4095) & !4095;
                if new_len <= old_len {
                    a0
                } else if a3 & 1 != 0 {
                    let base = self.map(new_len);
                    if (base as i64) > 0 {
                        let (i, from) = self.mem.locate(a0, old_len as usize)?;
                        let (_, to) = self.mem.locate(base, old_len as usize)?;
                        self.mem.regions[i].data.copy_within(from..from + old_len as usize, to);
                    }
                    base
                } else {
                    -12i64 as u64
                }
            }
            28 => {
                if a2 == 4 {
                    if let Ok(b) = self.mem.bytes(a0, a1 as usize) {
                        b.fill(0);
                    }
                }
                0
            }
            13 | 24 => 0,
            14 => {
                if a0 == 3 {
                    -22i64 as u64
                } else {
                    0
                }
            }
            97 => {
                self.mem.write(a1, 8, STACK_SIZE)?;
                self.mem.write(a1 + 8, 8, STACK_SIZE)?;
                0
            }
            99 => {
                self.mem.bytes(a0, 112)?.fill(0);
                self.mem.write(a0 + 32, 8, 1 << 30)?;
                self.mem.write(a0 + 104, 4, 1)?;
                0
            }
            202 => {
                if a1 & 0x7F == 0 || a1 & 0x7F == 9 {
                    -11i64 as u64
                } else {
                    0
                }
            }
            228 => {
                self.mem.write(a1, 8, self.insns / 1_000_000_000)?;
                self.mem.write(a1 + 8, 8, self.insns % 1_000_000_000)?;
                0
            }
            318 => {
                for b in self.mem.bytes(a0, a1 as usize)?.iter_mut() {
                    *b = 0x5a;
                }
                a1
            }
            60 | 231 => return Err(Exit::Code(a0 as u8)),
            _ => {
                if !self.unknown.contains(&nr) {
                    self.unknown.push(nr);
                }
                -38i64 as u64
            }
        };
        self.r[0] = ret;
        Ok(())
    }
}

const NONE: u8 = 0xFF;

/// An instruction of a common form, decoded once.
#[derive(Clone, Copy)]
struct D {
    /// What runs the form.
    run: Run,
    kind: u8,
    k: u8,
    ww: u8,
    isreg: bool,
    reg: u8,
    rm: u8,
    base: u8,
    idx: u8,
    scale: u8,
    len: u8,
    /// Nothing reads the flags that this instruction sets.
    nf: bool,
    /// For a comparison joined with the conditional jump that follows it: the jump's condition,
    /// and the `pc` after the jump when it is taken and when it is not.
    cc: u8,
    jump: u32,
    after: u32,
    disp: u64,
    imm: u64,
}

const K_ALU_RM_R: u8 = 1;
const K_ALU_R_RM: u8 = 2;
const K_ALU_IMM: u8 = 3;
const K_TEST: u8 = 4;
const K_MOV_RM_R: u8 = 5;
const K_MOV_R_RM: u8 = 6;
const K_LEA: u8 = 7;
const K_MOVSXD: u8 = 8;
const K_MOV_R_IMM: u8 = 9;
const K_MOV_RM_IMM: u8 = 10;
const K_SHIFT_IMM: u8 = 11;
const K_SHIFT_CL: u8 = 12;
const K_PUSH: u8 = 13;
const K_POP: u8 = 14;
const K_RET: u8 = 15;
const K_CALL: u8 = 16;
const K_JMP: u8 = 17;
const K_JCC: u8 = 18;
const K_SETCC: u8 = 19;
const K_CMOV: u8 = 20;
const K_MOVZX: u8 = 21;
const K_MOVSX: u8 = 22;
const K_IMUL: u8 = 23;
const K_CALL_RM: u8 = 24;
const K_JMP_RM: u8 = 25;
const K_ALU_RR64: u8 = 26;
const K_ALU_RR32: u8 = 27;
const K_ALU_RI64: u8 = 28;
const K_ALU_RI32: u8 = 29;
const K_MOV_RR64: u8 = 30;
const K_MOV_RR32: u8 = 31;
const K_LEA64: u8 = 32;
const K_RR_JCC: u8 = 33;
const K_RI_JCC: u8 = 34;
const K_INCDEC: u8 = 35;
const K_MULTIPLY_ADD: u8 = 36;

/// A comparison of a loop's counter with a limit and the jump on `cc` after it, with the `pc`
/// after the jump when it is taken and when it is not. The limit is register `limit`, or the
/// 8 bytes of memory that `compare` names if `limit` is `NONE`.
#[derive(Clone, Copy)]
struct Check {
    limit: u8,
    compare: D,
    cc: u8,
    taken: u32,
    fall: u32,
}

/// A load of an inner-product loop: `size` bytes at `disp + (fixed << scale) + (counter << shift)`,
/// sign-extended. `fixed` is a register that the loop leaves alone, or `NONE`.
#[derive(Clone, Copy)]
struct Element {
    size: u8,
    fixed: u8,
    scale: u8,
    shift: u8,
    disp: u64,
}

/// The loop of an inner product, as the Rattle compiler writes it for checked 64-bit sums:
///
/// ```text
/// head: movsx  x, [..]      or movsxd: 1, 2 or 4 bytes at an address that the counter indexes
///       mov    t, [..]      only in some loops: a pointer that was spilled to the stack
///       movsxd y, [..]      or movsx
///       imul   x, y         or imul y, x
///       add    sum, x       the register that imul wrote
///       jo     overflow
///       inc    counter
///       cmp    counter, limit      a register, or 8 bytes of memory
///       jcc    ..                  to head, or past the loop
///       cmp    counter, limit2     these two only if the first jump leaves the loop when taken
///       jcc    ..                  to head, or past the loop
/// ```
///
/// One dispatch runs iterations of it for as long as the allowance of instructions covers a whole
/// iteration. The form stands at `head`; the other instructions keep their own forms, for a jump
/// into the middle, and for the end of an allowance. Whatever the loop reads besides the two
/// elements, the counter and the sum stays the same from one iteration to the next: the loop
/// writes no memory, and `multiply_add_at` declines a loop that writes a register it reads there.
#[derive(Clone, Copy)]
struct MultiplyAdd {
    first: D,
    reload: Option<D>,
    elements: [Element; 2],
    registers: [u8; 2],
    product: u8,
    sum: u8,
    counter: u8,
    overflow: u32,
    checks: [Check; 2],
    count: u8,
    /// The instructions of the longest iteration, without its first.
    most: u8,
    /// The loop goes on exactly while the counter is below every limit, as an unsigned number.
    below: bool,
}

/// The loop at `pc`, if the instructions there are one.
fn multiply_add_at(pc: u32, form_at: &dyn Fn(u32) -> Option<D>) -> Option<MultiplyAdd> {
    let at = core::cell::Cell::new(pc);
    let next = || {
        let d = form_at(at.get())?;
        at.set(at.get().wrapping_add(d.len as u32));
        Some(d)
    };
    let size = |d: &D| match d.kind {
        K_MOVSXD if d.ww == 8 && !d.isreg => Some(4),
        K_MOVSX if d.ww == 8 && !d.isreg => Some(d.k),
        _ => None,
    };
    let pair = |d: &D| match d.kind {
        K_ALU_RM_R if d.isreg && d.ww == 8 => Some((d.rm, d.reg)),
        K_ALU_R_RM if d.isreg && d.ww == 8 => Some((d.reg, d.rm)),
        _ => None,
    };
    let uses = |d: &D, r: u8| d.base == r || d.idx == r;
    let first = next()?;
    let sizes = [size(&first)?, 0];
    let mut second = next()?;
    let mut reload = None;
    if second.kind == K_MOV_R_RM && second.ww == 8 && !second.isreg {
        reload = Some(second);
        second = next()?;
    }
    let (multiply, add, jo, inc) = (next()?, next()?, next()?, next()?);
    let sizes = [sizes[0], size(&second)?];
    let (x, y) = (first.reg, second.reg);
    if multiply.kind != K_IMUL || multiply.ww != 8 || !multiply.isreg {
        return None;
    }
    if x == y || ((multiply.reg, multiply.rm) != (x, y) && (multiply.reg, multiply.rm) != (y, x)) {
        return None;
    }
    let (sum, addend) = pair(&add)?;
    if add.k != 0 || addend != multiply.reg || sum == x || sum == y {
        return None;
    }
    if jo.kind != K_JCC || jo.k != 0 {
        return None;
    }
    let overflow = at.get().wrapping_sub(inc.len as u32).wrapping_add(jo.imm as u32);
    if inc.kind != K_INCDEC || inc.k != 0 || !inc.isreg || inc.ww != 8 {
        return None;
    }
    let counter = inc.rm;
    let t = reload.map_or(NONE, |d| d.reg);
    let written = [x, y, sum, counter, t];
    if written[..3].contains(&counter) || [x, sum, counter].contains(&t) {
        return None;
    }
    let steady = |d: &D| !written.iter().any(|r| *r != NONE && uses(d, *r));
    if reload.is_some_and(|d| !steady(&d)) {
        return None;
    }
    let element = |d: &D, size: u8, taken: &[u8]| {
        let (fixed, scale, shift) = match (d.base == counter, d.idx == counter) {
            (true, false) => (d.idx, d.scale, 0),
            (false, true) => (d.base, 0, d.scale),
            _ => return None,
        };
        if taken.contains(&fixed) && fixed != NONE {
            return None;
        }
        Some(Element { size, fixed, scale, shift, disp: d.disp })
    };
    let elements = [element(&first, sizes[0], &[x, y, sum, t])?, element(&second, sizes[1], &[x, if y == t { x } else { y }, sum])?];
    let check = || {
        let (compare, jump) = (next()?, next()?);
        let limit = if compare.kind == K_ALU_R_RM && !compare.isreg && compare.ww == 8 && compare.reg == counter && steady(&compare) {
            NONE
        } else {
            let (a, limit) = pair(&compare)?;
            if a != counter || written.contains(&limit) {
                return None;
            }
            limit
        };
        if compare.k != 7 || jump.kind != K_JCC || !matches!(jump.k >> 1, 1 | 2 | 3 | 6 | 7) {
            return None;
        }
        Some(Check { limit, compare, cc: jump.k, taken: at.get().wrapping_add(jump.imm as u32), fall: at.get() })
    };
    let one = check()?;
    let most = 7 + reload.is_some() as u8;
    let mut it = MultiplyAdd { first, reload, elements, registers: [x, y], product: multiply.reg, sum, counter, overflow, checks: [one; 2], count: 1, most, below: false };
    if one.taken == pc || one.fall == pc {
        it.below = one.cc == 2 && one.taken == pc;
        return Some(it);
    }
    let two = check()?;
    if two.taken == pc || two.fall == pc {
        it.checks[1] = two;
        it.count = 2;
        it.most += 2;
        it.below = one.cc == 3 && two.cc == 2 && two.taken == pc;
        return Some(it);
    }
    None
}

/// Whether the condition `cc` holds after `cmp a, b` on 64-bit registers, for the conditions that
/// `multiply_add_at` accepts.
#[inline(always)]
fn compared(cc: u8, a: u64, b: u64) -> bool {
    let holds = match cc >> 1 {
        1 => a < b,
        2 => a == b,
        3 => a <= b,
        6 => (a as i64) < (b as i64),
        _ => (a as i64) <= (b as i64),
    };
    holds ^ (cc & 1 == 1)
}

/// An element of `S` bytes (1, 2 or 4) at `p`, sign-extended.
#[inline(always)]
unsafe fn element<const S: usize>(p: *const u8) -> i32 {
    match S {
        1 => *p as i8 as i32,
        2 => i16::from_le((p as *const i16).read_unaligned()) as i32,
        _ => i32::from_le((p as *const i32).read_unaligned()),
    }
}

/// Adds to `sum` the products of up to `count` pairs of elements of `A` and `B` bytes, which lie
/// `steps` apart from `at`. It stops before a sum that overflows. It returns how many products it
/// added, whether it stopped for an overflow, and the last pair that it read.
#[inline(always)]
unsafe fn products<const A: usize, const B: usize>(at: [*const u8; 2], steps: [usize; 2], count: u32, sum: &mut i64) -> (u32, bool, i32, i32) {
    let [mut a, mut b] = at;
    let mut total = *sum;
    let (mut x, mut y) = (0, 0);
    let mut done = 0;
    let mut stopped = false;
    while done < count {
        x = element::<A>(a);
        y = element::<B>(b);
        let (next, overflow) = total.overflowing_add(x as i64 * y as i64);
        if overflow {
            stopped = true;
            break;
        }
        total = next;
        a = a.add(steps[0]);
        b = b.add(steps[1]);
        done += 1;
    }
    *sum = total;
    (done, stopped, x, y)
}

/// Where a `MultiplyAdd` stopped: at an instruction after one of its jumps, or at the head with
/// an element that cannot be read, which the first instruction's own form has to report.
const AT_HEAD: u32 = u32::MAX - 1;

fn run_multiply_add(cpu: &mut Cpu, d: &D, pc: u32) -> u32 {
    let it = unsafe { &*cpu.loops.as_ptr().add(d.imm as usize) };
    let most = it.most as u32;
    if cpu.left < most {
        return run_form(cpu, &it.first, pc);
    }
    let mut fixed = [0u64; 5];
    let reloaded = match it.reload {
        Some(d) => {
            let at = cpu.ea(&d);
            match cpu.mem.read(at, 8) {
                Ok(v) => Some((d.reg, v)),
                Err(_) => return run_form(cpu, &it.first, pc),
            }
        }
        None => None,
    };
    for (i, e) in it.elements.iter().enumerate() {
        let register = match reloaded {
            _ if e.fixed == NONE => 0,
            Some((r, v)) if r == e.fixed => v,
            _ => cpu.reg(e.fixed),
        };
        fixed[i] = e.disp.wrapping_add(register << e.scale);
    }
    for i in 0..it.count as usize {
        let check = &it.checks[i];
        fixed[2 + i] = if check.limit == NONE {
            let at = cpu.ea(&check.compare);
            match cpu.mem.read(at, 8) {
                Ok(v) => v,
                Err(_) => return run_form(cpu, &it.first, pc),
            }
        } else {
            cpu.reg(check.limit)
        };
    }
    let [e0, e1] = it.elements;
    let before = 4 + it.reload.is_some() as u32;
    let two = it.count == 2;
    let mut counter = cpu.reg(it.counter);
    let mut sum = cpu.reg(it.sum) as i64;
    let mut left = cpu.left;
    let (mut x, mut y, mut product, mut limit) = (0u64, 0u64, 0i64, 0u64);
    let mut any = false;
    let mut flags = SUBTRACTED;
    let mut stopped = false;
    let bound = if two { fixed[2].min(fixed[3]) } else { fixed[2] };
    if it.below && counter < bound {
        let mut count = (bound - counter - 1).min(((left - most) / (most + 1)) as u64);
        let mut at = [core::ptr::null(); 2];
        for (i, e) in it.elements.iter().enumerate() {
            let offset = fixed[i].wrapping_add(counter << e.shift).wrapping_sub(cpu.mem.base);
            let end = (cpu.mem.len - e.size as u32) as u64;
            count = if offset <= end { count.min(((end - offset) >> e.shift) + 1) } else { 0 };
            at[i] = unsafe { cpu.mem.data.add(offset as u32 as usize) as *const u8 };
        }
        let steps = [1usize << e0.shift, 1usize << e1.shift];
        let count = count as u32;
        let (done, overflow, a, b) = unsafe {
            match (e0.size, e1.size) {
                (1, 4) => products::<1, 4>(at, steps, count, &mut sum),
                (4, 4) => products::<4, 4>(at, steps, count, &mut sum),
                (4, 1) => products::<4, 1>(at, steps, count, &mut sum),
                (1, 1) => products::<1, 1>(at, steps, count, &mut sum),
                _ => (0, false, 0, 0),
            }
        };
        if done > 0 || overflow {
            any = true;
            x = a as i64 as u64;
            y = b as i64 as u64;
            product = a as i64 * b as i64;
            counter = counter.wrapping_add(done as u64);
            left -= done * (most + 1);
            limit = fixed[1 + it.count as usize];
        }
        if overflow {
            left -= before;
            flags = ADDED;
            stopped = true;
        }
    }
    let next = loop {
        if stopped {
            break it.overflow;
        }
        let at_x = fixed[0].wrapping_add(counter << e0.shift);
        let at_y = fixed[1].wrapping_add(counter << e1.shift);
        let (a, b) = match (cpu.mem.read(at_x, e0.size as usize), cpu.mem.read(at_y, e1.size as usize)) {
            (Ok(a), Ok(b)) => (a, b),
            _ => break AT_HEAD,
        };
        x = sx(a, e0.size as usize);
        y = sx(b, e1.size as usize);
        product = (x as i32 as i64) * (y as i32 as i64);
        any = true;
        left -= before;
        let (total, overflow) = sum.overflowing_add(product);
        if overflow {
            flags = ADDED;
            break it.overflow;
        }
        sum = total;
        counter = counter.wrapping_add(1);
        left -= 3;
        limit = fixed[2];
        let mut next = if compared(it.checks[0].cc, counter, limit) { it.checks[0].taken } else { it.checks[0].fall };
        if two && next == it.checks[0].fall {
            limit = fixed[3];
            next = if compared(it.checks[1].cc, counter, limit) { it.checks[1].taken } else { it.checks[1].fall };
            left -= 2;
        }
        if next != pc || left <= most {
            break next;
        }
        left -= 1;
    };
    cpu.left = left;
    if any {
        cpu.set_reg(it.registers[0], x);
        cpu.set_reg(it.registers[1], y);
        cpu.set_reg(it.product, product as u64);
        if let Some((r, v)) = reloaded.filter(|(r, _)| *r != it.registers[1]) {
            cpu.set_reg(r, v);
        }
        cpu.set_reg(it.counter, counter);
        if flags == ADDED {
            let r = cpu.alu_later(0, sum as u64, product as u64, 8);
            cpu.set_reg(it.sum, r);
        } else {
            cpu.set_reg(it.sum, sum as u64);
            cpu.alu_later(7, counter, limit, 8);
        }
    }
    if next == AT_HEAD {
        return run_form(cpu, &it.first, pc);
    }
    next
}

/// Whether the form sets all the flags and reads none.
fn sets_flags(d: &D) -> bool {
    match d.kind {
        K_ALU_RM_R | K_ALU_R_RM | K_ALU_IMM => d.k != 2 && d.k != 3,
        K_TEST => true,
        _ => false,
    }
}

/// Replaces a decoded form by a narrower one that does the same, given the `pc` after it and the
/// forms of other instructions. The image's executable bytes do not change, so what follows an
/// instruction is fixed.
fn refine(mut d: D, after: u32, form_at: &dyn Fn(u32) -> Option<D>) -> D {
    d = narrowed(d, after, form_at);
    d.run = runner(&d);
    d
}

fn narrowed(mut d: D, after: u32, form_at: &dyn Fn(u32) -> Option<D>) -> D {
    let next = form_at(after);
    let wide = d.ww == 4 || d.ww == 8;
    if d.kind == K_ALU_R_RM && d.isreg {
        (d.reg, d.rm) = (d.rm, d.reg);
        d.kind = K_ALU_RM_R;
    }
    if d.kind == K_MOV_R_RM && d.isreg {
        (d.reg, d.rm) = (d.rm, d.reg);
        d.kind = K_MOV_RM_R;
    }
    if d.kind == K_INCDEC {
        d.nf = matches!(next, Some(n) if sets_flags(&n));
    }
    if sets_flags(&d) {
        match next {
            Some(n) if sets_flags(&n) => d.nf = true,
            Some(n) if n.kind == K_JCC && d.isreg && (d.k == 7 || d.kind == K_TEST) => {
                d.cc = n.k;
                d.after = after.wrapping_add(n.len as u32);
                d.jump = d.after.wrapping_add(n.imm as u32);
                if d.kind == K_TEST {
                    d.k = 4;
                }
                d.kind = if d.kind == K_ALU_IMM { K_RI_JCC } else { K_RR_JCC };
                d.nf = matches!((form_at(d.jump), form_at(d.after)), (Some(a), Some(b)) if sets_flags(&a) && sets_flags(&b));
                return d;
            }
            _ => {}
        }
    }
    if d.isreg && wide {
        d.kind = match (d.kind, d.ww) {
            (K_ALU_RM_R, 8) => K_ALU_RR64,
            (K_ALU_RM_R, _) => K_ALU_RR32,
            (K_ALU_IMM, 8) => K_ALU_RI64,
            (K_ALU_IMM, _) => K_ALU_RI32,
            (K_MOV_RM_R, 8) => K_MOV_RR64,
            (K_MOV_RM_R, _) => K_MOV_RR32,
            (kind, _) => kind,
        };
    }
    if d.kind == K_LEA && d.ww == 8 {
        d.kind = K_LEA64;
    }
    d
}

/// Runs the decoded form of the instruction at `pc`, and returns the next `pc`, or `STOP`.
type Run = for<'a, 'b, 'c> fn(&'a mut Cpu<'b>, &'c D, u32) -> u32;

/// No instruction is at this `pc`. A form returns it after it has set `Cpu::err`.
const STOP: u32 = u32::MAX;

fn run_form(cpu: &mut Cpu, d: &D, pc: u32) -> u32 {
    match cpu.exec(d, pc) {
        Ok(next) => next,
        Err(e) => cpu.fail(pc, e),
    }
}

/// The general decoder.
fn run_step(cpu: &mut Cpu, _: &D, pc: u32) -> u32 {
    cpu.leave(pc);
    cpu.insns = cpu.done + (cpu.chunk - cpu.left) as u64;
    match cpu.step() {
        Ok(()) => cpu.target(cpu.rip),
        Err(e) => {
            cpu.err = Some(e);
            STOP
        }
    }
}

fn run_rr64<const K: u8, const NF: bool>(cpu: &mut Cpu, d: &D, pc: u32) -> u32 {
    let (a, b) = (cpu.reg(d.rm), cpu.reg(d.reg));
    let r = if NF { plain(K, a, b) } else { cpu.alu_form(K, a, b, 8) };
    if K != 7 {
        cpu.set_reg(d.rm, r);
    }
    pc.wrapping_add(d.len as u32)
}

fn run_ri64<const K: u8, const NF: bool>(cpu: &mut Cpu, d: &D, pc: u32) -> u32 {
    let (a, b) = (cpu.reg(d.rm), d.imm);
    let r = if NF { plain(K, a, b) } else { cpu.alu_form(K, a, b, 8) };
    if K != 7 {
        cpu.set_reg(d.rm, r);
    }
    pc.wrapping_add(d.len as u32)
}

fn run_rr32<const K: u8, const NF: bool>(cpu: &mut Cpu, d: &D, pc: u32) -> u32 {
    let (a, b) = (cpu.reg(d.rm) as u32 as u64, cpu.reg(d.reg) as u32 as u64);
    let r = if NF { plain(K, a, b) } else { cpu.alu_form(K, a, b, 4) };
    if K != 7 {
        cpu.set_reg(d.rm, r as u32 as u64);
    }
    pc.wrapping_add(d.len as u32)
}

fn run_ri32<const K: u8, const NF: bool>(cpu: &mut Cpu, d: &D, pc: u32) -> u32 {
    let (a, b) = (cpu.reg(d.rm) as u32 as u64, d.imm);
    let r = if NF { plain(K, a, b) } else { cpu.alu_form(K, a, b, 4) };
    if K != 7 {
        cpu.set_reg(d.rm, r as u32 as u64);
    }
    pc.wrapping_add(d.len as u32)
}

/// `inc` or `dec` of a 64-bit register whose flags nothing reads.
fn run_incdec64<const DEC: bool>(cpu: &mut Cpu, d: &D, pc: u32) -> u32 {
    let a = cpu.reg(d.rm);
    cpu.set_reg(d.rm, if DEC { a.wrapping_sub(1) } else { a.wrapping_add(1) });
    pc.wrapping_add(d.len as u32)
}

fn run_mov_rr64(cpu: &mut Cpu, d: &D, pc: u32) -> u32 {
    cpu.set_reg(d.rm, cpu.reg(d.reg));
    pc.wrapping_add(d.len as u32)
}

fn run_mov_rr32(cpu: &mut Cpu, d: &D, pc: u32) -> u32 {
    cpu.set_reg(d.rm, cpu.reg(d.reg) as u32 as u64);
    pc.wrapping_add(d.len as u32)
}

fn run_mov_r_imm(cpu: &mut Cpu, d: &D, pc: u32) -> u32 {
    cpu.set_reg(d.rm, d.imm);
    pc.wrapping_add(d.len as u32)
}

fn run_lea64(cpu: &mut Cpu, d: &D, pc: u32) -> u32 {
    let a = cpu.ea(d);
    cpu.set_reg(d.reg, a);
    pc.wrapping_add(d.len as u32)
}

fn run_load<const W: usize>(cpu: &mut Cpu, d: &D, pc: u32) -> u32 {
    let a = cpu.ea(d);
    match cpu.mem.read(a, W) {
        Ok(v) => {
            cpu.set_reg(d.reg, v);
            pc.wrapping_add(d.len as u32)
        }
        Err(e) => cpu.fail(pc, e),
    }
}

fn run_store<const W: usize>(cpu: &mut Cpu, d: &D, pc: u32) -> u32 {
    let a = cpu.ea(d);
    match cpu.mem.write(a, W, cpu.reg(d.reg)) {
        Ok(()) => pc.wrapping_add(d.len as u32),
        Err(e) => cpu.fail(pc, e),
    }
}

fn run_jmp(_: &mut Cpu, d: &D, pc: u32) -> u32 {
    pc.wrapping_add(d.len as u32).wrapping_add(d.imm as u32)
}

fn run_jcc<const C: u8>(cpu: &mut Cpu, d: &D, pc: u32) -> u32 {
    let next = pc.wrapping_add(d.len as u32);
    if cpu.cond(C) {
        next.wrapping_add(d.imm as u32)
    } else {
        next
    }
}

/// `cmp` on registers of `W` bytes (4 or 8), or on one and an immediate, with the jump on `C`
/// after it.
fn run_cmp_jcc<const C: u8, const IMM: bool, const NF: bool, const W: usize>(cpu: &mut Cpu, d: &D, pc: u32) -> u32 {
    let m = mask(W);
    let a = cpu.reg(d.rm) & m;
    let b = if IMM { d.imm & m } else { cpu.reg(d.reg) & m };
    if !NF || cpu.left == 0 {
        cpu.alu_later(7, a, b, W);
    }
    if cpu.left == 0 {
        return pc.wrapping_add(d.len as u32);
    }
    cpu.left -= 1;
    let holds = match C >> 1 {
        1 => a < b,
        2 => a == b,
        3 => a <= b,
        6 => (sx(a, W) as i64) < (sx(b, W) as i64),
        7 => (sx(a, W) as i64) <= (sx(b, W) as i64),
        _ => {
            cpu.alu_later(7, a, b, W);
            cpu.cond(C & 14)
        }
    };
    if holds ^ (C & 1 == 1) {
        d.jump
    } else {
        d.after
    }
}

/// `test` on registers of `W` bytes (4 or 8), with the jump on `C` after it.
fn run_test_jcc<const C: u8, const NF: bool, const W: usize>(cpu: &mut Cpu, d: &D, pc: u32) -> u32 {
    let m = mask(W);
    let (a, b) = (cpu.reg(d.rm) & m, cpu.reg(d.reg) & m);
    let r = a & b;
    if !NF || cpu.left == 0 {
        cpu.alu_later(4, a, b, W);
    }
    if cpu.left == 0 {
        return pc.wrapping_add(d.len as u32);
    }
    cpu.left -= 1;
    let holds = match C >> 1 {
        0 | 1 => false,
        2 | 3 => r == 0,
        4 | 6 => neg(r, W),
        7 => r == 0 || neg(r, W),
        _ => {
            cpu.alu_later(4, a, b, W);
            cpu.cond(C & 14)
        }
    };
    if holds ^ (C & 1 == 1) {
        d.jump
    } else {
        d.after
    }
}

impl<'a> Cpu<'a> {
    /// Register `i`. A decoded form's register numbers are below 16.
    #[inline(always)]
    fn reg(&self, i: u8) -> u64 {
        self.r[(i & 15) as usize]
    }

    #[inline(always)]
    fn set_reg(&mut self, i: u8, v: u64) {
        self.r[(i & 15) as usize] = v;
    }

    /// Ends the loop with `e` at the instruction at `pc`.
    #[inline(never)]
    fn fail(&mut self, pc: u32, e: Exit) -> u32 {
        self.rip = self.lo.wrapping_add(pc as u64);
        self.err = Some(e);
        STOP
    }
}

/// What runs the form `d`.
fn runner(d: &D) -> Run {
    match d.kind {
        K_INCDEC if d.isreg && d.ww == 8 && d.nf => {
            if d.k == 0 {
                run_incdec64::<false>
            } else {
                run_incdec64::<true>
            }
        }
        K_ALU_RR64 => match (d.k & 7, d.nf) {
        (0, false) => run_rr64::<0, false>,
        (0, true) => run_rr64::<0, true>,
        (1, false) => run_rr64::<1, false>,
        (1, true) => run_rr64::<1, true>,
        (2, false) => run_rr64::<2, false>,
        (2, true) => run_rr64::<2, true>,
        (3, false) => run_rr64::<3, false>,
        (3, true) => run_rr64::<3, true>,
        (4, false) => run_rr64::<4, false>,
        (4, true) => run_rr64::<4, true>,
        (5, false) => run_rr64::<5, false>,
        (5, true) => run_rr64::<5, true>,
        (6, false) => run_rr64::<6, false>,
        (6, true) => run_rr64::<6, true>,
        (7, false) => run_rr64::<7, false>,
        (7, true) => run_rr64::<7, true>,
            _ => run_form,
        },
        K_ALU_RI64 => match (d.k & 7, d.nf) {
        (0, false) => run_ri64::<0, false>,
        (0, true) => run_ri64::<0, true>,
        (1, false) => run_ri64::<1, false>,
        (1, true) => run_ri64::<1, true>,
        (2, false) => run_ri64::<2, false>,
        (2, true) => run_ri64::<2, true>,
        (3, false) => run_ri64::<3, false>,
        (3, true) => run_ri64::<3, true>,
        (4, false) => run_ri64::<4, false>,
        (4, true) => run_ri64::<4, true>,
        (5, false) => run_ri64::<5, false>,
        (5, true) => run_ri64::<5, true>,
        (6, false) => run_ri64::<6, false>,
        (6, true) => run_ri64::<6, true>,
        (7, false) => run_ri64::<7, false>,
        (7, true) => run_ri64::<7, true>,
            _ => run_form,
        },
        K_ALU_RR32 => match (d.k & 7, d.nf) {
        (0, false) => run_rr32::<0, false>,
        (0, true) => run_rr32::<0, true>,
        (1, false) => run_rr32::<1, false>,
        (1, true) => run_rr32::<1, true>,
        (2, false) => run_rr32::<2, false>,
        (2, true) => run_rr32::<2, true>,
        (3, false) => run_rr32::<3, false>,
        (3, true) => run_rr32::<3, true>,
        (4, false) => run_rr32::<4, false>,
        (4, true) => run_rr32::<4, true>,
        (5, false) => run_rr32::<5, false>,
        (5, true) => run_rr32::<5, true>,
        (6, false) => run_rr32::<6, false>,
        (6, true) => run_rr32::<6, true>,
        (7, false) => run_rr32::<7, false>,
        (7, true) => run_rr32::<7, true>,
            _ => run_form,
        },
        K_ALU_RI32 => match (d.k & 7, d.nf) {
        (0, false) => run_ri32::<0, false>,
        (0, true) => run_ri32::<0, true>,
        (1, false) => run_ri32::<1, false>,
        (1, true) => run_ri32::<1, true>,
        (2, false) => run_ri32::<2, false>,
        (2, true) => run_ri32::<2, true>,
        (3, false) => run_ri32::<3, false>,
        (3, true) => run_ri32::<3, true>,
        (4, false) => run_ri32::<4, false>,
        (4, true) => run_ri32::<4, true>,
        (5, false) => run_ri32::<5, false>,
        (5, true) => run_ri32::<5, true>,
        (6, false) => run_ri32::<6, false>,
        (6, true) => run_ri32::<6, true>,
        (7, false) => run_ri32::<7, false>,
        (7, true) => run_ri32::<7, true>,
            _ => run_form,
        },
        K_MOV_RR64 => run_mov_rr64,
        K_MOV_RR32 => run_mov_rr32,
        K_MOV_R_IMM => run_mov_r_imm,
        K_LEA64 => run_lea64,
        K_MOV_R_RM if !d.isreg && d.ww == 8 => run_load::<8>,
        K_MOV_R_RM if !d.isreg && d.ww == 4 => run_load::<4>,
        K_MOV_RM_R if !d.isreg && d.ww == 8 => run_store::<8>,
        K_MOV_RM_R if !d.isreg && d.ww == 4 => run_store::<4>,
        K_JMP => run_jmp,
        K_JCC => match d.k & 15 {
        0 => run_jcc::<0>,
        1 => run_jcc::<1>,
        2 => run_jcc::<2>,
        3 => run_jcc::<3>,
        4 => run_jcc::<4>,
        5 => run_jcc::<5>,
        6 => run_jcc::<6>,
        7 => run_jcc::<7>,
        8 => run_jcc::<8>,
        9 => run_jcc::<9>,
        10 => run_jcc::<10>,
        11 => run_jcc::<11>,
        12 => run_jcc::<12>,
        13 => run_jcc::<13>,
        14 => run_jcc::<14>,
        15 => run_jcc::<15>,
            _ => run_form,
        },
        K_RR_JCC if d.ww == 8 && d.k == 7 => match (d.cc & 15, d.nf) {
            (0, false) => run_cmp_jcc::<0, false, false, 8>,
            (0, true) => run_cmp_jcc::<0, false, true, 8>,
            (1, false) => run_cmp_jcc::<1, false, false, 8>,
            (1, true) => run_cmp_jcc::<1, false, true, 8>,
            (2, false) => run_cmp_jcc::<2, false, false, 8>,
            (2, true) => run_cmp_jcc::<2, false, true, 8>,
            (3, false) => run_cmp_jcc::<3, false, false, 8>,
            (3, true) => run_cmp_jcc::<3, false, true, 8>,
            (4, false) => run_cmp_jcc::<4, false, false, 8>,
            (4, true) => run_cmp_jcc::<4, false, true, 8>,
            (5, false) => run_cmp_jcc::<5, false, false, 8>,
            (5, true) => run_cmp_jcc::<5, false, true, 8>,
            (6, false) => run_cmp_jcc::<6, false, false, 8>,
            (6, true) => run_cmp_jcc::<6, false, true, 8>,
            (7, false) => run_cmp_jcc::<7, false, false, 8>,
            (7, true) => run_cmp_jcc::<7, false, true, 8>,
            (8, false) => run_cmp_jcc::<8, false, false, 8>,
            (8, true) => run_cmp_jcc::<8, false, true, 8>,
            (9, false) => run_cmp_jcc::<9, false, false, 8>,
            (9, true) => run_cmp_jcc::<9, false, true, 8>,
            (10, false) => run_cmp_jcc::<10, false, false, 8>,
            (10, true) => run_cmp_jcc::<10, false, true, 8>,
            (11, false) => run_cmp_jcc::<11, false, false, 8>,
            (11, true) => run_cmp_jcc::<11, false, true, 8>,
            (12, false) => run_cmp_jcc::<12, false, false, 8>,
            (12, true) => run_cmp_jcc::<12, false, true, 8>,
            (13, false) => run_cmp_jcc::<13, false, false, 8>,
            (13, true) => run_cmp_jcc::<13, false, true, 8>,
            (14, false) => run_cmp_jcc::<14, false, false, 8>,
            (14, true) => run_cmp_jcc::<14, false, true, 8>,
            (15, false) => run_cmp_jcc::<15, false, false, 8>,
            (15, true) => run_cmp_jcc::<15, false, true, 8>,
            _ => run_form,
        },
        K_RR_JCC if d.ww == 8 && d.k == 4 => match (d.cc & 15, d.nf) {
            (0, false) => run_test_jcc::<0, false, 8>,
            (0, true) => run_test_jcc::<0, true, 8>,
            (1, false) => run_test_jcc::<1, false, 8>,
            (1, true) => run_test_jcc::<1, true, 8>,
            (2, false) => run_test_jcc::<2, false, 8>,
            (2, true) => run_test_jcc::<2, true, 8>,
            (3, false) => run_test_jcc::<3, false, 8>,
            (3, true) => run_test_jcc::<3, true, 8>,
            (4, false) => run_test_jcc::<4, false, 8>,
            (4, true) => run_test_jcc::<4, true, 8>,
            (5, false) => run_test_jcc::<5, false, 8>,
            (5, true) => run_test_jcc::<5, true, 8>,
            (6, false) => run_test_jcc::<6, false, 8>,
            (6, true) => run_test_jcc::<6, true, 8>,
            (7, false) => run_test_jcc::<7, false, 8>,
            (7, true) => run_test_jcc::<7, true, 8>,
            (8, false) => run_test_jcc::<8, false, 8>,
            (8, true) => run_test_jcc::<8, true, 8>,
            (9, false) => run_test_jcc::<9, false, 8>,
            (9, true) => run_test_jcc::<9, true, 8>,
            (10, false) => run_test_jcc::<10, false, 8>,
            (10, true) => run_test_jcc::<10, true, 8>,
            (11, false) => run_test_jcc::<11, false, 8>,
            (11, true) => run_test_jcc::<11, true, 8>,
            (12, false) => run_test_jcc::<12, false, 8>,
            (12, true) => run_test_jcc::<12, true, 8>,
            (13, false) => run_test_jcc::<13, false, 8>,
            (13, true) => run_test_jcc::<13, true, 8>,
            (14, false) => run_test_jcc::<14, false, 8>,
            (14, true) => run_test_jcc::<14, true, 8>,
            (15, false) => run_test_jcc::<15, false, 8>,
            (15, true) => run_test_jcc::<15, true, 8>,
            _ => run_form,
        },
        K_RI_JCC if d.ww == 8 => match (d.cc & 15, d.nf) {
            (0, false) => run_cmp_jcc::<0, true, false, 8>,
            (0, true) => run_cmp_jcc::<0, true, true, 8>,
            (1, false) => run_cmp_jcc::<1, true, false, 8>,
            (1, true) => run_cmp_jcc::<1, true, true, 8>,
            (2, false) => run_cmp_jcc::<2, true, false, 8>,
            (2, true) => run_cmp_jcc::<2, true, true, 8>,
            (3, false) => run_cmp_jcc::<3, true, false, 8>,
            (3, true) => run_cmp_jcc::<3, true, true, 8>,
            (4, false) => run_cmp_jcc::<4, true, false, 8>,
            (4, true) => run_cmp_jcc::<4, true, true, 8>,
            (5, false) => run_cmp_jcc::<5, true, false, 8>,
            (5, true) => run_cmp_jcc::<5, true, true, 8>,
            (6, false) => run_cmp_jcc::<6, true, false, 8>,
            (6, true) => run_cmp_jcc::<6, true, true, 8>,
            (7, false) => run_cmp_jcc::<7, true, false, 8>,
            (7, true) => run_cmp_jcc::<7, true, true, 8>,
            (8, false) => run_cmp_jcc::<8, true, false, 8>,
            (8, true) => run_cmp_jcc::<8, true, true, 8>,
            (9, false) => run_cmp_jcc::<9, true, false, 8>,
            (9, true) => run_cmp_jcc::<9, true, true, 8>,
            (10, false) => run_cmp_jcc::<10, true, false, 8>,
            (10, true) => run_cmp_jcc::<10, true, true, 8>,
            (11, false) => run_cmp_jcc::<11, true, false, 8>,
            (11, true) => run_cmp_jcc::<11, true, true, 8>,
            (12, false) => run_cmp_jcc::<12, true, false, 8>,
            (12, true) => run_cmp_jcc::<12, true, true, 8>,
            (13, false) => run_cmp_jcc::<13, true, false, 8>,
            (13, true) => run_cmp_jcc::<13, true, true, 8>,
            (14, false) => run_cmp_jcc::<14, true, false, 8>,
            (14, true) => run_cmp_jcc::<14, true, true, 8>,
            (15, false) => run_cmp_jcc::<15, true, false, 8>,
            (15, true) => run_cmp_jcc::<15, true, true, 8>,
            _ => run_form,
        },
        K_RR_JCC if d.ww == 4 && d.k == 7 => match (d.cc & 15, d.nf) {
            (0, false) => run_cmp_jcc::<0, false, false, 4>,
            (0, true) => run_cmp_jcc::<0, false, true, 4>,
            (1, false) => run_cmp_jcc::<1, false, false, 4>,
            (1, true) => run_cmp_jcc::<1, false, true, 4>,
            (2, false) => run_cmp_jcc::<2, false, false, 4>,
            (2, true) => run_cmp_jcc::<2, false, true, 4>,
            (3, false) => run_cmp_jcc::<3, false, false, 4>,
            (3, true) => run_cmp_jcc::<3, false, true, 4>,
            (4, false) => run_cmp_jcc::<4, false, false, 4>,
            (4, true) => run_cmp_jcc::<4, false, true, 4>,
            (5, false) => run_cmp_jcc::<5, false, false, 4>,
            (5, true) => run_cmp_jcc::<5, false, true, 4>,
            (6, false) => run_cmp_jcc::<6, false, false, 4>,
            (6, true) => run_cmp_jcc::<6, false, true, 4>,
            (7, false) => run_cmp_jcc::<7, false, false, 4>,
            (7, true) => run_cmp_jcc::<7, false, true, 4>,
            (8, false) => run_cmp_jcc::<8, false, false, 4>,
            (8, true) => run_cmp_jcc::<8, false, true, 4>,
            (9, false) => run_cmp_jcc::<9, false, false, 4>,
            (9, true) => run_cmp_jcc::<9, false, true, 4>,
            (10, false) => run_cmp_jcc::<10, false, false, 4>,
            (10, true) => run_cmp_jcc::<10, false, true, 4>,
            (11, false) => run_cmp_jcc::<11, false, false, 4>,
            (11, true) => run_cmp_jcc::<11, false, true, 4>,
            (12, false) => run_cmp_jcc::<12, false, false, 4>,
            (12, true) => run_cmp_jcc::<12, false, true, 4>,
            (13, false) => run_cmp_jcc::<13, false, false, 4>,
            (13, true) => run_cmp_jcc::<13, false, true, 4>,
            (14, false) => run_cmp_jcc::<14, false, false, 4>,
            (14, true) => run_cmp_jcc::<14, false, true, 4>,
            (15, false) => run_cmp_jcc::<15, false, false, 4>,
            (15, true) => run_cmp_jcc::<15, false, true, 4>,
            _ => run_form,
        },
        K_RR_JCC if d.ww == 4 && d.k == 4 => match (d.cc & 15, d.nf) {
            (0, false) => run_test_jcc::<0, false, 4>,
            (0, true) => run_test_jcc::<0, true, 4>,
            (1, false) => run_test_jcc::<1, false, 4>,
            (1, true) => run_test_jcc::<1, true, 4>,
            (2, false) => run_test_jcc::<2, false, 4>,
            (2, true) => run_test_jcc::<2, true, 4>,
            (3, false) => run_test_jcc::<3, false, 4>,
            (3, true) => run_test_jcc::<3, true, 4>,
            (4, false) => run_test_jcc::<4, false, 4>,
            (4, true) => run_test_jcc::<4, true, 4>,
            (5, false) => run_test_jcc::<5, false, 4>,
            (5, true) => run_test_jcc::<5, true, 4>,
            (6, false) => run_test_jcc::<6, false, 4>,
            (6, true) => run_test_jcc::<6, true, 4>,
            (7, false) => run_test_jcc::<7, false, 4>,
            (7, true) => run_test_jcc::<7, true, 4>,
            (8, false) => run_test_jcc::<8, false, 4>,
            (8, true) => run_test_jcc::<8, true, 4>,
            (9, false) => run_test_jcc::<9, false, 4>,
            (9, true) => run_test_jcc::<9, true, 4>,
            (10, false) => run_test_jcc::<10, false, 4>,
            (10, true) => run_test_jcc::<10, true, 4>,
            (11, false) => run_test_jcc::<11, false, 4>,
            (11, true) => run_test_jcc::<11, true, 4>,
            (12, false) => run_test_jcc::<12, false, 4>,
            (12, true) => run_test_jcc::<12, true, 4>,
            (13, false) => run_test_jcc::<13, false, 4>,
            (13, true) => run_test_jcc::<13, true, 4>,
            (14, false) => run_test_jcc::<14, false, 4>,
            (14, true) => run_test_jcc::<14, true, 4>,
            (15, false) => run_test_jcc::<15, false, 4>,
            (15, true) => run_test_jcc::<15, true, 4>,
            _ => run_form,
        },
        K_RI_JCC if d.ww == 4 => match (d.cc & 15, d.nf) {
            (0, false) => run_cmp_jcc::<0, true, false, 4>,
            (0, true) => run_cmp_jcc::<0, true, true, 4>,
            (1, false) => run_cmp_jcc::<1, true, false, 4>,
            (1, true) => run_cmp_jcc::<1, true, true, 4>,
            (2, false) => run_cmp_jcc::<2, true, false, 4>,
            (2, true) => run_cmp_jcc::<2, true, true, 4>,
            (3, false) => run_cmp_jcc::<3, true, false, 4>,
            (3, true) => run_cmp_jcc::<3, true, true, 4>,
            (4, false) => run_cmp_jcc::<4, true, false, 4>,
            (4, true) => run_cmp_jcc::<4, true, true, 4>,
            (5, false) => run_cmp_jcc::<5, true, false, 4>,
            (5, true) => run_cmp_jcc::<5, true, true, 4>,
            (6, false) => run_cmp_jcc::<6, true, false, 4>,
            (6, true) => run_cmp_jcc::<6, true, true, 4>,
            (7, false) => run_cmp_jcc::<7, true, false, 4>,
            (7, true) => run_cmp_jcc::<7, true, true, 4>,
            (8, false) => run_cmp_jcc::<8, true, false, 4>,
            (8, true) => run_cmp_jcc::<8, true, true, 4>,
            (9, false) => run_cmp_jcc::<9, true, false, 4>,
            (9, true) => run_cmp_jcc::<9, true, true, 4>,
            (10, false) => run_cmp_jcc::<10, true, false, 4>,
            (10, true) => run_cmp_jcc::<10, true, true, 4>,
            (11, false) => run_cmp_jcc::<11, true, false, 4>,
            (11, true) => run_cmp_jcc::<11, true, true, 4>,
            (12, false) => run_cmp_jcc::<12, true, false, 4>,
            (12, true) => run_cmp_jcc::<12, true, true, 4>,
            (13, false) => run_cmp_jcc::<13, true, false, 4>,
            (13, true) => run_cmp_jcc::<13, true, true, 4>,
            (14, false) => run_cmp_jcc::<14, true, false, 4>,
            (14, true) => run_cmp_jcc::<14, true, true, 4>,
            (15, false) => run_cmp_jcc::<15, true, false, 4>,
            (15, true) => run_cmp_jcc::<15, true, true, 4>,
            _ => run_form,
        },
        _ => run_form,
    }
}

/// An addition, subtraction or bitwise operation without its flags.
#[inline(always)]
fn plain(k: u8, a: u64, b: u64) -> u64 {
    match k {
        0 => a.wrapping_add(b),
        1 => a | b,
        4 => a & b,
        6 => a ^ b,
        _ => a.wrapping_sub(b),
    }
}

/// The name of a decoded form, as [`run_observed`] numbers them.
pub fn form_name(kind: u8) -> &'static str {
    const NAMES: [&str; 37] = [
        "general decoder",
        "alu r/m, r",
        "alu r, r/m",
        "alu r/m, imm",
        "test r/m, r",
        "mov r/m, r",
        "mov r, r/m",
        "lea",
        "movsxd",
        "mov r, imm",
        "mov r/m, imm",
        "shift r/m, imm",
        "shift r/m, cl",
        "push",
        "pop",
        "ret",
        "call rel",
        "jmp rel",
        "jcc",
        "setcc",
        "cmovcc",
        "movzx",
        "movsx",
        "imul r, r/m",
        "call r/m",
        "jmp r/m",
        "alu r64, r64",
        "alu r32, r32",
        "alu r64, imm",
        "alu r32, imm",
        "mov r64, r64",
        "mov r32, r32",
        "lea r64",
        "cmp or test r, r with jcc",
        "cmp r, imm with jcc",
        "inc or dec",
        "multiply-add loop",
    ];
    NAMES.get(kind as usize).copied().unwrap_or("?")
}

/// Decodes at `p`, which is the code at `rip`. It declines whatever `step` should run.
unsafe fn predecode(p: *const u8, rip: u64) -> Option<D> {
    let mut pos = 0usize;
    let mut p66 = false;
    let mut op;
    loop {
        op = *p.add(pos);
        pos += 1;
        match op {
            0x66 => p66 = true,
            0x2E | 0x3E => {}
            0xF0 | 0xF2 | 0xF3 => return None,
            _ => break,
        }
    }
    let mut rex = 0u8;
    if op & 0xF0 == 0x40 {
        rex = op;
        op = *p.add(pos);
        pos += 1;
    }
    let w: u8 = if rex & 8 != 0 {
        8
    } else if p66 {
        2
    } else {
        4
    };
    let rexb = (rex & 1) << 3;
    let mut d = D { run: run_form, kind: 0, k: 0, ww: w, isreg: true, reg: 0, rm: 0, base: NONE, idx: NONE, scale: 0, len: 0, nf: false, cc: 0, jump: 0, after: 0, disp: 0, imm: 0 };
    let mut riprel = false;
    macro_rules! modrm {
        () => {{
            let m = *p.add(pos);
            pos += 1;
            let md = m >> 6;
            d.reg = ((m >> 3) & 7) | ((rex & 4) << 1);
            let rm = m & 7;
            if md == 3 {
                d.isreg = true;
                d.rm = rm | rexb;
            } else {
                d.isreg = false;
                if rm == 4 {
                    let sib = *p.add(pos);
                    pos += 1;
                    d.scale = sib >> 6;
                    let idx = ((sib >> 3) & 7) | ((rex & 2) << 2);
                    let base = sib & 7;
                    if base == 5 && md == 0 {
                        d.disp = rd32(p, &mut pos) as i32 as i64 as u64;
                    } else {
                        d.base = base | rexb;
                    }
                    if idx != 4 {
                        d.idx = idx;
                    }
                } else if rm == 5 && md == 0 {
                    d.disp = rd32(p, &mut pos) as i32 as i64 as u64;
                    riprel = true;
                } else {
                    d.base = rm | rexb;
                }
                if md == 1 {
                    d.disp = *p.add(pos) as i8 as i64 as u64;
                    pos += 1;
                } else if md == 2 {
                    d.disp = rd32(p, &mut pos) as i32 as i64 as u64;
                }
            }
        }};
    }
    macro_rules! imm {
        ($w:expr) => {{
            match $w {
                1 => {
                    let x = *p.add(pos) as i8 as i64 as u64;
                    pos += 1;
                    x
                }
                2 => {
                    let x = u16::from_le((p.add(pos) as *const u16).read_unaligned()) as i16 as i64 as u64;
                    pos += 2;
                    x
                }
                _ => rd32(p, &mut pos) as i32 as i64 as u64,
            }
        }};
    }
    match op {
        0x00..=0x3F if (op & 7) < 4 => {
            d.k = op >> 3;
            if op & 1 == 0 {
                d.ww = 1;
            }
            d.kind = if op & 2 == 0 { K_ALU_RM_R } else { K_ALU_R_RM };
            modrm!();
        }
        0x50..=0x57 => {
            d.kind = K_PUSH;
            d.rm = (op & 7) | rexb;
        }
        0x58..=0x5F => {
            d.kind = K_POP;
            d.rm = (op & 7) | rexb;
        }
        0x63 => {
            d.kind = K_MOVSXD;
            modrm!();
        }
        0x70..=0x7F => {
            d.kind = K_JCC;
            d.k = op & 15;
            d.imm = imm!(1);
        }
        0x80 | 0x81 | 0x83 => {
            d.kind = K_ALU_IMM;
            if op == 0x80 {
                d.ww = 1;
            }
            modrm!();
            d.k = d.reg & 7;
            d.imm = if op == 0x81 { imm!(w) } else { imm!(1) };
        }
        0x84 | 0x85 => {
            d.kind = K_TEST;
            if op == 0x84 {
                d.ww = 1;
            }
            modrm!();
        }
        0x88 | 0x89 | 0x8A | 0x8B => {
            d.kind = if op < 0x8A { K_MOV_RM_R } else { K_MOV_R_RM };
            if op & 1 == 0 {
                d.ww = 1;
            }
            modrm!();
        }
        0x8D => {
            d.kind = K_LEA;
            modrm!();
            if d.isreg {
                return None;
            }
        }
        0xB8..=0xBF => {
            d.kind = K_MOV_R_IMM;
            d.rm = (op & 7) | rexb;
            if w == 8 {
                let lo = rd32(p, &mut pos) as u64;
                let hi = rd32(p, &mut pos) as u64;
                d.imm = lo | (hi << 32);
            } else if w == 4 {
                d.imm = rd32(p, &mut pos) as u64;
                d.ww = 8;
            } else {
                return None;
            }
        }
        0xC1 | 0xD1 | 0xD3 => {
            modrm!();
            d.k = d.reg & 7;
            if d.k == 2 || d.k == 3 {
                return None;
            }
            if op == 0xD3 {
                d.kind = K_SHIFT_CL;
            } else {
                d.kind = K_SHIFT_IMM;
                d.imm = if op == 0xC1 { imm!(1) & 0xFF } else { 1 };
            }
        }
        0xC3 => d.kind = K_RET,
        0xC6 | 0xC7 => {
            d.kind = K_MOV_RM_IMM;
            if op == 0xC6 {
                d.ww = 1;
            }
            modrm!();
            d.imm = imm!(d.ww);
        }
        0xE8 => {
            d.kind = K_CALL;
            d.imm = imm!(4);
        }
        0xE9 => {
            d.kind = K_JMP;
            d.imm = imm!(4);
        }
        0xEB => {
            d.kind = K_JMP;
            d.imm = imm!(1);
        }
        0xFE => {
            d.ww = 1;
            modrm!();
            d.k = d.reg & 7;
            if d.k > 1 {
                return None;
            }
            d.kind = K_INCDEC;
        }
        0xFF => {
            modrm!();
            d.k = d.reg & 7;
            d.kind = match d.k {
                0 | 1 => K_INCDEC,
                2 => K_CALL_RM,
                4 => K_JMP_RM,
                _ => return None,
            };
        }
        0x0F => {
            let op2 = *p.add(pos);
            pos += 1;
            match op2 {
                0x40..=0x4F => {
                    d.kind = K_CMOV;
                    d.k = op2 & 15;
                    modrm!();
                }
                0x80..=0x8F => {
                    d.kind = K_JCC;
                    d.k = op2 & 15;
                    d.imm = imm!(4);
                }
                0x90..=0x9F => {
                    d.kind = K_SETCC;
                    d.k = op2 & 15;
                    modrm!();
                }
                0xAF => {
                    d.kind = K_IMUL;
                    modrm!();
                }
                0xB6 | 0xB7 | 0xBE | 0xBF => {
                    d.kind = if op2 < 0xBE { K_MOVZX } else { K_MOVSX };
                    d.k = if op2 & 1 == 0 { 1 } else { 2 };
                    modrm!();
                }
                _ => return None,
            }
        }
        _ => return None,
    }
    d.len = pos as u8;
    if riprel {
        d.disp = d.disp.wrapping_add(rip).wrapping_add(pos as u64);
    }
    Some(d)
}

impl<'a> Cpu<'a> {
    #[inline(always)]
    fn ea(&self, d: &D) -> u64 {
        let mut a = d.disp;
        if d.base != NONE {
            a = a.wrapping_add(self.r[d.base as usize]);
        }
        if d.idx != NONE {
            a = a.wrapping_add(match d.scale {
                0 => self.r[d.idx as usize],
                1 => self.r[d.idx as usize] << 1,
                2 => self.r[d.idx as usize] << 2,
                _ => self.r[d.idx as usize] << 3,
            });
        }
        a
    }

    #[inline(always)]
    fn dget(&mut self, d: &D, w: usize) -> R<u64> {
        if d.isreg {
            Ok(self.getr(d.rm as usize, w))
        } else {
            let a = self.ea(d);
            self.mem.read(a, w)
        }
    }

    #[inline(always)]
    fn dset(&mut self, d: &D, w: usize, v: u64) -> R<()> {
        if d.isreg {
            self.setr(d.rm as usize, w, v);
            Ok(())
        } else {
            let a = self.ea(d);
            self.mem.write(a, w, v)
        }
    }

    /// The `pc` of the address `to`. If it is not within 2 GiB above the image's base, `rip` gets
    /// the address and `far` says so.
    #[inline(always)]
    fn target(&mut self, to: u64) -> u32 {
        let offset = to.wrapping_sub(self.lo);
        if offset < 1 << 31 {
            offset as u32
        } else {
            self.rip = to;
            self.far = true;
            u32::MAX
        }
    }

    /// Sets `rip` from a `pc` that `exec` or `target` returned.
    fn leave(&mut self, pc: u32) {
        if self.far {
            self.far = false;
        } else {
            self.rip = self.lo.wrapping_add(pc as i32 as i64 as u64);
        }
    }

    /// Runs the decoded form `d` of the instruction at `lo + pc`, and returns the next `pc`. A form
    /// that is two instructions takes one from `left` for the second, and runs only the first if
    /// none is left.
    fn exec(&mut self, d: &D, pc: u32) -> R<u32> {
        let w = d.ww as usize;
        let reg = d.reg as usize;
        let next = pc.wrapping_add(d.len as u32);
        match d.kind {
            K_ALU_RR64 | K_ALU_RI64 => {
                let a = self.r[d.rm as usize];
                let b = if d.kind == K_ALU_RR64 { self.r[reg] } else { d.imm };
                let r = if d.nf { plain(d.k, a, b) } else { self.alu_form(d.k, a, b, 8) };
                if d.k != 7 {
                    self.r[d.rm as usize] = r;
                }
            }
            K_ALU_RR32 | K_ALU_RI32 => {
                let a = self.r[d.rm as usize] as u32 as u64;
                let b = if d.kind == K_ALU_RR32 { self.r[reg] as u32 as u64 } else { d.imm };
                let r = if d.nf { plain(d.k, a, b) } else { self.alu_form(d.k, a, b, 4) };
                if d.k != 7 {
                    self.r[d.rm as usize] = r as u32 as u64;
                }
            }
            K_MOV_RR64 => self.r[d.rm as usize] = self.r[reg],
            K_MOV_RR32 => self.r[d.rm as usize] = self.r[reg] as u32 as u64,
            K_LEA64 => self.r[reg] = self.ea(d),
            K_RR_JCC | K_RI_JCC => {
                let a = self.getr(d.rm as usize, w);
                let b = if d.kind == K_RR_JCC { self.getr(reg, w) } else { d.imm };
                self.alu_later(d.k, a, b, w);
                if self.left == 0 {
                    return Ok(next);
                }
                self.left -= 1;
                return Ok(if self.cond(d.cc) { d.jump } else { d.after });
            }
            K_ALU_RM_R => {
                let a = self.dget(d, w)?;
                let b = self.getr(reg, w);
                let r = if d.nf { plain(d.k, a, b) } else { self.alu_form(d.k, a, b, w) };
                if d.k != 7 {
                    self.dset(d, w, r)?;
                }
            }
            K_ALU_R_RM => {
                let b = self.dget(d, w)?;
                let a = self.getr(reg, w);
                let r = if d.nf { plain(d.k, a, b) } else { self.alu_form(d.k, a, b, w) };
                if d.k != 7 {
                    self.setr(reg, w, r);
                }
            }
            K_ALU_IMM => {
                let a = self.dget(d, w)?;
                let r = if d.nf { plain(d.k, a, d.imm) } else { self.alu_form(d.k, a, d.imm, w) };
                if d.k != 7 {
                    self.dset(d, w, r)?;
                }
            }
            K_TEST => {
                let a = self.dget(d, w)?;
                let b = self.getr(reg, w);
                if !d.nf {
                    self.alu_later(4, a, b, w);
                }
            }
            K_MOV_RM_R => {
                let v = self.getr(reg, w);
                self.dset(d, w, v)?;
            }
            K_MOV_R_RM => {
                let v = self.dget(d, w)?;
                self.setr(reg, w, v);
            }
            K_LEA => {
                let a = self.ea(d);
                self.setr(reg, w, a);
            }
            K_MOVSXD => {
                let v = self.dget(d, 4)?;
                self.setr(reg, w, sx(v, 4));
            }
            K_MOV_R_IMM => self.r[d.rm as usize] = d.imm,
            K_MOV_RM_IMM => self.dset(d, w, d.imm)?,
            K_SHIFT_IMM | K_SHIFT_CL => {
                let count = if d.kind == K_SHIFT_IMM { d.imm as u8 } else { self.r[1] as u8 };
                let a = self.dget(d, w)?;
                self.settle();
                let r = self.shift(d.k, a, count, w);
                self.dset(d, w, r)?;
            }
            K_PUSH => {
                let v = self.r[d.rm as usize];
                self.push(v)?;
            }
            K_POP => {
                let v = self.pop()?;
                self.r[d.rm as usize] = v;
            }
            K_RET => {
                let to = self.pop()?;
                return Ok(self.target(to));
            }
            K_CALL => {
                self.push(self.lo.wrapping_add(next as u64))?;
                return Ok(next.wrapping_add(d.imm as u32));
            }
            K_JMP => return Ok(next.wrapping_add(d.imm as u32)),
            K_JCC => return Ok(if self.cond(d.k) { next.wrapping_add(d.imm as u32) } else { next }),
            K_SETCC => {
                let v = self.cond(d.k) as u64;
                self.dset(d, 1, v)?;
            }
            K_CMOV => {
                let v = self.dget(d, w)?;
                if self.cond(d.k) {
                    self.setr(reg, w, v);
                } else if w == 4 {
                    self.r[reg] = self.r[reg] as u32 as u64;
                }
            }
            K_MOVZX => {
                let v = self.dget(d, d.k as usize)?;
                self.setr(reg, w, v);
            }
            K_MOVSX => {
                let v = self.dget(d, d.k as usize)?;
                self.setr(reg, w, sx(v, d.k as usize));
            }
            K_IMUL => {
                let a = sx(self.dget(d, w)?, w) as i64;
                let b = sx(self.getr(reg, w), w) as i64;
                let (r, o) = if a as i32 as i64 == a && b as i32 as i64 == b {
                    ((a as i32 as i64).wrapping_mul(b as i32 as i64), false)
                } else {
                    a.overflowing_mul(b)
                };
                let o = o || sx(r as u64, w) as i64 != r;
                self.settle();
                self.cf = o;
                self.of = o;
                self.setr(reg, w, r as u64);
            }
            K_INCDEC => {
                let a = self.dget(d, w)?;
                let r = if d.nf {
                    (if d.k == 0 { a.wrapping_add(1) } else { a.wrapping_sub(1) }) & mask(w)
                } else {
                    self.settle();
                    let carry = self.cf;
                    let r = self.alu(if d.k == 0 { 0 } else { 5 }, a, 1, w);
                    self.cf = carry;
                    r
                };
                self.dset(d, w, r)?;
            }
            K_CALL_RM => {
                let to = self.dget(d, 8)?;
                self.push(self.lo.wrapping_add(next as u64))?;
                return Ok(self.target(to));
            }
            _ => {
                let to = self.dget(d, 8)?;
                return Ok(self.target(to));
            }
        }
        Ok(next)
    }
}

/// Loads the image, and returns its entry, its first address, the ends of its memory and of its
/// bytes from the file, the address and count of its program headers, and the bounds of its
/// executable segment.
fn load(elf: &[u8], mem: &mut Mem) -> Option<(u64, u64, u64, u64, u64, u64, u64, u64)> {
    if elf.len() < 64 || &elf[..4] != b"\x7fELF" || elf[4] != 2 {
        return None;
    }
    let entry = le64(&elf[0x18..]);
    let phoff = le64(&elf[0x20..]) as usize;
    let phentsize = u16::from_le_bytes([elf[0x36], elf[0x37]]) as usize;
    let phnum = u16::from_le_bytes([elf[0x38], elf[0x39]]) as usize;
    let mut lo = u64::MAX;
    let mut hi = 0u64;
    let mut hi_file = 0u64;
    let mut segs = Vec::new();
    let (mut writable, mut fixed_end, mut executable) = (u64::MAX, 0u64, None);
    for i in 0..phnum {
        let ph = elf.get(phoff + i * phentsize..phoff + (i + 1) * phentsize)?;
        if u32::from_le_bytes([ph[0], ph[1], ph[2], ph[3]]) != 1 {
            continue;
        }
        let (offset, vaddr, filesz, memsz) = (le64(&ph[8..]), le64(&ph[0x10..]), le64(&ph[0x20..]), le64(&ph[0x28..]));
        lo = lo.min(vaddr & !4095);
        hi = hi.max((vaddr + memsz + 4095) & !4095);
        hi_file = hi_file.max((vaddr + filesz + 4095) & !4095);
        segs.push((offset as usize, vaddr, filesz as usize));
        let flags = ph[4];
        let (start, end) = (vaddr & !4095, (vaddr + memsz + 4095) & !4095);
        if flags & 2 != 0 {
            writable = writable.min(start);
        } else {
            fixed_end = fixed_end.max(end);
        }
        if flags & 1 != 0 {
            if flags & 2 != 0 || executable.is_some() {
                return None;
            }
            executable = Some((start, (vaddr + filesz + 4095) & !4095));
        }
    }
    if segs.is_empty() || hi - lo > ARENA - (1 << 26) || fixed_end > writable {
        return None;
    }
    let (x_lo, x_hi) = executable?;
    let writable = writable.min(hi);
    let bias = if lo < 0x10000 { 0x40_0000 } else { 0 };
    mem.add(lo + bias, ARENA);
    let r = mem.regions.last_mut()?;
    for (offset, vaddr, filesz) in segs {
        let src = elf.get(offset..offset + filesz)?;
        let o = (vaddr - lo) as usize;
        r.data[o..o + filesz].copy_from_slice(src);
    }
    mem.writable = (writable - lo) as u32;
    Some((entry + bias, lo + bias, hi + bias, hi_file + bias, phoff as u64 + lo + bias, phnum as u64, x_lo + bias, x_hi + bias))
}

/// Runs the executable to its exit, a trap, a fault or `limit` instructions.
pub fn run(elf: &[u8], input: &[u8], limit: u64) -> Outcome {
    run_loop(elf, input, limit, true, |_, _, _| {})
}

/// Like [`run`], and calls `seen` before every instruction with its address, the number of its
/// decoded form (0 when the general decoder runs it) and its first four bytes (0 outside the
/// image).
pub fn run_observed(elf: &[u8], input: &[u8], limit: u64, seen: impl FnMut(u64, u8, u32)) -> Outcome {
    run_loop(elf, input, limit, false, seen)
}

/// Runs decoded forms from `pc` until the instruction there has none yet, is outside the code, or
/// has to be counted against the limit, and returns that `pc`. `index` has the offset in `forms`
/// of the form of each `pc` below `text_len`, or 0.
#[inline(never)]
fn spin(cpu: &mut Cpu, index: *const u32, forms: *const D, text_len: u32, mut pc: u32) -> u32 {
    loop {
        if pc >= text_len {
            return pc;
        }
        let at = unsafe { *index.add(pc as usize) };
        let left = cpu.left;
        if at == 0 || left == 0 {
            return pc;
        }
        cpu.left = left - 1;
        let d = unsafe { &*forms.byte_add(at as usize) };
        pc = (d.run)(cpu, d, pc);
    }
}

/// `fast` leaves `seen` out for the instructions that `spin` runs.
fn run_loop(elf: &[u8], input: &[u8], limit: u64, fast: bool, mut seen: impl FnMut(u64, u8, u32)) -> Outcome {
    let mut mem = Mem { regions: Vec::new(), last: 0, base: 0, len: 8, data: core::ptr::null_mut(), writable: 0 };
    let loaded = load(elf, &mut mem);
    let (entry, lo, hi, hi_file, phdr, phnum, x_lo, x_hi) = loaded.unwrap_or((0, 0, 0, 0, 0, 0, 0, 0));
    let stack_top = lo + ARENA - 4 * 4096;
    let mut cpu = Cpu {
        r: [0; 16],
        rip: entry,
        lo: x_lo,
        far: false,
        cf: false,
        zf: false,
        sf: false,
        of: false,
        pf_src: 0,
        pending: EXACT,
        fw: 8,
        fa: 0,
        fb: 0,
        fr: 0,
        v: [[0; 4]; 16],
        mem,
        code_ptr: core::ptr::null(),
        code_base: 0,
        code_len: 0,
        input,
        in_pos: 0,
        stdout: Vec::new(),
        stderr: Vec::new(),
        next_map: hi + 65536,
        map_end: stack_top - STACK_SIZE - 65536,
        mapped: 0,
        insns: 0,
        left: 0,
        chunk: 0,
        done: 0,
        err: None,
        loops: Vec::new(),
        syscalls: 0,
        unknown: Vec::new(),
    };
    let exit = if loaded.is_none() {
        Exit::BadElf
    } else {
        let strings = stack_top - 64;
        let sp = stack_top - 512;
        let setup = [1u64, strings, 0, 0, 6, 4096, 25, strings + 16, 3, phdr, 4, 56, 5, phnum, 9, entry, 0, 0];
        let mut r = cpu.mem.bytes(strings, 10).map(|b| b.copy_from_slice(b"prog\0prog\0"));
        for (i, v) in setup.iter().enumerate() {
            r = r.and(cpu.mem.write(sp + 8 * i as u64, 8, *v));
        }
        cpu.r[4] = sp;
        match r {
            Err(e) => e,
            Ok(()) => {
                let text_len = (x_hi - x_lo) as u32;
                let mut index: Vec<u32> = fresh_words(text_len as usize + 16);
                let none = D { run: run_form, kind: 0, k: 0, ww: 0, isreg: true, reg: 0, rm: 0, base: NONE, idx: NONE, scale: 0, len: 0, nf: false, cc: 0, jump: 0, after: 0, disp: 0, imm: 0 };
                let mut decoded: Vec<D> = Vec::new();
                decoded.push(none);
                decoded.push(D { run: run_step, ..none });
                let code = unsafe { cpu.mem.regions[0].data.as_ptr().add((x_lo - lo) as usize) };
                let form_at = |pc: u32| {
                    if pc < text_len {
                        unsafe { predecode(code.add(pc as usize), x_lo.wrapping_add(pc as u64)) }
                    } else {
                        None
                    }
                };
                let mut pc = cpu.target(entry);
                let exit = loop {
                    if fast {
                        pc = spin(&mut cpu, index.as_ptr(), decoded.as_ptr(), text_len, pc);
                    }
                    if pc >= text_len {
                        if let Some(e) = cpu.err.take() {
                            break e;
                        }
                        cpu.leave(pc);
                        break Exit::Fault(cpu.rip, 0);
                    }
                    if cpu.left == 0 {
                        cpu.done += cpu.chunk as u64;
                        cpu.chunk = (limit - cpu.done).min(1 << 30) as u32;
                        cpu.left = cpu.chunk;
                        if cpu.chunk == 0 {
                            cpu.leave(pc);
                            break Exit::Limit;
                        }
                    }
                    let known = unsafe { *index.as_ptr().add(pc as usize) };
                    if known == 0 {
                        index[pc as usize] = match form_at(pc) {
                            Some(d) => {
                                let mut d = refine(d, pc + d.len as u32, &form_at);
                                if let Some(found) = multiply_add_at(pc, &form_at).filter(|_| fast) {
                                    d.kind = K_MULTIPLY_ADD;
                                    d.imm = cpu.loops.len() as u64;
                                    d.run = run_multiply_add;
                                    cpu.loops.push(found);
                                }
                                decoded.push(d);
                                ((decoded.len() - 1) * core::mem::size_of::<D>()) as u32
                            }
                            None => core::mem::size_of::<D>() as u32,
                        };
                        continue;
                    }
                    cpu.left -= 1;
                    let d = unsafe { &*decoded.as_ptr().byte_add(known as usize) };
                    seen(x_lo.wrapping_add(pc as u64), d.kind, unsafe { rd32(code.add(pc as usize), &mut 0usize) });
                    if d.kind == K_RR_JCC || d.kind == K_RI_JCC {
                        let jump = pc.wrapping_add(d.len as u32);
                        seen(x_lo.wrapping_add(jump as u64), K_JCC, unsafe { rd32(code.add(jump as usize), &mut 0usize) });
                    }
                    pc = (d.run)(&mut cpu, d, pc);
                };
                cpu.insns = cpu.done + (cpu.chunk - cpu.left) as u64;
                exit
            }
        }
    };
    let mut stack = Vec::new();
    if !matches!(exit, Exit::Code(_) | Exit::BadElf) {
        stack.push(lo);
        stack.push(cpu.rip);
        for i in 0..4096u64 {
            match cpu.mem.read(cpu.r[4].wrapping_add(8 * i), 8) {
                Ok(v) if v >= lo + 0xc000 && v < hi_file => stack.push(v),
                Ok(_) => {}
                Err(_) => break,
            }
            if stack.len() >= 600 {
                break;
            }
        }
    }
    Outcome {
        exit,
        stdout: cpu.stdout,
        stderr: cpu.stderr,
        insns: cpu.insns,
        syscalls: cpu.syscalls,
        mapped_bytes: cpu.mapped,
        unknown_syscalls: cpu.unknown,
        stack,
    }
}
