//! Samples the title's submitting thread when no submission arrives for over
//! 100 ms (`LARP_CARD_TIMES` only; zero cost otherwise).
//!
//! When the card sees "a submission not yet sent" gaps of 100-400 ms, the GPU
//! is waiting on the title's graphics submitting thread to call
//! `ExecuteCommandLists`. This module watches the time since the last graphics
//! submission from a dedicated thread (`larp-submit-gap`, spawned lazily only
//! when `LARP_CARD_TIMES` is active and after the first submission) and, while
//! a gap exceeds [`GAP_THRESHOLD_MS`], samples that thread every
//! [`SAMPLE_INTERVAL`] (capped at [`MAX_SAMPLES_PER_GAP`] samples per gap).
//!
//! Stack walking strategy (why not `RtlCaptureStackBackTrace` or live
//! `RtlVirtualUnwind`):
//! - `RtlCaptureStackBackTrace` only walks the calling thread, never another
//!   thread.
//! - Calling `RtlLookupFunctionEntry` / `RtlVirtualUnwind` while the target
//!   thread is suspended can deadlock on Windows' loader / dynamic function
//!   table locks if the target thread holds them; calling them after resume
//!   against the live stack can fault as the thread mutates or uncommits pages.
//! - Instead, as in `larp-loader`'s `stacks.rs` + `crash::unwind_copy`, while
//!   the target thread is suspended we execute ONLY raw kernel syscalls with
//!   zero heap allocations and zero user-mode locks: `SuspendThread`,
//!   `GetThreadContext`, `VirtualQuery` (for the committed stack span from
//!   `Rsp`), `ReadProcessMemory` into a pre-allocated buffer, and
//!   `ResumeThread`. All unwinding (`RtlLookupFunctionEntry` +
//!   `RtlVirtualUnwind` over the private copy, bounded to [`MAX_FRAMES`] with
//!   strict bounds and forward-progress checks), module lookup
//!   (`GetModuleHandleExW`), and stats locking happen strictly after
//!   `ResumeThread`.
//! - The title image (`larp-image-*.dll`) is mapped by `larp-loader` via
//!   `LoadLibraryExW` as a real PE32+ DLL, so its `.pdata`/`.xdata` unwind
//!   tables are registered with Windows and visible to `RtlLookupFunctionEntry`.

use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, Once, OnceLock};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HMODULE};
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT, CONTEXT_FULL_AMD64, GetThreadContext, ReadProcessMemory, RtlLookupFunctionEntry,
    RtlVirtualUnwind, UNW_FLAG_NHANDLER,
};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleFileNameW, GetModuleHandleExW,
};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_GUARD, VirtualQuery,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThreadId, OpenThread, ResumeThread, SuspendThread,
    THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION, THREAD_SUSPEND_RESUME,
};

/// Gap without a graphics submission before sampling starts.
const GAP_THRESHOLD_MS: u64 = 100;
const GAP_THRESHOLD_NS: u64 = GAP_THRESHOLD_MS * 1_000_000;

/// Cadence while sampling an active gap (5-10 ms target).
const SAMPLE_INTERVAL: Duration = Duration::from_millis(8);
/// Cadence while waiting for a gap to develop.
const WATCH_POLL: Duration = Duration::from_millis(10);
/// Maximum samples taken during a single gap (prevents interfering with long
/// pauses or loading screens).
const MAX_SAMPLES_PER_GAP: u32 = 50;

/// Pre-allocated stack snapshot geometry (zero heap allocations during suspend).
const HEAD_SLACK: usize = 4 << 10;
const COPY_BYTES: usize = 64 << 10;
const TAIL_SLACK: usize = 16 << 10;
/// RIP plus up to 11 return addresses (enough to unwind through ntdll /
/// kernelbase / our layer into the title image).
const MAX_FRAMES: usize = 12;
/// Maximum entries shown per list in the per-window log line.
const TOP_PLACES: usize = 8;
/// A gap this long has every other thread of the process sampled once
/// ([`census`]): at 250 ms most >100 ms submit-gap stalls (100-249 ms) were
/// missed or sampled after resuming, so start at [`GAP_THRESHOLD_MS`] with a
/// per-window cap ([`CENSUS_LIMIT`]) and deferred module resolution.
const CENSUS_AT_MS: u64 = GAP_THRESHOLD_MS;
/// Maximum full-process censuses logged per reporting window.
const CENSUS_LIMIT: u64 = 4;
/// Censuses attempted in the current reporting window.
static CENSUS_ATTEMPTS: AtomicU64 = AtomicU64::new(0);
/// Threads sampled in one census at most.
const CENSUS_MAX_THREADS: usize = 512;
/// Title frames kept of the submitting thread's chain in a census.
const CHAIN_FRAMES: usize = 5;

/// The title build whose render-submit semaphore a census reads (Test 46):
/// its submitting thread waits at `+0x2481f6e` for one unit of the counting
/// semaphore at `+0x1b38` of the render context (the unit count in the high
/// 32 bits, as `+0x6180` takes them), which the same function gives back at
/// its end (`+0x248253d`). The context is the global `+0x78aef40`, stored
/// where the semaphore is registered (`+0x23a5515`, `mov [rip+x], rsi`).
/// Every offset is checked against the image's bytes before a read
/// ([`RenderSemaphore::find`]); another build reads nothing.
mod render_sem {
    /// The cached image of the build (`larp-loader`'s `larp-image-<hash>`).
    pub(super) const IMAGE: &str = "larp-image-b99f876b74d4a77f.dll";
    /// `mov [rip+x], rsi` storing the render context.
    pub(super) const STORE: usize = 0x23a_5515;
    pub(super) const CONTEXT_GLOBAL: usize = 0x78a_ef40;
    /// The submit function, from its start to its end (`.pdata`).
    pub(super) const SUBMIT_FN: (usize, usize) = (0x248_1e90, 0x248_2653);
    /// The return from its wait for a unit (`call +0x6180`): a thread there
    /// waits for one and holds none.
    pub(super) const ACQUIRE_RETURN: usize = 0x248_1f73;
    /// `lea r12, [rcx+0x1b38]` in it.
    pub(super) const SUBMIT_LEA: usize = 0x248_1ebe;
    pub(super) const LEA_BYTES: [u8; 7] = [0x4c, 0x8d, 0xa1, 0x38, 0x1b, 0x00, 0x00];
    pub(super) const SEMAPHORE: usize = 0x1b38;
}

/// The global a `mov [rip+disp32], rsi` at `at` (its seven `bytes`) stores
/// to, as an offset in the same image.
fn rip_store_target(bytes: &[u8], at: usize) -> Option<usize> {
    let [0x48, 0x89, 0x35, d0, d1, d2, d3] = *bytes else {
        return None;
    };
    let disp = i32::from_le_bytes([d0, d1, d2, d3]) as isize;
    at.checked_add(7)?.checked_add_signed(disp)
}

/// The words of the render-submit semaphore (five: its count word, then
/// what the title keeps beside it), as a census line says them.
fn format_semaphore(words: &[u64; 5]) -> String {
    let w = words[0];
    format!(
        "units {} wait slot {} middle {:#x} raw [{}]",
        (w >> 32) as u32 as i32,
        w & 0x7f,
        (w >> 7) & 0x00ff_ffff,
        words.iter().map(|w| format!("{w:#x}")).collect::<Vec<_>>().join(" ")
    )
}

/// Reads `len` bytes of this process at `at` through the kernel (never
/// faults); false if any could not be read.
fn read_own(at: usize, out: &mut [u8]) -> bool {
    let mut read = 0usize;
    // SAFETY: reads our own process into `out`; a range not readable fails.
    let ok = unsafe {
        ReadProcessMemory(GetCurrentProcess(), at as *const c_void, out.as_mut_ptr().cast(), out.len(), &mut read)
    };
    ok != 0 && read == out.len()
}

/// The render-submit semaphore of [`render_sem`]'s build, found once.
struct RenderSemaphore {
    base: usize,
}

