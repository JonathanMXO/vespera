//! Asymmetric hysteresis patches for the title's stream-fit adjusters.
//!
//! Without hysteresis, the title's owner adjuster (`0x3E44D50`) lowers owners
//! whenever `available < 0` and immediately raises them back whenever
//! `available > 0`, and category 1 (`0x1195B70`) unconditionally restores every
//! entry's cap at `+0x1195BF8` before checking `sum > budget` at `+0x1195C4E`.
//! With a lowered pool budget sitting near 100 % full, that produces continuous
//! drop/re-request churn (2.5 M re-requested textures in Test 43).
//!
//! This module patches four verified sites using `tls::near` executable stubs
//! (`larp_loader::callhook::place_stub_with` + `patch_bytes`):
//!
//! - Owners:
//!   - `+0x3E44E5B` (12 B) -> `stub_owner_up`: gates real raises (`delta > 0`)
//!     on `available > owner_margin && available >= delta` before `+0x3E44E67`
//!     so `0x3E45000` is not called to evict others for a raise; exits through
//!     the title's own stop for a raise that does not fit, `+0x3E44FB8`
//!     (`mov ebp, edi`; never `+0x3E44EC2`, which would spin on `edi`). Held at
//!     `begin`, that path writes the bucket reached (`+0x3E44FE9`); the caller's
//!     cascade (`+0x3E44963` .. `+0x3E449A5`) repeats while the adjuster returns
//!     `begin` and takes its next bucket from that write (`+0x3E44A00`), so an
//!     exit past it (`+0x3E44FBA`, 707a24f) froze the title in Test 44.
//!     `+0x3E43EAE` is intentionally untouched so `[0x6C392E8]` stays `< 4` and
//!     lowered owners can always recover once headroom exceeds the margin.
//!   - `+0x3E44955` (9 B) -> `stub_owner_nocascade`: suppresses a false cascade
//!     into `bucket - 1` (`0x3E44A00`) when `0x3E44D50` stopped at `begin` due
//!     to the margin while `available >= sum(deltas[0..3])`.
//! - Category 1:
//!   - `+0x1195BF8` (4 B) -> 4x `nop`: stops Loop 1 from clobbering lowered
//!     caps before the budget comparison.
//!   - `+0x1195C4E` (11 B) -> `stub_cat1`: implements three regimes using an
//!     inline x86-64 `restore_cat1_caps` walk (chosen over a Rust call because
//!     only Win64 volatile dead registers `rax, rcx, rdx, r8..r11` are needed,
//!     avoiding stack-alignment, shadow-space and XMM save/restore overhead in
//!     the middle of `0x1195B70`):
//!     1. `sum <= budget` and `sum + cat1_margin <= budget` (or `margin == 0`):
//!        restore `[entry+0x25] = [entry+0x26]` for set bits and jump to `+0x1195D89`.
//!     2. `budget - cat1_margin < sum <= budget` (deadband): keep lowered caps,
//!        count once in `cat1_held` if any active entry has `cur_cap < max_cap`,
//!        and jump to `+0x1195D89`.
//!     3. `sum > budget`: restore `[entry+0x25] = [entry+0x26]` so Loop 2's
//!        `r12` accounting stays exact, then jump to `+0x1195C59`.
//!
//! Both margins are read live from `larp_gpu::pager::MarginState`: when a
//! margin is `0` (unlowered budget on large cards, or `STREAMING_PAUSE`), the
//! stubs follow the exact unpatched behavior.

use std::sync::atomic::{AtomicBool, Ordering};

use larp_loader::callhook;

use crate::hooks::FitMargin;

/// Byte offsets into `larp_gpu::pager::MarginState` (`#[repr(C, align(64))]`).
pub const OFF_OWNER_MARGIN: u8 = 0x00;
pub const OFF_CAT1_MARGIN: u8 = 0x08;
pub const OFF_OWNER_HELD: u8 = 0x10;
pub const OFF_CAT1_HELD: u8 = 0x18;

const CAT1_NOP_REPLACEMENT: [u8; 4] = [0x90; 4];

static WARN_ONCE: AtomicBool = AtomicBool::new(false);

struct Asm {
    code: Vec<u8>,
}

impl Asm {
    fn new() -> Self {
        Self { code: Vec::with_capacity(256) }
    }

    fn emit(&mut self, bytes: &[u8]) {
        self.code.extend_from_slice(bytes);
    }

    fn emit_u64(&mut self, value: u64) {
        self.code.extend_from_slice(&value.to_le_bytes());
    }

    fn pos(&self) -> usize {
        self.code.len()
    }

    fn jcc8_fwd(&mut self, opcode: u8) -> usize {
        self.code.push(opcode);
        let at = self.code.len();
        self.code.push(0);
        at
    }

    fn bind8(&mut self, at: usize) -> Result<(), String> {
        let rel = self.code.len() as isize - (at as isize + 1);
        let disp = i8::try_from(rel).map_err(|_| format!("short branch overflow: {rel}"))?;
        self.code[at] = disp as u8;
        Ok(())
    }

    fn jcc8_back(&mut self, opcode: u8, target: usize) -> Result<(), String> {
        self.code.push(opcode);
        let rel = target as isize - (self.code.len() as isize + 1);
        let disp = i8::try_from(rel).map_err(|_| format!("short back-branch overflow: {rel}"))?;
        self.code.push(disp as u8);
        Ok(())
    }

    fn jcc32_fwd(&mut self, op2: u8) -> usize {
        self.code.push(0x0F);
        self.code.push(op2);
        let at = self.code.len();
        self.code.extend_from_slice(&[0; 4]);
        at
    }

    fn jmp32_fwd(&mut self) -> usize {
        self.code.push(0xE9);
        let at = self.code.len();
        self.code.extend_from_slice(&[0; 4]);
        at
    }

    fn bind32(&mut self, at: usize) -> Result<(), String> {
        let rel = self.code.len() as i64 - (at as i64 + 4);
        let disp = i32::try_from(rel).map_err(|_| format!("rel32 local branch overflow: {rel}"))?;
        self.code[at..at + 4].copy_from_slice(&disp.to_le_bytes());
        Ok(())
    }

