#![no_std]
#![no_main]

use core::{arch::global_asm, ptr};
use sha2::{Digest, Sha256};
use tekmar_tn4_firmware as _;

global_asm!(include_str!("start.S"), options(raw));

const HASH: u32 = u32::from_le_bytes(*b"HASH");
const DUMP: u32 = u32::from_le_bytes(*b"DUMP");
const DONE: u32 = u32::from_le_bytes(*b"DONE");
const FLASH_BYTES: usize = 256 * 1024;
const VECTORS: usize = 64;

unsafe extern "C" {
    #[link_name = "__inspect_user_flash_tail"]
    static USER_FLASH_TAIL: [u8; FLASH_BYTES - VECTORS];
}

#[repr(C)]
struct Mailbox {
    command: u32,
    length: u32,
    nonce: [u8; 16],
    done: u32,
    hashed_bytes: u32,
    echoed_nonce: [u8; 16],
    digest: [u8; 32],
    vectors: [u8; VECTORS],
}

// The ARM entry masks interrupts and establishes the user-flash vector map.
#[unsafe(no_mangle)]
extern "C" fn inspect(job: &mut Mailbox, vectors: &[u8; VECTORS]) {
    let length = job.length as usize;
    if !(VECTORS..=FLASH_BYTES).contains(&length)
        || !(job.command == HASH || (job.command == DUMP && length == FLASH_BYTES))
    {
        return;
    }
    // This linker-defined object covers physical user flash following the vectors.
    let Some(rest) = (unsafe { &USER_FLASH_TAIL }).get(..length - VECTORS) else {
        return;
    };
    let mut hash = Sha256::new();
    hash.update(vectors);
    hash.update(rest);
    job.digest = hash.finalize().into();
    if job.command == DUMP {
        job.vectors = *vectors;
    }
    job.hashed_bytes = job.length;
    job.echoed_nonce = job.nonce;
    unsafe { ptr::write_volatile(&raw mut job.done, DONE) };
}
