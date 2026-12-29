//! Standalone Windows ABI and behavior test. Never attach to an existing writer.
#[path = "../../../rust/xinput-proxy/src/pad_abi.rs"]
mod abi;
use abi::*;
use std::{
    env,
    ffi::c_void,
    mem::{offset_of, size_of},
    os::windows::ffi::OsStrExt,
    ptr,
    sync::atomic::{fence, Ordering},
    time::Instant,
};

type Handle = *mut c_void;
#[link(name = "kernel32")]
extern "system" {
    fn CreateFileMappingW(
        file: Handle,
        sa: Handle,
        protect: u32,
        high: u32,
        low: u32,
        name: *const u16,
    ) -> Handle;
    fn MapViewOfFile(h: Handle, access: u32, high: u32, low: u32, len: usize) -> *mut PadSharedV1;
    fn GetLastError() -> u32;
    fn CloseHandle(h: Handle) -> i32;
    fn UnmapViewOfFile(p: *mut PadSharedV1) -> i32;
    fn LoadLibraryW(name: *const u16) -> Handle;
    fn FreeLibrary(h: Handle) -> i32;
    fn GetProcAddress(h: Handle, name: *const u8) -> Handle;
    fn GetTickCount64() -> u64;
    fn GetCurrentProcessorNumber() -> u32;
}
#[repr(C)]
#[derive(Default, Copy, Clone)]
struct State {
    packet: u32,
    buttons: u16,
    lt: u8,
    rt: u8,
    lx: i16,
    ly: i16,
    rx: i16,
    ry: i16,
}
type Get = unsafe extern "system" fn(u32, *mut State) -> u32;
type Set = unsafe extern "system" fn(u32, *const u32) -> u32;
type Query = unsafe extern "system" fn(u32, u32, *mut u32) -> u32;
type Enable = unsafe extern "system" fn(i32);

unsafe fn publish(p: *mut PadSharedV1, buttons: u16, lx: i16, ly: i16) {
    (*p).seq += 1;
    fence(Ordering::SeqCst);
    (*p).buttons = buttons;
    (*p).left_trigger = if buttons == 0 { 0 } else { 11 };
    (*p).right_trigger = if buttons == 0 { 0 } else { 22 };
    (*p).thumb_lx = lx;
    (*p).thumb_ly = ly;
    (*p).thumb_rx = 0;
    (*p).thumb_ry = 0;
    fence(Ordering::SeqCst);
    (*p).seq += 1;
    (*p).heartbeat_ms = GetTickCount64() as i64;
}
fn main() {
    println!("ABI size={} seq={} hb={} flags={} mask={} buttons={} lt={} rt={} lx={} ly={} rx={} ry={} seen={} calls={}",
        size_of::<PadSharedV1>(),offset_of!(PadSharedV1,seq),offset_of!(PadSharedV1,heartbeat_ms),
        offset_of!(PadSharedV1,flags),offset_of!(PadSharedV1,target_mask),offset_of!(PadSharedV1,buttons),
        offset_of!(PadSharedV1,left_trigger),offset_of!(PadSharedV1,right_trigger),offset_of!(PadSharedV1,thumb_lx),
        offset_of!(PadSharedV1,thumb_ly),offset_of!(PadSharedV1,thumb_rx),offset_of!(PadSharedV1,thumb_ry),
        offset_of!(PadSharedV1,proxy_seen_ms),offset_of!(PadSharedV1,proxy_calls));
    let mut path = env::current_exe().unwrap().with_file_name("xinput1_3.dll");
    let mut slot = None;
    let mut pass = false;
    for arg in env::args().skip(1) {
        match arg.as_str() {
            "--expect-foreign-caller" | "--expect-passthrough" => pass = true,
            "--read-slot=1_3" => slot = Some(5usize),
            "--read-slot=1_4" => slot = Some(6usize),
            _ => {
                path = arg
                    .strip_prefix("--dll=")
                    .expect("unexpected argument")
                    .into()
            }
        }
    }
    let dll: Vec<_> = std::path::absolute(path)
        .unwrap()
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    // Single process, synchronous calls. Never retain references across a DLL call.
    unsafe {
        let map = CreateFileMappingW(
            -1isize as Handle,
            ptr::null_mut(),
            4,
            0,
            STRUCT_SIZE as u32,
            NAME_WIDE.as_ptr(),
        );
        let err = GetLastError();
        assert!(!map.is_null(), "mapping failed {err}");
        if err == 183 {
            CloseHandle(map);
            panic!("Controller in use. Refusing to modify a live session.")
        }
        let p = MapViewOfFile(map, 6, 0, 0, STRUCT_SIZE);
        assert!(!p.is_null());
        p.write(PadSharedV1 {
            magic: MAGIC,
            version: VERSION,
            struct_size: STRUCT_SIZE as u32,
            writer_pid: std::process::id(),
            target_mask: TARGET_GLOBAL,
            flags: FLAG_ACTIVE | FLAG_READY,
            ..Default::default()
        });
        let h = LoadLibraryW(dll.as_ptr());
        assert!(!h.is_null(), "load failed {}", GetLastError());
        let ok = run(h, p, slot, pass);
        FreeLibrary(h);
        UnmapViewOfFile(p);
        CloseHandle(map);
        if !ok {
            std::process::exit(1)
        }
    }
}