impl RenderSemaphore {
    fn find() -> Option<&'static RenderSemaphore> {
        static FOUND: OnceLock<Option<RenderSemaphore>> = OnceLock::new();
        FOUND
            .get_or_init(|| {
                use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
                let name: Vec<u16> = render_sem::IMAGE.encode_utf16().chain([0]).collect();
                // SAFETY: a name, NUL-terminated; no reference taken.
                let base = unsafe { GetModuleHandleW(name.as_ptr()) } as usize;
                if base == 0 {
                    return None;
                }
                let mut store = [0u8; 7];
                let mut lea = [0u8; 7];
                let known = read_own(base + render_sem::STORE, &mut store)
                    && rip_store_target(&store, render_sem::STORE) == Some(render_sem::CONTEXT_GLOBAL)
                    && read_own(base + render_sem::SUBMIT_LEA, &mut lea)
                    && lea == render_sem::LEA_BYTES;
                tracing::info!(known, "submit-gap census: the title's render-submit semaphore (+0x1b38 of +0x78aef40)");
                known.then_some(RenderSemaphore { base })
            })
            .as_ref()
    }

    /// Its five words now; else why they were not read, as a census line says it (Test 47 read
    /// none in 44 censuses, and its line did not say why).
    fn words(&self) -> Result<[u64; 5], String> {
        let mut context = [0u8; 8];
        if !read_own(self.base + render_sem::CONTEXT_GLOBAL, &mut context) {
            return Err("the context's global unreadable".into());
        }
        let context = u64::from_le_bytes(context) as usize;
        if context == 0 {
            return Err("no render context: its global holds 0".into());
        }
        let mut raw = [0u8; 40];
        let at = context.checked_add(render_sem::SEMAPHORE).ok_or_else(|| format!("context {context:#x} out of range"))?;
        if !read_own(at, &mut raw) {
            return Err(format!("context {context:#x} unreadable at +{:#x}", render_sem::SEMAPHORE));
        }
        Ok(std::array::from_fn(|i| u64::from_le_bytes(raw[i * 8..i * 8 + 8].try_into().unwrap())))
    }

    /// Whether a stack of code addresses `pcs` holds a unit: one of its
    /// frames is in the submit function, and that thread is not waiting for
    /// its unit there ([`holds_unit`]).
    fn holds(&self, pcs: &[usize]) -> bool {
        holds_unit(pcs.iter().map(|&pc| pc.wrapping_sub(self.base)))
    }
}

/// Whether a stack of title offsets holds a unit of the render-submit
/// semaphore: a frame in the submit function past the wait for it.
fn holds_unit(offsets: impl Iterator<Item = usize>) -> bool {
    let (start, end) = render_sem::SUBMIT_FN;
    let mut inside = false;
    for at in offsets {
        if at == render_sem::ACQUIRE_RETURN {
            return false;
        }
        inside |= (start..end).contains(&at);
    }
    inside
}

/// A census's threads as one line (`LARP_CARD_TIMES`): each standing with
/// its title chain, grouped, the most first; `holding` marks those with a
/// frame in the submit function (they hold a unit of its semaphore).
fn format_census_detail(gap_ms: u64, semaphore: Option<String>, threads: &[(Standing, Vec<FrameLoc>, bool)]) -> String {
    let mut groups: HashMap<(String, bool), u64> = HashMap::new();
    for (standing, chain, holding) in threads {
        let chain: Vec<String> = chain.iter().map(FrameLoc::format_short).collect();
        let key = format!(
            "{} {}: {}",
            if standing.running { "running" } else { "waiting" },
            standing.format(),
            if chain.is_empty() { "-".into() } else { chain.join(" <- ") }
        );
        *groups.entry((key, *holding)).or_insert(0) += 1;
    }
    let mut groups: Vec<((String, bool), u64)> = groups.into_iter().collect();
    groups.sort_by(|a, b| b.0.1.cmp(&a.0.1).then(b.1.cmp(&a.1)).then_with(|| a.0.0.cmp(&b.0.0)));
    let holding = threads.iter().filter(|t| t.2).count();
    format!(
        "submit-gap census threads (LARP_CARD_TIMES) at a gap of {gap_ms} ms: render-submit semaphore {}; \
         {holding} other threads in the submit function (holding a unit); {}",
        semaphore.unwrap_or_else(|| "not read".into()),
        groups
            .iter()
            .map(|((key, holding), n)| format!("{}{key} ({n})", if *holding { "[holds] " } else { "" }))
            .collect::<Vec<_>>()
            .join("; ")
    )
}

/// OS thread ID of the title's submitting thread (0: none seen yet).
static SUBMIT_TID: AtomicU32 = AtomicU32::new(0);
/// Timestamp (`now_ns`, >= 1) of the most recent submission activity (0: none).
static LAST_SUBMIT_NS: AtomicU64 = AtomicU64::new(0);
/// Monotonic sequence bumped on each new submission (resets per-gap cap).
static SUBMIT_SEQ: AtomicU64 = AtomicU64::new(0);
/// Ensures at most one watcher thread is ever spawned (only with CARD_TIMES).
static WATCHER: Once = Once::new();
/// Aggregated samples for the current reporting window.
/// Lock discipline: the watcher thread NEVER acquires this while any thread is
/// suspended (only after `ResumeThread`), so no deadlock with the submitting
/// thread is possible.
static STATS: Mutex<Option<WindowStats>> = Mutex::new(None);
/// Aggregated censuses for the current reporting window (same discipline).
static CENSUS: Mutex<Option<CensusStats>> = Mutex::new(None);

/// Monotonic nanoseconds since the first timestamp read here (>= 1).
fn now_ns() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    (START.get_or_init(Instant::now).elapsed().as_nanos() as u64).max(1)
}

/// Guard returned by [`on_execute`]; refreshes `LAST_SUBMIT_NS` on exit when
/// `LARP_CARD_TIMES` is active.
pub(crate) struct SubmitGuard(bool, u64);

/// Marks the start of a title `ExecuteCommandLists` call.
///
/// Without `LARP_CARD_TIMES`, this does a single cached boolean check and
/// returns immediately (no atomics, no thread spawn, zero overhead).
#[inline]
pub(crate) fn on_execute(graphics: bool) -> SubmitGuard {
    if !crate::cardzones::times() {
        return SubmitGuard(false, 0);
    }
    let start = record_submit(graphics);
    SubmitGuard(start != 0, start)
}

impl Drop for SubmitGuard {
    fn drop(&mut self) {
        if !self.0 {
            return;
        }
        let now = now_ns();
        let prev = LAST_SUBMIT_NS.swap(now, Ordering::Relaxed);
        // If `ExecuteCommandLists` itself stalled past the threshold, start a
        // fresh gap sequence so any subsequent wait between submissions gets
        // its own sample budget.
        if prev != 0 && now.saturating_sub(prev) >= GAP_THRESHOLD_NS {
            SUBMIT_SEQ.fetch_add(1, Ordering::Relaxed);
        }
        // Wall span only. A gap between calls has no matching long guard.
        let span_us = now.saturating_sub(self.1) / 1_000;
        if span_us >= 100_000 {
            let end_us = crate::host::now_us();
            let begin_us = end_us.saturating_sub(span_us);
            tracing::info!(frame = crate::frame::current(), thread = crate::host::thread_id(),
                begin_us, end_us, span_us, "long tracked execute span");
        }
    }
}

// now_ns() reserves zero for an untracked call.
fn record_submit(graphics: bool) -> u64 {
    // SAFETY: plain OS query.
    let tid = unsafe { GetCurrentThreadId() };
    let tracked = if graphics {
        SUBMIT_TID.store(tid, Ordering::Relaxed);
        true
    } else {
        match SUBMIT_TID.compare_exchange(0, tid, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => true,
            Err(existing) => existing == tid,
        }
    };
    if !tracked {
        return 0;
    }
    let start = now_ns();
    LAST_SUBMIT_NS.store(start, Ordering::Relaxed);
    SUBMIT_SEQ.fetch_add(1, Ordering::Relaxed);
    WATCHER.call_once(spawn_watcher);
    start
}

fn spawn_watcher() {
    let _ = std::thread::Builder::new()
        .name("larp-submit-gap".into())
        .spawn(watcher_loop);
}

/// Coarse owner bucket for a sampled instruction pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ModuleKind {
    Title,
    Ntdll,
    Driver,
    Ours,
    Other,
}

/// Resolved code address (module + RVA, or raw address when outside any module).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FrameLoc {
    kind: ModuleKind,
    /// Basename of the module (empty for `Title` or unknown).
    module: String,
    /// Offset from module base (or raw address when `module` is empty and `kind != Title`).
    offset: usize,
}

impl FrameLoc {
    fn format_place(&self) -> String {
        match self.kind {
            ModuleKind::Title => format!("+{:#x} en la imagen del título", self.offset),
            _ if !self.module.is_empty() => format!("{}+{:#x}", self.module, self.offset),
            _ => format!("{:#x}", self.offset),
        }
    }

    fn format_short(&self) -> String {
        match self.kind {
            ModuleKind::Title => format!("+{:#x}", self.offset),
            _ if !self.module.is_empty() => format!("{}+{:#x}", self.module, self.offset),
            _ => format!("{:#x}", self.offset),
        }
    }
}

/// A compact caller key when RIP itself landed outside the title image
/// (e.g., `ntdll.dll` wait called from `+0xA <- +0xB` in the title).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CallerKey {
    first: FrameLoc,
    second: Option<FrameLoc>,
}

