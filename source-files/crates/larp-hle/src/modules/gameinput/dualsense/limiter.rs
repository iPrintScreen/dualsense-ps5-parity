//! The Adaptive Speed Limiter, as the PS5 build has it.
//!
//! Both builds' driving routine (PS5 `0x370cd00`, Xbox `0x14381fd30`) ends
//! the same way: the vehicle's navigation component holds a target speed
//! (+0x460 PS5, +0x470 Xbox), set from the road while the player's
//! "limit speed" control flag (0x20) is on, and the title's speed
//! controller (`0x64e920` / `0x1454155c0`) caps the gas to it and adds
//! brake above it. What only the PS5 has is the gate that turns the flag
//! on (`0x370ce19`..`0x370cee1`); at that point the Xbox build calls the
//! gate's kill-switch lookup and drops its answer, then stamps the
//! re-arm time (+0x114) as the PS5 does when the gate fails. The call is
//! redirected here ([`stub`]), and the gate runs as on the PS5:
//!
//! - the setting: the menu's Adaptive Speed Limiter (+0x27c of the PS5's
//!   settings); here a DualSense being open, unless
//!   `LARP_DS_SPEED_LIMITER=0` ([`super::limiter_setting`]; the notch
//!   follows it, as on the PS5);
//! - the vehicle's driving object (+8 of the state) has its script flag
//!   +0x14d set; accelerate below 0.88 and no brake; state +0x28 clear;
//!   the vehicle's slot-18 component without bit 0x10 of +0x12; and the
//!   re-arm time clear (the title clears it 1750 ms after it was set);
//! - the kill switch: on the PS5, while the system its lookup names is
//!   active, the gate also needs two globals to differ; the Xbox build has
//!   no counterpart of them (nothing there writes or compares them), so
//!   the lookup is called, as the Xbox code does, and not held against it.
//!
//! When it passes, the flag goes on, the controls update runs, and the
//! PS5's output block for a frame with the limiter on (`0x370cee9`..,
//! `bl` = 1) sets the gas; the title then resumes at its target-speed cap
//! (`0x14381ff77`). When it fails, the Xbox code runs as it was (the stamp,
//! the controls update, the output block with `bl` = 0, which is the
//! Xbox's own).

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

/// The kill-switch lookup's call in the Xbox driving routine, and where the
/// routine reaches its target-speed cap.
const CALL_SITE: usize = 0x381_fee6;
const CALL: [u8; 5] = [0xe8, 0xa5, 0x75, 0x78, 0x01];
const RESUME: usize = 0x381_ff77;
const COOLDOWN_RESUME: usize = 0x381_fef4;
const COOLDOWN_TAIL: [u8; 14] = [
    0x48, 0x89, 0xf9, 0x89, 0xae, 0x14, 0x01, 0x00, 0x00, 0xe8, 0x87, 0x62, 0x5f, 0xff,
];
const ROUTE_CALL: usize = 0x2e1_6648;
const ROUTE_SPEED: usize = 0x312_05e0;
const ROUTE_BYTES: [u8; 5] = [0xe8, 0x93, 0x9f, 0x30, 0];
const SPEED_CONTROL_CALL: usize = 0x2e1_681c;
const SPEED_CONTROL: usize = 0x541_55c0;
const SPEED_CONTROL_BYTES: [u8; 5] = [0xe8, 0x9f, 0xed, 0x5f, 0x02];
const DRIVE_CALL: usize = 0x381_e39f;
const DRIVE: usize = 0x381_fd30;
const DRIVE_BYTES: [u8; 5] = [0xe8, 0x8c, 0x19, 0, 0];
const LOCAL_PLAYER: usize = 0xab5_6e38;
const DRIVER: usize = 0x4eb_3750;
const NOTCH_START: f32 = 0.69;
const KICKDOWN: f32 = 0.88;
/// The title functions the PS5 gate and its output block call, in the Xbox
/// build (PS5 in brackets).
const KILL_SWITCH: usize = 0x4fa_7490; // 0x370dac0
const VEHICLE_SLOT_18: usize = 0x505_72a0; // 0x28bdb0
const SET_FLAG: usize = 0x1a7_b4d0; // 0x370ca00
const UPDATE_CONTROLS: usize = 0x2e1_6180; // 0x370d2f0
const DRIVER_CHECK: usize = 0x4fe_3840; // 0x73b180
const VEHICLE_CHECK: usize = 0x4eb_36c0; // 0xdf6560
const NAVIGATION: usize = 0x4db_7a10; // 0x174910

