//! The vehicle camera's auto-centre against the 1:1 mouse (`crate::mouselook`), retail
//! b99f876b only (installed with the look hook, which checks the build; RVAs from the
//! preferred base `0x140000000`).
//!
//! The follow camera pulls the view back behind the vehicle, which fights a mouse that turns
//! the camera directly. Its call to the auto-centre update (`0x1407c5ee1`) is hooked; while the
//! player is in a vehicle (`vehicle_auto_center` in `controls.ini`, or
//! `LARP_VEHICLE_AUTO_CENTER`):
//! - `auto` (the default): the camera stays where the mouse left it until the mouse has been
//!   still 1.5 s, then the title centres it (GTA V on PC)
//! - `off`: the camera stays where the mouse left it
//! - `on`: the title's own auto-centre, as with a pad
//!
//! Camera and vehicle seat detection ported from
//! gamingwithhomie/larp `vehicle.rs` (cb4b72167 by r32601366, the `auto` mode 449414335 by
//! greedtv92), from Darner's `mousehook.rs` (TrustNo1, GPL-3.0): the in-vehicle read of the
//! title's entity state and the auto-centre hold.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};

use larp_loader::callhook::{self, Regs};

const MODEL_TYPE_MASK: u8 = 0x07;
const MODEL_TYPE_VEHICLE: u8 = 5;
const VEH_MODEL_TYPE_OFF: u64 = 0x1dc;
const VEH_TYPE_AIRCRAFT_MASK: u32 = 0x62;
const PED_POOL: usize = 0x0abb_6918;
const ENTITY_POOL_PED: usize = 0x0abb_e7d8;
const GLOBAL_COMP_REGISTRY: usize = 0x0abb_f3b0;
const GLOBAL_COMP_REG_STRIDE: usize = 0x238;
const VEH_SEAT_COMP_SLOT_OFF: usize = 0x77;

const LOCAL_PLAYER: usize = 0x0ab5_6e38;
/// The follow camera's call to its auto-centre update (`0x1407c5ee1: call 0x140b69900`).
const AUTO_CENTER_CALL_SITE: usize = 0x007c_5ee1;
const AUTO_CENTER_UPDATE: usize = 0x00b6_9900;
/// `auto`: the camera is held this long after the mouse last moved.
const AUTO_CENTER_IDLE_US: u64 = 1_500_000;

const ENTITY_TYPE_VEHICLE: u8 = 2;
const ENTITY_TYPE_PED: u8 = 3;
const INVALID_HANDLE_IDX: u32 = 0x0001_ffff;
/// The peds' component table: stride (u32), map (*u16), pools.
const PED_COMP_STRIDE: usize = 0x0abb_eecc;
const PED_COMP_MAP: usize = 0x0abb_eed8;
const PED_COMP_POOLS: usize = 0x0abb_eee8;
const PED_COMP_VEH_ALT: usize = 0x46;
const PED_COMP_VEHICLE: usize = 0x47;
const PED_IN_VEHICLE_BIT: u32 = 0x20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoCenter {
    On = 0,
    Auto = 1,
    Off = 2,
}

impl AutoCenter {
    /// `on` / `1`, `off` / `0`, anything else `auto`.
    fn parse(value: Option<&str>) -> Self {
        match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("on" | "1" | "true") => Self::On,
            Some("off" | "0" | "false") => Self::Off,
            _ => Self::Auto,
        }
    }

    /// Whether the title's auto-centre is held back now, the mouse last moved at `last_move`
    /// (µs; 0 never).
    fn holds(self, last_move: u64, now: u64) -> bool {
        match self {
            Self::On => false,
            Self::Off => true,
            Self::Auto => last_move != 0 && now.saturating_sub(last_move) < AUTO_CENTER_IDLE_US,
        }
    }
}

static BASE: AtomicUsize = AtomicUsize::new(0);
static AFTER: AtomicUsize = AtomicUsize::new(0);
static MODE: AtomicU8 = AtomicU8::new(AutoCenter::On as u8);
static HOOKED: AtomicBool = AtomicBool::new(false);
static LAST_MOVE_US: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// Auto-centre updates under way on this thread, held: `(real_ret, auto_center, heading, pitch)`.
    static CALLS: RefCell<Vec<(u64, u64, f32, f32)>> = const { RefCell::new(Vec::new()) };
}