impl CallerKey {
    fn format(&self) -> String {
        match &self.second {
            Some(next) => format!("{} <- {}", self.first.format_place(), next.format_short()),
            None => self.first.format_place(),
        }
    }
}

/// Aggregated statistics for one `LARP_CARD_TIMES` reporting window.
#[derive(Default)]
struct WindowStats {
    gaps: u64,
    samples: u64,
    longest_gap_ms: u64,
    title: u64,
    ntdll: u64,
    driver: u64,
    ours: u64,
    other: u64,
    rips: HashMap<FrameLoc, u64>,
    callers: HashMap<CallerKey, u64>,
}

impl WindowStats {
    fn record_sample(&mut self, first_in_gap: bool, gap_ms: u64, frames: &[FrameLoc]) {
        let Some(rip) = frames.first() else {
            return;
        };
        if first_in_gap {
            self.gaps += 1;
        }
        self.samples += 1;
        self.longest_gap_ms = self.longest_gap_ms.max(gap_ms);
        match rip.kind {
            ModuleKind::Title => self.title += 1,
            ModuleKind::Ntdll => self.ntdll += 1,
            ModuleKind::Driver => self.driver += 1,
            ModuleKind::Ours => self.ours += 1,
            ModuleKind::Other => self.other += 1,
        }
        *self.rips.entry(rip.clone()).or_insert(0) += 1;
        if rip.kind != ModuleKind::Title
            && let Some(caller) = pick_caller(&frames[1..])
        {
            *self.callers.entry(caller).or_insert(0) += 1;
        }
    }
}

/// Picks the most informative caller chain from unwound return addresses when
/// RIP landed outside the title image (e.g. inside `ntdll` or the driver):
/// prefers the first title-image frame (plus its next title caller if any),
/// falling back to the first `Ours` or `Driver` caller.
fn pick_caller(returns: &[FrameLoc]) -> Option<CallerKey> {
    if let Some(pos) = returns.iter().position(|f| f.kind == ModuleKind::Title) {
        let first = returns[pos].clone();
        let second = returns[pos + 1..]
            .iter()
            .find(|f| f.kind == ModuleKind::Title)
            .cloned();
        return Some(CallerKey { first, second });
    }
    returns
        .iter()
        .find(|f| matches!(f.kind, ModuleKind::Ours | ModuleKind::Driver))
        .map(|f| CallerKey {
            first: f.clone(),
            second: None,
        })
}

/// Where a title thread stood in a census: running (its RIP in the title's,
/// our or the driver's code) or waiting (in `ntdll` or elsewhere), at the
/// first frame of the title, ours or the driver, with the title's frame that
/// called into it when that first frame is ours or the driver's.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Standing {
    running: bool,
    at: FrameLoc,
    from: Option<FrameLoc>,
}

impl Standing {
    fn format(&self) -> String {
        match &self.from {
            Some(from) => format!("{} <- {}", self.at.format_place(), from.format_short()),
            None => self.at.format_place(),
        }
    }
}

/// A thread's standing, if a frame of the title is on its stack (the title's
/// threads; the layer's own run no title code and hold none of its locks).
fn standing(frames: &[FrameLoc]) -> Option<Standing> {
    let rip = frames.first()?;
    frames.iter().find(|f| f.kind == ModuleKind::Title)?;
    let code = |f: &FrameLoc| {
        matches!(
            f.kind,
            ModuleKind::Title | ModuleKind::Ours | ModuleKind::Driver
        )
    };
    let pos = frames.iter().position(code)?;
    let at = frames[pos].clone();
    let from = if at.kind == ModuleKind::Title {
        None
    } else {
        frames[pos + 1..]
            .iter()
            .find(|f| f.kind == ModuleKind::Title)
            .cloned()
    };
    Some(Standing {
        running: code(rip),
        at,
        from,
    })
}

/// The title frames of a stack, innermost first, at most [`CHAIN_FRAMES`].
fn title_chain(frames: &[FrameLoc]) -> Vec<FrameLoc> {
    frames
        .iter()
        .filter(|f| f.kind == ModuleKind::Title)
        .take(CHAIN_FRAMES)
        .cloned()
        .collect()
}

/// Censuses of one reporting window.
#[derive(Default)]
struct CensusStats {
    censuses: u64,
    threads: u64,
    standings: HashMap<Standing, u64>,
    chains: HashMap<Vec<FrameLoc>, u64>,
}

impl CensusStats {
    fn record(&mut self, submitting: &[FrameLoc], others: &[Vec<FrameLoc>]) {
        self.censuses += 1;
        let chain = title_chain(submitting);
        if !chain.is_empty() {
            *self.chains.entry(chain).or_insert(0) += 1;
        }
        for frames in others {
            if let Some(st) = standing(frames) {
                self.threads += 1;
                *self.standings.entry(st).or_insert(0) += 1;
            }
        }
    }
}

/// The census line; `None` when no gap was long enough.
fn format_census(frames: f64, stats: &CensusStats) -> Option<String> {
    if stats.censuses == 0 {
        return None;
    }
    let top = |pick: &dyn Fn(&Standing) -> bool| -> String {
        let mut v: Vec<(String, u64)> = stats
            .standings
            .iter()
            .filter(|(st, _)| pick(st))
            .map(|(st, &n)| (st.format(), n))
            .collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let v: Vec<String> = v
            .into_iter()
            .take(TOP_PLACES)
            .map(|(p, n)| format!("{p} ({n})"))
            .collect();
        if v.is_empty() {
            "none".into()
        } else {
            v.join(", ")
        }
    };
    let mut chains: Vec<(String, u64)> = stats
        .chains
        .iter()
        .map(|(c, &n)| {
            (
                c.iter()
                    .map(FrameLoc::format_short)
                    .collect::<Vec<_>>()
                    .join(" <- "),
                n,
            )
        })
        .collect();
    chains.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let chains: Vec<String> = chains
        .into_iter()
        .take(4)
        .map(|(c, n)| format!("{c} ({n})"))
        .collect();
    Some(format!(
        "submit-gap census (LARP_CARD_TIMES), every title thread sampled once a gap passed {CENSUS_AT_MS} ms, \
         over {frames:.0} frames: {} censuses, {} title threads; the submitting thread's title frames: {}; \
         running: {}; waiting in the layer or the driver: {}; waiting in the title: {}",
        stats.censuses,
        stats.threads,
        if chains.is_empty() {
            "none".into()
        } else {
            chains.join(", ")
        },
        top(&|st| st.running),
        top(&|st| !st.running && st.at.kind != ModuleKind::Title),
        top(&|st| !st.running && st.at.kind == ModuleKind::Title),
    ))
}

/// Whether a census is due: once per gap ([`SUBMIT_SEQ`] value), past
/// [`CENSUS_AT_MS`].
fn census_due(done_seq: u64, seq: u64, gap_ns: u64) -> bool {
    done_seq != seq && gap_ns >= CENSUS_AT_MS * 1_000_000
}

/// Whether a census is both due and within the per-window cap.
fn census_allowed(done_seq: u64, seq: u64, gap_ns: u64, attempts: u64) -> bool {
    census_due(done_seq, seq, gap_ns) && attempts < CENSUS_LIMIT
}

