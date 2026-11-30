/// Returns None when the caller needs an IDR, Some(true) when the next picture
/// must confirm recovery, and Some(false) for an already invalidated range.
pub fn invalidate_references(
    first: u64,
    last: u64,
    encoded: u64,
    dpb: u32,
    previous: &mut (u64, u64),
    mut invalidate: impl FnMut(u64) -> bool,
) -> Option<bool> {
    if first > last {
        return None;
    }
    if first >= previous.0 && last <= previous.1 {
        return Some(false);
    }
    let span = encoded.checked_sub(first)?;
    if dpb <= 1 || span >= u64::from(dpb - 1) {
        return None;
    }
    for timestamp in first..=encoded {
        if !invalidate(timestamp) {
            return None;
        }
    }
    *previous = (first, encoded);
    Some(true)
}