fn now_us() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_micros() as u64 + 1
}

fn mode() -> AutoCenter {
    match MODE.load(Ordering::Relaxed) {
        1 => AutoCenter::Auto,
        2 => AutoCenter::Off,
        _ => AutoCenter::On,
    }
}

/// The mouse turned the look (`crate::mouselook`), for `auto`.
pub fn note_mouse_motion() {
    if HOOKED.load(Ordering::Relaxed) {
        LAST_MOVE_US.store(now_us(), Ordering::Relaxed);
    }
}

fn ptr_ok(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 3) == 0
}

fn ptr_ok_u16(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 1) == 0
}

/// Hooks the auto-centre call unless `vehicle_auto_center = on`.
///
/// # Safety
/// `base` is the mapped title image of `crate::mouselook::BUILD`, and no title thread runs.
pub unsafe fn install(base: usize) {
    let mode = AutoCenter::parse(crate::modules::gameinput::setting("vehicle_auto_center", "LARP_VEHICLE_AUTO_CENTER").as_deref());
    if mode == AutoCenter::On {
        tracing::info!("vehicle camera: the title's auto-centre (vehicle_auto_center = on)");
        return;
    }
    let stub = match callhook::after_stub(returned) {
        Ok(stub) => stub,
        Err(e) => {
            tracing::warn!("vehicle camera: the title's auto-centre stays, its return stub was not made: {e}");
            return;
        }
    };
    AFTER.store(stub, Ordering::Relaxed);
    BASE.store(base, Ordering::Release);
    MODE.store(mode as u8, Ordering::Relaxed);
    // SAFETY: the caller's promise; `redirect_call` checks the 5 bytes are that call.
    match unsafe { callhook::redirect_call(base + AUTO_CENTER_CALL_SITE, base + AUTO_CENTER_UPDATE, entered) } {
        Ok(()) => {
            HOOKED.store(true, Ordering::Release);
            tracing::info!(?mode, "vehicle camera: auto-centre held while the mouse turns it");
        }
        Err(e) => {
            BASE.store(0, Ordering::Release);
            tracing::warn!("vehicle camera: the title's auto-centre stays, its call is not the code expected: {e}");
        }
    }
}

/// Before the auto-centre update (`rcx` the auto-centre, `dl` a flag): when it is to be held,
/// the heading and pitch it follows now are kept and its return taken.
unsafe extern "C" fn entered(regs: *mut Regs) {
    // SAFETY: `callhook`'s saved registers and return slot.
    let regs = unsafe { &mut *regs };
    let Ok(Some((h, p))) = std::panic::catch_unwind(|| held_state(regs.rcx, regs.rdx)) else {
        return;
    };
    CALLS.with(|c| c.borrow_mut().push((regs.ret, regs.rcx, h, p)));
    regs.ret = AFTER.load(Ordering::Relaxed) as u64;
}

unsafe extern "C" fn returned(_rax: u64, slot: *mut u64) {
    let Some((ret, ac, h, p)) = CALLS.with(|c| c.borrow_mut().pop()) else {
        std::process::abort();
    };
    // SAFETY: the stub's return-address slot.
    unsafe { *slot = ret };
    let _ = std::panic::catch_unwind(|| {
        // SAFETY: `ac` was checked in `held_state` for this call.
        unsafe { hold(ac, h, p) };
    });
}

/// The heading and pitch the auto-centre at `ac` follows, when its update is to be held
/// (flag 0, the player in a vehicle, the mode says so).
fn held_state(ac: u64, flag: u64) -> Option<(f32, f32)> {
    if !mode().holds(LAST_MOVE_US.load(Ordering::Relaxed), now_us()) || flag & 0xff != 0 || !ptr_ok(ac) || !in_vehicle()
    {
        return None;
    }
    // SAFETY: `ac + 0xd8` / `ac + 0xe0` point at the current heading and pitch (the
    // auto-centre's layout in this build), each checked.
    let (h, p) = unsafe {
        let h_ptr = ((ac + 0xd8) as *const u64).read_unaligned();
        let p_ptr = ((ac + 0xe0) as *const u64).read_unaligned();
        if !ptr_ok(h_ptr) || !ptr_ok(p_ptr) {
            return None;
        }
        ((h_ptr as *const f32).read_unaligned(), (p_ptr as *const f32).read_unaligned())
    };
    (h.is_finite() && p.is_finite()).then_some((h, p))
}

