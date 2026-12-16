//! Clean-up of a finished module before it is written: the lowering emits
//! one instruction after another as the console code names them, and
//! nothing stands between it and the driver's compiler. Every pass here is
//! exact: the module computes the same values and has the same effects for
//! every input.
//!
//! - [`DEAD`]: instructions without an effect whose result nothing reads
//!   are left out (the lowering computes every dword of every register a
//!   console instruction writes; a guarded write reads the register's old
//!   value whether anything reads the new one or not).
//! - [`FOLD`]: integer arithmetic on constants is done here, and identities
//!   (`x + 0`, `x & -1`, a select between a value and itself, a cast there
//!   and back, a join of one value) give their operand. Float arithmetic is
//!   left alone: `x + 0.0` and `x * 1.0` are not `x` for every `x`.
//! - [`REUSE`]: an instruction without an effect whose operands are those
//!   of an earlier one that every path to it has run gives that one's
//!   result (a descriptor handle made again in each block, an index clamped
//!   again, a register read as a float again).
//! - [`FACTS`]: in the blocks only one side of a branch leads to, the
//!   branch's condition is that side's constant, and so is what the
//!   condition was made of (both terms of an `and` that held, the opposite
//!   comparison). The lowering branches on a lane's condition and then
//!   guards each instruction behind the branch with the same condition.
//! - [`LOADS`]: within a block, a read of the same place as an earlier read
//!   gives that one's result while no store, atomic, barrier or other call
//!   with an effect stands between them (another thread's unsynchronised
//!   store may fall between any two reads or before both: the title's code
//!   cannot tell which).
//! - [`FIXED`]: a read of a buffer the program cannot change gives the
//!   result of the same read in a block above it (one every path to it has
//!   run), as a value without an effect does: in a program that stores to
//!   no buffer, every buffer read; in any program, the reads of the host's
//!   own tables (the lists of view slots, the views' shifts and strides).
//!   The handles and bounds made from a slot so read are then one value
//!   for [`REUSE`]. A read whose first place is inside a branch or a loop
//!   stays there. Not by the view's kind alone: a program can hold a
//!   writable view of memory its read-only views lie in (one of the whole
//!   graphics heap, where its constants are).
//!
//! Which passes run is `emit::shader_opt()` (`LARP_SHADER_OPT`), part of
//! the translation and so of the shader cache's key.

use std::hash::{Hash, Hasher};

use super::{
    Attr, Bin, Cast, Const, Func, FxHashMap, FxHasher, Inst, MdDef, Module, Op, Term, Ty, TypeDef,
    V, for_each_operand, pred, successors,
};
use crate::emit::shader::{ROOT_CBV_SPACE, SLOT_SHIFTS, SLOT_STRIDES, SLOT_TABLES};

/// Dead-code elimination.
pub const DEAD: u32 = 1;
/// Constants folded, identities removed.
pub const FOLD: u32 = 2;
/// One instruction for one value.
pub const REUSE: u32 = 4;
/// What a branch taken says about its condition.
pub const FACTS: u32 = 8;
/// One read for one place within a block, while nothing is stored.
pub const LOADS: u32 = 16;
/// One read for one place of a buffer the program cannot change, over the
/// blocks above it.
pub const FIXED: u32 = 64;
/// Not a pass over the module: the lowering of a first-lane read in a
/// wave64 program run as two host waves skips the exchange that asks which
/// half has a lane where every lane is in EXEC (`lower.rs`,
/// `v_readfirstlane_b32`).
pub const FIRST: u32 = 32;
/// The passes over the module.
pub const MODULE: u32 = DEAD | FOLD | REUSE | FACTS | LOADS | FIXED;
/// Every pass.
pub const ALL: u32 = MODULE | FIRST;

/// What the instructions a module writes use, of the features a shader
/// declares by flag (the validator's "flags must match usage").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Usage {
    /// A wave or quad operation.
    pub wave_ops: bool,
    /// A 64-bit integer, as a result or an operand.
    pub int64: bool,
    /// A typed load of several components from a UAV.
    pub typed_uav_loads: bool,
    /// A handle from the view heap.
    pub heap_views: bool,
    /// A handle from the sampler heap.
    pub heap_samplers: bool,
    /// A 64-bit atomic.
    pub atomic64: bool,
    /// A 16-bit value (`half`, `i16`), as a result or an operand.
    pub low_precision: bool,
}

const EMPTY_SLOT: u32 = u32::MAX;

/// Result of looking up (and inserting on miss) an instruction in [`InstSet`].
#[derive(Debug)]
enum Lookup {
    /// Identical earlier instruction already present in the set.
    Hit(V),
    /// Newly inserted with this hash (pass `(hash, inst_idx)` to [`InstSet::remove`]).
    Inserted(u64),
    /// Instruction kind is not value-numbered (Phi, Store, AtomicRmw, CmpXchg).
    Unkeyable,
}

/// Open-addressed hash set of instruction indices (`u32`) keyed by structural
/// value-numbering equality over `insts` and `types`, with backward-shift
/// deletion (zero tombstones, zero `Key`/`Vec<V>` heap allocations).
#[derive(Default)]
struct InstSet {
    slots: Vec<(u64, u32)>,
    len: usize,
}

#[inline]
fn inst_key_hash(insts: &[Inst], types: &[TypeDef], i: u32) -> Option<u64> {
    let inst = &insts[i as usize];
    let mut h = FxHasher::default();
    match &inst.op {
        Op::Bin(op, a, b) => {
            // Integer sums, products and bit operations whichever way round;
            // float ones as written (which NaN an operation of two NaNs gives
            // is the hardware's choice by operand).
            let commutes = matches!(op, Bin::Add | Bin::Mul | Bin::And | Bin::Or | Bin::Xor)
                && matches!(types[inst.ty.0 as usize], TypeDef::Int(_));
            let (a, b) = if commutes && b < a { (*b, *a) } else { (*a, *b) };
            h.add(0);
            h.add(u64::from(*op as u8));
            a.hash(&mut h);
            b.hash(&mut h);
        }
        Op::Cast(op, v) => {
            h.add(1);
            h.add(u64::from(*op as u8));
            h.add(u64::from(inst.ty.0));
            v.hash(&mut h);
        }
        Op::Cmp(p, a, b) => {
            h.add(2);
            h.add(u64::from(*p));
            a.hash(&mut h);
            b.hash(&mut h);
        }
        Op::Select(c, t, f) => {
            h.add(3);
            c.hash(&mut h);
            t.hash(&mut h);
            f.hash(&mut h);
        }
        Op::Extract(a, n) => {
            h.add(4);
            a.hash(&mut h);
            h.add(u64::from(*n));
        }
        Op::Call(f, args) => {
            h.add(5);
            h.add(u64::from(*f));
            h.add(args.len() as u64);
            for a in args {
                a.hash(&mut h);
            }
        }
        Op::Gep(ty, p, idx) => {
            h.add(6);
            h.add(u64::from(ty.0));
            p.hash(&mut h);
            h.add(idx.len() as u64);
            for x in idx {
                x.hash(&mut h);
            }
        }
        Op::Load(p) => {
            h.add(7);
            p.hash(&mut h);
        }
        _ => return None,
    }
    Some(h.finish())
}

#[inline]
fn inst_key_eq(insts: &[Inst], types: &[TypeDef], a_idx: u32, b_idx: u32) -> bool {
    let ia = &insts[a_idx as usize];
    let ib = &insts[b_idx as usize];
    match (&ia.op, &ib.op) {
        (Op::Bin(op1, x1, y1), Op::Bin(op2, x2, y2)) => {
            if op1 != op2 {
                return false;
            }
            let c1 = matches!(op1, Bin::Add | Bin::Mul | Bin::And | Bin::Or | Bin::Xor)
                && matches!(types[ia.ty.0 as usize], TypeDef::Int(_));
            let c2 = matches!(op2, Bin::Add | Bin::Mul | Bin::And | Bin::Or | Bin::Xor)
                && matches!(types[ib.ty.0 as usize], TypeDef::Int(_));
            let (x1, y1) = if c1 && y1 < x1 { (*y1, *x1) } else { (*x1, *y1) };
            let (x2, y2) = if c2 && y2 < x2 { (*y2, *x2) } else { (*x2, *y2) };
            x1 == x2 && y1 == y2
        }
        (Op::Cast(op1, v1), Op::Cast(op2, v2)) => op1 == op2 && ia.ty == ib.ty && v1 == v2,
        (Op::Cmp(p1, x1, y1), Op::Cmp(p2, x2, y2)) => p1 == p2 && x1 == x2 && y1 == y2,
        (Op::Select(c1, t1, f1), Op::Select(c2, t2, f2)) => c1 == c2 && t1 == t2 && f1 == f2,
        (Op::Extract(x1, n1), Op::Extract(x2, n2)) => x1 == x2 && n1 == n2,
        (Op::Call(f1, args1), Op::Call(f2, args2)) => f1 == f2 && args1 == args2,
        (Op::Gep(ty1, p1, idx1), Op::Gep(ty2, p2, idx2)) => {
            ty1 == ty2 && p1 == p2 && idx1 == idx2
        }
        (Op::Load(p1), Op::Load(p2)) => p1 == p2,
        _ => false,
    }
}

impl InstSet {
    fn grow(&mut self) {
        let new_cap = (self.slots.len() * 2).max(16);
        let mask = new_cap - 1;
        let mut next = vec![(0u64, EMPTY_SLOT); new_cap];
        for &(h, cur) in &self.slots {
            if cur == EMPTY_SLOT {
                continue;
            }
            let mut idx = (h as usize) & mask;
            while next[idx].1 != EMPTY_SLOT {
                idx = (idx + 1) & mask;
            }
            next[idx] = (h, cur);
        }
        self.slots = next;
    }

    fn get_or_insert(&mut self, insts: &[Inst], types: &[TypeDef], i: u32) -> Lookup {
        let Some(hash) = inst_key_hash(insts, types, i) else {
            return Lookup::Unkeyable;
        };
        if !self.slots.is_empty() {
            let mask = self.slots.len() - 1;
            let mut idx = (hash as usize) & mask;
            loop {
                let (h, cur) = self.slots[idx];
                if cur == EMPTY_SLOT {
                    if (self.len + 1) * 10 < self.slots.len() * 7 {
                        self.slots[idx] = (hash, i);
                        self.len += 1;
                        return Lookup::Inserted(hash);
                    }
                    break;
                }
                if h == hash && inst_key_eq(insts, types, cur, i) {
                    return Lookup::Hit(V::Inst(cur));
                }
                idx = (idx + 1) & mask;
            }
        }
        self.grow();
        let mask = self.slots.len() - 1;
        let mut idx = (hash as usize) & mask;
        while self.slots[idx].1 != EMPTY_SLOT {
            idx = (idx + 1) & mask;
        }
        self.slots[idx] = (hash, i);
        self.len += 1;
        Lookup::Inserted(hash)
    }

    fn remove(&mut self, hash: u64, i: u32) {
        if self.slots.is_empty() {
            return;
        }
        let mask = self.slots.len() - 1;
        let mut idx = (hash as usize) & mask;
        loop {
            let cur = self.slots[idx].1;
            debug_assert_ne!(cur, EMPTY_SLOT, "InstSet::remove of absent entry");
            if cur == EMPTY_SLOT {
                return;
            }
            if cur == i {
                break;
            }
            idx = (idx + 1) & mask;
        }
        let mut hole = idx;
        let mut next = (hole + 1) & mask;
        loop {
            let (h, cur) = self.slots[next];
            if cur == EMPTY_SLOT {
                break;
            }
            let ideal = (h as usize) & mask;
            let dist_hole = hole.wrapping_sub(ideal) & mask;
            let dist_next = next.wrapping_sub(ideal) & mask;
            if dist_hole < dist_next {
                self.slots[hole] = (h, cur);
                hole = next;
            }
            next = (next + 1) & mask;
        }
        self.slots[hole] = (0, EMPTY_SLOT);
        self.len -= 1;
    }

    #[cfg(test)]
    #[inline]
    fn clear(&mut self) {
        if self.len > 0 {
            self.slots.fill((0, EMPTY_SLOT));
            self.len = 0;
        }
    }

    fn get_or_insert_tracked(
        &mut self,
        insts: &[Inst],
        types: &[TypeDef],
        i: u32,
        dirty: &mut Vec<u32>,
    ) -> Lookup {
        let Some(hash) = inst_key_hash(insts, types, i) else {
            return Lookup::Unkeyable;
        };
        if !self.slots.is_empty() {
            let mask = self.slots.len() - 1;
            let mut idx = (hash as usize) & mask;
            loop {
                let (h, cur) = self.slots[idx];
                if cur == EMPTY_SLOT {
                    if (self.len + 1) * 10 < self.slots.len() * 7 {
                        self.slots[idx] = (hash, i);
                        self.len += 1;
                        dirty.push(idx as u32);
                        return Lookup::Inserted(hash);
                    }
                    break;
                }
                if h == hash && inst_key_eq(insts, types, cur, i) {
                    return Lookup::Hit(V::Inst(cur));
                }
                idx = (idx + 1) & mask;
            }
        }
        self.grow();
        dirty.clear();
        let mask = self.slots.len() - 1;
        let mut idx = (hash as usize) & mask;
        while self.slots[idx].1 != EMPTY_SLOT {
            idx = (idx + 1) & mask;
        }
        self.slots[idx] = (hash, i);
        self.len += 1;
        // After a grow, slots may hold entries not tracked in `dirty`;
        // force a full clear on the next reset by marking dirty as empty while len > 0.
        Lookup::Inserted(hash)
    }

    #[inline]
    fn clear_tracked(&mut self, dirty: &mut Vec<u32>) {
        if self.len == 0 {
            return;
        }
        if dirty.len() == self.len && dirty.len() * 4 <= self.slots.len() {
            for idx in dirty.drain(..) {
                self.slots[idx as usize] = (0, EMPTY_SLOT);
            }
        } else {
            dirty.clear();
            self.slots.fill((0, EMPTY_SLOT));
        }
        self.len = 0;
    }
}

/// Reusable open-addressed phi join deduplicator backed by a single flat arena:
/// zero per-phi heap allocations and O(entries) clear between blocks.
#[derive(Default)]
struct PhiSet {
    arena: Vec<(usize, V)>,
    entries: Vec<(u64, u32, u32, u32, V)>,
    slots: Vec<u32>,
    dirty: Vec<u32>,
}

impl PhiSet {
    #[inline]
    fn clear(&mut self) {
        if self.entries.is_empty() {
            return;
        }
        self.arena.clear();
        if self.dirty.len() == self.entries.len() && self.dirty.len() * 4 <= self.slots.len() {
            for idx in self.dirty.drain(..) {
                self.slots[idx as usize] = EMPTY_SLOT;
            }
        } else {
            self.dirty.clear();
            self.slots.fill(EMPTY_SLOT);
        }
        self.entries.clear();
    }

    fn grow(&mut self) {
        let new_cap = (self.slots.len() * 2).max(16);
        let mask = new_cap - 1;
        let mut next = vec![EMPTY_SLOT; new_cap];
        self.dirty.clear();
        for (ei, entry) in self.entries.iter().enumerate() {
            let mut idx = (entry.0 as usize) & mask;
            while next[idx] != EMPTY_SLOT {
                idx = (idx + 1) & mask;
            }
            next[idx] = ei as u32;
        }
        self.slots = next;
    }

    #[inline]
    fn get_or_insert(&mut self, ty: u32, incoming: &[(V, usize)], repl: &[Option<V>], here: V) -> Option<V> {
        let start = self.arena.len();
        for &(v, from) in incoming {
            self.arena.push((from, resolve(repl, v)));
        }
        let len = incoming.len();
        let slice = &mut self.arena[start..start + len];
        if len == 2 {
            if slice[0] > slice[1] {
                slice.swap(0, 1);
            }
        } else if len > 2 {
            slice.sort_unstable();
        }
        let mut h = FxHasher::default();
        h.add(u64::from(ty));
        h.add(len as u64);
        for &(from, v) in &self.arena[start..start + len] {
            h.add(from as u64);
            v.hash(&mut h);
        }
        let hash = h.finish();
        if !self.slots.is_empty() {
            let mask = self.slots.len() - 1;
            let mut idx = (hash as usize) & mask;
            loop {
                let ei = self.slots[idx];
                if ei == EMPTY_SLOT {
                    if (self.entries.len() + 1) * 10 < self.slots.len() * 7 {
                        let new_ei = self.entries.len() as u32;
                        self.entries.push((hash, ty, start as u32, len as u32, here));
                        self.slots[idx] = new_ei;
                        self.dirty.push(idx as u32);
                        return None;
                    }
                    break;
                }
                let e = self.entries[ei as usize];
                if e.0 == hash
                    && e.1 == ty
                    && e.3 as usize == len
                    && self.arena[e.2 as usize..(e.2 + e.3) as usize] == self.arena[start..start + len]
                {
                    self.arena.truncate(start);
                    return Some(e.4);
                }
                idx = (idx + 1) & mask;
            }
        }
        self.grow();
        let mask = self.slots.len() - 1;
        let mut idx = (hash as usize) & mask;
        while self.slots[idx] != EMPTY_SLOT {
            idx = (idx + 1) & mask;
        }
        let new_ei = self.entries.len() as u32;
        self.entries.push((hash, ty, start as u32, len as u32, here));
        self.slots[idx] = new_ei;
        None
    }
}

/// Precomputed per-function flags for [`Module::merge`]'s [`FIXED`] pass so
/// instruction loops compare integer IDs instead of matching `dx.op.` strings.
struct FixedFuncs {
    buf_load: Vec<bool>,
    annotate: Option<u32>,
    binding: Option<u32>,
}

/// Precomputed per-function category for [`Module::usage`].
#[derive(Clone, Copy)]
enum UsageCall {
    Other,
    Wave,
    Heap,
    Atomic64,
    TypedLoad,
}

/// The blocks reached from the entry, each after the blocks that dominate
/// it, and each block's children in the dominator tree.
struct Tree {
    order: Vec<usize>,
    children: Vec<Vec<usize>>,
    /// Per block: the reached blocks that branch to it, once per edge.
    preds: Vec<Vec<usize>>,
}

/// The comparison that holds exactly when `p` does not (floats 0-15,
/// integers 32-41).
fn opposite(p: u8) -> u8 {
    match p {
        0..=15 => 15 - p,
        pred::EQ => pred::NE,
        pred::NE => pred::EQ,
        pred::IUGT => pred::IULE,
        pred::IULE => pred::IUGT,
        pred::IUGE => pred::IULT,
        pred::IULT => pred::IUGE,
        pred::SGT => pred::SLE,
        pred::SLE => pred::SGT,
        pred::SGE => pred::SLT,
        _ => pred::SGE,
    }
}

/// What holds in the block being walked: values that are a known bit there
/// (direct-indexed by instruction ID: `0 = unknown, 1 = false, 2 = true`), and
/// comparisons (by their operands) with a known outcome, backed by flat undo
/// stacks to avoid per-block heap allocations during the dominator-tree walk.
struct Facts {
    bits: Vec<u8>,
    bits_undo: Vec<u32>,
    compares: FxHashMap<(u8, V, V), bool>,
    compares_undo: Vec<(u8, V, V)>,
}

impl Facts {
    fn new(num_insts: usize) -> Self {
        Self {
            bits: vec![0; num_insts],
            bits_undo: Vec::new(),
            compares: FxHashMap::default(),
            compares_undo: Vec::new(),
        }
    }
}

fn mask(bits: u32) -> u64 {
    if bits >= 64 { !0 } else { (1 << bits) - 1 }
}

/// `x` of `bits` bits as a signed number.
fn signed(bits: u32, x: u64) -> i64 {
    if bits < 64 && x >> (bits - 1) & 1 != 0 {
        (x | !mask(bits)) as i64
    } else {
        x as i64
    }
}

/// What `v` stands for after the replacements so far.
fn resolve(repl: &[Option<V>], mut v: V) -> V {
    while let V::Inst(i) = v {
        match repl[i as usize] {
            Some(r) => v = r,
            None => break,
        }
    }
    v
}

/// Replaces every value `op` reads by `f` of it.
fn map_operands(op: &mut Op, mut f: impl FnMut(V) -> V) {
    match op {
        Op::Bin(_, a, b) | Op::Cmp(_, a, b) | Op::Store(a, b) | Op::AtomicRmw(_, a, b) => {
            *a = f(*a);
            *b = f(*b);
        }
        Op::Cast(_, v) | Op::Extract(v, _) | Op::Load(v) => *v = f(*v),
        Op::Select(a, b, c) | Op::CmpXchg(a, b, c) => {
            *a = f(*a);
            *b = f(*b);
            *c = f(*c);
        }
        Op::Call(_, args) => args.iter_mut().for_each(|a| *a = f(*a)),
        Op::Phi(inc) => inc.iter_mut().for_each(|x| x.0 = f(x.0)),
        Op::Gep(_, p, idx) => {
            *p = f(*p);
            idx.iter_mut().for_each(|i| *i = f(*i));
        }
    }
}