unsafe fn run(h: Handle, p: *mut PadSharedV1, slot: Option<usize>, pass: bool) -> bool {
    macro_rules! proc_at {
        ($id:literal,$ty:ty) => {{
            let addr = GetProcAddress(h, $id as *const u8);
            assert!(!addr.is_null(), "missing ordinal {}", $id);
            std::mem::transmute::<Handle, $ty>(addr)
        }};
    }
    let get = proc_at!(2, Get);
    let set = proc_at!(3, Set);
    let caps = proc_at!(4, Query);
    let enable = proc_at!(5, Enable);
    let key = proc_at!(8, Query);
    let extended = proc_at!(100, Get);
    let (mut good, mut bad) = (0, 0);
    let mut check = |ok: bool, name: &str| {
        if ok {
            good += 1;
            println!("PASS {name}")
        } else {
            bad += 1;
            println!("FAIL {name}")
        }
    };
    check(true, "ordinals 2/3/4/5/8/100");
    let mut s = State::default();
    publish(p, 0x1000, 12345, -12345);
    let r = get(0, &mut s);
    if pass {
        check(
            !(r == 0 && s.lx == 12345 && s.buttons == 0x1000),
            "no synthetic state on passthrough",
        );
    } else {
        check(
            r == 0 && s.buttons == 0x1000 && s.lx == 12345 && s.lt == 11,
            "active snapshot",
        );
        check(get(1, &mut s) == 1167, "slot 1 disconnected");
        let before = p.read();
        if slot.is_some() { check(before.proxy_seen_ms > 0, "first read timestamp"); }
        check(
            before.proxy_calls == 1
                && before.reserved[1] == 1
                && before.reserved[4] == before.seq as u32,
            "actual sequence",
        );
        let mut info = [0u32; 8];
        check(
            caps(0, 0, info.as_mut_ptr()) == 0 && info[0] & 65535 == 257 && info[1] & 65535 != 0,
            "caps",
        );
        check(set(0, ptr::null()) == 0, "set");
        check(key(0, 0, info.as_mut_ptr()) == 1168, "keystroke");
        let after = p.read();
        check(
            after.proxy_calls == before.proxy_calls
                && after.proxy_seen_ms == before.proxy_seen_ms
                && after.reserved[4] == before.reserved[4]
                && after.reserved[1] == 1
                && after.reserved[2] == 2
                && after.reserved[3] == 1,
            "query and vibration distinct from state",
        );
        publish(p, 0x2000, -321, 456);
        let served = move |n: i32| {
            let snap = p.read();
            snap.proxy_calls == n
                && snap.reserved[1] == n as u32
                && snap.reserved[4] == snap.seq as u32
        };
        check(
            extended(0, &mut s) == 0 && s.buttons == 0x2000 && s.lx == -321 && served(2),
            "extended consumption",
        );
        publish(p, 0, 0, 0);
        ptr::write_bytes(&mut s, 255, 1);
        check(
            get(0, &mut s) == 0
                && s.buttons == 0
                && s.lt == 0
                && s.rt == 0
                && s.lx == 0
                && s.ly == 0
                && s.rx == 0
                && s.ry == 0
                && served(3),
            "neutral",
        );
        publish(p, 0x1000, 12345, -12345);
        let calls = (*p).proxy_calls;
        let seen = (*p).proxy_seen_ms;
        let unchanged = move || (*p).proxy_calls == calls && (*p).proxy_seen_ms == seen;
        let passthrough = || {
            let mut out = State::default();
            get(0, &mut out) != 0 || out.lx != 12345
        };
        (*p).heartbeat_ms = 0;
        check(passthrough(), "expired heartbeat");
        check(unchanged(), "passthrough consumption");
        publish(p, 0x1000, 12345, -12345);
        (*p).heartbeat_ms += 5000;
        check(passthrough(), "future heartbeat");
        publish(p, 0x1000, 12345, -12345);
        (*p).struct_size -= 1;
        check(passthrough(), "wrong ABI size");
        (*p).struct_size += 1;
        (*p).seq += 1;
        check(passthrough(), "odd sequence");
        (*p).seq += 1;
        publish(p, 0x1000, 12345, -12345);
        enable(0);
        check(passthrough(), "disabled");
        enable(1);
        check(unchanged(), "invalid snapshots not counted");
        publish(p, 0x1000, 12345, -12345);
        (*p).target_mask = 0x80;
        check(passthrough(), "foreign target");
        (*p).target_mask = TARGET_GLOBAL;
        publish(p, 0x1000, 12345, -12345);
        (*p).flags = 0;
        check(passthrough(), "manual play");
        (*p).flags = FLAG_ACTIVE | FLAG_PANIC;
        publish(p, 0x1000, 12345, -12345);
        check(
            get(0, &mut s) == 0
                && s.buttons == 0
                && s.lx == 0
                && s.ly == 0
                && s.lt == 0
                && s.rt == 0,
            "panic neutral",
        );
        check(served(calls + 1), "panic consumed once");
        check((*p).proxy_pid == std::process::id(), "pid");
        check((*p).proxy_seen_ms > 0, "seen");
        (*p).proxy_flags = 0x40;
        (*p).flags = FLAG_ACTIVE | FLAG_READY;
        publish(p, 0x2000, -1234, 5678);
        check(
            get(0, &mut s) == 0
                && s.buttons == 0x2000
                && s.lx == -1234
                && s.ly == 5678
                && s.rt == 22
                && served(calls + 2),
            "resume",
        );
        check((*p).proxy_flags == 0x41, "preserve flags");
        if let Some(i) = slot {
            check((*p).reserved[i] == (*p).seq as u32, "DLL sequence");
            check((*p).reserved[11 - i] == 0, "other DLL untouched");
        }
        // The C compatibility build retains its historical packet behavior.
        // Rust must honor the state-change semantics through both exports.
        if slot.is_some() {
            publish(p, 0x1000, 12345, -12345);
            let start_calls = (*p).proxy_calls;
            let rc = get(0, &mut s);
            let pressed_packet = s.packet;
            check(rc == 0 && s.buttons == 0x1000, "packet test press");
            let rc = extended(0, &mut s);
            check(rc == 0 && s.packet == pressed_packet, "same state through GetStateEx");
            publish(p, 0x1000, 12345, -12345);
            let rc = get(0, &mut s);
            check(rc == 0 && s.packet == pressed_packet && served(start_calls + 3),
                  "same payload despite changed producer sequence; receipt still recorded");
            publish(p, 0x2000, 12345, -12345);
            let rc = extended(0, &mut s);
            check(rc == 0 && s.buttons == 0x2000 && s.packet == pressed_packet.wrapping_add(1),
                  "different button advances packet");
            publish(p, 0, 0, 0);
            let rc = get(0, &mut s);
            let neutral_packet = s.packet;
            check(rc == 0 && s.buttons == 0 && neutral_packet == pressed_packet.wrapping_add(2),
                  "release advances packet");
            (*p).flags = FLAG_ACTIVE | FLAG_PANIC;
            publish(p, 0x1000, 12345, -12345);
            let rc = extended(0, &mut s);
            check(rc == 0 && s.buttons == 0 && s.lx == 0 && s.packet == neutral_packet,
                  "panic returns same neutral packet despite producer payload");
            (*p).flags = 0;
            let calls = (*p).proxy_calls;
            check(passthrough() && (*p).proxy_calls == calls,
                  "inactive stays native, no synthetic receipt");
            (*p).flags = FLAG_ACTIVE | FLAG_READY;
            publish(p, 0, 0, 0);
            let rc = get(0, &mut s);
            check(rc == 0 && s.packet == neutral_packet && served(calls + 1),
                  "native passthrough did not alter synthetic packet stream");
        }
        if let Some(path) = env::var_os("EFB_SCOPE_HELPER") {
            let path: Vec<_> = path.encode_wide().chain(Some(0)).collect();
            let helper = LoadLibraryW(path.as_ptr());
            assert!(!helper.is_null());
            let addr = GetProcAddress(helper, b"scope_bridge\0".as_ptr());
            assert!(!addr.is_null());
            let bridge: unsafe extern "system" fn(Get,*mut State)->u32 = std::mem::transmute(addr);
            let expected = |out:&State,rc| rc==0 && out.buttons==0x1000 && out.lx==12345;
            std::thread::sleep(std::time::Duration::from_millis(300));
            publish(p,0x1000,12345,-12345);
            let rc=get(0,&mut s); check(expected(&s,rc),"same-thread direct caller allowed");
            let local_packet=s.packet;
            let before=(*p).proxy_calls;
            let mut out=State::default();
            let rc=bridge(get,&mut out);
            check(!expected(&out,rc) && (*p).proxy_calls==before,"same-thread foreign caller must not inherit allowed cache");
            std::thread::sleep(std::time::Duration::from_millis(300));
            publish(p,0x1000,12345,-12345);
            let before=(*p).proxy_calls;
            let rc=bridge(get,&mut out);
            check(!expected(&out,rc) && (*p).proxy_calls==before,"same-thread foreign caller denied");
            let rc=get(0,&mut s);
            check(expected(&s,rc) && (*p).proxy_calls==before+1,"same-thread local caller must not inherit denied cache");
            if slot.is_some() {
                check(rc == 0 && s.packet == local_packet,
                      "foreign caller does not advance target virtual packet");
            }
            FreeLibrary(helper);
        }
        if env::var_os("EFB_AB_TIMING").is_some() {
            let mut errors = 0;
            for k in 0..12 {
                let b = if k % 2 == 1 { 0x1000 } else { 0x2000 };
                let lx = -1234 - k;
                publish(p, b, lx, 5678);
                let cpu = GetCurrentProcessorNumber();
                let prev = (*p).proxy_calls;
                let start = Instant::now();
                for _ in 0..10000 {
                    if get(0, &mut s) != 0
                        || s.buttons != b
                        || s.lx != lx
                        || s.ly != 5678
                        || s.rx != 0
                        || s.ry != 0
                        || s.lt != 11
                        || s.rt != 22
                        || (*p).reserved[4] != (*p).seq as u32
                    {
                        errors += 1;
                    }
                }
                let ns = start.elapsed().as_nanos() as f64 / 10000.;
                let end = GetCurrentProcessorNumber();
                if (*p).proxy_calls - prev != 10000 {
                    errors += 1;
                }
                if k >= 2 {
                    println!("cpu_start={cpu} cpu_end={end}\nread_ns={ns:.2}");
                }
            }
            check(errors == 0, "timed reads and consumption count");
        }
    }
    println!("{good} passed, {bad} failed");
    bad == 0
}