type Drive = extern "system" fn(usize, usize, f32, f32, *mut f32, *mut f32, *mut f32);
type RouteSpeed = extern "system" fn(usize, u8, *mut f32);
type SpeedControl = extern "system" fn(usize, usize, f32, f32, u8, u8, u8);
type Plain = extern "system" fn() -> u8;
type Lookup = extern "system" fn(u32) -> usize;
type SetFlag = extern "system" fn(usize, u32, u8);
type Update = extern "system" fn(usize);
type Check = extern "system" fn(usize, u8) -> u8;
type CheckId = extern "system" fn(u32, u8) -> u8;

static BASE: AtomicUsize = AtomicUsize::new(0);
/// `RESUME` in the image, for [`stub`].
static RESUME_AT: AtomicUsize = AtomicUsize::new(0);
static COOLDOWN_AT: AtomicUsize = AtomicUsize::new(0);
static ROUTE_HOLD_READY: AtomicBool = AtomicBool::new(false);
static RAW_R2: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());
static DETENT: AtomicBool = AtomicBool::new(false);

thread_local! {
    static HOLD_CONTROLS: Cell<Option<usize>> = const { Cell::new(None) };
    static ROUTE_REQUEST: Cell<Option<f32>> = const { Cell::new(None) };
    static APPLIED_TARGET: Cell<Option<f32>> = const { Cell::new(None) };
}

#[repr(u8)]
enum GateResult {
    Stock,
    Limiting,
    Rearming,
}

pub(in crate::modules::gameinput) fn record_r2(raw: Option<f32>) {
    RAW_R2.store(raw.unwrap_or(f32::NAN).to_bits(), Ordering::Relaxed);
    if raw.is_none() {
        DETENT.store(false, Ordering::Relaxed);
    }
}

pub(in crate::modules::gameinput) fn record_r2_effect(report: &[u8; 47]) {
    if report[0] & 0x04 != 0 {
        let zones = u16::from_le_bytes([report[11], report[12]]) & 0x3ff;
        DETENT.store(report[10] == 0x21 && zones == 1 << 7, Ordering::Relaxed);
    }
}
/// For `LARP_DS_LOG`: whether the limiter held in the last driving frame,
/// the navigation target then (f32 bits), and the kill switch's answer.
static HELD: AtomicBool = AtomicBool::new(false);
static TARGET: AtomicU32 = AtomicU32::new(0);
static KILL: AtomicBool = AtomicBool::new(false);

/// What the driving routine holds where it is redirected, as [`stub`]
/// passes it.
#[repr(C)]
struct Frame {
    gas: *mut f32,
    brake: *mut f32,
    out: *mut f32,
    accelerate: f32,
    braking: f32,
}

/// Redirects the kill-switch call.
///
/// # Safety
/// The image of `crate::mouselook::BUILD` is mapped at `base` and no title
/// code runs yet.
pub(super) unsafe fn install(base: usize) -> Result<(), String> {
    BASE.store(base, Ordering::Release);
    RESUME_AT.store(base + RESUME, Ordering::Release);
    // SAFETY: this routine runs only after the title image is identified.
    let cooldown_tail = unsafe {
        std::slice::from_raw_parts((base + CALL_SITE + CALL.len()) as *const u8, COOLDOWN_TAIL.len())
    };
    if cooldown_tail != COOLDOWN_TAIL {
        return Err("adaptive speed limiter: unexpected cooldown continuation".into());
    }
    COOLDOWN_AT.store(base + COOLDOWN_RESUME, Ordering::Release);
    // SAFETY: the caller's; every call pattern is checked before replacement.
    unsafe {
        larp_loader::call_site(base + CALL_SITE, &CALL, stub as *const () as usize)
            .map_err(|error| error.to_string())?;
        larp_loader::call_site(base + ROUTE_CALL, &ROUTE_BYTES, route_speed as *const () as usize)
            .map_err(|error| error.to_string())?;
        larp_loader::call_site(base + SPEED_CONTROL_CALL, &SPEED_CONTROL_BYTES, speed_control as *const () as usize)
            .map_err(|error| error.to_string())?;
        larp_loader::call_site(base + DRIVE_CALL, &DRIVE_BYTES, drive as *const () as usize)
            .map_err(|error| error.to_string())?;
    }
    ROUTE_HOLD_READY.store(true, Ordering::Release);
    Ok(())
}

