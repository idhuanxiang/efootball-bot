use std::ffi::c_void;
#[no_mangle]
#[inline(never)]
pub unsafe extern "system" fn scope_bridge(get: unsafe extern "system" fn(u32,*mut c_void)->u32, out:*mut c_void)->u32 {
    let rc=get(0,out);
    std::hint::black_box(rc)
}