    fn jmp_abs(&mut self, stub_base: usize, target: usize) -> Result<(), String> {
        let next = stub_base + self.code.len() + 5;
        let disp = i32::try_from(target as i64 - next as i64)
            .map_err(|_| format!("stub target {target:#x} out of rel32 reach from {next:#x}"))?;
        self.code.push(0xE9);
        self.code.extend_from_slice(&disp.to_le_bytes());
        Ok(())
    }
}

/// Encodes `stub_owner_up` for site `+0x3E44E5B`.
///
/// Preserves every live register (`rdx`, `r14`, `rbx`, `rdi`, `rbp`, `rsi`,
/// `r13`, `r15`, `rsp`, XMMs); writes `r12 = rax` and `[rsp+0x58] = 0`; uses
/// only dead scratch `rax` and `rcx`.
pub fn build_owner_up_stub(
    stub_base: usize,
    state_ptr: usize,
    resume: usize,
    exit_epilogue: usize,
) -> Result<Vec<u8>, String> {
    let mut a = Asm::new();
    // Displaced instructions at +0x3E44E5B (12 bytes):
    //   mov r12, rax
    //   mov qword ptr [rsp+0x58], 0
    a.emit(&[0x49, 0x89, 0xC4]);
    a.emit(&[0x48, 0xC7, 0x44, 0x24, 0x58, 0x00, 0x00, 0x00, 0x00]);
    // test r12, r12; jle .to_resume (delta <= 0 -> original path)
    a.emit(&[0x4D, 0x85, 0xE4]);
    let jle_delta = a.jcc8_fwd(0x7E);
    // mov rcx, state_ptr; mov rax, [rcx + OFF_OWNER_MARGIN]
    a.emit(&[0x48, 0xB9]);
    a.emit_u64(state_ptr as u64);
    debug_assert_eq!(OFF_OWNER_MARGIN, 0);
    a.emit(&[0x48, 0x8B, 0x01]);
    // test rax, rax; jle .to_resume (margin <= 0 -> exact original path)
    a.emit(&[0x48, 0x85, 0xC0]);
    let jle_margin = a.jcc8_fwd(0x7E);
    // cmp r14, rax; jle .hold (available <= owner_margin -> hold back)
    a.emit(&[0x49, 0x39, 0xC6]);
    let jle_avail = a.jcc8_fwd(0x7E);
    // cmp r14, r12; jl .hold (available < delta -> avoid evicting others to raise)
    a.emit(&[0x4D, 0x39, 0xE6]);
    let jl_delta = a.jcc8_fwd(0x7C);
    // .to_resume: jmp resume (+0x3E44E67)
    a.bind8(jle_delta)?;
    a.bind8(jle_margin)?;
    a.jmp_abs(stub_base, resume)?;
    // .hold: lock inc qword ptr [rcx + OFF_OWNER_HELD]; jmp exit_epilogue (+0x3E44FB8)
    a.bind8(jle_avail)?;
    a.bind8(jl_delta)?;
    a.emit(&[0xF0, 0x48, 0xFF, 0x41, OFF_OWNER_HELD]);
    a.jmp_abs(stub_base, exit_epilogue)?;
    Ok(a.code)
}

/// Encodes `stub_owner_nocascade` for site `+0x3E44955`.
///
/// Preserves every live register (`rbx` written on cascade, `rbp`, `rdi`,
/// `rsi`, `r12`, `r14`, `r15`, `rsp`, XMMs); uses only dead scratch `rax` and
/// `rcx`.
pub fn build_owner_nocascade_stub(
    stub_base: usize,
    state_ptr: usize,
    cascade: usize,
    exit_done: usize,
) -> Result<Vec<u8>, String> {
    let mut a = Asm::new();
    // cmp ebp, ebx; jne .to_done
    a.emit(&[0x39, 0xDD]);
    let jne_done = a.jcc8_fwd(0x75);
    // mov rcx, state_ptr; mov rax, [rcx + OFF_OWNER_MARGIN]
    a.emit(&[0x48, 0xB9]);
    a.emit_u64(state_ptr as u64);
    debug_assert_eq!(OFF_OWNER_MARGIN, 0);
    a.emit(&[0x48, 0x8B, 0x01]);
    // test rax, rax; jle .cascade (margin <= 0 -> exact original cascade)
    a.emit(&[0x48, 0x85, 0xC0]);
    let jle_cascade = a.jcc8_fwd(0x7E);
    // rax = deltas[0] + deltas[1] + deltas[2] + deltas[3] at [rsp+0x30..0x48]
    a.emit(&[0x48, 0x8B, 0x44, 0x24, 0x30]);
    a.emit(&[0x48, 0x03, 0x44, 0x24, 0x38]);
    a.emit(&[0x48, 0x03, 0x44, 0x24, 0x40]);
    a.emit(&[0x48, 0x03, 0x44, 0x24, 0x48]);
    // cmp rdi, rax; jge .to_done (available >= sum(deltas) -> no real deficit)
    a.emit(&[0x48, 0x39, 0xC7]);
    let jge_done = a.jcc8_fwd(0x7D);
    // .cascade: lea rbx, [rsp+0x2C]; jmp cascade (+0x3E4495E)
    a.bind8(jle_cascade)?;
    a.emit(&[0x48, 0x8D, 0x5C, 0x24, 0x2C]);
    a.jmp_abs(stub_base, cascade)?;
    // .to_done: jmp exit_done (+0x3E449A7)
    a.bind8(jne_done)?;
    a.bind8(jge_done)?;
    a.jmp_abs(stub_base, exit_done)?;
    Ok(a.code)
}

