//! USB playback of the title's mono controller-speaker mix.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicUsize, Ordering};

use windows_sys::Win32::System::{
    Diagnostics::Debug::FlushInstructionCache,
    Memory::{PAGE_EXECUTE_READ, VirtualProtect},
    Threading::GetCurrentProcess,
};

const FRAME: usize = 256;
const BACKLOG: usize = 2048;
const MANAGER: usize = 0xa92_4088;
const CREATE_GROUP: usize = 0x180_e380;
const REGISTER_GROUP: usize = 0x58f_baa0;
const INIT: usize = 0x1d2_dda2;
const INIT_BYTES: &[u8] = &[0xe8, 0x89, 0x52, 0xf8, 0x03];
const FALLBACK: usize = 0x4de_69cf;
const FALLBACK_BYTES: &[u8] = &[0xbf, 2, 0, 0, 0, 0xe9, 0xdf, 0xfd, 0xff, 0xff];
const SEND: usize = 0x4de_6bbd;
const SEND_BYTES: &[u8] = &[0x83, 0xfd, 6, 0x0f, 0x84, 0xf6, 3, 0, 0];
const LOOKUP_TABLE: usize = 0x674_f470;
const SPEAKER_SLOT: usize = LOOKUP_TABLE + (6 - 2) * 4;
const SLOT_BYTES: &[u8] = &[0xa7, 0x7e, 0x69, 0xfe];
const DISPATCH: usize = 0x0b9_a2aa;
const DISPATCH_BYTES: &[u8] = &[0x66, 0x41, 0x89, 0x8e, 0x82, 3, 0, 0];

static BASE: AtomicUsize = AtomicUsize::new(0);
static INSTALLED: AtomicBool = AtomicBool::new(false);
static ENDPOINT: AtomicBool = AtomicBool::new(false);
static HID_READY: AtomicBool = AtomicBool::new(false);
static SELECTED: AtomicI32 = AtomicI32::new(-1);
static GROUP: AtomicUsize = AtomicUsize::new(0);
static GROUP_ID: AtomicI32 = AtomicI32::new(-1);
static GAIN: AtomicU32 = AtomicU32::new(0);
static QUEUE: Mutex<VecDeque<f32>> = Mutex::new(VecDeque::new());
static ROUTE_LOCK: Mutex<()> = Mutex::new(());

fn queue() -> std::sync::MutexGuard<'static, VecDeque<f32>> {
    QUEUE.lock().unwrap_or_else(|error| error.into_inner())
}

fn gain(text: Option<&str>) -> f32 {
    let db = text
        .and_then(|value| value.trim().parse::<f32>().ok())
        .filter(|db| db.is_finite())
        .unwrap_or(-6.0);
    10.0_f32.powf(db.clamp(-24.0, 6.0) / 20.0)
}

pub(super) fn installed() -> bool {
    INSTALLED.load(Ordering::Acquire)
}

fn update_route() {
    let _guard = ROUTE_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let id = if ENDPOINT.load(Ordering::Acquire) && HID_READY.load(Ordering::Acquire) {
        GROUP_ID.load(Ordering::Acquire)
    } else {
        -1
    };
    if SELECTED.swap(id, Ordering::AcqRel) != id && id < 0 {
        queue().clear();
    }
}

pub(super) fn wants_hid() -> bool {
    installed() && ENDPOINT.load(Ordering::Acquire) && GROUP_ID.load(Ordering::Acquire) >= 0
}

pub(super) fn hid_ready(ready: bool) {
    if HID_READY.swap(ready, Ordering::AcqRel) != ready {
        update_route();
    }
}

pub(super) struct Endpoint(bool);

impl Endpoint {
    pub(super) fn start(rate: u32, channels: usize) -> Self {
        let enabled = installed() && rate == 48_000 && channels == 4;
        ENDPOINT.store(enabled, Ordering::Release);
        update_route();
        Self(enabled)
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        if self.0 {
            ENDPOINT.store(false, Ordering::Release);
            hid_ready(false);
            update_route();
        }
    }
}

/// Updates only the speaker fields in the common USB output payload.
pub(super) fn set_hid(block: &mut [u8], enabled: bool) {
    block[0] |= 0x80;
    block[7] = (block[7] & !0x30) | if enabled { 0x30 } else { 0 };
    if enabled {
        block[0] |= 0x20;
        block[5] = 0x64;
    }
}