/// The last frame's limiter state, the navigation target in m/s (`None`
/// while there is none) and the kill switch, for `LARP_DS_LOG`.
pub(super) fn state() -> (bool, Option<f32>, bool) {
    let target = f32::from_bits(TARGET.load(Ordering::Relaxed));
    (HELD.load(Ordering::Relaxed), (0.0..f32::MAX).contains(&target).then_some(target), KILL.load(Ordering::Relaxed))
}

fn at<T>(offset: usize) -> T {
    let address = BASE.load(Ordering::Acquire) + offset;
    // SAFETY: `T` is the type of the title function at `offset` (above).
    unsafe { std::mem::transmute_copy(&address) }
}

/// At the call: the state (rsi), the controls (rdi), the gas, brake and
/// output slots (r15, r14, rbx) and the accelerate and brake values (xmm7,
/// xmm6) go to [`gate`]. A frame it did not take returns to the routine,
/// as the call would; a frame it took leaves for the target-speed cap.
#[unsafe(naked)]
extern "system" fn stub() {
    core::arch::naked_asm!(
        "sub rsp, 0x48",
        "mov [rsp + 0x20], r15",
        "mov [rsp + 0x28], r14",
        "mov [rsp + 0x30], rbx",
        "movss [rsp + 0x38], xmm7",
        "movss [rsp + 0x3c], xmm6",
        "mov rcx, rsi",
        "mov rdx, rdi",
        "lea r8, [rsp + 0x20]",
        "call {gate}",
        "add rsp, 0x48",
        "cmp al, {rearming}",
        "je 3f",
        "cmp al, {limiting}",
        "je 2f",
        "ret",
        "2:",
        "add rsp, 8",
        "jmp qword ptr [rip + {resume}]",
        "3:",
        "mov rcx, rdi",
        "add rsp, 8",
        "jmp qword ptr [rip + {cooldown}]",
        gate = sym gate,
        resume = sym RESUME_AT,
        cooldown = sym COOLDOWN_AT,
        rearming = const GateResult::Rearming as u8,
        limiting = const GateResult::Limiting as u8,
    )
}

/// The PS5 gate for one driving frame; true when it held and the frame is
/// done up to the target-speed cap.
extern "system" fn gate(state: usize, controls: usize, frame: *const Frame) -> u8 {
    // The call the Xbox code makes here, made as it was.
    let kill = at::<Plain>(KILL_SWITCH)() != 0;
    KILL.store(kill, Ordering::Relaxed);
    // SAFETY: the routine's own state, controls and slots, live for the
    // frame; the calls are the title's, on its thread, with the arguments
    // the PS5 code gives them.
    let frame = unsafe { &*frame };
    let eligible = unsafe {
        super::limiter_setting() && pedals(frame.accelerate, frame.braking) && driving_vehicle(state).is_some()
    };
    HELD.store(false, Ordering::Relaxed);
    if !eligible {
        return GateResult::Stock as u8;
    }
    // SAFETY: as above. Keep the current timestamp so the title can clear it.
    if unsafe { *((state + 0x114) as *const u32) } != 0 {
        return GateResult::Rearming as u8;
    }
    HELD.store(true, Ordering::Relaxed);
    let hold = ROUTE_HOLD_READY.load(Ordering::Acquire)
        && DETENT.load(Ordering::Relaxed) && hold_band(raw_r2()) && frame.accelerate > 0.0;
    let previous = HOLD_CONTROLS.replace(hold.then_some(controls));
    ROUTE_REQUEST.set(None);
    APPLIED_TARGET.set(None);
    // SAFETY: as above. Only our own synchronous controls update is scoped.
    unsafe {
        at::<SetFlag>(SET_FLAG)(controls, 0x20, 1);
        at::<Update>(UPDATE_CONTROLS)(controls);
        HOLD_CONTROLS.set(previous);
        if let Some(target) = APPLIED_TARGET.get() {
            TARGET.store(target.to_bits(), Ordering::Relaxed);
            if *((controls + 0x44) as *const u8) == 1 {
                let brake = *((controls + 0x3c) as *const f32);
                if (0.0..=1.0).contains(&brake) && frame.brake.read().is_finite() {
                    *frame.brake = (*frame.brake).max(brake);
                }
            }
        }
        output(state, controls, frame);
    }
    GateResult::Limiting as u8
}

