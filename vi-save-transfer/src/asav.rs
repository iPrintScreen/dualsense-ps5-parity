//! The game's own storage of a save file (`ASAV`, header 0x170 bytes):
//! plain (flags 0, a raw LZ4 block, as LARP's converted slots), or as the
//! game writes it on PS5 and Xbox (flags 0x180): the LZ4 block with PKCS#7
//! padding under AES-256-CTR, then a 32-byte HMAC-SHA-256 trailer over the
//! header and the ciphertext. The key, counter and HMAC states are the
//! game's, as published by alfizari.

use aes::cipher::{KeyIvInit, StreamCipher};
use sha2::digest::generic_array::GenericArray;

use crate::saves::{header_checksum, put_u32, u32_at, Result, HEADER};

const ENCRYPTED: u32 = 0x80;
const INTEGRITY: u32 = 0x100;
const TAG: usize = 32;

const KEY: [u8; 32] = [
    0x76, 0xa1, 0x50, 0x74, 0xd1, 0xda, 0xee, 0xa8, 0x7a, 0x1d, 0x19, 0xef, 0xac, 0x61, 0xe8, 0xba,
    0xb3, 0xcc, 0xe5, 0xa1, 0x96, 0x58, 0xc5, 0xf5, 0xcb, 0x99, 0x8d, 0x22, 0x61, 0x91, 0x9e, 0xb2,
];
const COUNTER: [u8; 16] = [
    0x63, 0x70, 0xed, 0xc3, 0xc5, 0x8a, 0xa5, 0x6e, 0xaa, 0xc4, 0x55, 0x0b, 0x68, 0x55, 0x6e, 0x06,
];
/// SHA-256 states after the HMAC key's inner and outer pads.
const INNER: [u32; 8] = [0x4710EAAA, 0x037CCC2C, 0x6F0951E4, 0xF47E5CAB, 0x4336B48A, 0xD406CCBD, 0xFFB06142, 0x3AB12B69];
const OUTER: [u32; 8] = [0x249F1D72, 0x38AF7FB4, 0xFB751A8B, 0x18CC9974, 0x1983CA88, 0x9600194A, 0x1F423665, 0x81B17751];

fn ctr(data: &mut [u8]) {
    ctr::Ctr128BE::<aes::Aes256>::new(&KEY.into(), &COUNTER.into()).apply_keystream(data);
}

/// SHA-256 of `msg` continued from `state`, which has taken one 64-byte block.
fn sha256_from(mut state: [u32; 8], msg: &[u8]) -> [u8; 32] {
    let total = 64 + msg.len();
    let mut tail = msg[msg.len() / 64 * 64..].to_vec();
    tail.push(0x80);
    while tail.len() % 64 != 56 {
        tail.push(0);
    }
    tail.extend_from_slice(&((total as u64) * 8).to_be_bytes());
    for chunk in msg[..msg.len() / 64 * 64].chunks_exact(64).chain(tail.chunks_exact(64)) {
        sha2::compress256(&mut state, &[*GenericArray::from_slice(chunk)]);
    }
    let mut out = [0u8; 32];
    for (o, w) in out.chunks_exact_mut(4).zip(state) {
        o.copy_from_slice(&w.to_be_bytes());
    }
    out
}

fn tag(covered: &[u8]) -> [u8; 32] {
    sha256_from(OUTER, &sha256_from(INNER, covered))
}

/// The `JSAV` body of an `ASAV` file, plain or encrypted, checked: header
/// checksum, trailer, padding and sizes.
pub fn open(rec: &[u8]) -> Result<Vec<u8>> {
    if rec.len() < HEADER || &rec[..4] != b"ASAV" {
        return Err("not a GTA VI save (no ASAV header)".into());
    }
    if u32_at(rec, 0x160) != header_checksum(rec) {
        return Err("the save's header checksum is wrong".into());
    }
    let flags = u32_at(rec, 0x10);
    let clear = (u32_at(rec, 0x18) as usize).checked_sub(HEADER).ok_or("bad header")?;
    let size = (u32_at(rec, 0x1c) as usize).checked_sub(HEADER).ok_or("bad header")?;
    let end = u32_at(rec, 0x168) as usize;
    let comp = match flags {
        0 => rec.get(HEADER..HEADER + clear).ok_or("the save is cut short")?.to_vec(),
        f if f == ENCRYPTED | INTEGRITY => {
            let ct = rec.get(HEADER..end.checked_sub(TAG).ok_or("bad header")?).ok_or("the save is cut short")?;
            if tag(&rec[..end - TAG]) != rec[end - TAG..end] {
                return Err("the save's integrity trailer does not match".into());
            }
            let mut plain = ct.to_vec();
            ctr(&mut plain);
            let pad = *plain.last().ok_or("empty save")? as usize;
            if pad == 0 || pad > 16 || plain.len() < pad || plain[plain.len() - pad..].iter().any(|&b| b as usize != pad) {
                return Err("the save's padding is wrong".into());
            }
            plain.truncate(plain.len() - pad);
            if plain.len() != clear {
                return Err("the save's stored size does not match".into());
            }
            plain
        }
        f => return Err(format!("unknown save storage (flags {f:#x})")),
    };
    let body = lz4_flex::block::decompress(&comp, size).map_err(|e| format!("cannot unpack the save: {e}"))?;
    if body.len() < 4 || &body[..4] != b"JSAV" {
        return Err("the unpacked save is not JSAV".into());
    }
    Ok(body)
}

/// `hdr` (its names and fields already set) and `body` stored the way the
/// game stores them: compressed, encrypted, checksummed and signed.
pub fn seal(mut hdr: Vec<u8>, body: &[u8]) -> Result<Vec<u8>> {
    let comp = lz4_flex::block::compress(body);
    if lz4_flex::block::decompress(&comp, body.len()).map_err(|e| e.to_string())? != body {
        return Err("LZ4 round trip failed".into());
    }
    let pad = 16 - comp.len() % 16;
    let mut ct = comp.clone();
    ct.extend(std::iter::repeat(pad as u8).take(pad));
    ctr(&mut ct);
    let end = HEADER + ct.len() + TAG;
    put_u32(&mut hdr, 0x10, ENCRYPTED | INTEGRITY);
    put_u32(&mut hdr, 0x18, (HEADER + comp.len()) as u32);
    put_u32(&mut hdr, 0x1c, (HEADER + body.len()) as u32);
    put_u32(&mut hdr, 0x168, end as u32);
    let sum = header_checksum(&hdr);
    put_u32(&mut hdr, 0x160, sum);
    let mut rec = hdr;
    rec.extend_from_slice(&ct);
    let t = tag(&rec);
    rec.extend_from_slice(&t);
    if open(&rec)? != body {
        return Err("the encrypted save does not read back".into());
    }
    Ok(rec)
}