/// Copies one completed mono mix block. The output hook owns the title buffers.
pub(super) unsafe fn capture(group: usize) {
    if SELECTED.load(Ordering::Acquire) < 0 || GROUP.load(Ordering::Acquire) != group {
        return;
    }
    let samples = unsafe { *((group + 0x670) as *const *const f32) };
    if samples.is_null() || unsafe { *((group + 0x7d0) as *const u32) } != 1 {
        return;
    }
    let samples = unsafe { std::slice::from_raw_parts(samples, FRAME) };
    let mut ring = queue();
    if SELECTED.load(Ordering::Acquire) >= 0 {
        if ring.is_empty() && samples.iter().all(|sample| *sample == 0.0) {
            return;
        }
        let over = (ring.len() + FRAME).saturating_sub(BACKLOG);
        ring.drain(..over);
        ring.extend(samples);
    }
}

pub(super) fn queued() -> usize {
    if SELECTED.load(Ordering::Acquire) < 0 {
        0
    } else {
        queue().len()
    }
}

pub(super) fn render(out: &mut [f32], channels: usize) {
    if channels != 4 || SELECTED.load(Ordering::Acquire) < 0 {
        return;
    }
    let gain = f32::from_bits(GAIN.load(Ordering::Relaxed));
    let mut ring = queue();
    let frames = (out.len() / channels).min(ring.len());
    for (frame, sample) in out.chunks_exact_mut(channels).zip(ring.drain(..frames)) {
        frame[1] = if sample.is_finite() {
            (sample * gain).clamp(-1.0, 1.0)
        } else {
            0.0
        };
    }
}

unsafe extern "system" fn init_groups() {
    let base = BASE.load(Ordering::Acquire);
    // The displaced call must always run, including if installation was rolled back.
    let original: unsafe extern "system" fn() = unsafe { std::mem::transmute(base + 0x5cb_3030) };
    unsafe { original() };
    if !installed() {
        return;
    }
    GROUP_ID.store(-1, Ordering::Release);
    GROUP.store(0, Ordering::Release);
    update_route();

    let manager = unsafe { *((base + MANAGER) as *const usize) };
    if manager == 0 || unsafe { *((manager + 0x12d0) as *const u32) } >= 18 {
        return;
    }
    let capacity = unsafe { *((manager + 0x10) as *const u32) };
    let count_before = unsafe { *((manager + 0x14) as *const u32) };
    if count_before >= capacity || unsafe { *((manager + 0x18) as *const usize) } == 0 {
        return;
    }
    let create: unsafe extern "system" fn(usize, *const u8, u32, u8, u8, i32) -> usize =
        unsafe { std::mem::transmute(base + CREATE_GROUP) };
    let register: unsafe extern "system" fn(usize, usize) =
        unsafe { std::mem::transmute(base + REGISTER_GROUP) };
    let group = unsafe { create(manager, c"DualSense Speaker".as_ptr().cast(), 1, 1, 0, -1) };
    if group == 0 {
        return;
    }
    let groups = unsafe { *((manager + 0x18) as *const usize) };
    let count = unsafe { *((manager + 0x14) as *const u32) };
    let Some(offset) = group.checked_sub(groups) else {
        return;
    };
    if groups == 0 || offset % 0x820 != 0 || offset / 0x820 >= count as usize {
        return;
    }
    unsafe { register(manager, group) };
    GROUP.store(group, Ordering::Release);
    GROUP_ID.store((offset / 0x820) as i32, Ordering::Release);
    update_route();
}

fn displacement(from: usize, to: usize) -> Result<[u8; 4], String> {
    i32::try_from(to as i64 - from as i64)
        .map(i32::to_le_bytes)
        .map_err(|_| "speaker branch is out of range".into())
}

fn jump(from: usize, to: usize, width: usize, opcode: u8) -> Result<Vec<u8>, String> {
    let mut code = vec![0x90; width];
    code[0] = opcode;
    code[1..5].copy_from_slice(&displacement(from + 5, to)?);
    Ok(code)
}

fn selector_code() -> Vec<u8> {
    // mov rax, &SELECTED; mov eax, [rax]; test eax, eax
    let mut code = vec![0x48, 0xb8];
    code.extend_from_slice(&(&SELECTED as *const AtomicI32 as u64).to_le_bytes());
    code.extend_from_slice(&[0x8b, 0x00, 0x85, 0xc0]);
    code
}