/// The ids of this process's threads but `skip`, at most
/// [`CENSUS_MAX_THREADS`].
fn other_threads(skip: &[u32]) -> Vec<u32> {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    let mut ids = Vec::new();
    // SAFETY: a snapshot of every thread, walked with a sized entry; no thread
    // is suspended meanwhile.
    unsafe {
        let process = GetCurrentProcessId();
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return ids;
        }
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..std::mem::zeroed()
        };
        let mut more = Thread32First(snapshot, &mut entry) != 0;
        while more && ids.len() < CENSUS_MAX_THREADS {
            if entry.th32OwnerProcessID == process && !skip.contains(&entry.th32ThreadID) {
                ids.push(entry.th32ThreadID);
            }
            more = Thread32Next(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    ids
}

/// Samples the submitting thread (`submitting`, open) and every other thread
/// but the watcher, one at a time: each is suspended only while its context
/// and stack are copied ([`sample_thread_into`]); module resolution happens
/// strictly after all thread snapshots are captured (with a per-census module
/// cache) so capture time stays short and the snapshot reflects one instant.
fn census(submitting: HANDLE, skip: &[u32], scratch: &mut SampleScratch, gap_ms: u64) {
    // The census can outlast the gap. Date the sample before walking threads.
    let sampled_ns = now_ns();
    let sampled_us = crate::host::now_us();
    let observed_tid = SUBMIT_TID.load(Ordering::Relaxed);
    let sampled_seq = SUBMIT_SEQ.load(Ordering::Relaxed);
    // Before walking the threads: a fence can retire during the census.
    let frame = crate::frame::current();
    let started = crate::host::started();
    let finished = crate::host::finished();
    let pending = crate::framewaits::pending_at_gap();
    // The semaphore first, as near the gap's state as can be.
    let semaphore = RenderSemaphore::find();
    let words = semaphore.map(RenderSemaphore::words);
    let waiter_pcs = if sample_thread_into(submitting, scratch) {
        scratch.frames.clone()
    } else {
        Vec::new()
    };
    let mut raw_others: Vec<Vec<usize>> = Vec::new();
    let mut holding = Vec::new();
    for tid in other_threads(skip) {
        // SAFETY: opens a thread of our own process for sampling.
        let h = unsafe {
            OpenThread(
                THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION,
                0,
                tid,
            )
        };
        if h.is_null() {
            continue;
        }
        let sampled = sample_thread_into(h, scratch);
        // SAFETY: opened above; resumed by `sample_thread_into`.
        unsafe { CloseHandle(h) };
        if sampled {
            holding.push(semaphore.is_some_and(|s| s.holds(&scratch.frames)));
            raw_others.push(scratch.frames.clone());
        }
    }
    let capture_us = now_ns().saturating_sub(sampled_ns) / 1_000;
    let after_frame = crate::frame::current();
    let after_started = crate::host::started();
    let after_finished = crate::host::finished();
    let after_pending = crate::framewaits::pending_at_gap();
    let after_seq = SUBMIT_SEQ.load(Ordering::Relaxed);
    let stable = after_seq == sampled_seq && after_frame == frame;

    // Resolve addresses only after all threads are captured, caching each
    // loaded module's basename once per census.
    let mut modules: HashMap<usize, (ModuleKind, String)> = HashMap::new();
    let mut resolve = |pcs: &[usize]| -> Vec<FrameLoc> {
        pcs.iter()
            .map(|&pc| resolve_address_cached(pc, &mut modules))
            .collect()
    };
    let waiter = resolve(&waiter_pcs);
    let waiter_chain: Vec<String> = title_chain(&waiter)
        .iter()
        .map(FrameLoc::format_short)
        .collect();
    let others: Vec<Vec<FrameLoc>> = raw_others.iter().map(|pcs| resolve(pcs)).collect();
    let threads: Vec<(Standing, Vec<FrameLoc>, bool)> = others
        .iter()
        .zip(&holding)
        .filter_map(|(frames, &holds)| standing(frames).map(|st| (st, title_chain(frames), holds)))
        .collect();
    let said = words.map(|w| match w {
        Ok(w) => format_semaphore(&w),
        Err(why) => format!("not read ({why})"),
    });
    tracing::info!(
        frame, started, finished, ?pending, sampled_seq, sampled_us, observed_tid,
        capture_us, stable,
        census_us = now_ns().saturating_sub(sampled_ns) / 1_000,
        after_frame, after_started, after_finished, ?after_pending, after_seq,
        ?waiter_chain,
        "submit-gap queue sample at {gap_ms} ms (pending signals, oldest fence, value, age ms; None if busy)"
    );
    tracing::info!("{}", format_census_detail(gap_ms, said, &threads));
    let mut guard = CENSUS.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .get_or_insert_with(CensusStats::default)
        .record(&waiter, &others);
}

/// Pure gap-sampler state machine (unit-tested independently of wall-clock OS
/// threads).
#[derive(Default)]
struct GapBudget {
    active_seq: u64,
    samples_in_gap: u32,
}

impl GapBudget {
    /// Returns `Some(first_in_gap)` if another sample should be taken now.
    fn should_sample(&mut self, seq: u64, gap_ns: u64) -> Option<bool> {
        if seq != self.active_seq {
            self.active_seq = seq;
            self.samples_in_gap = 0;
        }
        if gap_ns < GAP_THRESHOLD_NS || self.samples_in_gap >= MAX_SAMPLES_PER_GAP {
            return None;
        }
        let first = self.samples_in_gap == 0;
        self.samples_in_gap += 1;
        Some(first)
    }
}

/// Formats the per-window log line; returns `None` when no gap was sampled.
fn format_report(frames: f64, stats: &WindowStats) -> Option<String> {
    if stats.samples == 0 {
        return None;
    }
    let mut top_rips: Vec<(String, u64)> = stats
        .rips
        .iter()
        .map(|(loc, &n)| (loc.format_place(), n))
        .collect();
    top_rips.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let rips_text: Vec<String> = top_rips
        .into_iter()
        .take(TOP_PLACES)
        .map(|(place, n)| format!("{place} ({n})"))
        .collect();

    let mut line = format!(
        "submit-gap samples >{GAP_THRESHOLD_MS} ms (LARP_CARD_TIMES), over {frames:.0} frames: \
         {} gaps, {} samples, longest gap {} ms; \
         RIP buckets: title {}, ntdll {}, driver {}, ours {}, other {}; \
         top RIPs: {}",
        stats.gaps,
        stats.samples,
        stats.longest_gap_ms,
        stats.title,
        stats.ntdll,
        stats.driver,
        stats.ours,
        stats.other,
        rips_text.join(", "),
    );

    if !stats.callers.is_empty() {
        let mut top_callers: Vec<(String, u64)> = stats
            .callers
            .iter()
            .map(|(c, &n)| (c.format(), n))
            .collect();
        top_callers.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let callers_text: Vec<String> = top_callers
            .into_iter()
            .take(TOP_PLACES)
            .map(|(place, n)| format!("{place} ({n})"))
            .collect();
        line.push_str("; callers from non-title RIPs: ");
        line.push_str(&callers_text.join(", "));
    }
    Some(line)
}

/// Emits the per-window summary line behind `cardzones::report` (only when
/// `LARP_CARD_TIMES` is active and at least one >100 ms gap was sampled).
pub(crate) fn report(frames: f64) {
    if !crate::cardzones::times() {
        return;
    }
    let attempts = FIRST_ATTEMPTS.swap(0, Ordering::Relaxed);
    if attempts > FIRST_LIMIT {
        tracing::info!(attempts, omitted = attempts - FIRST_LIMIT, "submit gap first sample limit");
    }
    let census_attempts = CENSUS_ATTEMPTS.swap(0, Ordering::Relaxed);
    if census_attempts > CENSUS_LIMIT {
        tracing::info!(
            attempts = census_attempts,
            omitted = census_attempts - CENSUS_LIMIT,
            "submit-gap census limit"
        );
    }
    let taken = {
        let mut guard = STATS.lock().unwrap_or_else(|e| e.into_inner());
        guard.take()
    };
    if let Some(stats) = taken
        && let Some(line) = format_report(frames, &stats)
    {
        tracing::info!("{line}");
    }
    let census = CENSUS.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(stats) = census
        && let Some(line) = format_census(frames, &stats)
    {
        tracing::info!("{line}");
    }
}

/// Base address of the module containing this crate's code (`larp.exe` or the
/// test binary), cached once outside any suspend window.
fn own_module_base() -> usize {
    static OWN: OnceLock<usize> = OnceLock::new();
    *OWN.get_or_init(|| {
        let mut module: HMODULE = null_mut();
        // SAFETY: queries the loaded module containing our own function pointer;
        // UNCHANGED_REFCOUNT takes no extra reference.
        let ok = unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                    | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                own_module_base as *const () as *const u16,
                &mut module,
            )
        };
        if ok != 0 { module as usize } else { 0 }
    })
}

/// Classifies a module basename + base address into its owner bucket.
fn classify_module(module_base: usize, name: &str, own_base: usize) -> ModuleKind {
    let lower = name.to_ascii_lowercase();
    if lower.starts_with("larp-image-") {
        return ModuleKind::Title;
    }
    if (own_base != 0 && module_base == own_base) || lower.starts_with("larp") {
        return ModuleKind::Ours;
    }
    if lower == "ntdll.dll" {
        return ModuleKind::Ntdll;
    }
    if lower.starts_with("nvwgf")
        || lower.starts_with("nvldumd")
        || lower.starts_with("nvgpucomp")
        || lower.starts_with("nvapi")
        || lower.starts_with("nvngx")
        || lower.starts_with("nvppex")
        || lower.starts_with("nvspcap")
        || lower.starts_with("nvcuda")
        || lower.starts_with("amdxc")
        || lower.starts_with("amdihk")
        || lower.starts_with("amd_fidelityfx")
        || lower.starts_with("aticfx")
        || lower.starts_with("atidxx")
        || lower.starts_with("igd12")
        || lower.starts_with("igc")
        || lower.starts_with("igdgmm")
        || lower.starts_with("d3d12")
        || lower == "dxgi.dll"
        || lower.starts_with("sl.")
    {
        return ModuleKind::Driver;
    }
    ModuleKind::Other
}