/// A damped spring (0x1c bytes) at rest at `val`.
///
/// # Safety
/// `spring` is one.
unsafe fn reset_spring(spring: *mut u8, val: f32) {
    // SAFETY: the caller's.
    unsafe {
        spring.cast::<f32>().write_unaligned(val);
        spring.add(0x04).cast::<f32>().write_unaligned(0.0);
        spring.add(0x10).cast::<f32>().write_unaligned(val);
        spring.add(0x18).cast::<f32>().write_unaligned(1.0);
    }
}

/// The auto-centre's outputs held at `(h, p)`, its springs at rest.
///
/// # Safety
/// `ac` is the live auto-centre whose update just returned.
unsafe fn hold(ac: u64, h: f32, p: f32) {
    let out = [h, p, 0.0f32, 0.0f32];
    // SAFETY: the caller's; the output pointer is checked before use.
    unsafe {
        let out_ptr = ((ac + 0xe8) as *const u64).read_unaligned();
        if ptr_ok(out_ptr) {
            (out_ptr as *mut [f32; 4]).write_unaligned(out);
        }
        let a = ac as *mut u8;
        a.add(0xf0).cast::<[f32; 4]>().write_unaligned(out);
        reset_spring(a.add(0x48), 0.0);
        reset_spring(a.add(0x64), 0.0);
        reset_spring(a.add(0x80), h);
        reset_spring(a.add(0x9c), p);
        a.add(0x178).cast::<f32>().write_unaligned(0.0);
    }
}

/// The local player sits in a vehicle (in play: no menu, pause or map).
fn in_vehicle() -> bool {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 || crate::mouselook::menu_or_paused().is_some() {
        return false;
    }
    // SAFETY: the installed camera hook owns this build-specific base.
    unsafe { occupied_vehicle(base).is_some() }
}

// The seat reader needs a recognized image even with stick look or auto-centre on.
static DRIVING_BASE: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn configure_driving(base: usize) {
    let enabled = std::env::var("LARP_KEYBOARD_DRIVING").ok()
        .or_else(|| crate::modules::gameinput::setting("keyboard_driving", "LARP_KEYBOARD_DRIVING"))
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true"));
    DRIVING_BASE.store(if enabled { base } else { 0 }, Ordering::Release);
    if enabled {
        tracing::info!("keyboard driving enabled for car and boat driver seats");
    }
}

