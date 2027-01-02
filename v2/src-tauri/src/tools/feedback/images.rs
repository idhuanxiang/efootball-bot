pub(super) fn spend_image_budget(used: &mut u64, bytes: u64, max_bytes: u64) -> bool {
    let Some(total) = used.checked_add(bytes).filter(|n| *n <= max_bytes) else {
        return false;
    };
    *used = total;
    true
}