/// Resolves an instruction address to a [`FrameLoc`]. Must ONLY be called after
/// `ResumeThread`.
fn resolve_address(address: usize) -> FrameLoc {
    let mut module: HMODULE = null_mut();
    // SAFETY: queries the loaded module containing `address`; no ref taken.
    let found = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            address as *const u16,
            &mut module,
        )
    };
    if found == 0 || module.is_null() {
        return FrameLoc {
            kind: ModuleKind::Other,
            module: String::new(),
            offset: address,
        };
    }
    let mut path = [0u16; 260];
    // SAFETY: `module` is a live loaded module handle and `path` is sized.
    let len = unsafe { GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) } as usize;
    let full = String::from_utf16_lossy(&path[..len.min(path.len())]);
    let name = full.rsplit('\\').next().unwrap_or(&full).to_owned();
    let base = module as usize;
    let kind = classify_module(base, &name, own_module_base());
    let offset = address.saturating_sub(base);
    FrameLoc {
        kind,
        module: if kind == ModuleKind::Title {
            String::new()
        } else {
            name
        },
        offset,
    }
}

/// Resolves an instruction address using a per-census cache of module basenames
/// (`base -> (ModuleKind, display_name)`), avoiding repeated
/// `GetModuleFileNameW` calls across all sampled stacks. Must ONLY be called
/// after `ResumeThread`.
fn resolve_address_cached(
    address: usize,
    cache: &mut HashMap<usize, (ModuleKind, String)>,
) -> FrameLoc {
    let mut module: HMODULE = null_mut();
    // SAFETY: queries the loaded module containing `address`; no ref taken.
    let found = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            address as *const u16,
            &mut module,
        )
    };
    if found == 0 || module.is_null() {
        return FrameLoc {
            kind: ModuleKind::Other,
            module: String::new(),
            offset: address,
        };
    }
    let base = module as usize;
    let (kind, shown) = cache.entry(base).or_insert_with(|| {
        let mut path = [0u16; 260];
        // SAFETY: `module` is a live loaded module handle and `path` is sized.
        let len = unsafe { GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) } as usize;
        let full = String::from_utf16_lossy(&path[..len.min(path.len())]);
        let name = full.rsplit('\\').next().unwrap_or(&full).to_owned();
        let kind = classify_module(base, &name, own_module_base());
        let shown = if kind == ModuleKind::Title {
            String::new()
        } else {
            name
        };
        (kind, shown)
    });
    FrameLoc {
        kind: *kind,
        module: shown.clone(),
        offset: address.saturating_sub(base),
    }
}

/// 16-byte aligned `CONTEXT` required by `GetThreadContext` and
/// `RtlVirtualUnwind` on x86-64.
#[repr(C, align(16))]
struct AlignedContext(CONTEXT);

/// RAII guard that unconditionally calls `ResumeThread` on drop.
struct ResumeGuard(HANDLE);

impl Drop for ResumeGuard {
    fn drop(&mut self) {
        // SAFETY: `self.0` was successfully suspended by `SuspendThread`.
        unsafe { ResumeThread(self.0) };
    }
}

/// Pre-allocated per-watcher scratch space so nothing allocates between
/// `SuspendThread` and `ResumeThread`.
struct SampleScratch {
    buf: Vec<u8>,
    frames: Vec<usize>,
}

impl SampleScratch {
    fn new() -> Self {
        Self {
            buf: vec![0u8; HEAD_SLACK + COPY_BYTES + TAIL_SLACK],
            frames: Vec::with_capacity(MAX_FRAMES),
        }
    }
}

/// Suspends `thread`, captures its `CONTEXT` and a bounded slice of committed
/// stack bytes into `scratch.buf`, resumes `thread`, and only then unwinds up
/// to [`MAX_FRAMES`] addresses into `scratch.frames`.
///
/// Between `SuspendThread` and `ResumeThread`: zero heap allocations, zero
/// user-mode locks, only raw kernel syscalls (`SuspendThread`,
/// `GetThreadContext`, `VirtualQuery`, `ReadProcessMemory`, `ResumeThread`).
fn sample_thread_into(thread: HANDLE, scratch: &mut SampleScratch) -> bool {
    scratch.frames.clear();
    // SAFETY: zeroed is a valid x86-64 CONTEXT.
    let mut ctx = AlignedContext(unsafe { std::mem::zeroed() });
    ctx.0.ContextFlags = CONTEXT_FULL_AMD64;
    let mut copied = 0usize;
    let mut got_ctx = false;
    let dst = scratch.buf[HEAD_SLACK..HEAD_SLACK + COPY_BYTES].as_mut_ptr();

    // SAFETY: `thread` is a valid handle to another thread in this process with
    // `THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION`.
    // Nothing inside this block allocates or acquires any user-mode lock.
    unsafe {
        if SuspendThread(thread) == u32::MAX {
            return false;
        }
        let _resume = ResumeGuard(thread);
        if GetThreadContext(thread, &mut ctx.0) != 0 {
            got_ctx = true;
            let rsp = ctx.0.Rsp as usize;
            let mut mbi: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
            if rsp != 0
                && VirtualQuery(
                    rsp as *const c_void,
                    &mut mbi,
                    size_of::<MEMORY_BASIC_INFORMATION>(),
                ) != 0
                && mbi.State == MEM_COMMIT
                && (mbi.Protect & PAGE_GUARD) == 0
            {
                let region_end = (mbi.BaseAddress as usize).saturating_add(mbi.RegionSize);
                let want = region_end.saturating_sub(rsp).min(COPY_BYTES);
                if want > 0 {
                    let mut read = 0usize;
                    let ok = ReadProcessMemory(
                        GetCurrentProcess(),
                        rsp as *const c_void,
                        dst.cast(),
                        want,
                        &mut read,
                    );
                    copied = if ok != 0 { want } else { read }.min(COPY_BYTES);
                }
            }
        }
        // `_resume` drops here and calls `ResumeThread(thread)`.
    }

    if !got_ctx || ctx.0.Rip == 0 {
        return false;
    }

    // Target thread is running again; zero head/tail slack and unwind safely
    // over our private stack copy.
    scratch.buf[..HEAD_SLACK].fill(0);
    scratch.buf[HEAD_SLACK + copied..].fill(0);
    unwind_copy(ctx.0, &scratch.buf, HEAD_SLACK, copied, &mut scratch.frames);
    !scratch.frames.is_empty()
}

/// Unwinds up to [`MAX_FRAMES`] addresses from `context` using a private copy
/// of the stack (`buf[head..head + len]` holds the bytes copied from
/// `context.Rsp`, surrounded by zeroed head/tail slack).
fn unwind_copy(context: CONTEXT, buf: &[u8], head: usize, len: usize, frames: &mut Vec<usize>) {
    let mut aligned = AlignedContext(context);
    let ctx = &mut aligned.0;
    if ctx.Rip == 0 {
        return;
    }
    frames.push(ctx.Rip as usize);
    if len < 8 {
        return;
    }

    let real_lo = ctx.Rsp as usize;
    let real_hi = real_lo.saturating_add(len);
    let buf_lo = buf.as_ptr() as usize + head;
    let buf_hi = buf_lo + len;
    let moved = |x: u64| -> u64 {
        let addr = x as usize;
        if addr >= real_lo && addr < real_hi {
            (addr - real_lo + buf_lo) as u64
        } else {
            x
        }
    };
    let move_nonvolatile = |c: &mut CONTEXT| {
        for r in [
            &mut c.Rbx, &mut c.Rbp, &mut c.Rsi, &mut c.Rdi, &mut c.R12, &mut c.R13, &mut c.R14,
            &mut c.R15,
        ] {
            *r = moved(*r);
        }
    };
    ctx.Rsp = buf_lo as u64;
    move_nonvolatile(ctx);

    while frames.len() < MAX_FRAMES {
        let old_rsp = ctx.Rsp as usize;
        let old_rip = ctx.Rip;
        if old_rsp < buf_lo || old_rsp + 8 > buf_hi {
            break;
        }
        let mut image = 0u64;
        // SAFETY: reads PE32+ `.pdata` tables for `ctx.Rip` (target thread is
        // already resumed).
        let entry = unsafe { RtlLookupFunctionEntry(ctx.Rip, &mut image, null_mut()) };
        if entry.is_null() {
            // Leaf function or detour stub without unwind info: pop return
            // address from our private stack copy.
            // SAFETY: `old_rsp..old_rsp + 8` lies within `buf[head..head + len]`.
            ctx.Rip = unsafe { (old_rsp as *const u64).read_unaligned() };
            ctx.Rsp = (old_rsp + 8) as u64;
        } else {
            // Validate frame register + frame offset stay inside our copied
            // slice before invoking `RtlVirtualUnwind`. Chase PE32+ indirect
            // (`RUNTIME_FUNCTION_INDIRECT`, bit 0 set) entries if present.
            // SAFETY: `entry` is a valid `IMAGE_RUNTIME_FUNCTION_ENTRY` inside
            // loaded image `image`.
            let (frame_reg, frame_off) = unsafe {
                let mut cur = entry;
                let mut rva = (*cur).Anonymous.UnwindInfoAddress;
                for _ in 0..4 {
                    if rva & 1 == 0 {
                        break;
                    }
                    cur = ((image as usize) + (rva & !1) as usize) as *mut _;
                    rva = (*cur).Anonymous.UnwindInfoAddress;
                }
                if rva & 1 != 0 {
                    break;
                }
                let info = (image as usize) + rva as usize;
                let byte3 = (info as *const u8).add(3).read();
                (byte3 & 0x0f, ((byte3 >> 4) as usize) * 16)
            };
            if frame_reg != 0 {
                let reg = match frame_reg {
                    1 => &mut ctx.Rcx,
                    2 => &mut ctx.Rdx,
                    3 => &mut ctx.Rbx,
                    5 => &mut ctx.Rbp,
                    6 => &mut ctx.Rsi,
                    7 => &mut ctx.Rdi,
                    8 => &mut ctx.R8,
                    9 => &mut ctx.R9,
                    10 => &mut ctx.R10,
                    11 => &mut ctx.R11,
                    12 => &mut ctx.R12,
                    13 => &mut ctx.R13,
                    14 => &mut ctx.R14,
                    15 => &mut ctx.R15,
                    _ => break,
                };
                *reg = moved(*reg);
                let at = *reg as usize;
                if at < buf_lo.saturating_add(frame_off) || at >= buf_hi {
                    break;
                }
            }
            let (mut data, mut frame) = (null_mut(), 0u64);
            // SAFETY: `entry` belongs to `image`; `ctx` is 16-byte aligned and
            // its stack/frame pointers point into our private copy flanked by
            // zeroed head/tail slack.
            unsafe {
                RtlVirtualUnwind(
                    UNW_FLAG_NHANDLER,
                    image,
                    ctx.Rip,
                    entry,
                    ctx,
                    &mut data,
                    &mut frame,
                    null_mut(),
                );
            }
            move_nonvolatile(ctx);
        }
        if ctx.Rip == 0 {
            break;
        }
        let new_rsp = ctx.Rsp as usize;
        if new_rsp < old_rsp || (new_rsp == old_rsp && ctx.Rip == old_rip) {
            break;
        }
        frames.push(ctx.Rip as usize);
    }
}

