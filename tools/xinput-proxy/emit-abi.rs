//! Emit the legacy C comparison build's private view of the Rust ABI.
//! The shipping DLL and host do not need this build step.
#[path = "../../rust/xinput-proxy/src/pad_abi.rs"]
mod abi;
use abi::*;
use std::mem::offset_of;
fn main() {
    let mut header = format!(r#"#pragma once
#include <stdint.h>
#include <stddef.h>
#include <windows.h>
#define PAD_SHM_NAME L{SHM_NAME:?}
#define PAD_SHM_MAGIC {MAGIC}u
#define PAD_SHM_VERSION {VERSION}u
#define PAD_FLAG_ACTIVE {FLAG_ACTIVE}u
#define PAD_FLAG_READY {FLAG_READY}u
#define PAD_FLAG_PANIC {FLAG_PANIC}u
#define PAD_TARGET_GLOBAL {TARGET_GLOBAL}u
#define PAD_TARGET_CN {TARGET_CN}u
#define PAD_TARGET_ALL {TARGET_ALL}u
#define PAD_HEARTBEAT_TIMEOUT_MS {HEARTBEAT_TIMEOUT_MS}
#define PAD_HEARTBEAT_TIMEOUT_MIN_MS {HEARTBEAT_TIMEOUT_MIN_MS}
#define PAD_HEARTBEAT_TIMEOUT_MAX_MS {HEARTBEAT_TIMEOUT_MAX_MS}
#define PROXY_CALL_STATE 1
#define PROXY_CALL_QUERY 2
#define PROXY_CALL_VIBRATION 3
#pragma pack(push,1)
typedef struct PadSharedV1 {{
"#);
    macro_rules! fields {
        ($($field:ident => $decl:literal, $name:ident;)+) => {
            $(header.push_str(concat!("    ", $decl, ";\n"));)+
            header.push_str("} PadSharedV1;\n#pragma pack(pop)\n");
            header.push_str(&format!("typedef char abi_size[(sizeof(PadSharedV1)=={STRUCT_SIZE})?1:-1];\n"));
            $(header.push_str(&format!("typedef char abi_{0}[(offsetof(PadSharedV1,{0})=={1})?1:-1];\n",
                stringify!($name), offset_of!(PadSharedV1,$field)));)+
        };
    }
    fields! {
        magic => "uint32_t magic", magic;
        version => "uint32_t version", version;
        struct_size => "uint32_t structSize", structSize;
        seq => "volatile LONG64 seq", seq;
        heartbeat_ms => "volatile LONG64 heartbeatMs", heartbeatMs;
        writer_pid => "uint32_t writerPid", writerPid;
        flags => "uint32_t flags", flags;
        target_mask => "uint32_t targetMask", targetMask;
        buttons => "uint16_t buttons", buttons;
        left_trigger => "uint8_t leftTrigger", leftTrigger;
        right_trigger => "uint8_t rightTrigger", rightTrigger;
        thumb_lx => "int16_t thumbLX", thumbLX;
        thumb_ly => "int16_t thumbLY", thumbLY;
        thumb_rx => "int16_t thumbRX", thumbRX;
        thumb_ry => "int16_t thumbRY", thumbRY;
        proxy_seen_ms => "volatile LONG64 proxySeenMs", proxySeenMs;
        proxy_pid => "uint32_t proxyPid", proxyPid;
        proxy_calls => "volatile LONG proxyCalls", proxyCalls;
        proxy_flags => "uint32_t proxyFlags", proxyFlags;
        reserved => "uint32_t reserved[8]", reserved;
    }
    std::fs::write(std::env::args_os().nth(1).expect("output header"), header).unwrap();
}