/// The local driver's eligibility, before the pedal and re-arm checks.
///
/// # Safety
/// As [`gate`].
unsafe fn driving_vehicle(state: usize) -> Option<u32> {
    // SAFETY: the caller's.
    unsafe {
        if state == 0 {
            return None;
        }
        let driving = *((state + 8) as *const usize);
        if driving == 0 || *((driving + 0x14d) as *const u8) != 1
            || *((state + 0x28) as *const u8) != 0
        {
            return None;
        }
        let vehicle = *((driving + 8) as *const usize) & !0xf;
        let player = *at::<*const usize>(LOCAL_PLAYER);
        if vehicle == 0 || player == 0 {
            return None;
        }
        let id = *((vehicle + 0x9c) as *const u32);
        if at::<Lookup>(DRIVER)(id) != player {
            return None;
        }
        let target = match at::<Lookup>(NAVIGATION)(id) {
            0 => f32::MAX,
            n => *((n + 0x470) as *const f32),
        };
        TARGET.store(target.to_bits(), Ordering::Relaxed);
        let slot = at::<Lookup>(VEHICLE_SLOT_18)(id);
        (slot == 0 || *((slot + 0x12) as *const u8) & 0x10 == 0).then_some(id)
    }
}

fn raw_r2() -> f32 {
    f32::from_bits(RAW_R2.load(Ordering::Relaxed))
}

fn hold_band(raw: f32) -> bool {
    (NOTCH_START..KICKDOWN).contains(&raw)
}

fn kickdown_pedals(raw: f32, accelerate: f32, braking: f32) -> bool {
    (KICKDOWN..=1.0).contains(&raw) && (0.80..=1.0).contains(&accelerate)
        && braking.is_finite() && braking <= 0.0
}

fn route_target(request: f32, route: Option<f32>) -> Option<f32> {
    let route = route.filter(|&speed| speed.is_finite() && speed > 0.0 && speed < f32::MAX)?;
    (request.is_finite() && request > 0.0 && request < f32::MAX).then(|| request.min(route))
}

extern "system" fn route_speed(route: usize, interpolate: u8, out: *mut f32) {
    at::<RouteSpeed>(ROUTE_SPEED)(route, interpolate, out);
    if HOLD_CONTROLS.get().is_some() && !out.is_null() {
        // SAFETY: the title initialized this output before calling the route lookup.
        ROUTE_REQUEST.set(Some(unsafe { *out }));
    }
}

extern "system" fn speed_control(
    vehicle: usize, result: usize, current: f32, request: f32,
    first: u8, second: u8, third: u8,
) {
    let mut target = request;
    if let Some(controls) = HOLD_CONTROLS.get()
        && let Some(cap) = route_target(request, ROUTE_REQUEST.get())
    {
        target = cap;
        APPLIED_TARGET.set(Some(cap));
        // SAFETY: the scoped update just stored its request in this live object.
        unsafe { *((controls + 0xac) as *mut f32) = cap };
    }
    at::<SpeedControl>(SPEED_CONTROL)(vehicle, result, current, target, first, second, third);
}

extern "system" fn drive(
    state: usize, controls: usize, accelerate: f32, braking: f32,
    gas: *mut f32, brake: *mut f32, out: *mut f32,
) {
    let input = if ROUTE_HOLD_READY.load(Ordering::Acquire)
        && super::limiter_setting() && DETENT.load(Ordering::Relaxed)
        && kickdown_pedals(raw_r2(), accelerate, braking)
        // SAFETY: these are the original driving routine's arguments.
        && unsafe { driving_vehicle(state).is_some() }
    {
        1.0
    } else {
        accelerate
    };
    at::<Drive>(DRIVE)(state, controls, input, braking, gas, brake, out);
}