/// Owned Windows thread handle closed on drop or replacement.
struct ThreadHandle {
    tid: u32,
    handle: HANDLE,
}

impl ThreadHandle {
    fn empty() -> Self {
        Self {
            tid: 0,
            handle: null_mut(),
        }
    }

    fn get_or_open(&mut self, tid: u32) -> Option<HANDLE> {
        if tid == 0 {
            return None;
        }
        if self.tid == tid && !self.handle.is_null() {
            return Some(self.handle);
        }
        self.close();
        // SAFETY: opens a thread of our own process for sampling.
        let h = unsafe {
            OpenThread(
                THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION,
                0,
                tid,
            )
        };
        if h.is_null() {
            return None;
        }
        self.tid = tid;
        self.handle = h;
        Some(h)
    }

    fn close(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: we opened `self.handle` via `OpenThread`.
            unsafe { CloseHandle(self.handle) };
            self.handle = null_mut();
            self.tid = 0;
        }
    }
}

impl Drop for ThreadHandle {
    fn drop(&mut self) {
        self.close();
    }
}

// The 250 ms census misses shorter submit stalls. Date the first existing
// stack attempt per gap against the same clock as the peak present interval.
// No extra suspensions. Detect a submit or thread handoff during the sample.
static FIRST_ATTEMPTS: AtomicU64 = AtomicU64::new(0);
const FIRST_LIMIT: u64 = 4;

fn same_gap(a: (u64, u32, u64), b: (u64, u32, u64)) -> bool {
    a == b && a.1 != 0 && a.2 != 0
}

struct Early {
    frame: u64,
    us: u64,
    started: u64,
    finished: u64,
    pending: Option<(usize, u64, u64)>,
    making: u64,
    blocking: u64,
}

impl Early {
    fn read() -> Self {
        Self {
            frame: crate::frame::current(),
            us: crate::host::now_us(),
            started: crate::host::started(),
            finished: crate::host::finished(),
            pending: crate::framewaits::pending_at_gap().map(|(n, _, value, age)| (n, value, age)),
            making: crate::pipeline::host_counts()[2],
            blocking: crate::pipeline::blocking_calls(),
        }
    }

    fn report(self, key: (u64, u32, u64), gap_ns: u64, stack: Option<&[FrameLoc]>) {
        let end_us = crate::host::now_us();
        let after = (SUBMIT_SEQ.load(Ordering::Relaxed), SUBMIT_TID.load(Ordering::Relaxed),
            LAST_SUBMIT_NS.load(Ordering::Relaxed));
        let stable = same_gap(key, after) && self.frame == crate::frame::current();
        let chain = stack.map(|frames| title_chain(frames).iter().map(FrameLoc::format_short).collect::<Vec<_>>());
        tracing::info!(frame = self.frame, sampled_us = self.us, end_us,
            seq = key.0, tid = key.1, gap_us = gap_ns / 1000, stable, started = self.started,
            finished = self.finished, pending = ?self.pending, making = self.making,
            blocking = self.blocking, ?chain, "submit gap first sample");
    }
}