/// What a call does besides returning its result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Effect {
    /// Nothing, and the result depends on the arguments alone for the whole
    /// run of the shader (arithmetic, handles, inputs, constant buffers,
    /// resource sizes).
    Pure,
    /// Nothing, but the result depends on memory a store may change
    /// (buffer and texture reads).
    Reads,
    /// Nothing, but the result depends on which lanes run the instruction
    /// (wave and quad operations).
    Lanes,
    /// Stores, atomics, barriers, outputs, discards: always kept.
    Writes,
}

pub(super) fn effect(f: &Func) -> Effect {
    let name = f.name.strip_prefix("dx.op.").unwrap_or(&f.name);
    match f.attr {
        Some(Attr::ReadNone) => Effect::Pure,
        // A shader cannot write a constant buffer or resize a resource.
        Some(Attr::ReadOnly)
            if name.starts_with("cbufferLoadLegacy") || name.starts_with("getDimensions") =>
        {
            Effect::Pure
        }
        Some(Attr::ReadOnly) if name.starts_with("wave") => Effect::Lanes,
        Some(Attr::ReadOnly) => Effect::Reads,
        // Declared with the attribute of calls that have effects, and have
        // none: they read the other lanes' values.
        _ if name.starts_with("wave") || name.starts_with("quad") => Effect::Lanes,
        _ => Effect::Writes,
    }
}

impl Module {
    /// Runs the clean-up passes named in `passes` ([`ALL`]: every one).
    pub(crate) fn optimise(&mut self, passes: u32) {
        if passes & (FOLD | REUSE | FACTS | LOADS | FIXED) != 0 {
            // Values merged in one round can make two joins the same in
            // the next (a loop's registers that only go round), and a
            // branch that goes one way leaves blocks with one way in.
            // Merging replaces data operands, never branch targets. Only
            // pruning changes predecessors and invalidates the tree here.
            let mut tree = None;
            for _ in 0..4 {
                let mut changed = self.merge(passes, &mut tree);
                if passes & FOLD != 0 && self.prune() {
                    tree = None;
                    changed = true;
                }
                if !changed {
                    break;
                }
            }
        }
        if passes & DEAD != 0 {
            self.drop_dead();
        }
        if passes & (FOLD | DEAD) == (FOLD | DEAD)
            && super::super::lower::host_uses_wave32()
            && self.fold_zero_sign_blind_legacy_mul()
        {
            self.drop_dead();
        }
        if passes & MODULE != MODULE || !super::super::lower::host_uses_wave32() {
            return;
        }
        let hash = super::super::by_hash::current_hash();
        if super::super::lower::city_probe(hash) || super::super::lower::city_draw(hash)
            || super::super::lower::scene_pass(hash)
            || matches!(hash, 0xc519_f7a7_946e_3702 | 0xb58e_b3ca_6ee4_6427 | 0xf1ef_f11f_3156_6a6e)
        {
            self.bypass_empty_arms();
        }
        let changed = match hash {
            0xda16_56ad_2910_e4c7 => {
                let expanded = self.expand_pose_influences();
                self.skip_empty_pose_countdown() || expanded
            }
            // Only the two UAV-input variants improved consistently on wave32.
            0x8080_af82_aaac_33df | 0xae83_305f_523f_4b1b => self.fold_strand_limit(),
            _ => false,
        };
        // Keep the original loop shape until the pose/strand matchers run.
        if super::super::lower::strand_dynamics(hash) {
            self.bypass_empty_arms();
        }
        if changed {
            self.prune();
            let mut tree = None;
            for _ in 0..3 {
                if !self.merge(passes, &mut tree) {
                    break;
                }
            }
            self.drop_dead();
        }
    }

    /// Skip a single-entry trampoline on one arm of a branch. Preserve
    /// its exact incoming value at every join, including divergent lanes.
    /// Only forward edges; never collapse two edges from the same block.
    fn bypass_empty_arms(&mut self) {
        if self.blocks.is_empty() {
            return;
        }
        let (order, preds, _) = self.analyze();
        let mut rank = vec![usize::MAX; self.blocks.len()];
        for (i, &b) in order.iter().enumerate() {
            rank[b] = i;
        }
        for b in order {
            let [from] = preds[b].as_slice() else { continue };
            let from = *from;
            let Some(Term::CondBr(c, t, f)) = self.blocks[from].term else { continue };
            let arm = &self.blocks[b];
            let Some(Term::Br(to)) = arm.term else { continue };
            if !arm.body.is_empty() || !arm.phis.is_empty()
                || rank[from] >= rank[b] || rank[b] >= rank[to]
                || to == t || to == f
            {
                continue;
            }
            self.blocks[from].term = Some(if b == t {
                Term::CondBr(c, to, f)
            } else {
                debug_assert_eq!(b, f);
                Term::CondBr(c, t, to)
            });
            for &i in &self.blocks[to].phis {
                if let Op::Phi(args) = &mut self.insts[i as usize].op {
                    for (_, source) in args {
                        if *source == b {
                            *source = from;
                        }
                    }
                }
            }
        }
    }

    /// A strand starts at node 2 only if the packed node count is >= 3.
    /// Its last block exits when ++node == count. Proving both bounds
    /// leaves at most 253 trips, so the independent 4096 cap cannot fire.
    /// Keep the original node test, writes and all dynamic branches.
    fn fold_strand_limit(&mut self) -> bool {
        let tree = self.dominator_tree();
        for &latch in &tree.order {
            let Some(Term::CondBr(V::Inst(check), h, stop)) = self.term(latch) else { continue };
            let Op::Cmp(pred::IULT, tick, cap) = self.insts[check as usize].op else { continue };
            if self.int_k(cap) != Some((32, 4096)) || h == stop || h == latch
                || tree.preds[h].len() != 2
            {
                continue;
            }
            let Some(&pre) = tree.preds[h].iter().find(|&&b| b != latch) else { continue };
            let &[last] = tree.preds[latch].as_slice() else { continue };
            let &[entry] = tree.preds[pre].as_slice() else { continue };
            let Some(Term::CondBr(V::Inst(cond), skip, enter)) = self.term(entry) else { continue };
            let Op::Cmp(pred::IULT, n, min) = self.insts[cond as usize].op else { continue };
            if enter != pre || skip == pre || self.int_k(min) != Some((32, 3))
                || self.possible_bits(n, 1, false) > 255
                || !matches!(self.term(pre), Some(Term::Br(to)) if to == h)
                || !self.counts_from_zero(h, pre, latch, tick)
            {
                continue;
            }
            let Some(Term::CondBr(V::Inst(test), exit, step)) = self.term(last) else { continue };
            let Op::Cmp(pred::EQ, V::Inst(next), count) = self.insts[test as usize].op else { continue };
            let Op::Bin(Bin::Add, V::Inst(phi), inc) = self.insts[next as usize].op else { continue };
            let Op::Phi(edges) = &self.insts[phi as usize].op else { continue };
            if step != latch || exit == latch || n != count || self.int_k(inc) != Some((32, 1))
                || !self.blocks[h].phis.contains(&phi) || edges.len() != 2
                || !edges.contains(&(V::Inst(next), latch))
                || !edges.iter().any(|&(v, b)| b == pre && self.int_k(v) == Some((32, 2)))
            {
                continue;
            }
            let more = self.bool(true);
            self.terminate(latch, Term::CondBr(more, h, stop));
            return true;
        }
        false
    }

    /// A post-increment of an i32 header phi starting at zero. Require
    /// the same increment on the back edge, not just a matching compare.
    fn counts_from_zero(&self, header: usize, pre: usize, latch: usize, next: V) -> bool {
        let V::Inst(i) = next else { return false };
        let Op::Bin(Bin::Add, V::Inst(phi), inc) = self.insts[i as usize].op else { return false };
        if self.int_k(inc) != Some((32, 1)) || !self.blocks[header].phis.contains(&phi) {
            return false;
        }
        let Op::Phi(edges) = &self.insts[phi as usize].op else { return false };
        edges.len() == 2
            && edges.contains(&(next, latch))
            && edges.iter().any(|&(v, b)| b == pre && self.int_value(v) == Some(0))
    }

    /// UpdatePosePosition consumes one byte of each packed index word
    /// per trip. Only expand the four-trip loop. Its separate latch guard
    /// sees 1, 2 and 3, so cannot cut any of those trips short.
    fn expand_pose_influences(&mut self) -> bool {
        for h in 0..self.blocks.len() {
            let Some(Term::CondBr(V::Inst(test), exit, latch)) = self.term(h) else { continue };
            let Op::Cmp(pred::EQ, next, bound) = self.insts[test as usize].op else { continue };
            if self.int_k(bound) != Some((32, 4)) || exit == latch || exit == h || latch == h {
                continue;
            }
            let Some(&first) = self.blocks[h].phis.first() else { continue };
            let Op::Phi(edges) = &self.insts[first as usize].op else { continue };
            let Some(&(_, pre)) = edges.iter().find(|&&(_, b)| b != latch) else { continue };
            let Some(Term::CondBr(V::Inst(guard), back, stop)) = self.term(latch) else { continue };
            let Op::Cmp(pred::IULT, tick, cap) = self.insts[guard as usize].op else { continue };
            if !matches!(self.term(pre), Some(Term::Br(to)) if to == h)
                || back != h || stop == h || self.int_k(cap) != Some((32, 4096))
                || !self.counts_from_zero(h, pre, latch, next)
                || !self.counts_from_zero(h, pre, latch, tick)
                || !self.blocks[latch].phis.is_empty()
                || self.blocks.iter().enumerate().any(|(b, blk)| b != h && successors(blk.term).contains(&latch))
            {
                continue;
            }
            let mut carry = Vec::new();
            for &phi in &self.blocks[h].phis {
                let Op::Phi(edges) = &self.insts[phi as usize].op else { return false };
                let Some(&(start, _)) = edges.iter().find(|e| e.1 == pre) else { return false };
                let Some(&(back, _)) = edges.iter().find(|e| e.1 == latch) else { return false };
                if edges.len() != 2 {
                    return false;
                }
                carry.push((phi, start, back));
            }
            let mut body = self.blocks[h].body.clone();
            body.extend_from_slice(&self.blocks[latch].body);
            let effects = self.effects();
            if body.iter().any(|&i| matches!(self.class(&effects, i), Effect::Writes | Effect::Lanes)) {
                continue;
            }
            // Keep trip four and all its external users in place. Clone
            // the prefix in order and update the phi inputs simultaneously.
            let mut mapped = vec![None; self.insts.len()];
            let get = |map: &[Option<V>], v| match v {
                V::Inst(i) => map[i as usize].unwrap_or(v),
                _ => v,
            };
            for _ in 0..3 {
                for &(p, start, _) in &carry {
                    mapped[p as usize] = Some(start);
                }
                for &i in &body {
                    let Inst { ty, mut op } = self.insts[i as usize].clone();
                    map_operands(&mut op, |v| get(&mapped, v));
                    mapped[i as usize] = Some(self.push(pre, ty, op));
                }
                for (_, start, back) in &mut carry {
                    *start = get(&mapped, *back);
                }
            }
            for (p, start, back) in carry {
                self.set_phi(V::Inst(p), vec![(start, pre), (back, latch)]);
            }
            let done = self.bool(true);
            self.terminate(h, Term::CondBr(done, exit, latch));
            return true;
        }
        false
    }

    /// After dead-code elimination Pose still counts down a byte a second
    /// time. The loop exits normally in at most 255 trips, never via the
    /// 4096-trip guard. Only skip it if neither counter escapes.
    fn skip_empty_pose_countdown(&mut self) -> bool {
        for h in 0..self.blocks.len() {
            let Some(Term::CondBr(V::Inst(test), exit, latch)) = self.term(h) else { continue };
            let Op::Cmp(pred::SLT, V::Inst(left), two) = self.insts[test as usize].op else { continue };
            if self.int_k(two) != Some((32, 2)) || exit == latch || exit == h || latch == h
                || self.blocks[h].phis.len() != 2 || !self.blocks[h].phis.contains(&left)
                || self.blocks[h].body.as_slice() != [test]
            {
                continue;
            }
            let Some(Term::CondBr(V::Inst(guard), back, stop)) = self.term(latch) else { continue };
            let Op::Cmp(pred::IULT, tick, cap) = self.insts[guard as usize].op else { continue };
            let Op::Phi(edges) = &self.insts[left as usize].op else { continue };
            let Some(&(start, pre)) = edges.iter().find(|&&(_, b)| b != latch) else { continue };
            let Some(&(V::Inst(dec), _)) = edges.iter().find(|&&(_, b)| b == latch) else { continue };
            let Op::Bin(Bin::Add, x, minus) = self.insts[dec as usize].op else { continue };
            let b = &self.blocks[latch];
            if edges.len() != 2 || self.possible_bits(start, 1, false) > 255
                || x != V::Inst(left) || self.int_k(minus) != Some((32, u32::MAX as u64))
                || back != h || stop == h || self.int_k(cap) != Some((32, 4096))
                || !self.counts_from_zero(h, pre, latch, tick)
                || !b.phis.is_empty() || b.body.len() != 3 || !b.body.contains(&dec)
                || !b.body.contains(&guard) || !b.body.iter().any(|&i| tick == V::Inst(i))
                || self.blocks.iter().enumerate().any(|(i, blk)| i != h && successors(blk.term).contains(&latch))
            {
                continue;
            }
            let local = |v| matches!(v, V::Inst(i) if self.blocks[h].phis.contains(&i)
                || i == test || b.body.contains(&i));
            for (i, blk) in self.blocks.iter().enumerate() {
                if i == h || i == latch {
                    continue;
                }
                if matches!(blk.term, Some(Term::CondBr(c, ..)) if local(c)) {
                    return false;
                }
                for &id in blk.phis.iter().chain(&blk.body) {
                    let mut escapes = false;
                    for_each_operand(&self.insts[id as usize].op, |v| escapes |= local(v));
                    if escapes {
                        return false;
                    }
                }
            }
            let done = self.bool(true);
            self.terminate(h, Term::CondBr(done, exit, latch));
            return true;
        }
        false
    }

    /// Per function: what a call of it does.
    pub(super) fn effects(&self) -> Vec<Effect> {
        self.funcs.iter().map(effect).collect()
    }

    /// The blocks reached from the entry.
    pub(super) fn reached(&self) -> Vec<bool> {
        let mut seen = vec![false; self.blocks.len()];
        if self.blocks.is_empty() {
            return seen;
        }
        let mut stack = vec![0usize];
        seen[0] = true;
        while let Some(b) = stack.pop() {
            for &s in successors(self.blocks[b].term).iter() {
                if !seen[s] {
                    seen[s] = true;
                    stack.push(s);
                }
            }
        }
        seen
    }

    fn dominator_tree(&self) -> Tree {
        let n = self.blocks.len();
        let succs = |b: usize| successors(self.blocks[b].term);
        // Reverse postorder, as `write` lays the blocks out.
        let mut seen = vec![false; n];
        let mut post = Vec::new();
        let mut stack = vec![(0usize, 0usize)];
        seen[0] = true;
        while let Some(top) = stack.last_mut() {
            let (b, k) = *top;
            top.1 += 1;
            match succs(b).get(k) {
                Some(&s) if !seen[s] => {
                    seen[s] = true;
                    stack.push((s, 0));
                }
                Some(_) => {}
                None => {
                    post.push(b);
                    stack.pop();
                }
            }
        }
        post.reverse();
        let order = post;
        let mut number = vec![usize::MAX; n];
        for (k, &b) in order.iter().enumerate() {
            number[b] = k;
        }
        let mut preds = vec![Vec::new(); n];
        for &b in &order {
            for &s in succs(b).iter() {
                preds[s].push(b);
            }
        }
        // Immediate dominators (Cooper, Harvey and Kennedy's iteration).
        let mut idom = vec![usize::MAX; n];
        idom[0] = 0;
        let mut changed = true;
        while changed {
            changed = false;
            for &b in &order[1..] {
                let mut new = usize::MAX;
                for &p in &preds[b] {
                    if idom[p] == usize::MAX {
                        continue;
                    }
                    if new == usize::MAX {
                        new = p;
                        continue;
                    }
                    let (mut x, mut y) = (p, new);
                    while x != y {
                        while number[x] > number[y] {
                            x = idom[x];
                        }
                        while number[y] > number[x] {
                            y = idom[y];
                        }
                    }
                    new = x;
                }
                if idom[b] != new {
                    idom[b] = new;
                    changed = true;
                }
            }
        }
        let mut children = vec![Vec::new(); n];
        for &b in &order[1..] {
            children[idom[b]].push(b);
        }
        Tree {
            order,
            children,
            preds,
        }
    }

    /// Notes that `v` (an i1) is `holds` in the block being walked, and what
    /// follows from it for the values `v` was made of.
    fn learn(&self, v: V, holds: bool, facts: &mut Facts, depth: u32) {
        let V::Inst(i) = v else { return };
        if facts.bits[i as usize] != 0 {
            return;
        }
        facts.bits[i as usize] = if holds { 2 } else { 1 };
        facts.bits_undo.push(i);
        if depth == 0 {
            return;
        }
        match self.insts[i as usize].op {
            // Both terms of an `and` that holds hold; neither of an `or`
            // that does not.
            Op::Bin(Bin::And, a, b) if holds => {
                self.learn(a, true, facts, depth - 1);
                self.learn(b, true, facts, depth - 1);
            }
            Op::Bin(Bin::Or, a, b) if !holds => {
                self.learn(a, false, facts, depth - 1);
                self.learn(b, false, facts, depth - 1);
            }
            Op::Bin(Bin::Xor, a, b) => {
                let (x, k) = match (self.int_k(a), self.int_k(b)) {
                    (None, Some((1, k))) => (a, k),
                    (Some((1, k)), None) => (b, k),
                    _ => return,
                };
                self.learn(x, holds != (k != 0), facts, depth - 1);
            }
            // The opposite comparison of the same operands.
            Op::Cmp(p, a, b) => {
                let key = (opposite(p), a, b);
                if let std::collections::hash_map::Entry::Vacant(e) = facts.compares.entry(key) {
                    e.insert(!holds);
                    facts.compares_undo.push(key);
                }
            }
            _ => {}
        }
    }

    fn int_bits(&self, ty: Ty) -> Option<u32> {
        match self.types[ty.0 as usize] {
            TypeDef::Int(bits) => Some(bits),
            _ => None,
        }
    }

    /// An integer constant's width and value (the bits of that width).
    pub(crate) fn int_k(&self, v: V) -> Option<(u32, u64)> {
        let V::Const(i) = v else { return None };
        let (ty, Const::Int(x)) = &self.consts[i as usize] else {
            return None;
        };
        let bits = self.int_bits(*ty)?;
        Some((bits, *x as u64 & mask(bits)))
    }

    /// Conservative count of trailing low bits provably equal to 0 in `v` (0..=32).
    /// Exact across 32-bit wrap: `low_zero_bits(a + b) >= min(lz(a), lz(b))`.
    /// Also folds trivial constant `And` masks on shift amounts emitted before `opt::FOLD`.
    pub(crate) fn low_zero_bits(&self, v: V, depth: u8) -> u32 {
        let const_u32 = |x: V| -> Option<u32> {
            if let Some((32, n)) = self.int_k(x) {
                return Some(n as u32);
            }
            if let V::Inst(idx) = x
                && let Op::Bin(Bin::And, a, b) = self.insts[idx as usize].op
                && let (Some((32, ka)), Some((32, kb))) = (self.int_k(a), self.int_k(b))
            {
                return Some((ka & kb) as u32);
            }
            None
        };
        if let Some(n) = const_u32(v) {
            return n.trailing_zeros();
        }
        if depth == 0 {
            return 0;
        }
        let V::Inst(i) = v else { return 0 };
        match self.insts[i as usize].op {
            Op::Bin(Bin::Shl, x, k) => {
                if let Some(n) = const_u32(k) && n < 32 {
                    return (self.low_zero_bits(x, depth - 1) + n).min(32);
                }
                0
            }
            Op::Bin(Bin::And, a, b) => {
                self.low_zero_bits(a, depth - 1).max(self.low_zero_bits(b, depth - 1))
            }
            Op::Bin(Bin::Mul, a, b) => {
                (self.low_zero_bits(a, depth - 1) + self.low_zero_bits(b, depth - 1)).min(32)
            }
            Op::Bin(Bin::Or | Bin::Add | Bin::Sub, a, b) | Op::Select(_, a, b) => {
                self.low_zero_bits(a, depth - 1).min(self.low_zero_bits(b, depth - 1))
            }
            _ => 0,
        }
    }

    // Possible one bits, hence also a conservative unsigned upper bound.
    // Look back at most two instructions. Unknowns retain all bits.
    fn possible_bits(&self, v: V, depth: u8, packed: bool) -> u32 {
        if let Some((32, n)) = self.int_k(v) {
            return n as u32;
        }
        if depth == 0 {
            return u32::MAX;
        }
        if let V::Inst(i) = v {
            match self.insts[i as usize].op {
                Op::Bin(op @ (Bin::And | Bin::Shl | Bin::LShr), x, k) => {
                    if let Some((32, n)) = self.int_k(k) {
                        return shifted_bits(op, self.possible_bits(x, depth - 1, packed), n as u32);
                    }
                }
                Op::Bin(Bin::Or, a, b) if packed => {
                    return self.possible_bits(a, depth - 1, packed)
                        | self.possible_bits(b, depth - 1, packed);
                }
                Op::Select(_, a, b) if packed => {
                    return self.possible_bits(a, depth - 1, packed)
                        | self.possible_bits(b, depth - 1, packed);
                }
                Op::Cast(Cast::ZExt, x) if packed => {
                    if let Some(bits) = self.int_bits(self.type_of(x))
                        && bits < 32
                    {
                        return mask(bits) as u32;
                    }
                }
                // A non-power-of-two cap can still admit *any* lower bit.
                Op::Call(f, ref args)
                    if packed && self.funcs[f as usize].name == "dx.op.binary.i32" =>
                {
                    if let &[code, _, cap] = args.as_slice()
                        && self.int_k(code) == Some((32, 40))
                        && let Some((32, limit)) = self.int_k(cap)
                    {
                        return low_mask(limit as u32);
                    }
                }
                _ => {}
            }
        }
        u32::MAX
    }