/// As compared there: brake at or below 0 and accelerate below 0.88 (a NaN
/// fails both).
fn pedals(accelerate: f32, braking: f32) -> bool {
    0.0 >= braking && 0.88 > accelerate
}

/// The PS5's output block for a frame with the limiter on (`0x370cee9`,
/// `bl` = 1): only while the controls hold a pedal state (+0x44), the gas
/// takes the controls' (bounded by the accelerate value where the driver
/// checks pass). Route hold may also supply the native controller's brake request.
///
/// # Safety
/// As [`gate`].
unsafe fn output(state: usize, controls: usize, frame: &Frame) {
    // SAFETY: the caller's.
    unsafe {
        if *((controls + 0x44) as *const u8) != 1 {
            return;
        }
        let pedal = *((controls + 0x38) as *const f32);
        let flags = *((controls + 0x204) as *const u32);
        let gas = if flags & 0x20004 != 0 {
            pedal
        } else {
            let link = *((*((state + 8) as *const usize) + 8) as *const usize);
            let vehicle = link & !0xf;
            let bounded = at::<Check>(DRIVER_CHECK)(vehicle, 0) == 0
                || at::<CheckId>(VEHICLE_CHECK)(*((vehicle + 0x9c) as *const u32), 0) != 0;
            if bounded { lesser(frame.accelerate, pedal) } else { pedal }
        };
        *frame.gas = gas;
        *frame.out = *frame.brake;
    }
}

/// `vminss a, b`: `a` when below `b`, else `b` (also when either is NaN).
fn lesser(a: f32, b: f32) -> f32 {
    if a < b { a } else { b }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pedals_as_compared() {
        assert!(pedals(0.7, 0.0));
        assert!(pedals(0.0, -0.1));
        assert!(!pedals(0.88, 0.0));
        assert!(!pedals(0.5, 0.01));
        assert!(!pedals(f32::NAN, 0.0));
        assert!(!pedals(0.5, f32::NAN));
    }

    #[test]
    fn lesser_is_vminss() {
        assert_eq!(lesser(0.3, 0.6), 0.3);
        assert_eq!(lesser(0.6, 0.3), 0.3);
        assert_eq!(lesser(f32::NAN, 0.3), 0.3);
        assert!(lesser(0.3, f32::NAN).is_nan());
    }

    #[test]
    fn the_notch_holds_the_unscaled_route_speed() {
        assert!(hold_band(0.702));
        assert!(!hold_band(0.68));
        assert!(!hold_band(0.88));
        assert_eq!(route_target(31.88, Some(23.63)), Some(23.63));
        assert_eq!(route_target(15.0, Some(23.63)), Some(15.0));
        assert_eq!(route_target(31.88, None), None);
        assert_eq!(route_target(31.88, Some(f32::MAX)), None);
        assert_eq!(route_target(31.88, Some(0.0)), None);
    }

    #[test]
    fn kickdown_requires_a_physical_push_and_no_brake() {
        assert!(kickdown_pedals(0.88, 0.85, 0.0));
        assert!(!kickdown_pedals(0.87, 0.85, 0.0));
        assert!(!kickdown_pedals(0.91, 0.85, 0.1));
        assert!(!kickdown_pedals(0.91, 0.0, 0.0));
    }

    #[test]
    fn call_signatures_reach_the_original_routines() {
        for (site, bytes, target) in [
            (CALL_SITE, CALL, KILL_SWITCH),
            (SPEED_CONTROL_CALL, SPEED_CONTROL_BYTES, SPEED_CONTROL),
            (ROUTE_CALL, ROUTE_BYTES, ROUTE_SPEED),
            (DRIVE_CALL, DRIVE_BYTES, DRIVE),
        ] {
            let rel = i32::from_le_bytes(bytes[1..].try_into().unwrap());
            assert_eq!((site + 5).wrapping_add_signed(rel as isize), target);
        }
    }
}