fn watcher_loop() {
    // SAFETY: plain OS query.
    let my_tid = unsafe { GetCurrentThreadId() };
    let mut scratch = SampleScratch::new();
    let mut target = ThreadHandle::empty();
    let mut budget = GapBudget::default();
    let mut resolved = Vec::with_capacity(MAX_FRAMES);
    let mut census_seq = 0u64;

    loop {
        let tid = SUBMIT_TID.load(Ordering::Relaxed);
        let seq = SUBMIT_SEQ.load(Ordering::Relaxed);
        let last_ns = LAST_SUBMIT_NS.load(Ordering::Relaxed);
        if tid == 0 || tid == my_tid || last_ns == 0 {
            std::thread::sleep(WATCH_POLL);
            continue;
        }
        let gap_ns = now_ns().saturating_sub(last_ns);
        let Some(first_in_gap) = budget.should_sample(seq, gap_ns) else {
            std::thread::sleep(WATCH_POLL);
            continue;
        };
        let early = (first_in_gap && FIRST_ATTEMPTS.fetch_add(1, Ordering::Relaxed) < FIRST_LIMIT)
            .then(Early::read);
        let Some(handle) = target.get_or_open(tid) else {
            if let Some(e) = early { e.report((seq, tid, last_ns), gap_ns, None); }
            std::thread::sleep(WATCH_POLL);
            continue;
        };
        if sample_thread_into(handle, &mut scratch) {
            resolved.clear();
            for &pc in &scratch.frames {
                resolved.push(resolve_address(pc));
            }
            if let Some(e) = early { e.report((seq, tid, last_ns), gap_ns, Some(&resolved)); }
            let gap_ms = gap_ns / 1_000_000;
            // Lock acquired strictly after `ResumeThread`.
            let mut guard = STATS.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .get_or_insert_with(WindowStats::default)
                .record_sample(first_in_gap, gap_ms, &resolved);
        } else if let Some(e) = early {
            e.report((seq, tid, last_ns), gap_ns, None);
        }
        if census_due(census_seq, seq, gap_ns) {
            let prev_census = census_seq;
            census_seq = seq;
            if SUBMIT_SEQ.load(Ordering::Relaxed) == seq {
                let prior = CENSUS_ATTEMPTS.fetch_add(1, Ordering::Relaxed);
                if census_allowed(prev_census, seq, gap_ns, prior) {
                    let age_ms = now_ns().saturating_sub(last_ns) / 1_000_000;
                    census(handle, &[my_tid, tid], &mut scratch, age_ms);
                    // Re-read the sequence and age before attributing another stack.
                    continue;
                }
            }
        }
        std::thread::sleep(SAMPLE_INTERVAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    /// A semaphore whose context's global is `global`, in this process.
    fn semaphore_at(global: &u64) -> RenderSemaphore {
        RenderSemaphore { base: std::ptr::from_ref(global) as usize - render_sem::CONTEXT_GLOBAL }
    }

    #[test]
    fn the_semaphore_says_why_it_was_not_read() {
        // A global holding 0: no context yet, said as such.
        let empty = 0u64;
        assert_eq!(semaphore_at(&empty).words(), Err("no render context: its global holds 0".into()));
        // A context that cannot be read (the null page past the semaphore's offset).
        let wild = 0x10u64;
        let why = semaphore_at(&wild).words().unwrap_err();
        assert!(why.starts_with("context 0x10 unreadable at +0x1b38"), "{why}");
        // A context that can: its five words, from +0x1b38.
        let mut context = vec![0u64; (render_sem::SEMAPHORE + 40) / 8];
        let words = [0x3_0000_0291u64, 0, 0x10, 0x18, 0x20];
        context[render_sem::SEMAPHORE / 8..].copy_from_slice(&words);
        let global = context.as_ptr() as u64;
        assert_eq!(semaphore_at(&global).words(), Ok(words));
    }

    fn loc(kind: ModuleKind, module: &str, offset: usize) -> FrameLoc {
        FrameLoc {
            kind,
            module: module.to_owned(),
            offset,
        }
    }

    #[test]
    fn classify_module_separates_title_ntdll_driver_ours_and_other() {
        let own = 0x7ff7_0000_0000usize;
        assert_eq!(
            classify_module(0x1_4000_0000, "larp-image-a1b2c3d4e5f60708.dll", own),
            ModuleKind::Title
        );
        assert_eq!(
            classify_module(0x7ff8_1000_0000, "NTDLL.DLL", own),
            ModuleKind::Ntdll
        );
        assert_eq!(
            classify_module(0x7ff8_2000_0000, "nvwgf2umx.dll", own),
            ModuleKind::Driver
        );
        assert_eq!(
            classify_module(0x7ff8_3000_0000, "amdxc64.dll", own),
            ModuleKind::Driver
        );
        assert_eq!(
            classify_module(0x7ff8_4000_0000, "D3D12Core.dll", own),
            ModuleKind::Driver
        );
        assert_eq!(
            classify_module(own, "some_test_runner.exe", own),
            ModuleKind::Ours
        );
        assert_eq!(
            classify_module(0x7ff8_5000_0000, "larp.exe", own),
            ModuleKind::Ours
        );
        assert_eq!(
            classify_module(0x7ff8_6000_0000, "KERNELBASE.dll", own),
            ModuleKind::Other
        );
    }

    #[test]
    fn grouping_and_report_format_order_places_and_show_title_rvas_and_buckets() {
        let mut stats = WindowStats::default();
        let ntdll_wait = loc(ModuleKind::Ntdll, "ntdll.dll", 0x9f234);
        let kernel_sleep = loc(ModuleKind::Other, "KERNELBASE.dll", 0x31a20);
        let title_waiter = loc(ModuleKind::Title, "", 0x2a4180);
        let title_outer = loc(ModuleKind::Title, "", 0x2a3d10);
        let title_busy = loc(ModuleKind::Title, "", 0x110040);
        let driver_fn = loc(ModuleKind::Driver, "nvwgf2umx.dll", 0x18c40);
        let ours_fn = loc(ModuleKind::Ours, "larp.exe", 0x41200);

        // Gap 1: 3 samples in ntdll called from title +0x2a4180 <- +0x2a3d10.
        for i in 0..3 {
            stats.record_sample(
                i == 0,
                140 + i * 10,
                &[
                    ntdll_wait.clone(),
                    kernel_sleep.clone(),
                    title_waiter.clone(),
                    title_outer.clone(),
                ],
            );
        }
        // Gap 2: 2 samples directly in title, 1 in driver, 1 in ours.
        stats.record_sample(true, 220, &[title_busy.clone()]);
        stats.record_sample(false, 228, &[title_busy.clone()]);
        stats.record_sample(false, 236, &[driver_fn.clone(), title_outer.clone()]);
        stats.record_sample(false, 244, &[ours_fn.clone()]);

        let line = format_report(120.0, &stats).expect("non-empty report");
        assert!(line.contains("over 120 frames: 2 gaps, 7 samples, longest gap 244 ms"));
        assert!(line.contains("RIP buckets: title 2, ntdll 3, driver 1, ours 1, other 0"));
        assert!(line.contains(
            "top RIPs: ntdll.dll+0x9f234 (3), +0x110040 en la imagen del título (2), larp.exe+0x41200 (1), nvwgf2umx.dll+0x18c40 (1)"
        ));
        assert!(line.contains(
            "callers from non-title RIPs: +0x2a4180 en la imagen del título <- +0x2a3d10 (3), +0x2a3d10 en la imagen del título (1)"
        ));
    }

    #[test]
    fn empty_window_emits_nothing() {
        assert!(format_report(60.0, &WindowStats::default()).is_none());
    }

    #[test]
    fn first_sample_rejects_a_changed_submit_thread_sequence_or_exit_stamp() {
        let key = (10, 4548, 11);
        assert!(same_gap(key, key));
        for other in [(11, 4548, 11), (10, 22, 11), (10, 4548, 12)] {
            assert!(!same_gap(key, other));
        }
        assert!(!same_gap((0, 0, 0), (0, 0, 0)));
    }

    #[test]
    fn gap_budget_enforces_100ms_threshold_50_sample_cap_and_resets_on_new_submit() {
        let mut b = GapBudget::default();
        assert_eq!(b.should_sample(1, 99_999_999), None);
        assert_eq!(b.should_sample(1, GAP_THRESHOLD_NS), Some(true));
        for _ in 1..MAX_SAMPLES_PER_GAP {
            assert_eq!(
                b.should_sample(1, GAP_THRESHOLD_NS + 10_000_000),
                Some(false)
            );
        }
        // Cap reached for sequence 1.
        assert_eq!(b.should_sample(1, GAP_THRESHOLD_NS + 500_000_000), None);
        // New submission resets the budget.
        assert_eq!(b.should_sample(2, 10_000_000), None);
        assert_eq!(b.should_sample(2, GAP_THRESHOLD_NS), Some(true));
    }

    #[test]
    fn inactive_without_card_times_touches_nothing() {
        if crate::cardzones::times() {
            return;
        }
        let seq_before = SUBMIT_SEQ.load(Ordering::Relaxed);
        let guard = on_execute(true);
        assert!(!guard.0);
        drop(guard);
        assert_eq!(SUBMIT_SEQ.load(Ordering::Relaxed), seq_before);
        report(60.0);
    }

    #[inline(never)]
    fn sleeping_probe_target(ready: &AtomicBool, stop: &AtomicBool) {
        ready.store(true, Ordering::Release);
        while !stop.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(20));
        }
        // Prevent tail-call optimization so `sleeping_probe_target` stays on
        // the call stack while sleeping.
        std::hint::black_box(stop.load(Ordering::Relaxed));
    }

    #[test]
    fn suspends_and_samples_a_sleeping_thread_back_to_known_function() {
        let ready = std::sync::Arc::new(AtomicBool::new(false));
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let worker_tid = std::sync::Arc::new(AtomicU32::new(0));

        let r2 = ready.clone();
        let s2 = stop.clone();
        let t2 = worker_tid.clone();
        let handle = std::thread::spawn(move || {
            // SAFETY: plain OS query.
            let tid = unsafe { GetCurrentThreadId() };
            t2.store(tid, Ordering::Release);
            sleeping_probe_target(&r2, &s2);
        });

        while !ready.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
        // Give the worker a moment to enter `Sleep`.
        std::thread::sleep(Duration::from_millis(15));

        let tid = worker_tid.load(Ordering::Acquire);
        assert_ne!(tid, 0);

        let mut th = ThreadHandle::empty();
        let os_handle = th.get_or_open(tid).expect("OpenThread on test worker");
        let mut scratch = SampleScratch::new();

        let target_start = sleeping_probe_target as *const () as usize;
        let mut saw_known_caller = false;
        let mut saw_sleep_rip = false;

        for _ in 0..10 {
            if sample_thread_into(os_handle, &mut scratch) {
                let locs: Vec<FrameLoc> = scratch
                    .frames
                    .iter()
                    .map(|&pc| resolve_address(pc))
                    .collect();
                if matches!(locs[0].kind, ModuleKind::Ntdll | ModuleKind::Other) {
                    saw_sleep_rip = true;
                }
                if scratch
                    .frames
                    .iter()
                    .any(|&pc| pc >= target_start && pc < target_start + 0x400)
                {
                    saw_known_caller = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        stop.store(true, Ordering::Release);
        handle.join().expect("worker joined cleanly after resume");

        assert!(
            saw_known_caller,
            "expected unwound stack to include sleeping_probe_target ({target_start:#x}), got {:?}",
            scratch
                .frames
                .iter()
                .map(|&pc| format!("{pc:#x} ({})", resolve_address(pc).format_place()))
                .collect::<Vec<_>>()
        );
        assert!(saw_sleep_rip, "expected leaf RIP inside ntdll/kernel sleep");
    }

    #[test]
    fn a_census_places_title_threads_and_skips_the_layers_own() {
        let ntdll = loc(ModuleKind::Ntdll, "ntdll.dll", 0x16_6464);
        let ours = loc(ModuleKind::Ours, "vespera.exe", 0x68_be4d);
        let title = |o| loc(ModuleKind::Title, "", o);
        // Waiting in ntdll, called by the title: waiting in the title at its frame.
        let w = standing(&[ntdll.clone(), title(0x56a0d), title(0x4e7f358)]).unwrap();
        assert!(!w.running);
        assert_eq!(w.at, title(0x56a0d));
        assert_eq!(w.from, None);
        // Waiting inside the layer for a title call: the layer's place and the title's caller.
        let l = standing(&[ntdll.clone(), ours.clone(), title(0x1234), title(0x5678)]).unwrap();
        assert!(!l.running);
        assert_eq!(
            (l.at.clone(), l.from.clone()),
            (ours.clone(), Some(title(0x1234)))
        );
        assert_eq!(l.format(), "vespera.exe+0x68be4d <- +0x1234");
        // Running title code.
        assert!(standing(&[title(0x99), title(0x77)]).unwrap().running);
        // A thread of the layer's own, with no title frame, is not counted.
        assert_eq!(standing(&[ntdll, ours]), None);
        assert_eq!(standing(&[]), None);
    }

    #[test]
    fn a_census_is_taken_once_a_gap_and_only_past_its_threshold() {
        let at = CENSUS_AT_MS * 1_000_000;
        assert!(!census_due(0, 7, at - 1));
        assert!(census_due(0, 7, at));
        assert!(!census_due(7, 7, at * 4));
        assert!(census_due(7, 8, at));
    }

    #[test]
    fn the_census_line_names_the_waiters_chain_and_the_threads_by_standing() {
        let ntdll = loc(ModuleKind::Ntdll, "ntdll.dll", 0x16_6464);
        let ours = loc(ModuleKind::Ours, "vespera.exe", 0x10);
        let title = |o| loc(ModuleKind::Title, "", o);
        let waiter = [
            ntdll.clone(),
            title(0x56a0d),
            title(0x4e7f358),
            title(0x6259),
            title(0x100),
            title(0x200),
            title(0x300),
        ];
        let others = vec![
            vec![title(0xaaa), title(0xbbb)],
            vec![ntdll.clone(), ours, title(0xccc)],
            vec![ntdll.clone(), title(0xddd)],
            vec![ntdll],
        ];
        let mut stats = CensusStats::default();
        assert_eq!(format_census(60.0, &stats), None);
        stats.record(&waiter, &others);
        assert_eq!(title_chain(&waiter).len(), CHAIN_FRAMES);
        let line = format_census(60.0, &stats).unwrap();
        assert!(line.contains("1 censuses, 3 title threads"), "{line}");
        assert!(
            line.contains(
                "title frames: +0x56a0d <- +0x4e7f358 <- +0x6259 <- +0x100 <- +0x200 (1)"
            ),
            "{line}"
        );
        assert!(
            line.contains("running: +0xaaa en la imagen del título (1)"),
            "{line}"
        );
        assert!(
            line.contains("waiting in the layer or the driver: vespera.exe+0x10 <- +0xccc (1)"),
            "{line}"
        );
        assert!(
            line.contains("waiting in the title: +0xddd en la imagen del título (1)"),
            "{line}"
        );
    }

    #[test]
    fn a_census_walks_the_live_process_and_skips_whom_it_is_told() {
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let sleeper = std::thread::spawn(move || {
            // SAFETY: plain OS query.
            tx.send(unsafe { GetCurrentThreadId() }).unwrap();
            while !stopping.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(2));
            }
        });
        let tid = rx.recv().unwrap();
        // SAFETY: plain OS query.
        let me = unsafe { GetCurrentThreadId() };
        let all = other_threads(&[me]);
        assert!(all.contains(&tid) && !all.contains(&me));
        assert!(!other_threads(&[me, tid]).contains(&tid));
        // SAFETY: opens a thread of our own process for sampling.
        let h = unsafe {
            OpenThread(
                THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION,
                0,
                tid,
            )
        };
        assert!(!h.is_null());
        let mut scratch = SampleScratch::new();
        census(h, &[me, tid], &mut scratch, 300);
        // SAFETY: opened above.
        unsafe { CloseHandle(h) };
        stop.store(true, Ordering::Relaxed);
        sleeper.join().unwrap();
        let stats = CENSUS.lock().unwrap().take().unwrap();
        // No title image in a test: one census, no title threads, no chain.
        assert_eq!(
            (stats.censuses, stats.threads, stats.chains.len()),
            (1, 0, 0)
        );
    }

    #[test]
    fn the_render_context_store_is_read_from_its_instruction() {
        // +0x23a5515: mov [0x1478aef40], rsi, with the image at 0x140000000.
        let disp = (0x78a_ef40i64 - (0x23a_5515 + 7)) as i32;
        let mut bytes = vec![0x48, 0x89, 0x35];
        bytes.extend_from_slice(&disp.to_le_bytes());
        assert_eq!(rip_store_target(&bytes, render_sem::STORE), Some(render_sem::CONTEXT_GLOBAL));
        bytes[2] = 0x05; // mov [rip+x], rax: not the store
        assert_eq!(rip_store_target(&bytes, render_sem::STORE), None);
        assert_eq!(rip_store_target(&bytes[..6], render_sem::STORE), None);
    }

    #[test]
    fn a_unit_is_held_past_the_wait_for_it_only() {
        let fun = render_sem::SUBMIT_FN.0;
        // Inside the submit function, past its wait (a vtable call's return).
        assert!(holds_unit([0x56a0d, 0x24_821e3, 0x221_5eca].into_iter()));
        // Waiting for its unit there: holds none.
        assert!(!holds_unit([0x56a0d, 0x4e7_f358, 0x6259, render_sem::ACQUIRE_RETURN, 0x221_5eca].into_iter()));
        // Not in the function at all.
        assert!(!holds_unit([0x221_c3c2, fun - 1].into_iter()));
        assert!(!holds_unit([render_sem::SUBMIT_FN.1].into_iter()));
    }

    #[test]
    fn the_semaphore_words_say_units_and_slot() {
        let words = [(3u64 << 32) | (5 << 7) | 0x11, 0, 0x10, 0x18, 0x20];
        let text = format_semaphore(&words);
        assert!(text.starts_with("units 3 wait slot 17 middle 0x5 raw [0x300000291 0x0 0x10 0x18 0x20]"), "{text}");
        let none = format_semaphore(&[0x11, 0, 0, 0, 0]);
        assert!(none.starts_with("units 0 wait slot 17"), "{none}");
    }

    #[test]
    fn the_census_detail_puts_holders_first_and_groups_the_rest() {
        let title = |o| loc(ModuleKind::Title, "", o);
        let idle = Standing { running: false, at: title(0x221_c3c2), from: None };
        let holder = Standing {
            running: false,
            at: loc(ModuleKind::Ours, "vespera.exe", 0x30_bc5c),
            from: Some(title(0x24_821e3)),
        };
        let threads = vec![
            (idle.clone(), vec![title(0x221_c3c2), title(0x237d8)], false),
            (idle.clone(), vec![title(0x221_c3c2), title(0x237d8)], false),
            (holder, vec![title(0x24_821e3), title(0x221_5eca)], true),
        ];
        let line = format_census_detail(512, Some("units 0".into()), &threads);
        assert!(line.contains("at a gap of 512 ms: render-submit semaphore units 0; 1 other threads"), "{line}");
        let holds = line.find("[holds] waiting vespera.exe+0x30bc5c <- +0x24821e3: +0x24821e3 <- +0x2215eca (1)");
        let idle_at = line.find("waiting +0x221c3c2 en la imagen del título: +0x221c3c2 <- +0x237d8 (2)");
        assert!(holds.is_some() && idle_at.is_some() && holds < idle_at, "{line}");
        assert!(format_census_detail(300, None, &[]).contains("semaphore not read; 0 other threads"));
    }

    #[test]
    fn census_starts_at_100ms_and_respects_window_limit() {
        let at = GAP_THRESHOLD_NS;
        assert_eq!(CENSUS_AT_MS, GAP_THRESHOLD_MS);
        assert!(!census_allowed(0, 7, at - 1, 0));
        assert!(census_allowed(0, 7, at, 0));
        assert!(census_allowed(0, 7, at, CENSUS_LIMIT - 1));
        assert!(!census_allowed(0, 7, at, CENSUS_LIMIT));
        assert!(!census_allowed(7, 7, at * 2, 0));
    }

    #[test]
    fn cached_module_resolution_matches_uncached_and_reuses_entry() {
        let addr = own_module_base as *const () as usize;
        let expected = resolve_address(addr);
        let mut cache = HashMap::new();
        assert_eq!(resolve_address_cached(addr, &mut cache), expected);
        assert_eq!(cache.len(), 1);
        assert_eq!(resolve_address_cached(addr, &mut cache), expected);
        assert_eq!(cache.len(), 1);
    }
}