    /// The constant `x` of the integer type `ty`, kept sign-extended as
    /// [`Module::i32`] and [`Module::bool`] keep theirs.
    fn k(&mut self, ty: Ty, bits: u32, x: u64) -> V {
        self.int_const(ty, signed(bits, x & mask(bits)))
    }

    // A four-byte offset preserves alignment even on i32 wrap. Never
    // infer alignment from the descriptor or from the requested load.
    fn dword_aligned(&self, v: V) -> bool {
        let base = if let V::Inst(i) = v
            && let Op::Bin(Bin::Add, x, k) = self.insts[i as usize].op
            && matches!(self.int_k(k), Some((32, n)) if n & 3 == 0)
        {
            x
        } else {
            v
        };
        self.possible_bits(base, 2, false) & 3 == 0
    }

    /// Whether `v` is a finite non-zero `f32` constant (neither ±0, ±Inf, nor NaN).
    fn finite_nonzero_f32(&self, v: V) -> Option<u32> {
        let V::Const(k) = v else { return None };
        let Const::Float(bits) = self.consts[k as usize].1 else { return None };
        let mag = bits & 0x7fff_ffff;
        (mag != 0 && mag < 0x7f80_0000).then_some(bits)
    }

    /// Whether `v` is a finite `f32` constant of normal magnitude (`2^-126` to `FLT_MAX`).
    /// A denormal constant is not enough where the sign of a zero matters: a host that
    /// flushes denormal inputs reads it as a zero of its own sign.
    fn normal_f32(&self, v: V) -> bool {
        let V::Const(k) = v else { return false };
        let Const::Float(bits) = self.consts[k as usize].1 else { return false };
        (0x0080_0000..0x7f80_0000).contains(&(bits & 0x7fff_ffff))
    }

    /// Whether `Saturate(x)` provably has sign bit 0. D3D does not say which zero
    /// `Saturate(-0.0)` (or of a negative denormal a host flushes) gives, so only an
    /// `x` with sign bit 0 is taken.
    fn saturate_non_neg(&self, args: &[V], depth: u8) -> bool {
        depth > 0 && args.len() == 2 && self.non_neg_sign_bit(args[1], depth - 1)
    }

    fn is_pos_zero_f32(&self, v: V) -> bool {
        matches!(v, V::Const(k) if matches!(self.consts[k as usize].1, Const::Float(0)))
    }

    /// Whether float value `v` provably has sign bit 0 (never negative, `-0.0`,
    /// or negative denormal).
    fn non_neg_sign_bit(&self, v: V, depth: u8) -> bool {
        match v {
            V::Const(k) => matches!(
                self.consts[k as usize].1,
                Const::Float(bits) if bits & 0x8000_0000 == 0
            ),
            V::Inst(i) => match &self.insts[i as usize].op {
                Op::Cast(Cast::UiToFp, _) => true,
                Op::Cast(Cast::Bitcast, iv) => {
                    self.possible_bits(*iv, depth.min(2), true) & 0x8000_0000 == 0
                }
                Op::Bin(Bin::Mul, a, b) => a == b,
                Op::Call(f, args) => {
                    let name = self.funcs[*f as usize].name.as_str();
                    if name == "dx.op.unary.f32" {
                        match args.first().and_then(|&c| self.int_k(c)) {
                            Some((32, 6 | 21)) => true,
                            Some((32, 7)) => self.saturate_non_neg(args, depth),
                            _ => false,
                        }
                    } else if depth > 0 && name == "dx.op.binary.f32" {
                        args.as_slice().len() == 3
                            && matches!(self.int_k(args[0]), Some((32, 35 | 36)))
                            && self.non_neg_sign_bit(args[1], depth - 1)
                            && self.non_neg_sign_bit(args[2], depth - 1)
                    } else {
                        false
                    }
                }
                Op::Select(_, a, b) if depth > 0 => {
                    self.non_neg_sign_bit(*a, depth - 1) && self.non_neg_sign_bit(*b, depth - 1)
                }
                _ => false,
            },
            _ => false,
        }
    }

    /// Whether float value `v` is provably finite and non-negative (`[+0.0, FLT_MAX]`):
    /// never `-0.0`, negative, `±Inf`, or `NaN`.
    fn finite_non_neg_f32(&self, v: V, depth: u8) -> bool {
        match v {
            V::Const(k) => matches!(
                self.consts[k as usize].1,
                Const::Float(bits) if bits < 0x7f80_0000
            ),
            V::Inst(i) => match &self.insts[i as usize].op {
                Op::Cast(Cast::UiToFp, _) => true,
                Op::Call(f, args) => {
                    self.funcs[*f as usize].name == "dx.op.unary.f32"
                        && args.first().and_then(|&c| self.int_k(c)) == Some((32, 7))
                        && self.saturate_non_neg(args, depth)
                }
                Op::Select(_, a, b) if depth > 0 => {
                    self.finite_non_neg_f32(*a, depth - 1)
                        && self.finite_non_neg_f32(*b, depth - 1)
                }
                _ => false,
            },
            _ => false,
        }
    }

    fn is_fcmp_oeq_zero(&self, v: V, target: V) -> bool {
        let V::Inst(i) = v else { return false };
        let Op::Cmp(pred::OEQ, a, b) = self.insts[i as usize].op else { return false };
        (a == target && self.is_pos_zero_f32(b)) || (b == target && self.is_pos_zero_f32(a))
    }

    /// If `select(c, +0.0, fmul(a, b))` is a `v_mul_legacy_f32` whose plain product
    /// is bit-exact for every input (both finite non-negative, or positive finite
    /// non-zero constant times a sign-bit-zero value), return `f`.
    fn fold_legacy_mul_exact(&self, c: V, t: V, f: V) -> Option<V> {
        if !self.is_pos_zero_f32(t) {
            return None;
        }
        let V::Inst(m_idx) = f else { return None };
        let Op::Bin(Bin::Mul, a, b) = self.insts[m_idx as usize].op else { return None };
        // Two-variable legacy mul: `c == (a == 0) || (b == 0)`.
        if let V::Inst(ci) = c
            && let Op::Bin(Bin::Or, x, y) = self.insts[ci as usize].op
            && ((self.is_fcmp_oeq_zero(x, a) && self.is_fcmp_oeq_zero(y, b))
                || (self.is_fcmp_oeq_zero(x, b) && self.is_fcmp_oeq_zero(y, a)))
            && self.finite_non_neg_f32(a, 3)
            && self.finite_non_neg_f32(b, 3)
        {
            return Some(f);
        }
        // One-constant legacy mul: `c == (var == 0)` and the other operand is a
        // finite non-zero constant.
        let (k_bits, var) = if let Some(bits) = self.finite_nonzero_f32(a)
            && self.is_fcmp_oeq_zero(c, b)
        {
            (bits, b)
        } else if let Some(bits) = self.finite_nonzero_f32(b) && self.is_fcmp_oeq_zero(c, a) {
            (bits, a)
        } else {
            return None;
        };
        if k_bits & 0x8000_0000 == 0 && self.non_neg_sign_bit(var, 3) {
            return Some(f);
        }
        None
    }

    /// Post-merge pass (wave32): for `v_mul_legacy_f32(K, x)` where `K` is any
    /// finite non-zero constant, the select differs from `fmul(K, x)` *only* in
    /// the sign bit of zero (`-0.0` vs `+0.0`). When every consumer of the select
    /// is strictly blind to the sign bit of zero, replace the select with `fmul`.
    fn fold_zero_sign_blind_legacy_mul(&mut self) -> bool {
        let n = self.insts.len();
        if n == 0 {
            return false;
        }
        let mut mul_of: Vec<Option<V>> = vec![None; n];
        let mut any_cand = false;
        let reached = self.reached();
        for (b, blk) in self.blocks.iter().enumerate() {
            if !reached[b] {
                continue;
            }
            for &i in &blk.body {
                let Op::Select(c, t, f) = self.insts[i as usize].op else { continue };
                if !self.is_pos_zero_f32(t) {
                    continue;
                }
                let V::Inst(m_idx) = f else { continue };
                let Op::Bin(Bin::Mul, a, b_op) = self.insts[m_idx as usize].op else { continue };
                let ok = (self.finite_nonzero_f32(a).is_some() && self.is_fcmp_oeq_zero(c, b_op))
                    || (self.finite_nonzero_f32(b_op).is_some() && self.is_fcmp_oeq_zero(c, a));
                if ok {
                    mul_of[i as usize] = Some(f);
                    any_cand = true;
                }
            }
        }
        if !any_cand {
            return false;
        }
        let mut ok = vec![true; n];
        let mut used = vec![false; n];
        let mut unary_fn = vec![false; self.funcs.len()];
        let mut fmad_fn = vec![false; self.funcs.len()];
        for (idx, f) in self.funcs.iter().enumerate() {
            if f.name == "dx.op.unary.f32" {
                unary_fn[idx] = true;
            } else if f.name == "dx.op.tertiary.f32" {
                fmad_fn[idx] = true;
            }
        }
        for (b, blk) in self.blocks.iter().enumerate() {
            if !reached[b] {
                continue;
            }
            // Any phi or terminator use is conservatively non-blind.
            for &p in &blk.phis {
                for_each_operand(&self.insts[p as usize].op, |v| {
                    if let V::Inst(idx) = v && mul_of[idx as usize].is_some() {
                        ok[idx as usize] = false;
                    }
                });
            }
            if let Some(Term::CondBr(c, ..)) = blk.term
                && let V::Inst(idx) = c
                && mul_of[idx as usize].is_some()
            {
                ok[idx as usize] = false;
            }
            for &u in &blk.body {
                let op = &self.insts[u as usize].op;
                for_each_operand(op, |v| {
                    let V::Inst(idx) = v else { return };
                    if mul_of[idx as usize].is_none() {
                        return;
                    }
                    used[idx as usize] = true;
                    if !ok[idx as usize] {
                        return;
                    }
                    let blind = match op {
                        Op::Cmp(..) => true,
                        Op::Cast(Cast::FpToSi | Cast::FpToUi, _) => true,
                        Op::Bin(Bin::Add | Bin::Sub, x, y) => {
                            let other = if *x == v && *y != v {
                                *y
                            } else if *y == v && *x != v {
                                *x
                            } else {
                                return ok[idx as usize] = false;
                            };
                            self.normal_f32(other)
                        }
                        // (FAbs only: which zero Saturate(-0.0) gives is the host's)
                        Op::Call(f, args) if unary_fn[*f as usize] => {
                            args.first().and_then(|&c| self.int_k(c)) == Some((32, 6))
                        }
                        Op::Call(f, args) if fmad_fn[*f as usize] && args.len() == 4 => {
                            self.int_k(args[0]) == Some((32, 46))
                                && args[3] != v
                                && self.normal_f32(args[3])
                        }
                        _ => false,
                    };
                    if !blind {
                        ok[idx as usize] = false;
                    }
                });
            }
        }
        let mut repl: Vec<Option<V>> = vec![None; n];
        let mut changed = false;
        for i in 0..n {
            if used[i] && ok[i] && let Some(m) = mul_of[i] {
                repl[i] = Some(m);
                changed = true;
            }
        }
        if !changed {
            return false;
        }
        let (blocks, insts) = (&self.blocks, &mut self.insts);
        for (b, blk) in blocks.iter().enumerate() {
            if !reached[b] {
                continue;
            }
            for &i in &blk.body {
                map_operands(&mut insts[i as usize].op, |v| resolve(&repl, v));
            }
        }
        true
    }

    /// Whether float value `v` is provably never `-0.0` (`0x8000_0000`).
    /// Never claims this for `Sqrt` (`sqrt(-0.0) == -0.0`) or arbitrary arithmetic.
    fn cannot_be_neg_zero(&self, v: V, depth: u8) -> bool {
        match v {
            // (a negative denormal is -0.0 to a host that flushes it)
            V::Const(k) => matches!(
                self.consts[k as usize].1,
                Const::Float(bits) if bits & 0x8000_0000 == 0 || bits & 0x7fff_ffff >= 0x0080_0000
            ),
            V::Inst(i) => match &self.insts[i as usize].op {
                Op::Cast(Cast::UiToFp, _) => true,
                Op::Cast(Cast::Bitcast, iv) => {
                    self.possible_bits(*iv, depth.min(2), true) & 0x8000_0000 == 0
                }
                Op::Bin(Bin::Mul, a, b) => a == b,
                Op::Call(f, args) => {
                    let name = self.funcs[*f as usize].name.as_str();
                    if name == "dx.op.unary.f32" {
                        match args.first().and_then(|&c| self.int_k(c)) {
                            Some((32, 6 | 21)) => true,
                            Some((32, 7)) => self.saturate_non_neg(args, depth),
                            _ => false,
                        }
                    } else if depth > 0 && name == "dx.op.binary.f32" {
                        args.as_slice().len() == 3
                            && matches!(self.int_k(args[0]), Some((32, 35 | 36)))
                            && self.cannot_be_neg_zero(args[1], depth - 1)
                            && self.cannot_be_neg_zero(args[2], depth - 1)
                    } else {
                        false
                    }
                }
                Op::Select(_, a, b) if depth > 0 => {
                    self.cannot_be_neg_zero(*a, depth - 1)
                        && self.cannot_be_neg_zero(*b, depth - 1)
                }
                _ => false,
            },
            _ => false,
        }
    }

    /// Whether integer value `iv` is the exact bit representation of float `fv`.
    fn float_bits_of(&self, iv: V, fv: V) -> bool {
        if let V::Inst(i) = iv
            && let Op::Cast(Cast::Bitcast, x) = self.insts[i as usize].op
            && x == fv
        {
            return true;
        }
        if let V::Inst(i) = fv
            && let Op::Cast(Cast::Bitcast, x) = self.insts[i as usize].op
            && x == iv
        {
            return true;
        }
        if let (Some((32, bits)), V::Const(k)) = (self.int_k(iv), fv)
            && let Const::Float(fb) = self.consts[k as usize].1
        {
            return bits as u32 == fb;
        }
        false
    }

    /// If `select(c, t, f)` is `max_min`'s signed-zero fixup around `FMax`/`FMin(a, b)`
    /// and neither operand can be `-0.0` (or `a == b`), return `f` directly.
    fn fold_max_min_signed_zero(&self, c: V, t: V, f: V) -> Option<V> {
        let V::Inst(r_idx) = f else { return None };
        let Op::Call(rf, ref r_args) = self.insts[r_idx as usize].op else { return None };
        if self.funcs[rf as usize].name != "dx.op.binary.f32" {
            return None;
        }
        let &[code, a, b] = r_args.as_slice() else { return None };
        let op_code = match self.int_k(code) {
            Some((32, n @ (35 | 36))) => n,
            _ => return None,
        };
        let V::Inst(z_idx) = c else { return None };
        let Op::Cmp(pred::EQ, V::Inst(mag_idx), zero) = self.insts[z_idx as usize].op else {
            return None;
        };
        if self.int_k(zero) != Some((32, 0)) {
            return None;
        }
        let (or_val, mask) = match self.insts[mag_idx as usize].op {
            Op::Bin(Bin::And, x, y) if self.int_k(y) == Some((32, 0x7fff_ffff)) => (x, y),
            Op::Bin(Bin::And, x, y) if self.int_k(x) == Some((32, 0x7fff_ffff)) => (y, x),
            _ => return None,
        };
        let _ = mask;
        let V::Inst(or_idx) = or_val else { return None };
        let Op::Bin(Bin::Or, ia, ib) = self.insts[or_idx as usize].op else { return None };
        let pair_matches = (self.float_bits_of(ia, a) && self.float_bits_of(ib, b))
            || (self.float_bits_of(ia, b) && self.float_bits_of(ib, a));
        if !pair_matches {
            return None;
        }
        let V::Inst(s_idx) = t else { return None };
        let Op::Cast(Cast::Bitcast, V::Inst(sgn_idx)) = self.insts[s_idx as usize].op else {
            return None;
        };
        let expected_op = if op_code == 35 { Bin::And } else { Bin::Or };
        let Op::Bin(got_op, sa, sb) = self.insts[sgn_idx as usize].op else { return None };
        if got_op != expected_op || !((sa == ia && sb == ib) || (sa == ib && sb == ia)) {
            return None;
        }
        if a == b || (self.cannot_be_neg_zero(a, 4) && self.cannot_be_neg_zero(b, 4)) {
            return Some(f);
        }
        None
    }