/// Encodes `stub_cat1` (with inline `restore_cat1_caps`) for site `+0x1195C4E`.
///
/// Expects `[rsp+0x28] = sum`, `rsi = budget`, `rbx = bitset_ptr`, `r13w = count`.
/// Preserves all callee-saved registers (`rbx`, `rbp`, `rdi`, `rsi`, `r12..r15`,
/// `rsp`) and all XMMs; uses only Win64 volatile dead registers `rax`, `rcx`,
/// `rdx`, `r8`, `r9`, `r10`, `r11`.
pub fn build_cat1_stub(
    stub_base: usize,
    state_ptr: usize,
    table_ptr_addr: usize,
    loop2: usize,
    done: usize,
) -> Result<Vec<u8>, String> {
    let mut a = Asm::new();
    // mov rax, [rsp+0x28] (sum at max cap)
    a.emit(&[0x48, 0x8B, 0x44, 0x24, 0x28]);
    // cmp rax, rsi; ja .over (Regime 3: sum > budget)
    a.emit(&[0x48, 0x39, 0xF0]);
    let ja_over = a.jcc32_fwd(0x87);

    // mov r9, state_ptr; mov rcx, [r9 + OFF_CAT1_MARGIN]
    a.emit(&[0x49, 0xB9]);
    a.emit_u64(state_ptr as u64);
    a.emit(&[0x49, 0x8B, 0x49, OFF_CAT1_MARGIN]);
    // test rcx, rcx; jz .restore_then_done (margin == 0 -> Regime 1)
    a.emit(&[0x48, 0x85, 0xC9]);
    let jz_restore1 = a.jcc32_fwd(0x84);
    // add rax, rcx; jc .deadband (u64 overflow -> Regime 2)
    a.emit(&[0x48, 0x01, 0xC8]);
    let jc_deadband = a.jcc8_fwd(0x72);
    // cmp rax, rsi; jbe .restore_then_done (sum + margin <= budget -> Regime 1)
    a.emit(&[0x48, 0x39, 0xF0]);
    let jbe_restore1 = a.jcc32_fwd(0x86);

    // === Regime 2 (DEADBAND): keep lowered caps; count 1 if any entry has cur_cap < max_cap ===
    a.bind8(jc_deadband)?;
    // movzx r8d, r13w; test r8d, r8d; jz .jmp_done
    a.emit(&[0x45, 0x0F, 0xB7, 0xC5]);
    a.emit(&[0x45, 0x85, 0xC0]);
    let db_jz_count = a.jcc32_fwd(0x84);
    // test rbx, rbx; jz .jmp_done
    a.emit(&[0x48, 0x85, 0xDB]);
    let db_jz_bits = a.jcc32_fwd(0x84);
    // mov r10, table_ptr_addr; mov r10, [r10]; test r10, r10; jz .jmp_done
    a.emit(&[0x49, 0xBA]);
    a.emit_u64(table_ptr_addr as u64);
    a.emit(&[0x4D, 0x8B, 0x12]);
    a.emit(&[0x4D, 0x85, 0xD2]);
    let db_jz_table = a.jcc32_fwd(0x84);
    // xor ecx, ecx
    a.emit(&[0x31, 0xC9]);
    let db_word = a.pos();
    // mov edx, [rbx + rcx*4]; test edx, edx; jz .db_next
    a.emit(&[0x8B, 0x14, 0x8B]);
    a.emit(&[0x85, 0xD2]);
    let db_jz_word = a.jcc8_fwd(0x74);
    let db_bit = a.pos();
    // bsf eax, edx
    a.emit(&[0x0F, 0xBC, 0xC2]);
    // mov r11d, ecx; shl r11d, 5; add r11d, eax (zero-extends to r11)
    a.emit(&[0x41, 0x89, 0xCB]);
    a.emit(&[0x41, 0xC1, 0xE3, 0x05]);
    a.emit(&[0x41, 0x01, 0xC3]);
    // lea r11, [r11 + r11*4]; lea r11, [r10 + r11*8] (&table[bit_index], stride 0x28)
    a.emit(&[0x4F, 0x8D, 0x1C, 0x9B]);
    a.emit(&[0x4F, 0x8D, 0x1C, 0xDA]);
    // mov al, [r11 + 0x26]; cmp [r11 + 0x25], al; jb .db_hit
    a.emit(&[0x41, 0x8A, 0x43, 0x26]);
    a.emit(&[0x41, 0x38, 0x43, 0x25]);
    let db_jb_hit = a.jcc8_fwd(0x72);
    // lea eax, [rdx - 1]; and edx, eax; jnz .db_bit
    a.emit(&[0x8D, 0x42, 0xFF]);
    a.emit(&[0x21, 0xC2]);
    a.jcc8_back(0x75, db_bit)?;
    // .db_next: inc ecx; cmp ecx, r8d; jb .db_word
    a.bind8(db_jz_word)?;
    a.emit(&[0xFF, 0xC1]);
    a.emit(&[0x44, 0x39, 0xC1]);
    a.jcc8_back(0x72, db_word)?;
    let db_end_jmp_done = a.jmp32_fwd();
    // .db_hit: lock inc qword ptr [r9 + OFF_CAT1_HELD]; jmp .jmp_done
    a.bind8(db_jb_hit)?;
    a.emit(&[0xF0, 0x49, 0xFF, 0x41, OFF_CAT1_HELD]);
    let db_hit_jmp_done = a.jmp32_fwd();

    // === Regime 3 (.over): r9d = 1 -> restore caps, then jmp loop2 ===
    a.bind32(ja_over)?;
    a.emit(&[0x41, 0xB9, 0x01, 0x00, 0x00, 0x00]); // mov r9d, 1
    let jmp_restore = a.jcc8_fwd(0xEB);

    // === Regime 1 (.restore_then_done): r9d = 0 -> restore caps, then jmp done ===
    a.bind32(jz_restore1)?;
    a.bind32(jbe_restore1)?;
    a.emit(&[0x45, 0x31, 0xC9]); // xor r9d, r9d

    // === Inline restore_cat1_caps: sets [entry+0x25] = [entry+0x26] for every set bit ===
    a.bind8(jmp_restore)?;
    // movzx r8d, r13w; test r8d, r8d; jz .after_restore
    a.emit(&[0x45, 0x0F, 0xB7, 0xC5]);
    a.emit(&[0x45, 0x85, 0xC0]);
    let rs_jz_count = a.jcc8_fwd(0x74);
    // test rbx, rbx; jz .after_restore
    a.emit(&[0x48, 0x85, 0xDB]);
    let rs_jz_bits = a.jcc8_fwd(0x74);
    // mov r10, table_ptr_addr; mov r10, [r10]; test r10, r10; jz .after_restore
    a.emit(&[0x49, 0xBA]);
    a.emit_u64(table_ptr_addr as u64);
    a.emit(&[0x4D, 0x8B, 0x12]);
    a.emit(&[0x4D, 0x85, 0xD2]);
    let rs_jz_table = a.jcc8_fwd(0x74);
    // xor ecx, ecx
    a.emit(&[0x31, 0xC9]);
    let rs_word = a.pos();
    // mov edx, [rbx + rcx*4]; test edx, edx; jz .rs_next
    a.emit(&[0x8B, 0x14, 0x8B]);
    a.emit(&[0x85, 0xD2]);
    let rs_jz_word = a.jcc8_fwd(0x74);
    let rs_bit = a.pos();
    // bsf eax, edx
    a.emit(&[0x0F, 0xBC, 0xC2]);
    // mov r11d, ecx; shl r11d, 5; add r11d, eax
    a.emit(&[0x41, 0x89, 0xCB]);
    a.emit(&[0x41, 0xC1, 0xE3, 0x05]);
    a.emit(&[0x41, 0x01, 0xC3]);
    // lea r11, [r11 + r11*4]; lea r11, [r10 + r11*8]
    a.emit(&[0x4F, 0x8D, 0x1C, 0x9B]);
    a.emit(&[0x4F, 0x8D, 0x1C, 0xDA]);
    // mov al, [r11 + 0x26]; mov [r11 + 0x25], al
    a.emit(&[0x41, 0x8A, 0x43, 0x26]);
    a.emit(&[0x41, 0x88, 0x43, 0x25]);
    // lea eax, [rdx - 1]; and edx, eax; jnz .rs_bit
    a.emit(&[0x8D, 0x42, 0xFF]);
    a.emit(&[0x21, 0xC2]);
    a.jcc8_back(0x75, rs_bit)?;
    // .rs_next: inc ecx; cmp ecx, r8d; jb .rs_word
    a.bind8(rs_jz_word)?;
    a.emit(&[0xFF, 0xC1]);
    a.emit(&[0x44, 0x39, 0xC1]);
    a.jcc8_back(0x72, rs_word)?;

    // .after_restore: test r9d, r9d; jnz .jmp_loop2
    a.bind8(rs_jz_count)?;
    a.bind8(rs_jz_bits)?;
    a.bind8(rs_jz_table)?;
    a.emit(&[0x45, 0x85, 0xC9]);
    let jnz_loop2 = a.jcc8_fwd(0x75);

    // .jmp_done: jmp done (+0x1195D89)
    a.bind32(db_jz_count)?;
    a.bind32(db_jz_bits)?;
    a.bind32(db_jz_table)?;
    a.bind32(db_end_jmp_done)?;
    a.bind32(db_hit_jmp_done)?;
    a.jmp_abs(stub_base, done)?;

    // .jmp_loop2: jmp loop2 (+0x1195C59)
    a.bind8(jnz_loop2)?;
    a.jmp_abs(stub_base, loop2)?;
    Ok(a.code)
}