/// Installs only on the verified title build, before any title code runs.
pub(super) unsafe fn install(base: usize, size: usize) -> Result<(), String> {
    if std::env::var("LARP_DS_SPEAKER").is_ok_and(|value| value.trim() == "0") {
        return Ok(());
    }
    let sites = [
        (INIT, INIT_BYTES),
        (FALLBACK, FALLBACK_BYTES),
        (SEND, SEND_BYTES),
        (SPEAKER_SLOT, SLOT_BYTES),
        (DISPATCH, DISPATCH_BYTES),
    ];
    for (site, expected) in sites {
        if site + expected.len() > size
            || unsafe { std::slice::from_raw_parts((base + site) as *const u8, expected.len()) }
                != expected
        {
            return Err(format!(
                "controller speaker signature mismatch at {site:#x}"
            ));
        }
    }
    BASE.store(base, Ordering::Release);
    GAIN.store(
        gain(std::env::var("LARP_DS_SPEAKER_GAIN").ok().as_deref()).to_bits(),
        Ordering::Relaxed,
    );
    queue().reserve(BACKLOG);

    let page =
        larp_loader::near_data(base + LOOKUP_TABLE, 4096).map_err(|error| error.to_string())?;
    let (initial, fallback, send, lookup, dispatch) =
        (page, page + 64, page + 128, page + 192, page + 256);

    let mut init_code = vec![0xff, 0x25, 0, 0, 0, 0];
    init_code.extend_from_slice(&(init_groups as *const () as u64).to_le_bytes());

    let mut fallback_code = vec![0x9c, 0x50]; // pushfq; push rax
    fallback_code.extend(selector_code());
    // Choose selector 2 or 6 without changing registers used by the caller.
    fallback_code.extend_from_slice(&[0xbf, 2, 0, 0, 0, 0x78, 5, 0xbf, 6, 0, 0, 0, 0x58, 0x9d]);
    fallback_code.extend(jump(
        fallback + fallback_code.len(),
        base + 0x4de_67b8,
        5,
        0xe9,
    )?);

    let mut send_code = vec![0x83, 0xfd, 6, 0x75, 23, 0x50]; // Non-speaker voices take the stock path.
    send_code.extend(selector_code());
    send_code.extend_from_slice(&[0x58, 0x79, 5]); // Active speaker uses the ordinary group send.
    send_code.extend(jump(send + send_code.len(), base + 0x4de_6fbc, 5, 0xe9)?);
    send_code.extend(jump(
        send + send_code.len(),
        base + SEND + SEND_BYTES.len(),
        5,
        0xe9,
    )?);

    let mut lookup_code = selector_code();
    lookup_code.extend_from_slice(&[0x79, 2, 0x31, 0xc0, 0xc3]); // Return stock zero if unavailable.

    let mut dispatch_code = vec![0x9c, 0x50]; // The stock group-ID store does not change flags.
    dispatch_code.extend(selector_code());
    dispatch_code.extend_from_slice(&[0x78, 8, 0x41, 0xc6, 0x86, 0x94, 3, 0, 0, 6]);
    dispatch_code.extend_from_slice(&[0x58, 0x9d]);
    dispatch_code.extend_from_slice(DISPATCH_BYTES);
    dispatch_code.extend(jump(
        dispatch + dispatch_code.len(),
        base + DISPATCH + DISPATCH_BYTES.len(),
        5,
        0xe9,
    )?);

    for (dst, code) in [
        (initial, init_code),
        (fallback, fallback_code),
        (send, send_code),
        (lookup, lookup_code),
        (dispatch, dispatch_code),
    ] {
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), dst as *mut u8, code.len()) };
    }
    let mut old = 0;
    if unsafe { VirtualProtect(page as _, 4096, PAGE_EXECUTE_READ, &mut old) } == 0 {
        return Err("could not make speaker code executable".into());
    }
    unsafe { FlushInstructionCache(GetCurrentProcess(), page as _, 4096) };

    let replacements = [
        jump(base + INIT, initial, INIT_BYTES.len(), 0xe8)?,
        jump(base + FALLBACK, fallback, FALLBACK_BYTES.len(), 0xe9)?,
        jump(base + SEND, send, SEND_BYTES.len(), 0xe9)?,
        displacement(base + LOOKUP_TABLE, lookup)?.to_vec(),
        jump(base + DISPATCH, dispatch, DISPATCH_BYTES.len(), 0xe9)?,
    ];
    for (index, &(site, expected)) in sites.iter().enumerate() {
        if let Err(error) =
            unsafe { larp_loader::patch(base + site, expected, &replacements[index]) }
        {
            for (&(site, expected), replacement) in sites[..index].iter().zip(&replacements).rev() {
                unsafe { larp_loader::patch(base + site, replacement, expected) }
                    .map_err(|error| format!("speaker patch rollback failed: {error}"))?;
            }
            return Err(error.to_string());
        }
    }
    INSTALLED.store(true, Ordering::Release);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speaker_gain_defaults_and_rejects_invalid_numbers() {
        assert_eq!(gain(Some("0")), 1.0);
        assert_eq!(gain(Some("NaN")), gain(None));
        assert_eq!(gain(Some("99")), gain(Some("6")));
    }

    #[test]
    fn usb_speaker_output_preserves_trigger_and_motor_controls() {
        let mut report = [0; 47];
        report[0] = 0x0f;
        report[10] = 0x21;
        set_hid(&mut report, true);
        assert_eq!((report[0], report[7], report[10]), (0xaf, 0x30, 0x21));
        set_hid(&mut report, false);
        assert_eq!((report[7], report[10]), (0, 0x21));
    }
}