    /// The value instruction `i` is known to have without it, if any: a
    /// constant or an earlier value. May instead give `i` simpler operands
    /// (`changed` says so).
    fn simplify(&mut self, i: u32, changed: &mut bool, narrow: bool, packed: bool, zero_tests: bool, aligned_loads: bool) -> Option<V> {
        let ty = self.insts[i as usize].ty;
        match self.insts[i as usize].op {
            Op::Call(f, ref args) if narrow && self.funcs[f as usize].name == "dx.op.binary.i32" => {
                let &[code, x, limit] = args.as_slice() else { return None };
                if self.int_k(code) != Some((32, 40)) {
                    return None;
                }
                // UMin on descriptor-table offsets. A clamp on any actual
                // data index with unknown high bits remains in place.
                let (32, cap) = self.int_k(limit)? else { return None };
                (u64::from(self.possible_bits(x, 2, packed)) <= cap).then_some(x)
            }
            Op::Bin(op, a, b) => {
                // Floats: `x + 0.0`, `x * 1.0` and the like are not `x` for
                // every `x` (a negative zero, a signalling NaN).
                let bits = self.int_bits(ty)?;
                let (ka, kb) = (self.int_k(a).map(|k| k.1), self.int_k(b).map(|k| k.1));
                let all = mask(bits);
                if let (Some(x), Some(y)) = (ka, kb) {
                    // A shift by the width or more and a division by zero
                    // have no defined result: left as they are.
                    let amount = u32::try_from(y).ok().filter(|&y| y < bits);
                    let r = match op {
                        Bin::Add => x.wrapping_add(y),
                        Bin::Sub => x.wrapping_sub(y),
                        Bin::Mul => x.wrapping_mul(y),
                        Bin::And => x & y,
                        Bin::Or => x | y,
                        Bin::Xor => x ^ y,
                        Bin::Shl => x << amount?,
                        Bin::LShr => x >> amount?,
                        Bin::AShr => (signed(bits, x) >> amount?) as u64,
                        Bin::UDiv if y != 0 => x / y,
                        Bin::URem if y != 0 => x % y,
                        _ => return None,
                    };
                    return Some(self.k(ty, bits, r));
                }
                if packed && bits == 32 && let V::Inst(inner) = a {
                    let prev = &self.insts[inner as usize].op;
                    // Paired logical shifts mask off the bits that were lost.
                    // E.g. probe tile X is already restricted to seven bits.
                    if let Op::Bin(first, x, k) = *prev
                        && let Some(n @ 1..=31) = kb
                        && self.int_k(k) == Some((32, n))
                        && let Some(mask) = shift_pair_mask(first, op, n as u32)
                    {
                        if self.possible_bits(x, 2, true) & !mask == 0 {
                            return Some(x);
                        }
                        let mask = self.i32(mask);
                        self.insts[i as usize].op = Op::Bin(Bin::And, x, mask);
                        *changed = true;
                        return None;
                    }
                    // GatherCopy uses six elements per lane. Both terms must
                    // use the very same source. All arithmetic wraps at 32 bits.
                    if matches!(op, Bin::Add)
                        && let V::Inst(other) = b
                        && let Op::Bin(Bin::Shl, x, k) = *prev
                        && let Op::Bin(Bin::Shl, y, j) = self.insts[other as usize].op
                        && x == y
                        && matches!((self.int_k(k), self.int_k(j)),
                            (Some((32, 1)), Some((32, 2))) | (Some((32, 2)), Some((32, 1))))
                    {
                        let six = self.i32(6);
                        self.insts[i as usize].op = Op::Bin(Bin::Mul, x, six);
                        *changed = true;
                        return None;
                    }
                }
                match (op, ka, kb) {
                    (
                        Bin::Add | Bin::Sub | Bin::Or | Bin::Xor | Bin::Shl | Bin::LShr | Bin::AShr,
                        _,
                        Some(0),
                    ) => Some(a),
                    (Bin::Add | Bin::Or | Bin::Xor, Some(0), _) => Some(b),
                    (Bin::Mul | Bin::UDiv, _, Some(1)) => Some(a),
                    (Bin::Mul, Some(1), _) => Some(b),
                    (Bin::Mul | Bin::And, _, Some(0)) => Some(b),
                    (Bin::Mul | Bin::And, Some(0), _) => Some(a),
                    (Bin::And, _, Some(0xffff_fffc)) if aligned_loads && bits == 32 && self.dword_aligned(a) => Some(a),
                    (Bin::And, _, Some(m)) if m == all => Some(a),
                    (Bin::And, Some(m), _) if m == all => Some(b),
                    (Bin::And, _, Some(m))
                        if narrow && bits == 32 && self.possible_bits(a, 2, packed) & !(m as u32) == 0 => Some(a),
                    (Bin::Or, _, Some(m)) if m == all => Some(b),
                    (Bin::Or, Some(m), _) if m == all => Some(a),
                    (Bin::And | Bin::Or, _, _) if a == b => Some(a),
                    _ => None,
                }
            }
            Op::Cmp(p, a, b) if p <= pred::TRUE => {
                // A u32 converted to f32 lies in [0, 2^32]. Its reciprocal
                // is +inf for zero and at least 2^-32 otherwise. Neither can
                // equal zero, even with denormal flushing. Keep the actual
                // division, product and any unrelated zero test untouched.
                if zero_tests && matches!(p, pred::OEQ | pred::UNE)
                    && matches!(super::super::by_hash::current_hash(),
                        0xa53a_7977_fe76_2268 | 0x2fe0_7814_6e70_45ff |
                        0x89a6_2261_7919_c92a | 0xadc5_c689_b055_2cc2 |
                        0x6539_386a_badf_88c7 | 0x64ea_0f34_28db_6a24)
                    && let (V::Inst(j), V::Const(k)) = (a, b)
                    && matches!(self.consts[k as usize].1, Const::Float(0))
                    && let Op::Bin(Bin::SDiv, V::Const(one), V::Inst(d)) = self.insts[j as usize].op
                    && matches!(self.consts[one as usize].1, Const::Float(0x3f80_0000))
                    && let Op::Cast(Cast::UiToFp, x) = self.insts[d as usize].op
                    && self.int_bits(self.type_of(x)) == Some(32)
                {
                    return Some(self.bool(p == pred::UNE));
                }
                // Negation cannot change an ordered-zero test. Keep the
                // original subtraction for any other use (including -0).
                if zero_tests && matches!(p, pred::OEQ | pred::UNE)
                    && super::super::lower::light_select(super::super::by_hash::current_hash())
                    && let (V::Inst(j), V::Const(k)) = (a, b)
                    && let Op::Bin(Bin::Sub, V::Const(z), x) = self.insts[j as usize].op
                    && matches!(self.consts[z as usize].1, Const::Float(0x8000_0000))
                    && matches!(self.consts[k as usize].1, Const::Float(0))
                {
                    self.insts[i as usize].op = Op::Cmp(p, x, b);
                    *changed = true;
                    return None;
                }
                if zero_tests && matches!(p, pred::OEQ | pred::UNE)
                    && super::super::lower::light_select(super::super::by_hash::current_hash())
                    && let V::Inst(j) = a
                    && let Op::Select(c, t, f) = self.insts[j as usize].op
                    && let (V::Const(t), V::Const(f), V::Const(k)) = (t, f, b)
                    && matches!(self.consts[t as usize].1, Const::Float(0x3f80_0000))
                    && matches!(self.consts[f as usize].1, Const::Float(0))
                    && matches!(self.consts[k as usize].1, Const::Float(0))
                {
                    if p == pred::UNE { return Some(c); }
                    let yes = self.bool(true);
                    self.insts[i as usize].op = Op::Bin(Bin::Xor, c, yes);
                    *changed = true;
                    return None;
                }
                // Two float constants compare one way (`v_mul_legacy` asks
                // whether its constant factor is zero).
                let (V::Const(x), V::Const(y)) = (a, b) else {
                    return None;
                };
                let (Const::Float(x), Const::Float(y)) =
                    (&self.consts[x as usize].1, &self.consts[y as usize].1)
                else {
                    return None;
                };
                let (x, y) = (f32::from_bits(*x), f32::from_bits(*y));
                let unordered = x.is_nan() || y.is_nan();
                // Bits 0-2 of a predicate: equal, greater, less; bit 3:
                // or unordered.
                let holds = if unordered {
                    p & 8 != 0
                } else {
                    (p & 1 != 0 && x == y) || (p & 2 != 0 && x > y) || (p & 4 != 0 && x < y)
                };
                Some(self.bool(holds))
            }
            Op::Cmp(p, a, b) => {
                if !(pred::EQ..=pred::SLE).contains(&p) {
                    return None;
                }
                let holds = |x: u64, y: u64, bits: u32| {
                    let (sx, sy) = (signed(bits, x), signed(bits, y));
                    match p {
                        pred::EQ => x == y,
                        pred::NE => x != y,
                        pred::IUGT => x > y,
                        pred::IUGE => x >= y,
                        pred::IULT => x < y,
                        pred::IULE => x <= y,
                        pred::SGT => sx > sy,
                        pred::SGE => sx >= sy,
                        pred::SLT => sx < sy,
                        _ => sx <= sy,
                    }
                };
                if let (Some((bits, x)), Some((_, y))) = (self.int_k(a), self.int_k(b)) {
                    return Some(self.bool(holds(x, y, bits)));
                }
                if a == b {
                    return Some(self.bool(holds(0, 0, 32)));
                }
                // GatherVBuffer materializes ray status as 254/255 or
                // 1/0, then compares against either code. Keep the bit
                // only when both arms provably map back to the predicate.
                if packed && matches!(p, pred::EQ | pred::NE)
                    && super::super::by_hash::current_hash() == 0xb58e_b3ca_6ee4_6427
                {
                    let (v, k) = if matches!(a, V::Const(_)) { (b, a) } else { (a, b) };
                    if let V::Inst(j) = v
                        && let Op::Select(c, t, f) = self.insts[j as usize].op
                        && let (Some((32, x)), Some((32, y)), Some((32, z))) = (self.int_k(t), self.int_k(f), self.int_k(k))
                        && holds(x, z, 32) && !holds(y, z, 32)
                    {
                        return Some(c);
                    }
                }
                if zero_tests && matches!(p, pred::EQ | pred::NE) && self.int_k(b) == Some((32, 0))
                    && let V::Inst(j) = a
                {
                    match self.insts[j as usize].op {
                        // Descriptor tag. Test the sign directly, leaving any
                        // other consumer of the logical shift untouched.
                        Op::Bin(Bin::LShr, x, k) if self.int_k(k) == Some((32, 31)) => {
                            let sign = if p == pred::NE { pred::SLT } else { pred::SGE };
                            self.insts[i as usize].op = Op::Cmp(sign, x, b);
                            *changed = true;
                            return None;
                        }
                        // The signed-zero fixup for min/max cannot apply if a
                        // constant sets any magnitude bit. Keep both +/-0.
                        Op::Bin(Bin::And, V::Inst(v), mask)
                            if self.int_k(mask) == Some((32, 0x7fff_ffff))
                                && let Op::Bin(Bin::Or, x, y) = self.insts[v as usize].op
                                && [x, y].into_iter().any(|k| self.int_k(k)
                                    .is_some_and(|(_, n)| n & 0x7fff_ffff != 0)) =>
                        {
                            return Some(self.bool(p == pred::NE));
                        }
                        _ => {}
                    }
                }
                // A bit widened and tested again is the bit.
                if p == pred::NE
                    && self.int_k(b).is_some_and(|k| k.1 == 0)
                    && let V::Inst(z) = a
                    && let Op::Cast(Cast::ZExt, x) = self.insts[z as usize].op
                    && self.type_of(x) == ty
                {
                    return Some(x);
                }
                None
            }
            Op::Select(c, mut t, mut f) => {
                if let Some((_, c)) = self.int_k(c) {
                    return Some(if c != 0 { t } else { f });
                }
                // Under the same condition an inner select is one of its
                // operands (two guarded writes of one register in a row).
                let mut inner = false;
                while let V::Inst(x) = t
                    && let Op::Select(c2, t2, _) = self.insts[x as usize].op
                    && c2 == c
                {
                    (t, inner) = (t2, true);
                }
                while let V::Inst(x) = f
                    && let Op::Select(c2, _, f2) = self.insts[x as usize].op
                    && c2 == c
                {
                    (f, inner) = (f2, true);
                }
                if t == f {
                    return Some(t);
                }
                if self.int_bits(ty) == Some(1)
                    && self.int_k(t).is_some_and(|k| k.1 == 1)
                    && self.int_k(f).is_some_and(|k| k.1 == 0)
                {
                    return Some(c);
                }
                // Invert the *predicate*, never a float operand. LLVM's
                // complementary unordered predicate includes NaN exactly
                // when the original ordered comparison was false.
                if zero_tests && super::super::lower::light_select(super::super::by_hash::current_hash())
                    && self.int_k(t) == Some((1, 0)) && self.int_k(f) == Some((1, 1))
                    && let V::Inst(j) = c
                    && let Op::Cmp(p, x, y) = self.insts[j as usize].op
                    && matches!(p, pred::OLT | pred::OGT | pred::EQ..=pred::SLE)
                {
                    self.insts[i as usize].op = Op::Cmp(opposite(p), x, y);
                    *changed = true;
                    return None;
                }
                if super::super::lower::host_uses_wave32() {
                    if let Some(direct) = self.fold_max_min_signed_zero(c, t, f) {
                        return Some(direct);
                    }
                    if let Some(direct) = self.fold_legacy_mul_exact(c, t, f) {
                        return Some(direct);
                    }
                }
                if inner {
                    self.insts[i as usize].op = Op::Select(c, t, f);
                    *changed = true;
                }
                None
            }
            Op::Cast(op, x) => {
                let from = self.type_of(x);
                let through = match x {
                    V::Inst(y) => match self.insts[y as usize].op {
                        Op::Cast(op2, z) => Some((op2, z)),
                        _ => None,
                    },
                    _ => None,
                };
                match op {
                    Cast::Bitcast => {
                        if from == ty {
                            return Some(x);
                        }
                        // There and back: the bits are the same.
                        if let Some((Cast::Bitcast, z)) = through
                            && self.type_of(z) == ty
                        {
                            return Some(z);
                        }
                        let to_float = matches!(self.types[ty.0 as usize], TypeDef::Float);
                        // Lighting materializes a boolean as the bits of
                        // +1/+0. Keep the predicate through the type change.
                        if to_float && zero_tests && let V::Inst(j) = x
                            && super::super::lower::light_select(super::super::by_hash::current_hash())
                            && let Op::Select(c, t, f) = self.insts[j as usize].op
                            && self.int_k(t) == Some((32, 0x3f80_0000))
                            && self.int_k(f) == Some((32, 0))
                        {
                            let (one, zero) = (self.f32(0x3f80_0000), self.f32(0));
                            self.insts[i as usize].op = Op::Select(c, one, zero);
                            *changed = true;
                            return None;
                        }
                        let V::Const(c) = x else { return None };
                        match self.consts[c as usize].1 {
                            Const::Int(bits) if to_float && self.int_bits(from) == Some(32) => {
                                Some(self.f32(bits as u32))
                            }
                            Const::Float(bits) if self.int_bits(ty) == Some(32) => {
                                Some(self.int_const(ty, i64::from(bits as i32)))
                            }
                            _ => None,
                        }
                    }
                    Cast::ZExt | Cast::SExt | Cast::Trunc => {
                        let to = self.int_bits(ty)?;
                        if let Some((bits, k)) = self.int_k(x) {
                            let k = if op == Cast::SExt {
                                signed(bits, k) as u64
                            } else {
                                k
                            };
                            return Some(self.k(ty, to, k));
                        }
                        // Widened and narrowed again.
                        if op == Cast::Trunc
                            && let Some((Cast::ZExt | Cast::SExt, z)) = through
                            && self.type_of(z) == ty
                        {
                            return Some(z);
                        }
                        None
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// What kind of instruction `i` is for merging.
    fn class(&self, effects: &[Effect], i: u32) -> Effect {
        match &self.insts[i as usize].op {
            Op::Bin(..)
            | Op::Cast(..)
            | Op::Cmp(..)
            | Op::Select(..)
            | Op::Extract(..)
            | Op::Gep(..) => Effect::Pure,
            Op::Load(p) => {
                // A constant table reads the same whatever is stored.
                let base = match *p {
                    V::Inst(g) => match &self.insts[g as usize].op {
                        Op::Gep(_, base, _) => *base,
                        _ => *p,
                    },
                    _ => *p,
                };
                match base {
                    V::Global(g) if self.globals[g as usize].init.is_some() => Effect::Pure,
                    _ => Effect::Reads,
                }
            }
            Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => Effect::Writes,
            Op::Phi(_) => Effect::Lanes,
            Op::Call(f, _) => effects[*f as usize],
        }
    }

    /// Whether the program holds a store to a buffer or an atomic (texture
    /// stores change no buffer).
    fn stores_to_buffers(&self) -> bool {
        let is_store: Vec<bool> = self
            .funcs
            .iter()
            .map(|f| {
                let name = f.name.strip_prefix("dx.op.").unwrap_or(&f.name);
                name.starts_with("bufferStore")
                    || name.starts_with("rawBufferStore")
                    || name.starts_with("atomic")
            })
            .collect();
        if !is_store.iter().any(|&s| s) {
            return false;
        }
        self.blocks.iter().flat_map(|blk| &blk.body).any(|&i| {
            matches!(self.insts[i as usize].op, Op::Call(f, _) if is_store[f as usize])
        })
    }

    fn fixed_funcs(&self) -> FixedFuncs {
        let mut buf_load = Vec::with_capacity(self.funcs.len());
        let mut annotate = None;
        let mut binding = None;
        for (idx, f) in self.funcs.iter().enumerate() {
            let name = f.name.as_str();
            let short = name.strip_prefix("dx.op.").unwrap_or(name);
            buf_load.push(short.starts_with("rawBufferLoad") || short.starts_with("bufferLoad"));
            if name == "dx.op.annotateHandle" {
                annotate = Some(idx as u32);
            } else if name == "dx.op.createHandleFromBinding" {
                binding = Some(idx as u32);
            }
        }
        FixedFuncs { buf_load, annotate, binding }
    }

    /// [`FIXED`]: whether `i` reads a buffer the program cannot change:
    /// any buffer read where the program stores to none (`every`), else a
    /// read of one of the host's own tables, which no view of the title's
    /// lies in.
    fn fixed_read(&self, i: u32, every: bool, ff: &FixedFuncs) -> bool {
        let call = |v: V, expected_fn: Option<u32>| -> Option<&[V]> {
            let target = expected_fn?;
            let V::Inst(a) = v else { return None };
            let Op::Call(f, args) = &self.insts[a as usize].op else {
                return None;
            };
            (*f == target).then_some(&args[..])
        };
        let Op::Call(f, args) = &self.insts[i as usize].op else {
            return false;
        };
        if !ff.buf_load[*f as usize] {
            return false;
        }
        if every {
            return true;
        }
        // The handle's binding: (first, last, space, class), class 0 an SRV.
        let binding = || -> Option<bool> {
            let annotated = call(*args.get(1)?, ff.annotate)?;
            let made = call(*annotated.get(1)?, ff.binding)?;
            let V::Const(bind) = *made.get(1)? else {
                return None;
            };
            let Const::Aggregate(fields) = &self.consts[bind as usize].1 else {
                return None;
            };
            let field = |n: usize| match self.consts[*fields.get(n)? as usize].1 {
                Const::Int(x) => Some(x as u64 & 0xffff_ffff),
                _ => None,
            };
            let tables = [SLOT_TABLES, SLOT_SHIFTS, SLOT_STRIDES].map(u64::from);
            Some(tables.contains(&field(0)?) && field(2)? == u64::from(ROOT_CBV_SPACE) && field(3)? == 0)
        };
        binding().unwrap_or(false)
    }

    /// [`FOLD`], [`REUSE`], [`FACTS`], [`LOADS`] and [`FIXED`]: one walk over the
    /// dominator tree. Returns whether anything changed.
    fn merge(&mut self, passes: u32, cached: &mut Option<Tree>) -> bool {
        if self.blocks.is_empty() {
            return false;
        }
        let effects = self.effects();
        let tree = cached.get_or_insert_with(|| self.dominator_tree());
        let fixed = (passes & FIXED != 0).then(|| (!self.stores_to_buffers(), self.fixed_funcs()));
        let mut repl: Vec<Option<V>> = vec![None; self.insts.len()];
        let mut changed = false;
        // Joins of one value: until none is left (one gone can leave
        // another with one value).
        if passes & FOLD != 0 {
            let mut again = true;
            while again {
                again = false;
                for &b in &tree.order {
                    for &p in &self.blocks[b].phis {
                        if repl[p as usize].is_some() {
                            continue;
                        }
                        let Op::Phi(incoming) = &self.insts[p as usize].op else {
                            continue;
                        };
                        let mut one = None;
                        let mut same = true;
                        for &(v, _) in incoming {
                            let v = resolve(&repl, v);
                            if v == V::Inst(p) {
                                continue;
                            }
                            match one {
                                None => one = Some(v),
                                Some(o) if o == v => {}
                                Some(_) => { same = false; break; }
                            }
                        }
                        if let (true, Some(v)) = (same, one) {
                            repl[p as usize] = Some(v);
                            again = true;
                            changed = true;
                        }
                    }
                }
            }
        }
        // The values every path to the block being walked has computed
        // (those of the blocks above it in the tree, and its own so far).
        let mut known = InstSet::default();
        let narrow = passes & FOLD != 0
            && super::super::lower::compact_view_shift(super::super::by_hash::current_hash())
            && super::super::lower::host_uses_wave32();
        let hash = super::super::by_hash::current_hash();
        let surface = narrow && super::super::lower::surface_offsets(hash);
        let packed = surface || (narrow && super::super::lower::compact_character_or_probe(hash));
        let aligned_loads = surface || matches!(hash, 0xcf7a_9d32_8289_d2a8 | 0xa53a_7977_fe76_2268 | 0x2fe0_7814_6e70_45ff)
            && passes & FOLD != 0 && super::super::lower::host_uses_wave32();
        let zero_tests = narrow && (super::super::lower::scene_pass(hash)
            || super::super::lower::city_probe(hash) || super::super::lower::strand_dynamics(hash));
        let mut known_undo: Vec<(u64, u32)> = Vec::new();
        // The reads of the block being walked since its last store.
        let mut read = InstSet::default();
        let mut read_dirty: Vec<u32> = Vec::new();
        let mut facts = Facts::new(self.insts.len());
        let mut joins = PhiSet::default();
        let (yes, no) = (self.bool(true), self.bool(false));
        enum Step {
            Enter(usize),
            Leave(usize, usize, usize),
        }
        let mut steps = vec![Step::Enter(0)];
        while let Some(step) = steps.pop() {
            let b = match step {
                Step::Enter(b) => b,
                Step::Leave(known_mark, bits_mark, cmp_mark) => {
                    for (hash, idx) in known_undo.drain(known_mark..) {
                        known.remove(hash, idx);
                    }
                    for idx in facts.bits_undo.drain(bits_mark..) {
                        facts.bits[idx as usize] = 0;
                    }
                    for k in facts.compares_undo.drain(cmp_mark..) {
                        facts.compares.remove(&k);
                    }
                    continue;
                }
            };
            let known_mark = known_undo.len();
            let bits_mark = facts.bits_undo.len();
            let cmp_mark = facts.compares_undo.len();
            // Reached from one block alone, by one side of its branch: the
            // condition is that side's, here and in every block below.
            if passes & FACTS != 0
                && let [p] = tree.preds[b][..]
                && let Some(Term::CondBr(c, t, f)) = self.blocks[p].term
                && t != f
            {
                self.learn(resolve(&repl, c), b == t, &mut facts, 8);
            }
            let has_bits = !facts.bits_undo.is_empty();
            let known_bit = |facts_bits: &[u8], v: V| match v {
                V::Inst(idx) => match facts_bits[idx as usize] {
                    2 => yes,
                    1 => no,
                    _ => v,
                },
                _ => v,
            };
            read.clear_tracked(&mut read_dirty);
            // Two joins of the same values from the same blocks are one.
            if passes & REUSE != 0 && self.blocks[b].phis.len() > 1 {
                joins.clear();
                for &p in &self.blocks[b].phis {
                    if repl[p as usize].is_some() {
                        continue;
                    }
                    let ty = self.insts[p as usize].ty;
                    let Op::Phi(incoming) = &self.insts[p as usize].op else {
                        continue;
                    };
                    if let Some(first) = joins.get_or_insert(ty.0, incoming, &repl, V::Inst(p)) {
                        repl[p as usize] = Some(first);
                        changed = true;
                    }
                }
            }
            let mut body = std::mem::take(&mut self.blocks[b].body);
            let mut kept = 0;
            for pos in 0..body.len() {
                let i = body[pos];
                map_operands(&mut self.insts[i as usize].op, |v| {
                    let v = resolve(&repl, v);
                    if !has_bits {
                        return v;
                    }
                    let bit = known_bit(&facts.bits, v);
                    changed |= bit != v;
                    bit
                });
                if !facts.compares.is_empty()
                    && let Op::Cmp(p, x, y) = self.insts[i as usize].op
                    && let Some(&holds) = facts.compares.get(&(p, x, y))
                {
                    repl[i as usize] = Some(if holds { yes } else { no });
                    changed = true;
                    continue;
                }
                if passes & FOLD != 0
                    && let Some(v) = self.simplify(i, &mut changed, narrow, packed, zero_tests, aligned_loads)
                {
                    repl[i as usize] = Some(v);
                    changed = true;
                    continue;
                }
                let class = self.class(&effects, i);
                let unchanging = match class {
                    Effect::Pure => passes & REUSE != 0,
                    Effect::Reads => fixed
                        .as_ref()
                        .is_some_and(|(every, ff)| self.fixed_read(i, *every, ff)),
                    _ => false,
                };
                if unchanging {
                    match known.get_or_insert(&self.insts, &self.types, i) {
                        Lookup::Hit(first) => {
                            repl[i as usize] = Some(first);
                            changed = true;
                            continue;
                        }
                        Lookup::Inserted(hash) => known_undo.push((hash, i)),
                        Lookup::Unkeyable => {}
                    }
                }
                // Reads of memory, and wave operations (the same lanes run
                // the whole block): the block's own earlier one.
                if passes & LOADS != 0
                    && matches!(class, Effect::Reads | Effect::Lanes)
                    && let Lookup::Hit(first) = read.get_or_insert_tracked(&self.insts, &self.types, i, &mut read_dirty)
                {
                    repl[i as usize] = Some(first);
                    changed = true;
                    continue;
                }
                if class == Effect::Writes {
                    read.clear_tracked(&mut read_dirty);
                }
                body[kept] = i;
                kept += 1;
            }
            body.truncate(kept);
            self.blocks[b].body = body;
            if let Some(Term::CondBr(c, t, f)) = self.blocks[b].term {
                let c = resolve(&repl, c);
                let c = if has_bits { known_bit(&facts.bits, c) } else { c };
                self.blocks[b].term = Some(Term::CondBr(c, t, f));
            }
            steps.push(Step::Leave(known_mark, bits_mark, cmp_mark));
            for &c in tree.children[b].iter().rev() {
                steps.push(Step::Enter(c));
            }
        }
        if !changed {
            return false;
        }
        // Everything that read a replaced value reads its replacement
        // (joins read values from blocks walked after them).
        for blk in &mut self.blocks {
            blk.phis.retain(|&p| repl[p as usize].is_none());
            if let Some(Term::CondBr(c, t, f)) = blk.term {
                blk.term = Some(Term::CondBr(resolve(&repl, c), t, f));
            }
        }
        let (blocks, insts) = (&self.blocks, &mut self.insts);
        for blk in blocks {
            for &i in blk.phis.iter().chain(&blk.body) {
                map_operands(&mut insts[i as usize].op, |v| resolve(&repl, v));
            }
        }
        true
    }

    /// [`FOLD`]: a branch on a constant goes one way. The side not taken
    /// loses the branching block's values at its joins, and so do the joins
    /// of blocks that nothing reaches any more. Returns whether a branch
    /// changed.
    fn prune(&mut self) -> bool {
        let mut changed = false;
        for b in 0..self.blocks.len() {
            let Some(Term::CondBr(c, t, f)) = self.blocks[b].term else {
                continue;
            };
            // Both sides one block: two edges into it, left as they are.
            if t == f {
                continue;
            }
            let Some((_, k)) = self.int_k(c) else {
                continue;
            };
            let (taken, not) = if k != 0 { (t, f) } else { (f, t) };
            self.blocks[b].term = Some(Term::Br(taken));
            changed = true;
            for n in 0..self.blocks[not].phis.len() {
                let p = self.blocks[not].phis[n];
                if let Op::Phi(incoming) = &mut self.insts[p as usize].op {
                    incoming.retain(|&(_, from)| from != b);
                }
            }
        }
        if !changed {
            return false;
        }
        let reached = self.reached();
        let (blocks, insts) = (&self.blocks, &mut self.insts);
        for (_, blk) in blocks.iter().enumerate().filter(|(b, _)| reached[*b]) {
            for &p in &blk.phis {
                if let Op::Phi(incoming) = &mut insts[p as usize].op {
                    incoming.retain(|&(_, from)| reached[from]);
                }
            }
        }
        true
    }

    /// Whether instruction `i` must stay whatever reads it.
    fn has_effect(&self, effects: &[Effect], i: u32) -> bool {
        match &self.insts[i as usize].op {
            Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => true,
            Op::Call(f, _) => effects[*f as usize] == Effect::Writes,
            _ => false,
        }
    }

    /// [`DEAD`]: keeps the instructions with an effect, the branch
    /// conditions, and what they read, transitively; the rest leave their
    /// blocks. Blocks no branch reaches are emptied (they are not written).
    fn drop_dead(&mut self) {
        let effects = self.effects();
        let reached = self.reached();
        let mut live = vec![false; self.insts.len()];
        let mut work: Vec<u32> = Vec::new();
        let mark = |live: &mut [bool], work: &mut Vec<u32>, v: V| {
            if let V::Inst(i) = v
                && !live[i as usize]
            {
                live[i as usize] = true;
                work.push(i);
            }
        };
        for (b, blk) in self.blocks.iter().enumerate() {
            if !reached[b] {
                continue;
            }
            for &i in &blk.body {
                if self.has_effect(&effects, i) {
                    mark(&mut live, &mut work, V::Inst(i));
                }
            }
            if let Some(Term::CondBr(c, ..)) = blk.term {
                mark(&mut live, &mut work, c);
            }
        }
        while let Some(i) = work.pop() {
            for_each_operand(&self.insts[i as usize].op, |v| {
                mark(&mut live, &mut work, v)
            });
        }
        for (b, blk) in self.blocks.iter_mut().enumerate() {
            if reached[b] {
                blk.body.retain(|&i| live[i as usize]);
                blk.phis.retain(|&i| live[i as usize]);
            } else {
                blk.body.clear();
                blk.phis.clear();
            }
        }
        self.drop_unused_functions();
        self.drop_unused_tables();
    }

    /// See [`Usage`]: over the blocks reached from the entry.
    pub(crate) fn usage(&self) -> Usage {
        let mut u = Usage::default();
        let reached = self.reached();
        let wide = |ty: Ty| self.types[ty.0 as usize] == TypeDef::Int(64);
        let narrow = |ty: Ty| matches!(self.types[ty.0 as usize], TypeDef::Half | TypeDef::Int(16));
        let mut call_kind = Vec::with_capacity(self.funcs.len());
        let mut annotate_id = None;
        for (idx, f) in self.funcs.iter().enumerate() {
            let full = f.name.as_str();
            if full == "dx.op.annotateHandle" {
                annotate_id = Some(idx as u32);
            }
            let name = full.strip_prefix("dx.op.").unwrap_or(full);
            let kind = if name.starts_with("wave") || name.starts_with("quad") {
                UsageCall::Wave
            } else if name == "createHandleFromHeap" {
                UsageCall::Heap
            } else if name.starts_with("atomic") && name.ends_with(".i64") {
                UsageCall::Atomic64
            } else if name.starts_with("textureLoad") || name.starts_with("bufferLoad") {
                UsageCall::TypedLoad
            } else {
                UsageCall::Other
            };
            call_kind.push(kind);
        }
        // The first field of a handle's annotation: its kind, with the UAV
        // bit; the second: the component type and count.
        let annotation = |h: V| -> Option<(i64, i64)> {
            let target = annotate_id?;
            let V::Inst(a) = h else { return None };
            let Op::Call(f, args) = &self.insts[a as usize].op else {
                return None;
            };
            if *f != target {
                return None;
            }
            let V::Const(props) = *args.get(2)? else {
                return None;
            };
            let Const::Aggregate(fields) = &self.consts[props as usize].1 else {
                return None;
            };
            match (
                &self.consts[fields[0] as usize].1,
                &self.consts[fields[1] as usize].1,
            ) {
                (Const::Int(kind), Const::Int(components)) => Some((*kind, *components)),
                _ => None,
            }
        };
        for (_, blk) in self.blocks.iter().enumerate().filter(|(b, _)| reached[*b]) {
            for &i in blk.phis.iter().chain(&blk.body) {
                let inst = &self.insts[i as usize];
                u.int64 |= wide(inst.ty);
                u.low_precision |= narrow(inst.ty);
                for_each_operand(&inst.op, |v| {
                    let ty = self.type_of(v);
                    u.int64 |= wide(ty);
                    u.low_precision |= narrow(ty);
                });
                let Op::Call(f, args) = &inst.op else {
                    continue;
                };
                match call_kind[*f as usize] {
                    UsageCall::Wave => u.wave_ops = true,
                    UsageCall::Heap => match args.get(2).and_then(|&s| self.int_k(s)) {
                        Some((_, 0)) => u.heap_views = true,
                        _ => u.heap_samplers = true,
                    },
                    UsageCall::Atomic64 => u.atomic64 = true,
                    UsageCall::TypedLoad => {
                        u.typed_uav_loads |= args.get(1).and_then(|&h| annotation(h)).is_none_or(
                            |(kind, components)| kind & 0x1000 != 0 && components >> 8 & 0xff > 1,
                        );
                    }
                    UsageCall::Other => {}
                }
            }
        }
        u
    }

    /// A constant table no remaining load reads leaves the module (the
    /// validator refuses an internal declaration nothing uses). Shared
    /// memory stays declared whether it is read or not.
    fn drop_unused_tables(&mut self) {
        let mut used: Vec<bool> = self.globals.iter().map(|g| g.init.is_none()).collect();
        if used.iter().all(|&u| u) {
            return;
        }
        for blk in &self.blocks {
            for &i in blk.phis.iter().chain(&blk.body) {
                for_each_operand(&self.insts[i as usize].op, |v| {
                    if let V::Global(g) = v {
                        used[g as usize] = true;
                    }
                });
            }
        }
        for md in &self.mds {
            if let MdDef::Value(_, V::Global(g)) = md {
                used[*g as usize] = true;
            }
        }
        if used.iter().all(|&u| u) {
            return;
        }
        let mut new = vec![u32::MAX; used.len()];
        for (next, (old, _)) in used.iter().enumerate().filter(|u| *u.1).enumerate() {
            new[old] = next as u32;
        }
        let mut old = 0;
        self.globals.retain(|_| {
            old += 1;
            used[old - 1]
        });
        let renumber = |v: V| match v {
            V::Global(g) if used[g as usize] => V::Global(new[g as usize]),
            v => v,
        };
        for inst in &mut self.insts {
            map_operands(&mut inst.op, renumber);
        }
        for md in &mut self.mds {
            if let MdDef::Value(_, v) = md {
                *v = renumber(*v);
            }
        }
    }

    /// Declarations no remaining call names leave the module (the validator
    /// refuses an external function nothing uses); the others keep their
    /// order, so `main` stays function 0.
    fn drop_unused_functions(&mut self) {
        let mut used: Vec<bool> = self.funcs.iter().map(|f| f.body).collect();
        for blk in &self.blocks {
            for &i in blk.phis.iter().chain(&blk.body) {
                if let Op::Call(f, _) = self.insts[i as usize].op {
                    used[f as usize] = true;
                }
            }
        }
        for md in &self.mds {
            if let MdDef::Value(_, V::Func(f)) = md {
                used[*f as usize] = true;
            }
        }
        if used.iter().all(|&u| u) {
            return;
        }
        let mut new = vec![u32::MAX; used.len()];
        for (next, (old, _)) in used.iter().enumerate().filter(|u| *u.1).enumerate() {
            new[old] = next as u32;
        }
        let mut old = 0;
        self.funcs.retain(|_| {
            old += 1;
            used[old - 1]
        });
        self.func_ids = self
            .funcs
            .iter()
            .enumerate()
            .map(|(i, f)| (f.name.clone(), i as u32))
            .collect();
        // Instructions that left their block keep a stale number: nothing
        // reads them again.
        for inst in &mut self.insts {
            if let Op::Call(f, _) = &mut inst.op
                && used[*f as usize]
            {
                *f = new[*f as usize];
            }
        }
        for md in &mut self.mds {
            if let MdDef::Value(_, V::Func(f)) = md {
                *f = new[*f as usize];
            }
        }
    }
}

fn low_mask(limit: u32) -> u32 {
    u32::MAX.checked_shr(limit.leading_zeros()).unwrap_or(0)
}

fn shift_pair_mask(first: Bin, second: Bin, n: u32) -> Option<u32> {
    match (first, second) {
        (Bin::Shl, Bin::LShr) => u32::MAX.checked_shr(n),
        (Bin::LShr, Bin::Shl) => u32::MAX.checked_shl(n),
        _ => None,
    }
}

fn shifted_bits(op: Bin, bits: u32, n: u32) -> u32 {
    match op {
        Bin::And => bits & n,
        Bin::Shl if n < 32 => bits << n,
        Bin::LShr if n < 32 => bits >> n,
        _ => u32::MAX,
    }
}

/// An exchange between the two host waves of a console wave through dwords of its own: they
/// are written at `lo..hi` of group memory `lds` before a meeting, read after it, and
/// `release` is the meeting after the reads that kept the next write of those dwords behind
/// every thread's read ([`Module::release_meetings`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Exchange {
    pub lo: u32,
    pub hi: u32,
    pub release: V,
}

/// `dx.op.barrier`.
const BARRIER_CODE: i64 = 80;

impl Module {
    /// Drops the meeting `release` of each exchange in `exchanges` behind which no write of
    /// its dwords can come before another meeting; returns how many went. A write of the
    /// exchange's dwords comes again only where the code goes round to it; where every way
    /// there from `release` holds another meeting (a group barrier with its fence on group
    /// memory, which every thread of the group meets in the same order), every thread has
    /// read the dwords before any thread writes them again: a thread that writes them has
    /// passed that meeting, which no thread reaches before its own reads (they come before it
    /// on the way). Group memory written where the address may fall in the dwords counts as
    /// such a write; an address that is not a known element of `lds` may fall anywhere.
    pub(crate) fn release_meetings(&mut self, lds: V, exchanges: &[Exchange]) -> usize {
        let (rpo, _, _) = self.analyze();
        let mut place: FxHashMap<u32, (usize, usize)> = FxHashMap::default();
        for &b in &rpo {
            for (k, &i) in self.blocks[b].body.iter().enumerate() {
                place.insert(i, (b, k));
            }
        }
        let mut gone: Vec<u32> = Vec::new();
        for e in exchanges {
            let V::Inst(t) = e.release else { continue };
            if self.dx_code(t) != Some(BARRIER_CODE) {
                continue;
            }
            let Some(&(b, k)) = place.get(&t) else { continue };
            if !self.written_before_meeting(lds, e.lo, e.hi, b, k + 1) {
                gone.push(t);
            }
        }
        if gone.is_empty() {
            return 0;
        }
        for blk in &mut self.blocks {
            blk.body.retain(|i| !gone.contains(i));
        }
        gone.len()
    }

    /// Whether some way from instruction `k` of block `b` writes group memory that may be
    /// dwords `lo..hi` of `lds` before it meets a group barrier.
    fn written_before_meeting(&self, lds: V, lo: u32, hi: u32, b: usize, k: usize) -> bool {
        let mut seen = vec![false; self.blocks.len()];
        let mut work = vec![(b, k)];
        while let Some((b, k)) = work.pop() {
            let mut met = false;
            for &i in self.blocks[b].body.iter().skip(k) {
                if self.dx_code(i) == Some(BARRIER_CODE) {
                    met = true;
                    break;
                }
                let ptr = match self.insts[i as usize].op {
                    Op::Store(p, _) | Op::AtomicRmw(_, p, _) | Op::CmpXchg(p, _, _) => p,
                    _ => continue,
                };
                if self.may_be_dwords(ptr, lds, lo, hi) {
                    return true;
                }
            }
            if met {
                continue;
            }
            for &s in successors(self.blocks[b].term).iter() {
                if !seen[s] {
                    seen[s] = true;
                    work.push((s, 0));
                }
            }
        }
        false
    }

    /// Whether `ptr` may address dwords `lo..hi` of `lds`: never for memory other than the
    /// group's; for an element of `lds`, where its index's bounds meet them; else always.
    fn may_be_dwords(&self, ptr: V, lds: V, lo: u32, hi: u32) -> bool {
        if !matches!(self.types[self.type_of(ptr).0 as usize], TypeDef::Ptr(_, 3)) {
            return false;
        }
        if let V::Inst(g) = ptr
            && let Op::Gep(_, base, idx) = &self.insts[g as usize].op
            && *base == lds
            && let [first, index] = idx[..]
            && self.int_value(first) == Some(0)
            && let Some((a, z)) = self.index_bounds(index, 6)
        {
            return a < u64::from(hi) && z >= u64::from(lo);
        }
        true
    }

    /// Bounds of an i32 index made of constants, sums, masks and right shifts.
    fn index_bounds(&self, v: V, depth: u8) -> Option<(u64, u64)> {
        if let Some(k) = self.int_value(v) {
            let k = u64::from(k as u32);
            return Some((k, k));
        }
        if depth == 0 {
            return None;
        }
        let V::Inst(i) = v else { return None };
        match self.insts[i as usize].op {
            Op::Bin(Bin::Add, a, b) => {
                let ((a0, a1), (b0, b1)) = (self.index_bounds(a, depth - 1)?, self.index_bounds(b, depth - 1)?);
                let hi = a1 + b1;
                (hi <= u64::from(u32::MAX)).then_some((a0 + b0, hi))
            }
            Op::Bin(Bin::And, a, b) => {
                let m = [a, b].iter().filter_map(|&x| self.int_value(x)).map(|k| u64::from(k as u32)).min()?;
                let other = if self.int_value(a).is_some() { b } else { a };
                let hi = self.index_bounds(other, depth - 1).map_or(m, |(_, z)| z.min(m));
                Some((0, hi))
            }
            Op::Bin(Bin::LShr, a, b) => {
                let s = u64::from(self.int_value(b)? as u32);
                if s >= 32 {
                    return None;
                }
                let (a0, a1) = self.index_bounds(a, depth - 1).unwrap_or((0, u64::from(u32::MAX)));
                Some((a0 >> s, a1 >> s))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod meeting_tests {
    use super::*;

    /// A loop whose body is exchanges at dwords `at` (each: write, meet, read, meet), then a
    /// write of group memory at `then` (`Some(None)`: at an index not known); the module, its
    /// group memory and the exchanges.
    fn looped(at: &[u32], then: Option<Option<u32>>) -> (Module, V, Vec<Exchange>) {
        let mut m = Module::default();
        let i32t = m.int(32);
        let arr = m.array(64, i32t);
        let lds = m.global("lds", arr, 3);
        let void = m.void();
        let bar_ty = m.func_ty(void, vec![i32t, i32t]);
        let bar = m.function("dx.op.barrier", bar_ty, Some(Attr::NoDuplicate), false);
        let (entry, body, exit) = (m.new_block(), m.new_block(), m.new_block());
        m.terminate(entry, Term::Br(body));
        let (code, mode, one) = (m.i32(80), m.i32(9), m.i32(1));
        let mut exchanges = Vec::new();
        for &d in at {
            let k = m.i32(d);
            let ptr = m.element(body, lds, k);
            m.store(body, ptr, one);
            m.call(body, bar, vec![code, mode]);
            let _ = m.load(body, ptr);
            let release = m.call(body, bar, vec![code, mode]);
            exchanges.push(Exchange { lo: d, hi: d + 2, release });
        }
        if let Some(index) = then {
            let index = match index {
                Some(k) => m.i32(k),
                None => m.undef(i32t),
            };
            let ptr = m.element(body, lds, index);
            m.store(body, ptr, one);
        }
        let flag = m.int(1);
        let c = m.undef(flag);
        m.terminate(body, Term::CondBr(c, body, exit));
        m.terminate(exit, Term::Ret);
        (m, lds, exchanges)
    }

    fn barriers(m: &Module) -> usize {
        m.blocks.iter().flat_map(|b| &b.body).filter(|&&i| m.dx_code(i) == Some(BARRIER_CODE)).count()
    }

    #[test]
    fn a_release_meeting_goes_only_where_another_meeting_stands_before_the_next_write() {
        // One exchange alone in a loop: its next write comes round with no other meeting.
        let (mut m, lds, e) = looped(&[10], None);
        assert_eq!(m.release_meetings(lds, &e), 0);
        assert_eq!(barriers(&m), 2);
        // Three exchanges of their own dwords: each one's next write is behind another
        // exchange's first meeting, the last one's too (round the loop, behind the first's).
        let (mut m, lds, e) = looped(&[10, 14, 18], None);
        assert_eq!(m.release_meetings(lds, &e), 3);
        assert_eq!(barriers(&m), 3);
        // Two exchanges of the same dwords: each writes the other's before meeting.
        let (mut m, lds, e) = looped(&[10, 10], None);
        assert_eq!(m.release_meetings(lds, &e), 0);
        assert_eq!(barriers(&m), 4);
    }

    #[test]
    fn a_write_that_may_fall_in_the_dwords_keeps_the_meeting() {
        // A write at an index not known after the second exchange: it may be the second's
        // dwords, and comes before any meeting; the first's way to it meets the second.
        let (mut m, lds, e) = looped(&[10, 14], Some(None));
        assert_eq!(m.release_meetings(lds, &e), 1);
        assert_eq!(barriers(&m), 3);
        // A write known to be elsewhere keeps nothing.
        let (mut m, lds, e) = looped(&[10, 14], Some(Some(40)));
        assert_eq!(m.release_meetings(lds, &e), 2);
        // ... and one known to fall in the second's dwords keeps the second's.
        let (mut m, lds, e) = looped(&[10, 14], Some(Some(15)));
        assert_eq!(m.release_meetings(lds, &e), 1);
    }

    #[test]
    fn index_bounds_cover_the_exchange_forms() {
        let mut m = Module::default();
        let b = m.new_block();
        let i32t = m.int(32);
        let x = m.undef(i32t);
        let (k63, k5, k130) = (m.i32(63), m.i32(5), m.i32(130));
        let lane = m.bin(b, Bin::And, x, k63);
        let half = m.bin(b, Bin::LShr, lane, k5);
        let at = m.bin(b, Bin::Add, k130, half);
        assert_eq!(m.index_bounds(at, 6), Some((130, 131)));
        assert_eq!(m.index_bounds(x, 6), None);
        let shifted = m.bin(b, Bin::LShr, x, k5);
        assert_eq!(m.index_bounds(shifted, 6), Some((0, u64::from(u32::MAX >> 5))));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn test40_gather_status_must_identify_exactly_the_true_arm() {
        let _hash = crate::emit::by_hash::enter_hash(0xb58e_b3ca_6ee4_6427);
        let mut m = Module::default();
        let b = m.new_block();
        let bit = m.int(1);
        let c = m.undef(bit);
        for (a, d, k, p, ok) in [(254,255,254,pred::EQ,true), (1,0,0,pred::NE,true),
            (254,255,255,pred::EQ,false), (1,0,2,pred::NE,false), (1,1,1,pred::EQ,false)] {
            let (a, d, k) = (m.i32(a), m.i32(d), m.i32(k));
            let v = m.select(b, c, a, d);
            for (x,y) in [(v,k),(k,v)] {
                let V::Inst(i) = m.cmp(b, p, x, y) else { unreachable!() };
                assert_eq!(m.simplify(i, &mut false, true, false, false, false), None);
                assert_eq!(m.simplify(i, &mut false, true, true, false, false), ok.then_some(c));
            }
        }
    }

    #[test]
    fn sky_alignment_needs_proven_low_bits_and_matching_mask() {
        let mut m = Module::default();
        let b = m.new_block();
        let ty = m.int(32);
        let x = m.undef(ty);
        for shift in [1, 2, 4, 32] {
            let k = m.i32(shift);
            let base = m.bin(b, Bin::Shl, x, k);
            for offset in [1, 4, 8, 0xffff_fffc] {
                let off = m.i32(offset);
                let addr = m.bin(b, Bin::Add, base, off);
                for mask in [0xffff_fffc, 0xffff_fff8] {
                    let k = m.i32(mask);
                    let V::Inst(i) = m.bin(b, Bin::And, addr, k) else { unreachable!() };
                    let ok = matches!(shift, 2 | 4) && offset % 4 == 0 && mask == 0xffff_fffc;
                    assert_eq!(m.simplify(i, &mut false, false, false, false, false), None);
                    assert_eq!(m.simplify(i, &mut false, false, false, false, true), ok.then_some(addr));
                }
            }
        }
    }

    #[test]
    fn test40_inverse_light_masks_keep_unordered_and_wave_semantics() {
        let _hash = crate::emit::by_hash::enter_hash(0x2fe0_7814_6e70_45ff);
        let mut m = Module::default();
        let b = m.new_block();
        let (no, yes) = (m.bool(false), m.bool(true));
        let ft = m.float();
        let (x, y) = (m.undef(ft), m.f32(0));
        for (p, inv) in [(pred::OLT, pred::UGE), (pred::OGT, pred::ULE)] {
            let test = m.cmp(b, p, x, y);
            let V::Inst(i) = m.select(b, test, no, yes) else { unreachable!() };
            let mut changed = false;
            m.simplify(i, &mut changed, true, true, false, false);
            assert!(!changed);
            m.simplify(i, &mut changed, true, true, true, false);
            assert!(changed && matches!(m.insts[i as usize].op, Op::Cmp(q,a,b) if (q,a,b)==(inv,x,y)));
            for relation in [1, 2, 4, 8] {
                assert_eq!(inv & relation != 0, p & relation == 0);
            }
        }
    }

    #[test]
    fn reciprocal_zero_fold_needs_unsigned_dword_unit_numerator_and_profile() {
        for hash in [
            0xa53a_7977_fe76_2268, 0x2fe0_7814_6e70_45ff,
            0x89a6_2261_7919_c92a, 0xadc5_c689_b055_2cc2,
            0x6539_386a_badf_88c7, 0x64ea_0f34_28db_6a24, 0x26cf_79a8_14c4_a7c8, 0,
        ] {
            let _hash = crate::emit::by_hash::enter_hash(hash);
            let mut m = Module::default();
            let b = m.new_block();
            let ft = m.float();
            let one = m.f32(0x3f80_0000);
            let zero = m.f32(0);
            let it = m.int(32);
            let word = m.undef(it);
            let other = m.undef(ft);
            let den = m.cast(b, Cast::UiToFp, word, ft);
            let signed = m.cast(b, Cast::SiToFp, word, ft);
            let xt = m.int(64);
            let wide = m.undef(xt);
            let large = m.cast(b, Cast::UiToFp, wide, ft);
            for (x, y, test, rhs, enabled, valid) in [
                (one, den, pred::OEQ, zero, true, true),
                (one, den, pred::UNE, zero, true, true),
                (one, den, pred::OEQ, zero, false, false),
                (zero, den, pred::OEQ, zero, true, false),
                (one, signed, pred::OEQ, zero, true, false),
                (one, large, pred::OEQ, zero, true, false),
                (one, other, pred::OEQ, zero, true, false),
                (one, den, pred::OEQ, one, true, false),
                (one, den, pred::OLT, zero, true, false),
            ] {
                let r = m.bin(b, Bin::SDiv, x, y);
                let V::Inst(i) = m.cmp(b, test, r, rhs) else { unreachable!() };
                let got = m.simplify(i, &mut false, true, true, enabled, false);
                assert_eq!(got, (valid && !matches!(hash, 0 | 0x26cf_79a8_14c4_a7c8)).then(|| m.bool(test == pred::UNE)));
            }
        }
    }

    #[test]
    fn light_negation_only_folds_ordered_zero_or_its_inverse() {
        let _hash = crate::emit::by_hash::enter_hash(0x2fe0_7814_6e70_45ff);
        let mut m = Module::default();
        let b = m.new_block();
        let ft = m.float();
        let x = m.undef(ft);
        let nz = m.f32(0x8000_0000);
        let zero = m.f32(0);
        let one = m.f32(0x3f80_0000);
        let neg = m.bin(b, Bin::Sub, nz, x);
        for (pred, rhs, fold) in [(pred::OEQ, zero, true), (pred::UNE, zero, true),
                                  (pred::OEQ, one, false), (pred::OLT, zero, false)] {
            let V::Inst(i) = m.cmp(b, pred, neg, rhs) else { unreachable!() };
            let mut changed = false;
            m.simplify(i, &mut changed, true, true, true, false);
            assert_eq!(changed, fold);
            let want = if fold { x } else { neg };
            assert!(matches!(m.insts[i as usize].op, Op::Cmp(p, a, b) if (p,a,b)==(pred,want,rhs)));
        }
    }

    #[test]
    fn lighting_float_masks_require_exact_constants_and_wave_gate() {
        let _hash = crate::emit::by_hash::enter_hash(0xa53a_7977_fe76_2268);
        let mut m = Module::default();
        let b = m.new_block();
        let i1 = m.int(1);
        let c = m.undef(i1);
        let ft = m.float();
        let z = m.i32(0);
        for (bits, enabled, expected) in [
            (0x7fc0_0000, true, false), (0x8000_0000, true, false),
            (0x3f80_0000, false, false), (0x3f80_0000, true, true),
        ] {
            let one = m.i32(bits);
            let pair = m.select(b, c, one, z);
            let cast = m.cast(b, Cast::Bitcast, pair, ft);
            let V::Inst(i) = cast else { unreachable!() };
            let mut changed = false;
            m.simplify(i, &mut changed, true, true, enabled, false);
            assert_eq!(changed, expected);
            if !expected { continue; }
            let zero = m.f32(0);
            let V::Inst(j) = m.cmp(b, pred::UNE, cast, zero) else { unreachable!() };
            assert_eq!(m.simplify(j, &mut false, true, true, true, false), Some(c));
            let V::Inst(k) = m.cmp(b, pred::OEQ, cast, zero) else { unreachable!() };
            m.simplify(k, &mut false, true, true, true, false);
            let yes = m.bool(true);
            assert!(matches!(m.insts[k as usize].op, Op::Bin(Bin::Xor, a, t) if (a,t)==(c,yes)));
        }
    }

    #[test]
    fn character_and_probe_tests_keep_both_zero_signs_and_require_an_exact_tag_shift() {
        let mut m = Module::default();
        let b = m.new_block();
        let ty = m.int(32);
        let x = m.undef(ty);
        let zero = m.i32(0);
        let mask = m.i32(0x7fff_ffff);
        for p in [pred::EQ, pred::NE] {
            for n in [0, 0x8000_0000, 1, 897988541, 0xff80_0000, 0x7fc0_0001] {
                let k = m.i32(n);
                for (a, c) in [(k, x), (x, k)] {
                    let pair = m.bin(b, Bin::Or, a, c);
                    let mag = m.bin(b, Bin::And, pair, mask);
                    let V::Inst(i) = m.cmp(b, p, mag, zero) else { unreachable!() };
                    assert_eq!(m.simplify(i, &mut false, true, true, false, false), None);
                    let expected = (n & 0x7fff_ffff != 0).then(|| m.bool(p == pred::NE));
                    assert_eq!(m.simplify(i, &mut false, true, true, true, false), expected);
                }
            }
            for shift in [30, 31] {
                let k = m.i32(shift);
                let tag = m.bin(b, Bin::LShr, x, k);
                let V::Inst(i) = m.cmp(b, p, tag, zero) else { unreachable!() };
                let mut changed = false;
                assert_eq!(m.simplify(i, &mut changed, true, true, true, false), None);
                assert_eq!(changed, shift == 31);
                if changed {
                    let sign = if p == pred::NE { pred::SLT } else { pred::SGE };
                    assert!(matches!(m.insts[i as usize].op, Op::Cmp(q, v, z) if (q,v,z) == (sign,x,zero)));
                }
            }
        }
    }

    #[test]
    fn packed_addresses_preserve_truncation_and_wrap() {
        assert_eq!(low_mask(0), 0);
        assert_eq!(low_mask(8), 15);
        assert_eq!(low_mask(2097151), 2097151);
        assert_eq!(low_mask(u32::MAX), u32::MAX);
        for n in 0..32 {
            for x in [0, 1, 7, 127, 0x00ff_ffff, 0x8000_0000, 0x5555_aaaa, u32::MAX] {
                assert_eq!((x << n) >> n, x & shift_pair_mask(Bin::Shl, Bin::LShr, n).unwrap());
                assert_eq!((x >> n) << n, x & shift_pair_mask(Bin::LShr, Bin::Shl, n).unwrap());
                assert_eq!((x << 1).wrapping_add(x << 2), x.wrapping_mul(6));
            }
        }
        assert_eq!(shift_pair_mask(Bin::Shl, Bin::AShr, 8), None);
        assert_eq!(shift_pair_mask(Bin::Shl, Bin::LShr, 32), None);
    }

    #[test]
    fn possible_bits_keep_every_set_bit_and_reject_invalid_shifts() {
        let bound = shifted_bits(Bin::Shl, shifted_bits(Bin::LShr, u32::MAX, 5), 2);
        assert_eq!(bound, 0x1fff_fffc);
        for n in 0..32 {
            for x in [0, 1, 0x8000_0000, 0xaaaa_5555, u32::MAX] {
                let m = shifted_bits(Bin::And, u32::MAX, 0x8fff_ffff);
                assert_eq!(((x & m) >> n) & !shifted_bits(Bin::LShr, m, n), 0);
                assert_eq!(((x & m) << n) & !shifted_bits(Bin::Shl, m, n), 0);
                assert!(((x >> 5) << 2) <= bound);
            }
        }
        assert_eq!(shifted_bits(Bin::LShr, 1, 32), u32::MAX);
        assert_eq!(shifted_bits(Bin::AShr, 1, 31), u32::MAX);
    }

    #[test]
    fn possible_bits_tracks_constants_zext_or_and_select_without_relaxing_unknowns() {
        use super::super::super::lower::TEST_HOST_WAVE32;
        let run_case = |hash: u64, wave32: bool| {
            let _h = super::super::super::by_hash::enter_hash(hash);
            let old = TEST_HOST_WAVE32.replace(Some(wave32));
            let mut m = Module::default();
            let b = m.new_block();
            let i32t = m.int(32);
            let i1t = m.int(1);
            let ptr = m.global("out", i32t, 3);
            let fty = m.func_ty(i32t, vec![i32t, i32t, i32t]);
            let umin_fn = m.function("dx.op.binary.i32", fty, Some(Attr::ReadNone), false);
            let (op40, cap) = (m.i32(40), m.i32(0x7fff_ffc0));
            let (k16, kbig, m16, m8) = (m.i32(16), m.i32(0x8000_0000), m.i32(0xffff), m.i32(0xff));
            // 1) UMin(16, 0x7fffffc0) -> 16; UMin(0x80000000, 0x7fffffc0) stays.
            let c_ok = m.call(b, umin_fn, vec![op40, k16, cap]);
            let c_hi = m.call(b, umin_fn, vec![op40, kbig, cap]);
            // 2) ZExt(i1) & 0xffff -> ZExt(i1).
            let cond = m.undef(i1t);
            let zext = m.cast(b, Cast::ZExt, cond, i32t);
            let zext_and = m.bin(b, Bin::And, zext, m16);
            // 3) Select(cond, x & 0xff, 16) & 0xffff -> Select(...), while unknown stays masked.
            let x = m.load(b, ptr);
            let low = m.bin(b, Bin::And, x, m8);
            let sel_narrow = m.select(b, cond, low, k16);
            let sel_narrow_and = m.bin(b, Bin::And, sel_narrow, m16);
            let sel_wide = m.select(b, cond, x, k16);
            let sel_wide_and = m.bin(b, Bin::And, sel_wide, m16);
            // 4) ((x & 0xff) | 0x100) & 0xffff -> (x & 0xff) | 0x100.
            let k256 = m.i32(0x100);
            let or_narrow = m.bin(b, Bin::Or, low, k256);
            let or_narrow_and = m.bin(b, Bin::And, or_narrow, m16);
            for v in [c_ok, c_hi, zext_and, sel_narrow_and, sel_wide_and, or_narrow_and] {
                m.store(b, ptr, v);
            }
            m.terminate(b, Term::Ret);
            m.optimise(ALL);
            TEST_HOST_WAVE32.set(old);
            let stored: Vec<V> = m.blocks[b]
                .body
                .iter()
                .filter_map(|&i| match m.insts[i as usize].op {
                    Op::Store(_, v) => Some(v),
                    _ => None,
                })
                .collect();
            (m, stored, [k16, c_hi, zext, sel_narrow, sel_wide_and, or_narrow])
        };
        // Profiled wave32 (3b8e): all 4 safe folds fire; high const UMin and wide Select stay.
        let (m32, stored32, exp32) = run_case(0x3b8e_20bf_bc47_af72, true);
        assert_eq!(stored32[0], exp32[0]); // UMin(16, cap) -> 16
        assert_eq!(stored32[1], exp32[1]); // UMin(0x8000_0000, cap) kept
        assert_eq!(stored32[2], exp32[2]); // ZExt(i1) & 0xffff -> ZExt(i1)
        assert_eq!(stored32[3], exp32[3]); // Select(narrow, 16) & 0xffff -> Select
        assert_eq!(stored32[4], exp32[4]); // Select(unknown, 16) & 0xffff kept
        assert_eq!(stored32[5], exp32[5]); // ((x & 0xff) | 0x100) & 0xffff -> Or
        let _ = m32;
        // Wave64 must NOT activate narrow folds.
        let (_, stored64, exp64) = run_case(0x3b8e_20bf_bc47_af72, false);
        assert_ne!(stored64[0], exp64[0]);
        assert_ne!(stored64[2], exp64[2]);
    }

    use std::collections::HashMap;

    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq, Hash)]
    enum RefKey {
        Bin(u8, V, V),
        Cast(u8, Ty, V),
        Cmp(u8, V, V),
        Select(V, V, V),
        Extract(V, u32),
        Call(u32, Vec<V>),
        Gep(Ty, V, Vec<V>),
        Load(V),
    }

    fn ref_key(insts: &[Inst], types: &[TypeDef], i: u32) -> Option<RefKey> {
        let inst = &insts[i as usize];
        Some(match &inst.op {
            Op::Bin(op, a, b) => {
                let commutes = matches!(op, Bin::Add | Bin::Mul | Bin::And | Bin::Or | Bin::Xor)
                    && matches!(types[inst.ty.0 as usize], TypeDef::Int(_));
                let (a, b) = if commutes && b < a { (*b, *a) } else { (*a, *b) };
                RefKey::Bin(*op as u8, a, b)
            }
            Op::Cast(op, v) => RefKey::Cast(*op as u8, inst.ty, *v),
            Op::Cmp(p, a, b) => RefKey::Cmp(*p, *a, *b),
            Op::Select(c, t, f) => RefKey::Select(*c, *t, *f),
            Op::Extract(a, n) => RefKey::Extract(*a, *n),
            Op::Call(f, args) => RefKey::Call(*f, args.clone()),
            Op::Gep(ty, p, idx) => RefKey::Gep(*ty, *p, idx.clone()),
            Op::Load(p) => RefKey::Load(*p),
            _ => return None,
        })
    }

    #[test]
    fn inst_set_backward_shift_matches_hashmap_across_stress_ops() {
        let types = vec![TypeDef::Int(32), TypeDef::Float, TypeDef::Int(1)];
        let (i32t, f32t, i1t) = (Ty(0), Ty(1), Ty(2));

        // Build a diverse pool of instructions covering all 8 keyable Op variants
        // (including commutative int vs non-commutative float Bin, duplicate Calls/Geps)
        // plus unkeyable Phi/Store.
        let mut insts = Vec::new();
        let vals = [V::Const(0), V::Const(1), V::Const(2), V::Const(3), V::Const(4), V::Const(5)];
        for round in 0..3 {
            for &a in &vals {
                for &b in &vals {
                    // Commutative int Add (reversed on round 1 -> must collide!)
                    let (x, y) = if round == 1 { (b, a) } else { (a, b) };
                    insts.push(Inst { ty: i32t, op: Op::Bin(Bin::Add, x, y) });
                    // Non-commutative float Add (reversed -> must NOT collide when a != b!)
                    insts.push(Inst { ty: f32t, op: Op::Bin(Bin::Add, x, y) });
                    // Non-commutative int Sub
                    insts.push(Inst { ty: i32t, op: Op::Bin(Bin::Sub, x, y) });
                }
            }
            for k in 0..16u32 {
                insts.push(Inst { ty: f32t, op: Op::Cast(Cast::Bitcast, vals[(k % 6) as usize]) });
                insts.push(Inst { ty: i1t, op: Op::Cmp(pred::EQ, vals[(k % 6) as usize], vals[((k + 1) % 6) as usize]) });
                insts.push(Inst { ty: i32t, op: Op::Select(vals[0], vals[(k % 6) as usize], vals[((k + 2) % 6) as usize]) });
                insts.push(Inst { ty: i32t, op: Op::Extract(vals[(k % 6) as usize], k % 4) });
                insts.push(Inst { ty: i32t, op: Op::Call(k % 3, vec![vals[0], vals[(k % 6) as usize], vals[((k + 3) % 6) as usize]]) });
                insts.push(Inst { ty: i32t, op: Op::Gep(i32t, V::Global(0), vec![vals[0], vals[(k % 6) as usize]]) });
                insts.push(Inst { ty: i32t, op: Op::Load(vals[(k % 6) as usize]) });
            }
            insts.push(Inst { ty: i32t, op: Op::Phi(vec![(vals[0], 0)]) });
            insts.push(Inst { ty: i32t, op: Op::Store(vals[0], vals[1]) });
        }

        let mut set = InstSet::default();
        let mut ref_map: HashMap<RefKey, V> = HashMap::new();
        let mut active: Vec<(u64, u32, RefKey)> = Vec::new();
        let mut rng = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };

        for step in 0..2_000 {
            let action = next() % 10;
            if action == 0 && !active.is_empty() && step % 37 == 0 {
                set.clear();
                ref_map.clear();
                active.clear();
                assert_eq!(set.len, 0);
            } else if action < 4 && !active.is_empty() {
                // Remove from arbitrary position to exercise backward-shift across wrap boundaries.
                let pos = (next() as usize) % active.len();
                let (hash, idx, key) = active.swap_remove(pos);
                set.remove(hash, idx);
                let removed = ref_map.remove(&key);
                assert_eq!(removed, Some(V::Inst(idx)));
                assert_eq!(set.len, ref_map.len());
            } else {
                let idx = (next() as usize % insts.len()) as u32;
                let rk = ref_key(&insts, &types, idx);
                match (set.get_or_insert(&insts, &types, idx), rk) {
                    (Lookup::Unkeyable, None) => {}
                    (Lookup::Hit(got), Some(key)) => {
                        assert_eq!(ref_map.get(&key).copied(), Some(got));
                    }
                    (Lookup::Inserted(hash), Some(key)) => {
                        assert!(ref_map.insert(key.clone(), V::Inst(idx)).is_none());
                        active.push((hash, idx, key));
                    }
                    other => panic!("InstSet/HashMap divergence at step {step}: {other:?}"),
                }
                assert_eq!(set.len, ref_map.len());
            }
        }
        // Drain everything in reverse (LIFO dominator-tree pattern).
        while let Some((hash, idx, key)) = active.pop() {
            set.remove(hash, idx);
            assert_eq!(ref_map.remove(&key), Some(V::Inst(idx)));
        }
        assert_eq!(set.len, 0);
        assert!(ref_map.is_empty());
    }

    fn build_random_module(seed: u64) -> Module {
        let mut rng = seed ^ 0x517c_c1b7_2722_0a95;
        let mut next = || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };

        let mut m = Module::default();
        let void = m.void();
        let i1t = m.int(1);
        let i8t = m.int(8);
        let i32t = m.int(32);
        let f32t = m.float();
        let bind_ty = m.named_struct("dx.types.ResBind", vec![i32t, i32t, i32t, i8t]);
        let props_ty = m.named_struct("dx.types.ResourceProperties", vec![i32t, i32t]);
        let ptr_i8 = m.ptr(i8t);
        let handle_ty = m.named_struct("dx.types.Handle", vec![ptr_i8]);
        let res_ret = m.named_struct("dx.types.ResRet.i32", vec![i32t, i32t, i32t, i32t, i32t]);

        let main_ty = m.func_ty(void, vec![]);
        m.ptr(main_ty);
        let _main = m.function("main", main_ty, None, true);

        let f_bind_ty = m.func_ty(handle_ty, vec![i32t, bind_ty, i32t, i1t]);
        m.ptr(f_bind_ty);
        let f_bind = m.function("dx.op.createHandleFromBinding", f_bind_ty, Some(Attr::ReadNone), false);

        let f_ann_ty = m.func_ty(handle_ty, vec![i32t, handle_ty, props_ty]);
        m.ptr(f_ann_ty);
        let f_ann = m.function("dx.op.annotateHandle", f_ann_ty, Some(Attr::ReadNone), false);

        let f_load_ty = m.func_ty(res_ret, vec![i32t, handle_ty, i32t, i32t, i8t, i32t]);
        m.ptr(f_load_ty);
        let f_load = m.function("dx.op.rawBufferLoad.i32", f_load_ty, Some(Attr::ReadOnly), false);

        let f_store_ty = m.func_ty(void, vec![i32t, handle_ty, i32t, i32t, i32t, i32t, i32t, i32t, i8t, i32t]);
        m.ptr(f_store_ty);
        let f_store = m.function("dx.op.rawBufferStore.i32", f_store_ty, Some(Attr::NoUnwind), false);

        let f_bin_ty = m.func_ty(i32t, vec![i32t, i32t, i32t]);
        m.ptr(f_bin_ty);
        let f_bin = m.function("dx.op.binary.i32", f_bin_ty, Some(Attr::ReadNone), false);

        let f_wave_ty = m.func_ty(i32t, vec![i32t, i32t]);
        m.ptr(f_wave_ty);
        let f_wave = m.function("dx.op.waveReadLaneFirst.i32", f_wave_ty, Some(Attr::ReadOnly), false);

        // Unused function + unused constant table to exercise DEAD cleanup.
        let f_dead_ty = m.func_ty(i32t, vec![i32t]);
        m.ptr(f_dead_ty);
        let _f_dead = m.function("dx.op.unusedHelper", f_dead_ty, Some(Attr::ReadNone), false);
        let arr_ty = m.array(4, i32t);
        let c0 = m.i32(0);
        let c1 = m.i32(1);
        let c2 = m.i32(2);
        let c3 = m.i32(3);
        let tbl_init = m.aggregate(arr_ty, &[c0, c1, c2, c3]);
        let live_tbl = m.constant_global("live_tbl", tbl_init);
        let _dead_tbl = m.constant_global("dead_tbl", tbl_init);
        let lds = m.global("lds", arr_ty, 3);

        let b_entry = m.new_block();
        let b_then = m.new_block();
        let b_else = m.new_block();
        let b_join = m.new_block();
        let b_loop = m.new_block();
        let b_exit = m.new_block();

        let slot = m.i32(u32::from(SLOT_TABLES));
        let space = m.i32(ROOT_CBV_SPACE);
        let srv_cls = m.i8(0);
        let uav_cls = m.i8(1);
        let bind_srv = m.aggregate(bind_ty, &[slot, slot, space, srv_cls]);
        let bind_uav = m.aggregate(bind_ty, &[c1, c1, space, uav_cls]);
        let c11 = m.i32(11);
        let c16 = m.i32(16);
        let op_bind = m.i32(217);
        let op_ann = m.i32(216);
        let op_load = m.i32(139);
        let op_store = m.i32(140);
        let op_bin = m.i32(40);
        let op_wave = m.i32(118);
        let b_false = m.bool(false);
        let props = m.aggregate(props_ty, &[c11, c0]);
        let h_raw = m.call(b_entry, f_bind, vec![op_bind, bind_srv, slot, b_false]);
        let h_srv = m.call(b_entry, f_ann, vec![op_ann, h_raw, props]);
        let h_uav_raw = m.call(b_entry, f_bind, vec![op_bind, bind_uav, c1, b_false]);
        let h_uav = m.call(b_entry, f_ann, vec![op_ann, h_uav_raw, props]);

        let undef = m.undef(i32t);
        let mask15 = m.i8(15);
        let four = m.i32(4);
        let mut pool: Vec<V> = vec![c0, c1, c2, c3];

        // Entry: fixed loads, ALU, branch facts (And / Cmp).
        for k in 0..8 {
            let off = m.i32(((next() % 4) as u32) * 4);
            let r = m.call(b_entry, f_load, vec![op_load, h_srv, off, undef, mask15, four]);
            let v = m.extract(b_entry, r, (k % 4) as u32);
            pool.push(v);
        }
        let cmp_a = m.cmp(b_entry, pred::IULT, pool[4], pool[5]);
        let cmp_b = m.cmp(b_entry, pred::NE, pool[6], c0);
        let cond = m.bin(b_entry, Bin::And, cmp_a, cmp_b);
        m.terminate(b_entry, Term::CondBr(cond, b_then, b_else));

        // Both branches emit redundant ALU, opposite compares, selects, casts, GEPs, loads, waves.
        let mut branch_out = [c0; 2];
        for (bi, &blk) in [b_then, b_else].iter().enumerate() {
            let mut local = pool.clone();
            for _ in 0..24 {
                let a = local[next() as usize % local.len()];
                let b = local[next() as usize % local.len()];
                let v = match next() % 8 {
                    0 => m.bin(blk, Bin::Add, a, b),
                    1 => m.bin(blk, Bin::Xor, a, b),
                    2 => m.bin(blk, Bin::And, a, b),
                    3 => {
                        let f = m.cast(blk, Cast::Bitcast, a, f32t);
                        m.cast(blk, Cast::Bitcast, f, i32t)
                    }
                    4 => {
                        let c = m.cmp(blk, pred::IUGE, pool[4], pool[5]);
                        m.select(blk, c, a, b)
                    }
                    5 => {
                        let off = m.i32(((next() % 4) as u32) * 4);
                        let r = m.call(blk, f_load, vec![op_load, h_srv, off, undef, mask15, four]);
                        m.extract(blk, r, 0)
                    }
                    6 => m.call(blk, f_bin, vec![op_bin, a, b]),
                    _ => {
                        let p = m.element(blk, live_tbl, c1);
                        m.load(blk, p)
                    }
                };
                local.push(v);
            }
            let last_v = *local.last().unwrap();
            let w1 = m.call(blk, f_wave, vec![op_wave, last_v]);
            let w2 = m.call(blk, f_wave, vec![op_wave, last_v]);
            let sum = m.bin(blk, Bin::Add, w1, w2);
            if bi == 0 && seed.is_multiple_of(2) {
                let p = m.element(blk, lds, c0);
                m.store(blk, p, sum);
            }
            branch_out[bi] = sum;
            m.terminate(blk, Term::Br(b_join));
        }

        // Duplicate phis in join block -> REUSE deduplicates them.
        let p1 = m.phi(b_join, i32t);
        let p2 = m.phi(b_join, i32t);
        m.set_phi(p1, vec![(branch_out[0], b_then), (branch_out[1], b_else)]);
        m.set_phi(p2, vec![(branch_out[1], b_else), (branch_out[0], b_then)]);
        let joined = m.bin(b_join, Bin::Add, p1, p2);
        // Constant branch on some seeds to exercise prune().
        if seed.is_multiple_of(3) {
            let always = m.bool(true);
            m.terminate(b_join, Term::CondBr(always, b_loop, b_exit));
        } else {
            m.terminate(b_join, Term::Br(b_loop));
        }

        // Loop with induction phi + invariant table read.
        let l_phi = m.phi(b_loop, i32t);
        let inv_r = m.call(b_loop, f_load, vec![op_load, h_srv, c0, undef, mask15, four]);
        let inv_v = m.extract(b_loop, inv_r, 0);
        let l_next = m.bin(b_loop, Bin::Add, l_phi, inv_v);
        let l_cmp = m.cmp(b_loop, pred::IULT, l_next, c16);
        m.set_phi(l_phi, vec![(joined, b_join), (l_next, b_loop)]);
        m.terminate(b_loop, Term::CondBr(l_cmp, b_loop, b_exit));

        let exit_phi = m.phi(b_exit, i32t);
        if seed.is_multiple_of(3) {
            m.set_phi(exit_phi, vec![(joined, b_join), (l_next, b_loop)]);
        } else {
            m.set_phi(exit_phi, vec![(l_next, b_loop)]);
        }
        m.call(
            b_exit,
            f_store,
            vec![op_store, h_uav, c0, undef, exit_phi, exit_phi, exit_phi, exit_phi, mask15, four],
        );
        m.terminate(b_exit, Term::Ret);
        m
    }

    #[test]
    fn empty_arm_preserves_incoming_values_and_keeps_distinct_edges() {
        let mut m = Module::default();
        let (entry, left, right, end) = (m.new_block(), m.new_block(), m.new_block(), m.new_block());
        let (one, two, ty) = (m.i32(1), m.i32(2), m.int(32));
        let c = m.cmp(entry, pred::EQ, one, two);
        m.terminate(entry, Term::CondBr(c, left, right));
        m.terminate(left, Term::Br(end));
        m.terminate(right, Term::Br(end));
        let p = m.phi(end, ty);
        m.set_phi(p, vec![(one, left), (two, right)]);
        m.terminate(end, Term::Ret);
        m.bypass_empty_arms();
        let Some(Term::CondBr(cond, t, f)) = m.blocks[entry].term else { panic!() };
        assert_eq!(cond, c);
        assert!(matches!((t, f), (x, y) if (x, y) == (left, end) || (x, y) == (end, right)));
        let V::Inst(i) = p else { panic!() };
        let Op::Phi(args) = &m.insts[i as usize].op else { panic!() };
        assert_eq!(args, &[(one, if t == end { entry } else { t }), (two, if f == end { entry } else { f })]);
        assert_eq!(m.reached().iter().filter(|&&b| b).count(), 3);
    }

    fn strand_nodes(mask: u32, min: u32, step: u32, cap: u32, same_count: bool) -> Module {
        let mut m = Module::default();
        let (entry, pre, h, latch) = (m.new_block(), m.new_block(), m.new_block(), m.new_block());
        let (exit, stop) = (m.new_block(), m.new_block());
        let ty = m.int(32);
        let ptr = m.global("nodes", ty, 3);
        let (zero, one, two) = (m.i32(0), m.i32(1), m.i32(2));
        let (bits, mask, min, step, cap) = (m.i32(0xffff), m.i32(mask), m.i32(min), m.i32(step), m.i32(cap));
        let count = m.bin(entry, Bin::And, bits, mask);
        let skip = m.cmp(entry, pred::IULT, count, min);
        m.terminate(entry, Term::CondBr(skip, exit, pre));
        m.terminate(pre, Term::Br(h));
        let index = m.phi(h, ty);
        let guard = m.phi(h, ty);
        let next = m.bin(h, Bin::Add, index, step);
        let done = m.cmp(h, pred::EQ, next, if same_count { count } else { bits });
        m.store(h, ptr, index);
        m.terminate(h, Term::CondBr(done, exit, latch));
        let tick = m.bin(latch, Bin::Add, guard, one);
        let ok = m.cmp(latch, pred::IULT, tick, cap);
        m.set_phi(index, vec![(two, pre), (next, latch)]);
        m.set_phi(guard, vec![(zero, pre), (tick, latch)]);
        m.terminate(latch, Term::CondBr(ok, h, stop));
        m.terminate(exit, Term::Ret);
        m.terminate(stop, Term::Ret);
        m
    }

    #[test]
    fn strand_limit_requires_both_bounds_and_unit_steps() {
        let mut m = strand_nodes(255, 3, 1, 4096, true);
        assert!(m.fold_strand_limit());
        assert!(m.prune());
        m.drop_dead();
        assert_eq!(m.reached(), vec![true, true, true, true, true, false]);
        assert!(matches!(m.term(2), Some(Term::CondBr(_, 4, 3))));
        assert!(m.blocks[2].body.iter().any(|&i| matches!(m.insts[i as usize].op, Op::Store(..))));
        assert!(!strand_nodes(65535, 3, 1, 4096, true).fold_strand_limit());
        assert!(!strand_nodes(255, 2, 1, 4096, true).fold_strand_limit());
        assert!(!strand_nodes(255, 3, 2, 4096, true).fold_strand_limit());
        assert!(!strand_nodes(255, 3, 1, 128, true).fold_strand_limit());
        assert!(!strand_nodes(255, 3, 1, 4096, false).fold_strand_limit());
    }

    fn pose_countdown(shift: u32, cap: u32, use_result: bool, write: bool) -> Module {
        let mut m = Module::default();
        let (pre, h, latch, exit, stop) =
            (m.new_block(), m.new_block(), m.new_block(), m.new_block(), m.new_block());
        let ty = m.int(32);
        let ptr = m.global("result", ty, 3);
        let (zero, one, two, minus) = (m.i32(0), m.i32(1), m.i32(2), m.i32(u32::MAX));
        let (word, distance, limit) = (m.i32(0xff000000), m.i32(shift), m.i32(cap));
        let start = m.bin(pre, Bin::LShr, word, distance);
        m.terminate(pre, Term::Br(h));
        let left = m.phi(h, ty);
        let guard = m.phi(h, ty);
        let done = m.cmp(h, pred::SLT, left, two);
        m.terminate(h, Term::CondBr(done, exit, latch));
        let dec = m.bin(latch, Bin::Add, left, minus);
        let tick = m.bin(latch, Bin::Add, guard, one);
        if write {
            m.store(latch, ptr, tick);
        }
        let ok = m.cmp(latch, pred::IULT, tick, limit);
        m.set_phi(left, vec![(start, pre), (dec, latch)]);
        m.set_phi(guard, vec![(zero, pre), (tick, latch)]);
        m.terminate(latch, Term::CondBr(ok, h, stop));
        m.store(exit, ptr, if use_result { guard } else { one });
        m.terminate(exit, Term::Ret);
        m.terminate(stop, Term::Ret);
        m
    }

    #[test]
    fn only_skip_bounded_unused_pose_countdown() {
        let mut m = pose_countdown(24, 4096, false, false);
        assert!(m.skip_empty_pose_countdown());
        assert!(m.prune());
        assert_eq!(m.reached(), vec![true, true, false, true, false]);
        assert!(!pose_countdown(16, 4096, false, false).skip_empty_pose_countdown());
        assert!(!pose_countdown(24, 8, false, false).skip_empty_pose_countdown());
        assert!(!pose_countdown(24, 4096, true, false).skip_empty_pose_countdown());
        assert!(!pose_countdown(24, 4096, false, true).skip_empty_pose_countdown());
    }

    // A packed byte walk with an independent guard.
    // Append each index as a decimal digit to check order and the last trip.
    fn influence_loop(step: u32, cap: Option<u32>, start: u32) -> (Module, V) {
        let mut m = Module::default();
        let (pre, h, latch, exit) = (m.new_block(), m.new_block(), m.new_block(), m.new_block());
        let back = if cap.is_some() { latch } else { h };
        let ty = m.int(32);
        let index = m.phi(h, ty);
        let acc = m.phi(h, ty);
        let (zero, initial, inc, four) = (m.i32(0), m.i32(start), m.i32(step), m.i32(4));
        let next = m.bin(h, Bin::Add, index, inc);
        let ten = m.i32(10);
        let prev = m.bin(h, Bin::Mul, acc, ten);
        let sum = m.bin(h, Bin::Add, prev, next);
        let done = m.cmp(h, pred::EQ, next, four);
        m.set_phi(index, vec![(initial, pre), (next, back)]);
        m.set_phi(acc, vec![(zero, pre), (sum, back)]);
        m.terminate(pre, Term::Br(h));
        m.terminate(h, Term::CondBr(done, exit, back));
        if let Some(max) = cap {
            let guard = m.phi(h, ty);
            let (one, bound) = (m.i32(1), m.i32(max));
            let tick = m.bin(latch, Bin::Add, guard, one);
            let more = m.cmp(latch, pred::IULT, tick, bound);
            m.set_phi(guard, vec![(zero, pre), (tick, latch)]);
            m.terminate(latch, Term::CondBr(more, h, exit));
        }
        let ptr = m.global("check", ty, 3);
        let value = m.phi(exit, ty);
        let mut edges = vec![(sum, h)];
        if cap.is_some() { edges.push((zero, latch)); }
        m.set_phi(value, edges);
        m.store(exit, ptr, value);
        m.terminate(exit, Term::Ret);
        (m, ptr)
    }

    #[test]
    fn test40_pruned_predecessors_are_not_reused_by_later_folds() {
        let mut m = Module::default();
        let (entry, left, right, join) = (m.new_block(), m.new_block(), m.new_block(), m.new_block());
        let (a, b) = (m.i32(4), m.i32(7));
        let ty = m.int(32);
        let cond = m.cmp(entry, pred::IULT, a, b);
        m.terminate(entry, Term::CondBr(cond, left, right));
        m.terminate(left, Term::Br(join));
        m.terminate(right, Term::Br(join));
        let phi = m.phi(join, ty);
        m.set_phi(phi, vec![(a, left), (b, right)]);
        let ptr = m.global("check", ty, 3);
        m.store(join, ptr, phi);
        m.terminate(join, Term::Ret);
        m.optimise(MODULE);
        assert_eq!(m.reached(), [true, true, false, true]);
        let Op::Store(p, v) = m.insts[m.blocks[join].body[0] as usize].op else { panic!() };
        assert_eq!((p, v), (ptr, a));
    }

    #[test]
    fn four_influences_keep_order_and_final_values() {
        let (mut m, ptr) = influence_loop(1, Some(4096), 0);
        assert!(m.expand_pose_influences());
        assert!(m.prune());
        for _ in 0..3 {
            m.merge(MODULE, &mut None);
        }
        let Op::Store(p, result) = m.insts[m.blocks[3].body[0] as usize].op else { panic!() };
        assert_eq!(p, ptr);
        assert_eq!(m.int_value(result), Some(1234));
    }

    #[test]
    fn skip_other_loop_counts_guards_and_stores() {
        for (step, cap, start) in [(1, Some(4096), 1), (1, None, 0), (1, Some(2), 0), (2, Some(4096), 0)] {
            assert!(!influence_loop(step, cap, start).0.expand_pose_influences());
        }
        let (mut m, ptr) = influence_loop(1, Some(4096), 0);
        let zero = m.i32(0);
        m.store(1, ptr, zero);
        assert!(!m.expand_pose_influences());
    }

    #[test]
    fn optimise_usage_and_write_are_deterministic_across_random_modules() {
        for seed in 0..50u64 {
            let mut m1 = build_random_module(seed);
            let mut m2 = build_random_module(seed);
            m1.optimise(ALL);
            m2.optimise(ALL);
            assert_eq!(m1.usage(), m2.usage());
            m1.single_latches();
            m2.single_latches();
            let b1 = m1.write();
            let b2 = m2.write();
            assert_eq!(b1, b2, "non-deterministic output on seed {seed}");
            assert!(b1.starts_with(b"BC\xC0\xDE"));
            // Unused helper function & unused constant table must be dropped.
            assert!(!m1.funcs.iter().any(|f| f.name == "dx.op.unusedHelper"));
            assert!(!m1.globals.iter().any(|g| g.name == "dead_tbl"));
        }
    }

    #[test]
    #[ignore = "release microbenchmark"]
    fn benchmark_bitcode_opt_and_write() {
        use std::hint::black_box;
        use std::time::Instant;

        // 1) Print combined digest of 50 seeded modules (for cross-branch bit-exact checks).
        let mut digest = blake3::Hasher::new();
        for seed in 0..50u64 {
            let mut m = build_random_module(seed);
            m.optimise(ALL);
            let u = m.usage();
            m.single_latches();
            let bytes = m.write();
            digest.update(&[
                u8::from(u.wave_ops),
                u8::from(u.int64),
                u8::from(u.typed_uav_loads),
                u8::from(u.heap_views),
                u8::from(u.heap_samplers),
                u8::from(u.atomic64),
            ]);
            digest.update(&(bytes.len() as u64).to_le_bytes());
            digest.update(&bytes);
        }
        println!("50-module blake3={}", digest.finalize().to_hex());

        // 2) Benchmark building + optimising + writing 2,000 complex modules.
        let t0 = Instant::now();
        let mut total_bytes = 0usize;
        for seed in 0..2_000u64 {
            let mut m = build_random_module(seed);
            m.optimise(ALL);
            let _ = black_box(m.usage());
            m.single_latches();
            total_bytes += black_box(m.write()).len();
        }
        let elapsed_mod = t0.elapsed();

        // 3) Benchmark large single-shader lowering + opt + write (200 shaders × 400 loop steps).
        let mut big_digest = blake3::Hasher::new();
        let t1 = Instant::now();
        let mut big_bytes = 0usize;
        for k in 0..200u32 {
            let mut s = crate::emit::shader::Shader::new(false);
            s.threads = Some([64, 1, 1]);
            let b = s.entry;
            let h_srv = s.root_srv_handle(0);
            let h_uav = s.root_uav_handle(1);
            let undef = s.m.undef(s.t.i32);
            let mask = s.m.i8(15);
            let four = s.m.i32(4);
            let mut acc = s.m.i32(k);
            for step in 0..400u32 {
                let off = s.m.i32((step % 32) * 4);
                let r = s.op(b, "rawBufferLoad.i32", Attr::ReadOnly, s.t.res_ret, 139, &[h_srv, off, undef, mask, four]);
                let v0 = s.m.extract(b, r, 0);
                let v1 = s.m.extract(b, r, 1);
                let m0 = s.op(b, "binary.i32", Attr::ReadNone, s.t.i32, 40, &[v0, v1]);
                let m1 = s.op(b, "binary.i32", Attr::ReadNone, s.t.i32, 40, &[v0, v1]);
                let sum = s.m.bin(b, Bin::Add, m0, m1);
                acc = s.m.bin(b, Bin::Xor, acc, sum);
            }
            let out_off = s.m.i32(0);
            s.op(b, "rawBufferStore.i32", Attr::NoUnwind, s.t.void, 140, &[h_uav, out_off, undef, acc, acc, acc, acc, mask, four]);
            s.m.terminate(b, Term::Ret);
            let dxil = black_box(s.finish());
            if k < 4 {
                big_digest.update(&dxil);
            }
            big_bytes += dxil.len();
        }
        let elapsed_big = t1.elapsed();
        println!("large-shader blake3={}", big_digest.finalize().to_hex());

        println!(
            "2000 complex modules (build+opt+usage+write): {:.2}ms ({total_bytes} bytes)",
            elapsed_mod.as_secs_f64() * 1e3
        );
        println!(
            "200 large shaders (Shader::op+opt+write+md5): {:.2}ms ({big_bytes} bytes)",
            elapsed_big.as_secs_f64() * 1e3
        );
    }

    #[test]
    fn phi_set_matches_hashmap_across_types_edge_orders_and_block_resets() {
        let mut set = PhiSet::default();
        let repl: Vec<Option<V>> = vec![None; 64];
        let mut reference: FxHashMap<Vec<(usize, V)>, V> = FxHashMap::default();
        for block in 0..4usize {
            set.clear();
            reference.clear();
            for p in 0..32u32 {
                let ty = (p % 3) as u32;
                let incoming: Vec<(V, usize)> = if p % 4 == 0 {
                    vec![(V::Inst(p % 5), 2), (V::Inst((p + 1) % 5), 1)]
                } else if p % 4 == 1 {
                    vec![(V::Inst((p + 1) % 5), 1), (V::Inst(p % 5), 2)]
                } else if p % 4 == 2 {
                    vec![(V::Const(0), 3), (V::Const(0), 1), (V::Const(0), 2)]
                } else {
                    vec![(V::Inst(p), 4), (V::Inst(p % 7), 1)]
                };
                let here = V::Inst(p);
                let got = set.get_or_insert(ty, &incoming, &repl, here);
                let mut key: Vec<(usize, V)> = incoming.iter().map(|&(v, f)| (f, v)).collect();
                key.sort_unstable();
                key.push((ty as usize, V::Global(u32::MAX)));
                let expected = match reference.get(&key) {
                    Some(&first) => Some(first),
                    None => {
                        reference.insert(key, here);
                        None
                    }
                };
                assert_eq!(got, expected, "block {block} phi {p}");
            }
        }
    }

    #[test]
    #[ignore = "CPU A/B microbenchmark for PhiSet vs FxHashMap<Vec<...>>"]
    fn test40_bench_phi_set() {
        use std::hint::black_box;
        use std::time::Instant;
        let repl: Vec<Option<V>> = vec![None; 256];
        let phis: Vec<(u32, Vec<(V, usize)>)> = (0..64u32)
            .map(|p| {
                let ty = p % 2;
                let inc = if p % 5 == 0 {
                    vec![(V::Inst(p % 16), 3), (V::Inst((p + 3) % 16), 1), (V::Inst((p + 7) % 16), 2)]
                } else {
                    vec![(V::Inst(p % 24), 2), (V::Inst((p + 5) % 24), 1)]
                };
                (ty, inc)
            })
            .collect();
        let mut times = [Vec::new(), Vec::new()];
        for round in 0..13 {
            for mode in [round % 2, 1 - round % 2] {
                let t0 = Instant::now();
                let mut hits = 0usize;
                if mode == 0 {
                    let mut joins: FxHashMap<Vec<(usize, V)>, V> = FxHashMap::default();
                    for _ in 0..2_000 {
                        joins.clear();
                        for (idx, (ty, incoming)) in black_box(&phis).iter().enumerate() {
                            let mut key: Vec<(usize, V)> = Vec::with_capacity(incoming.len() + 1);
                            for &(v, from) in incoming {
                                key.push((from, resolve(&repl, v)));
                            }
                            key.sort_unstable();
                            key.push((*ty as usize, V::Global(u32::MAX)));
                            if joins.get(&key).is_some() {
                                hits += 1;
                            } else {
                                joins.insert(key, V::Inst(idx as u32));
                            }
                        }
                    }
                } else {
                    let mut joins = PhiSet::default();
                    for _ in 0..2_000 {
                        joins.clear();
                        for (idx, (ty, incoming)) in black_box(&phis).iter().enumerate() {
                            if joins.get_or_insert(*ty, incoming, &repl, V::Inst(idx as u32)).is_some() {
                                hits += 1;
                            }
                        }
                    }
                }
                black_box(hits);
                times[mode].push(t0.elapsed().as_micros());
            }
        }
        for v in &mut times { v.sort_unstable(); }
        println!("phi_set 2k*64phis median us: {} -> {}", times[0][6], times[1][6]);
    }

    #[test]
    fn max_min_signed_zero_fold_requires_non_negative_or_identical_wave32() {
        let build = |make_operands: fn(&mut Module, usize, V) -> (V, V), is_max: bool, wave32: bool| {
            let old = crate::emit::lower::TEST_HOST_WAVE32.replace(Some(wave32));
            let mut m = Module::default();
            let b = m.new_block();
            let f32t = m.float();
            let i32t = m.int(32);
            let bin_ty = m.func_ty(f32t, vec![i32t, f32t, f32t]);
            let bin_fn = m.function("dx.op.binary.f32", bin_ty, Some(Attr::ReadNone), false);
            let un_ty = m.func_ty(f32t, vec![i32t, f32t]);
            let un_fn = m.function("dx.op.unary.f32", un_ty, Some(Attr::ReadNone), false);
            let (a, bb) = make_operands(&mut m, b, un_fn);
            let op_code = m.i32(if is_max { 35 } else { 36 });
            let r = m.call(b, bin_fn, vec![op_code, a, bb]);
            let ia = m.cast(b, Cast::Bitcast, a, i32t);
            let ib = m.cast(b, Cast::Bitcast, bb, i32t);
            let orv = m.bin(b, Bin::Or, ia, ib);
            let mask = m.i32(0x7fff_ffff);
            let mag = m.bin(b, Bin::And, orv, mask);
            let zero = m.i32(0);
            let zeros = m.cmp(b, pred::EQ, mag, zero);
            let sign = m.bin(b, if is_max { Bin::And } else { Bin::Or }, ia, ib);
            let signed = m.cast(b, Cast::Bitcast, sign, f32t);
            let V::Inst(sel) = m.select(b, zeros, signed, r) else { unreachable!() };
            let got = m.simplify(sel, &mut false, false, false, false, false);
            crate::emit::lower::TEST_HOST_WAVE32.set(old);
            (got, r)
        };
        let fabs_pair = |m: &mut Module, b: usize, un_fn: V| {
            let ft = m.float();
            let (x, y, c6) = (m.undef(ft), m.undef(ft), m.i32(6));
            (m.call(b, un_fn, vec![c6, x]), m.call(b, un_fn, vec![c6, y]))
        };
        let abs_mask_pair = |m: &mut Module, b: usize, _: V| {
            let (it, ft) = (m.int(32), m.float());
            let (x, y, mask) = (m.undef(it), m.undef(it), m.i32(0x7fff_ffff));
            let ax = m.bin(b, Bin::And, x, mask);
            let ay = m.bin(b, Bin::And, y, mask);
            (m.cast(b, Cast::Bitcast, ax, ft), m.cast(b, Cast::Bitcast, ay, ft))
        };
        let sat_ui_pair = |m: &mut Module, b: usize, un_fn: V| {
            let (it, ft) = (m.int(32), m.float());
            let (x, u, c7) = (m.undef(ft), m.undef(it), m.i32(7));
            (m.call(b, un_fn, vec![c7, x]), m.cast(b, Cast::UiToFp, u, ft))
        };
        // Saturate of a value whose sign bit is 0 (here |x|) cannot give -0.0.
        let sat_abs_ui_pair = |m: &mut Module, b: usize, un_fn: V| {
            let (it, ft) = (m.int(32), m.float());
            let (x, u, c6, c7) = (m.undef(ft), m.undef(it), m.i32(6), m.i32(7));
            let ax = m.call(b, un_fn, vec![c6, x]);
            (m.call(b, un_fn, vec![c7, ax]), m.cast(b, Cast::UiToFp, u, ft))
        };
        // A negative normal constant is never flushed to -0.0 ...
        let neg_normal_pair = |m: &mut Module, b: usize, un_fn: V| {
            let ft = m.float();
            let (x, c6) = (m.undef(ft), m.i32(6));
            (m.call(b, un_fn, vec![c6, x]), m.f32(0x8080_0000))
        };
        // ... but a negative denormal one is, by a host that flushes denormals.
        let neg_denormal_pair = |m: &mut Module, b: usize, un_fn: V| {
            let ft = m.float();
            let (x, c6) = (m.undef(ft), m.i32(6));
            (m.call(b, un_fn, vec![c6, x]), m.f32(0x8000_0001))
        };
        let neg_max_denormal_pair = |m: &mut Module, b: usize, un_fn: V| {
            let ft = m.float();
            let (x, c6) = (m.undef(ft), m.i32(6));
            (m.call(b, un_fn, vec![c6, x]), m.f32(0x807f_ffff))
        };
        let sqrt_pair = |m: &mut Module, b: usize, un_fn: V| {
            let ft = m.float();
            let (u, k1, k2, c24) = (m.undef(ft), m.f32(0x3f80_0000), m.f32(0x4000_0000), m.i32(24));
            let x = m.bin(b, Bin::Add, u, k1);
            let y = m.bin(b, Bin::Add, u, k2);
            (m.call(b, un_fn, vec![c24, x]), m.call(b, un_fn, vec![c24, y]))
        };
        let neg_zero_pair = |m: &mut Module, b: usize, un_fn: V| {
            let ft = m.float();
            let (x, c6) = (m.undef(ft), m.i32(6));
            (m.call(b, un_fn, vec![c6, x]), m.f32(0x8000_0000))
        };
        let unknown_pair = |m: &mut Module, b: usize, _: V| {
            let ft = m.float();
            let (u, k1, k2) = (m.undef(ft), m.f32(0x3f80_0000), m.f32(0x4000_0000));
            (m.bin(b, Bin::Add, u, k1), m.bin(b, Bin::Add, u, k2))
        };
        let same_pair = |m: &mut Module, b: usize, _: V| {
            let ft = m.float();
            let x = m.undef(ft);
            let z = m.f32(0x3f80_0000);
            let v = m.bin(b, Bin::Add, x, z);
            (v, v)
        };
        for is_max in [true, false] {
            for ok_fn in [fabs_pair, abs_mask_pair, sat_abs_ui_pair, neg_normal_pair, same_pair] {
                let (got32, r32) = build(ok_fn, is_max, true);
                assert_eq!(got32, Some(r32));
                let (got64, _) = build(ok_fn, is_max, false);
                assert_eq!(got64, None);
            }
            for bad_fn in [
                sqrt_pair, neg_zero_pair, unknown_pair, sat_ui_pair, neg_denormal_pair,
                neg_max_denormal_pair,
            ] {
                let (got32, _) = build(bad_fn, is_max, true);
                assert_eq!(got32, None);
            }
        }
    }

    #[test]
    fn legacy_mul_folds_only_when_bit_exact_or_zero_sign_blind_wave32() {
        // Part 1: local simplify (exact for all consumers)
        let run_local = |kind: u8, wave32: bool| {
            let old = crate::emit::lower::TEST_HOST_WAVE32.replace(Some(wave32));
            let mut m = Module::default();
            let b = m.new_block();
            let (ft, it) = (m.float(), m.int(32));
            let un_ty = m.func_ty(ft, vec![it, ft]);
            let un_fn = m.function("dx.op.unary.f32", un_ty, Some(Attr::ReadNone), false);
            let (u, v, c6, c7, pz, f1, f2) = (
                m.undef(ft), m.undef(it), m.i32(6), m.i32(7), m.f32(0),
                m.f32(0x3f80_0000), m.f32(0x4000_0000),
            );
            let x = m.bin(b, Bin::Add, u, f1);
            let y = m.bin(b, Bin::Add, u, f2);
            let (sel, mul) = match kind {
                // 0: sat(|x|) * ui(v) -> ok
                0 => {
                    let ax = m.call(b, un_fn, vec![c6, x]);
                    let a = m.call(b, un_fn, vec![c7, ax]);
                    let d = m.cast(b, Cast::UiToFp, v, ft);
                    let mul = m.bin(b, Bin::Mul, a, d);
                    let za = m.cmp(b, pred::OEQ, a, pz);
                    let zb = m.cmp(b, pred::OEQ, d, pz);
                    let z = m.bin(b, Bin::Or, za, zb);
                    (m.select(b, z, pz, mul), mul)
                }
                // 1: +2.0 * fabs(x) -> ok
                1 => {
                    let a = m.f32(0x4000_0000);
                    let d = m.call(b, un_fn, vec![c6, x]);
                    let mul = m.bin(b, Bin::Mul, a, d);
                    let z = m.cmp(b, pred::OEQ, d, pz);
                    (m.select(b, z, pz, mul), mul)
                }
                // 2: sat(x) * unknown y -> MUST NOT fold (y could be Inf/NaN)
                2 => {
                    let a = m.call(b, un_fn, vec![c7, x]);
                    let mul = m.bin(b, Bin::Mul, a, y);
                    let za = m.cmp(b, pred::OEQ, a, pz);
                    let zb = m.cmp(b, pred::OEQ, y, pz);
                    let z = m.bin(b, Bin::Or, za, zb);
                    (m.select(b, z, pz, mul), mul)
                }
                // 3: -2.0 * fabs(x) -> MUST NOT fold locally (-2.0 * +0.0 = -0.0)
                3 => {
                    let a = m.f32(0xc000_0000);
                    let d = m.call(b, un_fn, vec![c6, x]);
                    let mul = m.bin(b, Bin::Mul, a, d);
                    let z = m.cmp(b, pred::OEQ, d, pz);
                    (m.select(b, z, pz, mul), mul)
                }
                // 5: sat(x) * ui(v) -> MUST NOT fold (which zero Saturate(-0.0) gives is
                // the host's; -0.0 * ui would then be -0.0 against the legacy +0.0)
                5 => {
                    let a = m.call(b, un_fn, vec![c7, x]);
                    let d = m.cast(b, Cast::UiToFp, v, ft);
                    let mul = m.bin(b, Bin::Mul, a, d);
                    let za = m.cmp(b, pred::OEQ, a, pz);
                    let zb = m.cmp(b, pred::OEQ, d, pz);
                    let z = m.bin(b, Bin::Or, za, zb);
                    (m.select(b, z, pz, mul), mul)
                }
                // 4: +Inf * fabs(x) -> MUST NOT fold (+Inf * +0.0 = NaN vs +0.0)
                _ => {
                    let a = m.f32(0x7f80_0000);
                    let d = m.call(b, un_fn, vec![c6, x]);
                    let mul = m.bin(b, Bin::Mul, a, d);
                    let z = m.cmp(b, pred::OEQ, d, pz);
                    (m.select(b, z, pz, mul), mul)
                }
            };
            let V::Inst(si) = sel else { unreachable!() };
            let got = m.simplify(si, &mut false, false, false, false, false);
            crate::emit::lower::TEST_HOST_WAVE32.set(old);
            (got, mul)
        };
        for ok_kind in [0, 1] {
            let (g32, mul) = run_local(ok_kind, true);
            assert_eq!(g32, Some(mul), "kind {ok_kind} wave32");
            assert_eq!(run_local(ok_kind, false).0, None, "kind {ok_kind} wave64");
        }
        for bad_kind in [2, 3, 4, 5] {
            assert_eq!(run_local(bad_kind, true).0, None, "bad kind {bad_kind}");
        }

        // Part 2: post-merge zero-sign-blind pass (-2.0 * x)
        let run_blind = |consumer: u8, wave32: bool| {
            let old = crate::emit::lower::TEST_HOST_WAVE32.replace(Some(wave32));
            let mut m = Module::default();
            let b = m.new_block();
            let (ft, it) = (m.float(), m.int(32));
            let un_ty = m.func_ty(ft, vec![it, ft]);
            let un_fn = m.function("dx.op.unary.f32", un_ty, Some(Attr::ReadNone), false);
            let fma_ty = m.func_ty(ft, vec![it, ft, ft, ft]);
            let fma_fn = m.function("dx.op.tertiary.f32", fma_ty, Some(Attr::ReadNone), false);
            let (u, pz, neg2, one, nz) = (
                m.undef(ft), m.f32(0), m.f32(0xc000_0000), m.f32(0x3f80_0000), m.f32(0x8000_0000),
            );
            // the least and the greatest negative denormal, and the least negative normal
            let (dmin, dmax, nmin) = (m.f32(0x8000_0001), m.f32(0x807f_ffff), m.f32(0x8080_0000));
            let c6 = m.i32(6);
            let x = m.bin(b, Bin::Add, u, one);
            let mul = m.bin(b, Bin::Mul, neg2, x);
            let z = m.cmp(b, pred::OEQ, x, pz);
            let sel = m.select(b, z, pz, mul);
            let (c7, c46) = (m.i32(7), m.i32(46));
            match consumer {
                // sign-of-zero blind
                0 => { let _ = m.cmp(b, pred::OGT, sel, pz); }
                1 => { let _ = m.cast(b, Cast::FpToSi, sel, it); }
                2 => { let _ = m.call(b, un_fn, vec![c6, sel]); }
                3 => { let _ = m.bin(b, Bin::Add, sel, one); }
                4 => { let _ = m.call(b, fma_fn, vec![c46, sel, x, one]); }
                5 => { let _ = m.bin(b, Bin::Add, sel, nmin); }
                6 => { let _ = m.bin(b, Bin::Sub, nmin, sel); }
                7 => { let _ = m.call(b, fma_fn, vec![c46, sel, x, nmin]); }
                // not blind
                8 => { let _ = m.cast(b, Cast::Bitcast, sel, it); }
                9 => { let _ = m.bin(b, Bin::Add, sel, nz); }
                10 => { let _ = m.call(b, fma_fn, vec![c46, x, x, sel]); }
                // Saturate(+0.0) and Saturate(-0.0) may differ
                11 => { let _ = m.call(b, un_fn, vec![c7, sel]); }
                // a denormal addend is a signed zero to a host that flushes it
                12 => { let _ = m.bin(b, Bin::Add, sel, dmin); }
                13 => { let _ = m.bin(b, Bin::Add, sel, dmax); }
                14 => { let _ = m.bin(b, Bin::Sub, dmin, sel); }
                _ => { let _ = m.call(b, fma_fn, vec![c46, sel, x, dmin]); }
            }
            m.terminate(b, Term::Ret);
            let changed = if wave32 { m.fold_zero_sign_blind_legacy_mul() } else { false };
            crate::emit::lower::TEST_HOST_WAVE32.set(old);
            changed
        };
        for ok_c in 0..=7 {
            assert!(run_blind(ok_c, true), "blind consumer {ok_c}");
        }
        for bad_c in 8..=15 {
            assert!(!run_blind(bad_c, true), "non-blind consumer {bad_c}");
        }
    }
}