pub(crate) fn driving() -> bool {
    let base = DRIVING_BASE.load(Ordering::Acquire);
    base != 0 && crate::mouselook::menu_or_paused_at(base).is_none()
        && unsafe { player_seat(base) == Seat::Driver }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Seat {
    #[default]
    None,
    Driver,
    AircraftPilot,
    Passenger,
}

unsafe fn occupied_vehicle(base: usize) -> Option<(u64, u64)> {
    unsafe {
        let player = ((base + LOCAL_PLAYER) as *const u64).read_unaligned();
        if !ptr_ok(player) || ((player + 0x30) as *const u8).read() != ENTITY_TYPE_PED {
            return None;
        }
        let handle = ((player + 0x9c) as *const u32).read_unaligned();
        vehicle_ped_is_in(base, handle).map(|veh| (player, veh))
    }
}

unsafe fn player_seat(base: usize) -> Seat {
    unsafe {
        match occupied_vehicle(base) {
            None => Seat::None,
            Some((player, veh)) if !is_driver_of(base, veh, player) => Seat::Passenger,
            Some((_, veh)) if is_aircraft(veh) => Seat::AircraftPilot,
            Some(_) => Seat::Driver,
        }
    }
}

unsafe fn ecs_slot_ptr_with_size(
    ent_idx: usize,
    stride: usize,
    map: u64,
    pools: u64,
    comp_id: usize,
) -> Option<(u64, u64)> {
    if ent_idx == INVALID_HANDLE_IDX as usize
        || !(1..=512).contains(&stride)
        || comp_id >= stride
        || !ptr_ok_u16(map)
        || !ptr_ok(pools)
    {
        return None;
    }
    // SAFETY: pointer-shaped tables, the component below the stride.
    unsafe {
        let slot = (map as *const u16)
            .add(ent_idx * stride + comp_id)
            .read_unaligned();
        if slot == 0xffff {
            return None;
        }
        let pool_base = ((pools + (comp_id * 16) as u64) as *const u64).read_unaligned();
        let elem_size = ((pools + (comp_id * 16 + 8) as u64) as *const u64).read_unaligned();
        if !ptr_ok(pool_base) || !(1..=0x4_0000).contains(&elem_size) {
            return None;
        }
        let comp = pool_base.checked_add(u64::from(slot).checked_mul(elem_size)?)?;
        ptr_ok(comp).then_some((comp, elem_size))
    }
}

unsafe fn ped_comp_with_size(base: usize, ped_handle: u32, comp_id: usize) -> Option<(u64, u64)> {
    if (ped_handle & 0x003e_0000) != 0x0006_0000 {
        return None;
    }
    // SAFETY: `.data` globals of the image.
    unsafe {
        let stride = ((base + PED_COMP_STRIDE) as *const u32).read_unaligned() as usize;
        let map = ((base + PED_COMP_MAP) as *const u64).read_unaligned();
        let pools = ((base + PED_COMP_POOLS) as *const u64).read_unaligned();
        ecs_slot_ptr_with_size(
            (ped_handle & INVALID_HANDLE_IDX) as usize,
            stride,
            map,
            pools,
            comp_id,
        )
    }
}

unsafe fn ped_from_pool_ref(base: usize, ped_ref: u32) -> Option<u64> {
    let idx = ped_ref & INVALID_HANDLE_IDX;
    if idx == INVALID_HANDLE_IDX {
        return None;
    }
    // SAFETY: the ped pool (a `.data` global), its fields pointer-checked.
    unsafe {
        let mut pool = ((base + PED_POOL) as *const u64).read_unaligned();
        if !ptr_ok(pool) {
            pool = ((base + ENTITY_POOL_PED) as *const u64).read_unaligned();
        }
        if !ptr_ok(pool) {
            return None;
        }
        let storage = (pool as *const u64).read_unaligned();
        let elem_size = u64::from(((pool + 0x08) as *const u32).read_unaligned());
        let flags_ptr = ((pool + 0x28) as *const u64).read_unaligned();
        let occ_mask = ((pool + 0x30) as *const u32).read_unaligned();
        if !ptr_ok(storage)
            || !ptr_ok(flags_ptr)
            || occ_mask == 0
            || !(1..=0x4_0000).contains(&elem_size)
        {
            return None;
        }
        let flag = ((flags_ptr + u64::from(idx) * 4) as *const u32).read_unaligned();
        if (flag & occ_mask) != occ_mask || (flag & 0x07fe_0000) != (ped_ref & 0xfffe_0000) {
            return None;
        }
        let ped = storage.checked_add(u64::from(idx).checked_mul(elem_size)?)?;
        (ptr_ok(ped) && ((ped + 0x30) as *const u8).read() == ENTITY_TYPE_PED).then_some(ped)
    }
}

unsafe fn vehicle_ped_is_in(base: usize, ped_handle: u32) -> Option<u64> {
    // SAFETY: the player checked a ped, then its vehicle components.
    unsafe {
        if let Some((comp, size)) = ped_comp_with_size(base, ped_handle, PED_COMP_VEHICLE)
            && size >= 0x8a0
        {
            let flags = ((comp + 0x10) as *const u32).read_unaligned();
            let veh = ((comp + 0x898) as *const u64).read_unaligned();
            if flags & PED_IN_VEHICLE_BIT != 0
                && ptr_ok(veh)
                && ((veh + 0x30) as *const u8).read() == ENTITY_TYPE_VEHICLE
            {
                return Some(veh);
            }
        }
        if let Some((comp, size)) = ped_comp_with_size(base, ped_handle, PED_COMP_VEH_ALT)
            && size > 0xdb2
            && ((comp + 0xdb2) as *const u8).read() & 1 != 0
        {
            let veh = ((comp + 0xda0) as *const u64).read_unaligned();
            if ptr_ok(veh) && ((veh + 0x30) as *const u8).read() == ENTITY_TYPE_VEHICLE {
                return Some(veh);
            }
        }
        None
    }
}

unsafe fn veh_seat_comp(base: usize, veh_handle: u32) -> Option<(u64, u64)> {
    if (veh_handle & 0x003e_0000) != 0x0004_0000 {
        return None;
    }
    let ent_idx = (veh_handle & INVALID_HANDLE_IDX) as usize;
    let type_idx = ((veh_handle >> 17) & 0x1f) as usize;
    // SAFETY: the registry, in the image's `.data` (32 entries).
    unsafe {
        let reg = base + GLOBAL_COMP_REGISTRY + type_idx * GLOBAL_COMP_REG_STRIDE;
        let stride = ((reg + 0x14) as *const u32).read_unaligned() as usize;
        let comp_slot = ((reg + VEH_SEAT_COMP_SLOT_OFF) as *const u8).read() as usize;
        if comp_slot == 0xff {
            return None;
        }
        let map = ((reg + 0x20) as *const u64).read_unaligned();
        let pools = ((reg + 0x30) as *const u64).read_unaligned();
        ecs_slot_ptr_with_size(ent_idx, stride, map, pools, comp_slot)
    }
}

unsafe fn is_driver_of(base: usize, veh: u64, player: u64) -> bool {
    // SAFETY: the vehicle's seat manager (`seat_comp + 0x40`) and its driver's ped.
    unsafe {
        let veh_handle = ((veh + 0x9c) as *const u32).read_unaligned();
        let Some((seat_comp, size)) = veh_seat_comp(base, veh_handle) else {
            return false;
        };
        if size <= 0x40 { return false; }
        let seat_mgr = seat_comp + 0x40;
        let driver_seat = (seat_mgr as *const u8).read() as usize;
        if driver_seat > 0x0f || size < 0x88 + driver_seat as u64 * 4 {
            return false;
        }
        let ped_ref = ((seat_mgr + 0x44 + (driver_seat * 4) as u64) as *const u32).read_unaligned();
        ped_from_pool_ref(base, ped_ref) == Some(player)
    }
}

unsafe fn is_aircraft(veh: u64) -> bool {
    let veh = veh & !0x0f;
    if !ptr_ok(veh) {
        return false;
    }
    // SAFETY: the vehicle's model info, pointer-checked.
    unsafe {
        let model_info = ((veh + 0x20) as *const u64).read_unaligned();
        if !ptr_ok(model_info)
            || ((model_info + 0x99) as *const u8).read() & MODEL_TYPE_MASK != MODEL_TYPE_VEHICLE
        {
            return false;
        }
        let veh_type = ((model_info + VEH_MODEL_TYPE_OFF) as *const u32).read_unaligned();
        veh_type <= 6 && (VEH_TYPE_AIRCRAFT_MASK >> veh_type) & 1 != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_seat_follows_the_driver_slot_and_occupied_ped_reference() {
        let registry = GLOBAL_COMP_REGISTRY + 2 * GLOBAL_COMP_REG_STRIDE;
        let mut image = vec![0u8; registry + GLOBAL_COMP_REG_STRIDE];
        let base = image.as_ptr() as usize;
        let mut peds = vec![0u8; 2 * 0x100];
        let ped_ref = 0x0046_0000u32;
        let player = peds.as_ptr() as u64;
        peds[0x30] = ENTITY_TYPE_PED;
        peds[0x130] = ENTITY_TYPE_PED;
        write_u32(&mut peds, 0x9c, ped_ref);
        write_u64(&mut image, LOCAL_PLAYER, player);
        let occupied = 1u32 << 31;
        let flags = [occupied | ped_ref; 2];
        let mut pool = vec![0u8; 0x38];
        write_u64(&mut pool, 0, player);
        write_u32(&mut pool, 8, 0x100);
        write_u64(&mut pool, 0x28, flags.as_ptr() as u64);
        write_u32(&mut pool, 0x30, occupied);
        write_u64(&mut image, PED_POOL, pool.as_ptr() as u64);

        #[repr(align(16))]
        struct Vehicle([u8; 0xa0]);
        let mut vehicle = Vehicle([0; 0xa0]);
        let mut model = vec![0u8; 0x1e0];
        model[0x99] = MODEL_TYPE_VEHICLE;
        vehicle.0[0x30] = ENTITY_TYPE_VEHICLE;
        write_u64(&mut vehicle.0, 0x20, model.as_ptr() as u64);
        write_u32(&mut vehicle.0, 0x9c, 0x0004_0000);
        let mut link = vec![0u8; 0x900];
        write_u64(&mut link, 0x898, vehicle.0.as_ptr() as u64);
        let stride = PED_COMP_VEHICLE + 1;
        let mut map = vec![0xffffu16; stride];
        map[PED_COMP_VEHICLE] = 0;
        let mut pools = vec![0u64; stride * 2];
        pools[2 * PED_COMP_VEHICLE] = link.as_ptr() as u64;
        pools[2 * PED_COMP_VEHICLE + 1] = link.len() as u64;
        write_u32(&mut image, PED_COMP_STRIDE, stride as u32);
        write_u64(&mut image, PED_COMP_MAP, map.as_ptr() as u64);
        write_u64(&mut image, PED_COMP_POOLS, pools.as_ptr() as u64);

        let mut seats = vec![0u8; 0xc4];
        seats[0x40] = 1; // The driver occupies slot 1 of this layout.
        let driver_ref = 0x40 + 0x44 + 4;
        write_u32(&mut seats, driver_ref, ped_ref);
        let seat_map = [0u16];
        let seat_pool = [seats.as_ptr() as u64, seats.len() as u64];
        write_u32(&mut image, registry + 0x14, 1);
        write_u64(&mut image, registry + 0x20, seat_map.as_ptr() as u64);
        write_u64(&mut image, registry + 0x30, seat_pool.as_ptr() as u64);

        // SAFETY: all tables and pointees above outlive these reads.
        unsafe {
            assert_eq!(player_seat(base), Seat::None);
            write_u32(&mut link, 0x10, PED_IN_VEHICLE_BIT);
            assert_eq!(player_seat(base), Seat::Driver);
            write_u32(&mut model, VEH_MODEL_TYPE_OFF as usize, 14);
            assert_eq!(player_seat(base), Seat::Driver);
            write_u32(&mut model, VEH_MODEL_TYPE_OFF as usize, 1);
            assert_eq!(player_seat(base), Seat::AircraftPilot);
            write_u32(&mut seats, driver_ref, ped_ref | 1);
            assert_eq!(player_seat(base), Seat::Passenger);
            write_u32(&mut seats, driver_ref, INVALID_HANDLE_IDX);
            assert_eq!(player_seat(base), Seat::Passenger);
        }
    }

    fn write_u64(buf: &mut [u8], off: usize, val: u64) {
        buf[off..off + 8].copy_from_slice(&val.to_ne_bytes());
    }

    fn write_u32(buf: &mut [u8], off: usize, val: u32) {
        buf[off..off + 4].copy_from_slice(&val.to_ne_bytes());
    }

    #[test]
    fn auto_holds_for_1_5_s_after_the_mouse_moves() {
        assert_eq!(AutoCenter::parse(None), AutoCenter::Auto);
        assert_eq!(AutoCenter::parse(Some(" ON ")), AutoCenter::On);
        assert_eq!(AutoCenter::parse(Some("1")), AutoCenter::On);
        assert_eq!(AutoCenter::parse(Some("0")), AutoCenter::Off);
        assert!(!AutoCenter::On.holds(100, 200));
        assert!(AutoCenter::Off.holds(0, 10_000_000));
        // No mouse motion yet: the title centres.
        assert!(!AutoCenter::Auto.holds(0, 500_000));
        assert!(AutoCenter::Auto.holds(1_000_000, 2_499_999));
        assert!(!AutoCenter::Auto.holds(1_000_000, 2_500_000));
    }
}