fn check_site(base: usize, rva: usize, expected: &[u8], label: &str) -> Result<(), String> {
    let at = base + rva;
    // SAFETY: caller guarantees `base` is mapped title code not yet running.
    let found = unsafe { std::slice::from_raw_parts(at as *const u8, expected.len()) };
    if found != expected {
        return Err(format!(
            "{label} at title+{rva:#x}: found {found:02x?}, expected {expected:02x?}"
        ));
    }
    Ok(())
}

/// Verifies all four sites before modifying any byte, places the three stubs
/// on `tls::near` pages within `rel32` reach, and patches the four sites via
/// `callhook::patch_bytes`. On any mismatch or error, logs once and leaves the
/// title's code unchanged.
///
/// # Safety
/// `base` is the mapped title image for this `spec`, no title thread is
/// running yet, and `state_ptr` points to a `'static` `MarginState`.
pub unsafe fn install(base: usize, spec: &FitMargin, state_ptr: usize) -> Result<(), String> {
    if let Err(reason) = (|| -> Result<(), String> {
        // Pre-verify all 4 sites atomically before allocating stubs or writing anything.
        check_site(base, spec.owner_up_rva, &spec.owner_up_bytes, "owner_up")?;
        check_site(base, spec.owner_nocascade_rva, &spec.owner_nocascade_bytes, "owner_nocascade")?;
        check_site(base, spec.cat1_nop_rva, &spec.cat1_nop_bytes, "cat1_nop")?;
        check_site(base, spec.cat1_cmp_rva, &spec.cat1_cmp_bytes, "cat1_cmp")?;

        let owner_up_site = base + spec.owner_up_rva;
        let owner_nocascade_site = base + spec.owner_nocascade_rva;
        let cat1_nop_site = base + spec.cat1_nop_rva;
        let cat1_cmp_site = base + spec.cat1_cmp_rva;

        let stub_owner_up = callhook::place_stub_with(owner_up_site, |stub_base| {
            build_owner_up_stub(stub_base, state_ptr, base + spec.owner_up_resume, base + spec.owner_up_exit)
        })
        .map_err(|e| format!("owner_up stub: {e}"))?;

        let stub_owner_nocascade = callhook::place_stub_with(owner_nocascade_site, |stub_base| {
            build_owner_nocascade_stub(
                stub_base,
                state_ptr,
                base + spec.owner_nocascade_cascade,
                base + spec.owner_nocascade_exit,
            )
        })
        .map_err(|e| format!("owner_nocascade stub: {e}"))?;

        let stub_cat1 = callhook::place_stub_with(cat1_cmp_site, |stub_base| {
            build_cat1_stub(
                stub_base,
                state_ptr,
                base + spec.cat1_table_ptr,
                base + spec.cat1_loop2,
                base + spec.cat1_done,
            )
        })
        .map_err(|e| format!("cat1 stub: {e}"))?;

        let jmp_owner_up = callhook::encode_jmp_rel32(owner_up_site, stub_owner_up, spec.owner_up_bytes.len())
            .map_err(|e| format!("owner_up jump: {e}"))?;
        let jmp_owner_nocascade = callhook::encode_jmp_rel32(
            owner_nocascade_site,
            stub_owner_nocascade,
            spec.owner_nocascade_bytes.len(),
        )
        .map_err(|e| format!("owner_nocascade jump: {e}"))?;
        let jmp_cat1 = callhook::encode_jmp_rel32(cat1_cmp_site, stub_cat1, spec.cat1_cmp_bytes.len())
            .map_err(|e| format!("cat1 jump: {e}"))?;

        // SAFETY: all 4 sites verified above and no title code is running yet.
        unsafe {
            callhook::patch_bytes(owner_up_site, &spec.owner_up_bytes, &jmp_owner_up)
                .map_err(|e| format!("patch owner_up: {e}"))?;
            callhook::patch_bytes(owner_nocascade_site, &spec.owner_nocascade_bytes, &jmp_owner_nocascade)
                .map_err(|e| format!("patch owner_nocascade: {e}"))?;
            callhook::patch_bytes(cat1_nop_site, &spec.cat1_nop_bytes, &CAT1_NOP_REPLACEMENT)
                .map_err(|e| format!("patch cat1_nop: {e}"))?;
            callhook::patch_bytes(cat1_cmp_site, &spec.cat1_cmp_bytes, &jmp_cat1)
                .map_err(|e| format!("patch cat1_cmp: {e}"))?;
        }
        Ok(())
    })() {
        if !WARN_ONCE.swap(true, Ordering::Relaxed) {
            tracing::warn!("hook: stream fit margin not installed: {reason}");
        }
        return Err(reason);
    }
    tracing::info!(
        owner_up = %format_args!("+{:#x}", spec.owner_up_rva),
        owner_nocascade = %format_args!("+{:#x}", spec.owner_nocascade_rva),
        cat1_nop = %format_args!("+{:#x}", spec.cat1_nop_rva),
        cat1_cmp = %format_args!("+{:#x}", spec.cat1_cmp_rva),
        "hook: asymmetric stream fit margin installed (owners and category 1)"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicI64, AtomicU64, Ordering::Relaxed};

    use super::*;
    use crate::hooks::hooks;

    const RETAIL_HASH: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

    #[repr(C, align(64))]
    struct TestMarginState {
        owner_margin: AtomicI64,
        cat1_margin: AtomicU64,
        owner_held: AtomicU64,
        cat1_held: AtomicU64,
    }

    impl TestMarginState {
        fn new(owner_margin: i64, cat1_margin: u64) -> Self {
            Self {
                owner_margin: AtomicI64::new(owner_margin),
                cat1_margin: AtomicU64::new(cat1_margin),
                owner_held: AtomicU64::new(0),
                cat1_held: AtomicU64::new(0),
            }
        }
    }

    #[test]
    fn retail_expected_bytes_and_rel32_targets_match_disassembly() {
        let m = hooks(RETAIL_HASH).expect("retail build").fit_margin.expect("fit_margin entry");
        // Site 1: +0x3E44E5B (12 B), right before +0x3E44E67, exits to +0x3E44FB8
        // (not +0x3E44FBA, which skips the progress write, nor +0x3E44EC2).
        assert_eq!(m.owner_up_rva, 0x3E4_4E5B);
        assert_eq!(m.owner_up_rva + m.owner_up_bytes.len(), m.owner_up_resume);
        assert_eq!(m.owner_up_resume, 0x3E4_4E67);
        assert_eq!(m.owner_up_exit, 0x3E4_4FB8);
        assert_ne!(m.owner_up_exit, 0x3E4_4FBA);
        assert_ne!(m.owner_up_exit, 0x3E4_4EC2);
        assert_eq!(m.owner_up_bytes, [0x49, 0x89, 0xC4, 0x48, 0xC7, 0x44, 0x24, 0x58, 0, 0, 0, 0]);

        // Site 2: +0x3E44955 (9 B); `jne +0x4E` at +0x3E44957 lands on +0x3E449A7.
        assert_eq!(m.owner_nocascade_rva, 0x3E4_4955);
        assert_eq!(m.owner_nocascade_rva + m.owner_nocascade_bytes.len(), m.owner_nocascade_cascade);
        assert_eq!(m.owner_nocascade_bytes[2], 0x75);
        assert_eq!(m.owner_nocascade_rva + 4 + m.owner_nocascade_bytes[3] as usize, m.owner_nocascade_exit);
        assert_eq!(m.owner_nocascade_exit, 0x3E4_49A7);

        // Site 3: +0x1195BF8 (4 B): `mov byte ptr [r13+25h], dl`.
        assert_eq!(m.cat1_nop_rva, 0x119_5BF8);
        assert_eq!(m.cat1_nop_bytes, [0x41, 0x88, 0x55, 0x25]);

        // Site 4: +0x1195C4E (11 B); `jbe rel32` at +0x1195C53 lands on +0x1195D89.
        assert_eq!(m.cat1_cmp_rva, 0x119_5C4E);
        assert_eq!(m.cat1_cmp_rva + m.cat1_cmp_bytes.len(), m.cat1_loop2);
        assert_eq!(&m.cat1_cmp_bytes[5..7], &[0x0F, 0x86]);
        let disp = i32::from_le_bytes(m.cat1_cmp_bytes[7..11].try_into().unwrap()) as isize;
        assert_eq!((m.cat1_cmp_rva + 11).wrapping_add_signed(disp), m.cat1_done);
        assert_eq!(m.cat1_done, 0x119_5D89);
        assert_eq!(m.cat1_table_ptr, 0x857_0218);
    }

    #[test]
    fn rel32_jump_encoding_pads_nops_and_rejects_out_of_reach() {
        let site = 0x1_43E4_4E5Busize;
        let fwd = site + 0x12345;
        let patch = callhook::encode_jmp_rel32(site, fwd, 12).unwrap();
        assert_eq!(patch.len(), 12);
        assert_eq!(patch[0], 0xE9);
        let rel = i32::from_le_bytes(patch[1..5].try_into().unwrap()) as i64;
        assert_eq!((site as i64 + 5) + rel, fwd as i64);
        assert_eq!(&patch[5..], &[0x90; 7]);

        let back = site - 0x4000;
        let patch_b = callhook::encode_jmp_rel32(site, back, 9).unwrap();
        let rel_b = i32::from_le_bytes(patch_b[1..5].try_into().unwrap()) as i64;
        assert_eq!((site as i64 + 5) + rel_b, back as i64);
        assert_eq!(&patch_b[5..], &[0x90; 4]);

        // Out of rel32 range (> 2 GiB) is rejected.
        assert!(callhook::encode_jmp_rel32(site, site + 0x9000_0000, 12).is_err());
        assert!(callhook::encode_jmp_rel32(site, fwd, 4).is_err());
    }

    #[test]
    fn stub_cat1_executes_all_three_regimes_natively() {
        let state = TestMarginState::new(0, 5 << 20);
        let state_ptr = (&state as *const TestMarginState) as usize;
        // Simulated category 1 table: 64 entries of 0x28 bytes each.
        let mut table = vec![0u8; 64 * 0x28];
        let table_base: *mut u8 = table.as_mut_ptr();
        let table_ptr_addr = (&table_base as *const *mut u8) as usize;

        // Bitset spanning two dwords: bits 0, 5, 31 in dword 0; bits 32, 37, 63 in dword 1.
        // Inactive bit 3 (not set in bitset) must NEVER be touched!
        let active_bits = [0usize, 5, 31, 32, 37, 63];
        let bitset: [u32; 2] = [(1 << 0) | (1 << 5) | (1 << 31), (1 << 0) | (1 << 5) | (1 << 31)];

        let reset_caps = |table: &mut [u8], lowered: bool| {
            for i in 0..64 {
                table[i * 0x28 + 0x26] = 3; // max_cap
                table[i * 0x28 + 0x25] = if lowered && active_bits.contains(&i) { 1 } else { 3 };
            }
            // Inactive entry 3 deliberately has cur_cap=0, max_cap=3 to prove unset bits are ignored.
            table[3 * 0x28 + 0x25] = 0;
            table[3 * 0x28 + 0x26] = 3;
        };

        // Build a native Win64 test harness + production `stub_cat1` on one `tls::near` page:
        // extern "C" fn(sum: u64 [rcx], budget: u64 [rdx], bitset: *const u32 [r8], count: u16 [r9w]) -> u64
        // Returns 1 if stub jumped to `done` (+0x1195D89), 2 if stub jumped to `loop2` (+0x1195C59).
        let entry = callhook::place_stub_with(state_ptr, |page| {
            let mut h = Asm::new();
            // push rbx; push rsi; push r13; sub rsp, 0x38
            h.emit(&[0x53, 0x56, 0x41, 0x55, 0x48, 0x83, 0xEC, 0x38]);
            // mov [rsp+0x28], rcx; mov rsi, rdx; mov rbx, r8; movzx r13d, r9w
            h.emit(&[0x48, 0x89, 0x4C, 0x24, 0x28]);
            h.emit(&[0x48, 0x89, 0xD6]);
            h.emit(&[0x4C, 0x89, 0xC3]);
            h.emit(&[0x45, 0x0F, 0xB7, 0xE9]);
            let jmp_stub = h.jcc8_fwd(0xEB);
            // .done_pad: mov eax, 1; jmp .epi
            let done_off = h.pos();
            h.emit(&[0xB8, 0x01, 0x00, 0x00, 0x00]);
            let done_epi = h.jcc8_fwd(0xEB);
            // .loop2_pad: mov eax, 2
            let loop2_off = h.pos();
            h.emit(&[0xB8, 0x02, 0x00, 0x00, 0x00]);
            // .epi: add rsp, 0x38; pop r13; pop rsi; pop rbx; ret
            h.bind8(done_epi)?;
            h.emit(&[0x48, 0x83, 0xC4, 0x38, 0x41, 0x5D, 0x5E, 0x5B, 0xC3]);
            // Emit production `stub_cat1` right after the harness.
            let stub_off = h.pos();
            h.bind8(jmp_stub)?;
            let stub = build_cat1_stub(page + stub_off, state_ptr, table_ptr_addr, page + loop2_off, page + done_off)?;
            h.emit(&stub);
            Ok(h.code)
        })
        .expect("place cat1 test page");

        // SAFETY: `entry` is our executable Win64 trampoline calling `stub_cat1`.
        let run: extern "C" fn(u64, u64, *const u32, u16) -> u64 = unsafe { std::mem::transmute(entry) };
        let budget = 62u64 << 20;

        // Regime 1: sum + margin <= budget (57 MiB + 5 MiB == 62 MiB) -> restores caps, exits to `done` (1).
        reset_caps(&mut table, true);
        state.cat1_held.store(0, Relaxed);
        assert_eq!(run(57 << 20, budget, bitset.as_ptr(), 2), 1);
        for &i in &active_bits {
            assert_eq!(table[i * 0x28 + 0x25], 3, "Regime 1 must restore active entry {i}");
        }
        assert_eq!(table[3 * 0x28 + 0x25], 0, "unset bit 3 must stay untouched");
        assert_eq!(state.cat1_held.load(Relaxed), 0);

        // Regime 2a (deadband, lowered entries): 59 MiB + 5 MiB > 62 MiB, sum <= budget -> keeps lowered, exits `done` (1), cat1_held == 1.
        reset_caps(&mut table, true);
        state.cat1_held.store(0, Relaxed);
        assert_eq!(run(59 << 20, budget, bitset.as_ptr(), 2), 1);
        for &i in &active_bits {
            assert_eq!(table[i * 0x28 + 0x25], 1, "Regime 2 must preserve lowered entry {i}");
        }
        assert_eq!(state.cat1_held.load(Relaxed), 1);

        // Regime 2b (deadband, all active entries already at max_cap): exits `done` (1), cat1_held == 0 (no false count!).
        reset_caps(&mut table, false);
        state.cat1_held.store(0, Relaxed);
        assert_eq!(run(59 << 20, budget, bitset.as_ptr(), 2), 1);
        assert_eq!(state.cat1_held.load(Relaxed), 0);

        // Regime 2c (sum + margin u64 overflow): treated as deadband, keeps lowered, cat1_held == 1.
        reset_caps(&mut table, true);
        state.cat1_held.store(0, Relaxed);
        assert_eq!(run(u64::MAX - 10, u64::MAX, bitset.as_ptr(), 2), 1);
        assert_eq!(table[37 * 0x28 + 0x25], 1);
        assert_eq!(state.cat1_held.load(Relaxed), 1);

        // Regime 3 (sum > budget): restores caps so Loop 2's r12 math is exact, exits to `loop2` (2), cat1_held == 0.
        reset_caps(&mut table, true);
        state.cat1_held.store(0, Relaxed);
        assert_eq!(run(63 << 20, budget, bitset.as_ptr(), 2), 2);
        for &i in &active_bits {
            assert_eq!(table[i * 0x28 + 0x25], 3, "Regime 3 must restore entry {i} before Loop 2");
        }
        assert_eq!(table[3 * 0x28 + 0x25], 0);
        assert_eq!(state.cat1_held.load(Relaxed), 0);

        // Disabled (cat1_margin == 0, e.g. STREAMING_PAUSE or big card): 62 MiB restores & exits `done` (1).
        reset_caps(&mut table, true);
        state.cat1_margin.store(0, Relaxed);
        state.cat1_held.store(0, Relaxed);
        assert_eq!(run(budget, budget, bitset.as_ptr(), 2), 1);
        for &i in &active_bits {
            assert_eq!(table[i * 0x28 + 0x25], 3, "margin == 0 must restore immediately");
        }
        assert_eq!(state.cat1_held.load(Relaxed), 0);
    }

    #[test]
    fn owner_stubs_gate_raises_and_suppress_false_cascade_natively() {
        let state = TestMarginState::new(52 << 20, 0);
        let state_ptr = (&state as *const TestMarginState) as usize;

        // Harness for `stub_owner_up`:
        // extern "C" fn(delta: i64 [rcx], available: i64 [rdx], out_r12: *mut i64 [r8], out_slot58: *mut u64 [r9]) -> u64
        // Returns 1 for `resume` (+0x3E44E67), 2 for `exit_epilogue` (+0x3E44FBA).
        let up_entry = callhook::place_stub_with(state_ptr, |page| {
            let mut h = Asm::new();
            // push r12; push r14; push rsi; push rdi; sub rsp, 0x68
            h.emit(&[0x41, 0x54, 0x41, 0x56, 0x56, 0x57, 0x48, 0x83, 0xEC, 0x68]);
            // Save out pointers in rsi (r8) and rdi (r9); poison [rsp+0x58] = 0x5555; rax = delta (rcx), r14 = available (rdx).
            h.emit(&[0x4C, 0x89, 0xC6, 0x4C, 0x89, 0xCF]);
            h.emit(&[0x48, 0xC7, 0x44, 0x24, 0x58, 0x55, 0x55, 0x00, 0x00]);
            h.emit(&[0x48, 0x89, 0xC8, 0x49, 0x89, 0xD6]);
            let jmp_stub = h.jcc8_fwd(0xEB);
            let resume_off = h.pos();
            h.emit(&[0xB8, 0x01, 0x00, 0x00, 0x00]);
            let to_epi = h.jcc8_fwd(0xEB);
            let exit_off = h.pos();
            h.emit(&[0xB8, 0x02, 0x00, 0x00, 0x00]);
            h.bind8(to_epi)?;
            // *out_r12 = r12; *out_slot58 = [rsp+0x58]
            h.emit(&[0x4C, 0x89, 0x26]);
            h.emit(&[0x48, 0x8B, 0x4C, 0x24, 0x58, 0x48, 0x89, 0x0F]);
            h.emit(&[0x48, 0x83, 0xC4, 0x68, 0x5F, 0x5E, 0x41, 0x5E, 0x41, 0x5C, 0xC3]);
            let stub_off = h.pos();
            h.bind8(jmp_stub)?;
            let stub = build_owner_up_stub(page + stub_off, state_ptr, page + resume_off, page + exit_off)?;
            h.emit(&stub);
            Ok(h.code)
        })
        .expect("place owner_up test page");

        // SAFETY: `up_entry` is our executable Win64 trampoline calling `stub_owner_up`.
        let run_up: extern "C" fn(i64, i64, *mut i64, *mut u64) -> u64 = unsafe { std::mem::transmute(up_entry) };
        let (mut r12_out, mut slot_out) = (0i64, 99u64);

        // delta <= 0 -> always takes original `resume` (1), no hold counted.
        assert_eq!(run_up(-4 << 20, 10 << 20, &mut r12_out, &mut slot_out), 1);
        assert_eq!((r12_out, slot_out, state.owner_held.load(Relaxed)), (-4 << 20, 0, 0));

        // available <= margin (40 MiB <= 52 MiB) -> held back -> `exit_epilogue` (2), owner_held == 1.
        assert_eq!(run_up(8 << 20, 40 << 20, &mut r12_out, &mut slot_out), 2);
        assert_eq!((r12_out, slot_out, state.owner_held.load(Relaxed)), (8 << 20, 0, 1));

        // available > margin (60 MiB > 52 MiB) but available < delta (60 < 70 MiB) -> held back (2), owner_held == 2.
        assert_eq!(run_up(70 << 20, 60 << 20, &mut r12_out, &mut slot_out), 2);
        assert_eq!(state.owner_held.load(Relaxed), 2);

        // available > margin and available >= delta (60 > 52 && 60 >= 8) -> allowed -> `resume` (1).
        assert_eq!(run_up(8 << 20, 60 << 20, &mut r12_out, &mut slot_out), 1);
        assert_eq!(state.owner_held.load(Relaxed), 2);

        // margin == 0 -> exact original path (`resume` = 1) even when available < delta.
        state.owner_margin.store(0, Relaxed);
        assert_eq!(run_up(70 << 20, 10 << 20, &mut r12_out, &mut slot_out), 1);
        assert_eq!(state.owner_held.load(Relaxed), 2);

        // Harness for `stub_owner_nocascade`:
        // extern "C" fn(ebp: u32 [ecx], ebx: u32 [edx], available: i64 [r8], deltas: *const i64 [r9]) -> u64
        // Returns 1 for `exit_done` (+0x3E449A7), 2 for `cascade` (+0x3E4495E, verifying rbx == rsp+0x2C).
        state.owner_margin.store(52 << 20, Relaxed);
        let nc_entry = callhook::place_stub_with(state_ptr, |page| {
            let mut h = Asm::new();
            // push rbx; push rbp; push rdi; sub rsp, 0x58
            h.emit(&[0x53, 0x55, 0x57, 0x48, 0x83, 0xEC, 0x58]);
            // Copy 4 qwords from [r9+0..24] to [rsp+0x30..0x48].
            for i in 0..4u8 {
                h.emit(&[0x49, 0x8B, 0x41, i * 8]); // mov rax, [r9 + i*8]
                h.emit(&[0x48, 0x89, 0x44, 0x24, 0x30 + i * 8]); // mov [rsp + 0x30 + i*8], rax
            }
            // ebp = ecx; ebx = edx; rdi = r8
            h.emit(&[0x89, 0xCD, 0x89, 0xD3, 0x4C, 0x89, 0xC7]);
            let jmp_stub = h.jcc8_fwd(0xEB);
            let done_off = h.pos();
            h.emit(&[0xB8, 0x01, 0x00, 0x00, 0x00]);
            let to_epi = h.jcc8_fwd(0xEB);
            let casc_off = h.pos();
            // Verify rbx == rsp + 0x2C (return 2 if match, 99 if wrong).
            h.emit(&[0x48, 0x8D, 0x44, 0x24, 0x2C, 0x48, 0x39, 0xD8]); // lea rax,[rsp+0x2C]; cmp rax,rbx
            h.emit(&[0xB8, 0x02, 0x00, 0x00, 0x00]);
            let eq_ok = h.jcc8_fwd(0x74);
            h.emit(&[0xB8, 0x63, 0x00, 0x00, 0x00]);
            h.bind8(eq_ok)?;
            h.bind8(to_epi)?;
            h.emit(&[0x48, 0x83, 0xC4, 0x58, 0x5F, 0x5D, 0x5B, 0xC3]);
            let stub_off = h.pos();
            h.bind8(jmp_stub)?;
            let stub = build_owner_nocascade_stub(page + stub_off, state_ptr, page + casc_off, page + done_off)?;
            h.emit(&stub);
            Ok(h.code)
        })
        .expect("place owner_nocascade test page");

        // SAFETY: `nc_entry` is our executable Win64 trampoline calling `stub_owner_nocascade`.
        let run_nc: extern "C" fn(u32, u32, i64, *const i64) -> u64 = unsafe { std::mem::transmute(nc_entry) };
        let deltas = [2 << 20, 3 << 20, 1 << 20, 4 << 20]; // sum = 10 MiB

        // ebp != ebx -> normal exit (1).
        assert_eq!(run_nc(5, 3, -100, deltas.as_ptr()), 1);
        // ebp == ebx, available >= sum(deltas) (20 >= 10) -> false cascade suppressed -> exit (1).
        assert_eq!(run_nc(3, 3, 20 << 20, deltas.as_ptr()), 1);
        // ebp == ebx, available < sum(deltas) (5 < 10) -> real deficit -> cascade (2) with rbx == &rsp+0x2C.
        assert_eq!(run_nc(3, 3, 5 << 20, deltas.as_ptr()), 2);
        // margin == 0 -> original cascade (2) even when available >= sum(deltas).
        state.owner_margin.store(0, Relaxed);
        assert_eq!(run_nc(3, 3, 20 << 20, deltas.as_ptr()), 2);
    }

    #[test]
    fn install_is_all_or_nothing_when_any_site_mismatches() {
        let mut buf = vec![0xCCu8; 0x100];
        let spec = FitMargin {
            owner_up_rva: 0x10,
            owner_up_bytes: [0x49, 0x89, 0xC4, 0x48, 0xC7, 0x44, 0x24, 0x58, 0, 0, 0, 0],
            owner_up_resume: 0x1C,
            owner_up_exit: 0x80,
            owner_nocascade_rva: 0x30,
            owner_nocascade_bytes: [0x39, 0xDD, 0x75, 0x4E, 0x48, 0x8D, 0x5C, 0x24, 0x2C],
            owner_nocascade_cascade: 0x39,
            owner_nocascade_exit: 0x82,
            cat1_nop_rva: 0x50,
            cat1_nop_bytes: [0x41, 0x88, 0x55, 0x25],
            cat1_cmp_rva: 0x60,
            cat1_cmp_bytes: [0x48, 0x39, 0x74, 0x24, 0x28, 0x0F, 0x86, 0x30, 0x01, 0x00, 0x00],
            cat1_loop2: 0x6B,
            cat1_done: 0x90,
            cat1_table_ptr: 0xF0,
        };
        // Populate first 3 sites with matching bytes, leave 4th mismatched.
        buf[0x10..0x1C].copy_from_slice(&spec.owner_up_bytes);
        buf[0x30..0x39].copy_from_slice(&spec.owner_nocascade_bytes);
        buf[0x50..0x54].copy_from_slice(&spec.cat1_nop_bytes);
        let before = buf.clone();
        let state = TestMarginState::new(0, 0);
        // SAFETY: test-owned buffer, no code executing in it.
        let res = unsafe { install(buf.as_ptr() as usize, &spec, (&state as *const TestMarginState) as usize) };
        assert!(res.is_err());
        assert_eq!(buf, before, "a mismatch at site 4 must leave sites 1-3 untouched");
    }

    /// The title's owner pass as far as its cascade's progress goes: `0x3E44840`
    /// calls the adjuster `0x3E44D50` on a bucket and, while it returns `begin`,
    /// on the next bucket down (`+0x3E44963` .. `+0x3E449A5`), which
    /// `+0x3E44A00` takes from the frontier the adjuster's epilogue writes
    /// (`+0x3E44FBA` .. `+0x3E44FE9`: the bucket when `ebp <= begin`, the next one
    /// up when `edi` reached `end`, nothing otherwise); `0` ends the cascade.
    /// Every raise is held at `begin` through `exit`. The adjuster calls made,
    /// or `None` past `limit`.
    fn owner_pass_calls(exit: usize, frontier: u32, limit: usize) -> Option<usize> {
        let (begin, end) = (0u32, 4u32);
        let mut frontier = frontier;
        let adjust = |bucket: u32, frontier: &mut u32| {
            let (edi, ebp) = if exit == 0x3E4_4FB8 { (begin, begin) } else { (begin, end) };
            if ebp <= begin {
                *frontier = bucket;
            } else if edi >= end {
                *frontier = bucket + 1;
            }
            edi
        };
        let mut calls = 1;
        if adjust(frontier, &mut frontier) != begin {
            return Some(calls);
        }
        while calls < limit {
            if frontier == 0 {
                return Some(calls);
            }
            calls += 1;
            if adjust(frontier - 1, &mut frontier) != begin {
                return Some(calls);
            }
        }
        None
    }

    /// Test 44's freezes: held raises left the cascade without progress.
    #[test]
    fn held_raises_let_the_titles_cascade_end() {
        let m = hooks(RETAIL_HASH).expect("retail build").fit_margin.expect("fit_margin entry");
        assert_eq!(owner_pass_calls(m.owner_up_exit, 3, 1000), Some(4));
        assert_eq!(owner_pass_calls(0x3E4_4FBA, 3, 1000), None);
    }
}
