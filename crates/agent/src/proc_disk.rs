//! Root filesystem capacity and Linux I/O pressure.
//!
//! Split out of `proc` for length, along one of that module's real seams --
//! this is the only part of it that calls `statvfs` rather than parsing a
//! `/proc` pseudofile. It once read all of `/proc/self/mountinfo` every tick
//! to find the row mounted at `/` and then asked about `/` -- the answer was
//! the question (90 KB a tick on .33, roadmap M2), so it asks about `/`. The names stay reachable as `proc::*` (re-exported
//! there) because that is the path every caller and test already uses.

use crate::proc::Usage;

/// `(total, available)` bytes of the filesystem holding `path`. A `CStr`, so
/// asking costs no allocation: the root is asked every tick.
#[must_use]
pub fn statvfs_bytes(path: &std::ffi::CStr) -> Option<(u64, u64)> {
    unsafe {
        let mut st: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(path.as_ptr(), &raw mut st) != 0 {
            return None;
        }
        let frsize = st.f_frsize as u64;
        // `fsblkcnt_t` is u32 on macOS and u64 on Linux: widened on one,
        // taken as-is on the other.
        #[cfg(target_os = "macos")]
        let (blocks, bavail) = (u64::from(st.f_blocks), u64::from(st.f_bavail));
        #[cfg(not(target_os = "macos"))]
        let (blocks, bavail) = (st.f_blocks, st.f_bavail);
        Some((blocks * frsize, bavail * frsize))
    }
}

#[must_use]
pub fn get_disk() -> Usage {
    if let Some((total, free)) = statvfs_bytes(c"/") {
        Usage::new(total, total.saturating_sub(free))
    } else {
        Usage::default()
    }
}

/// Recent share of time with any task or all non-idle tasks stalled on I/O.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IoPressure {
    pub some_avg10: f32,
    pub full_avg10: f32,
}

#[cfg(target_os = "linux")]
#[must_use]
pub fn get_io_pressure() -> Option<IoPressure> {
    parse_io_pressure(&std::fs::read_to_string("/proc/pressure/io").ok()?)
}

#[cfg(not(target_os = "linux"))]
#[must_use]
pub const fn get_io_pressure() -> Option<IoPressure> {
    None
}

#[cfg(any(target_os = "linux", test))]
fn parse_io_pressure(input: &str) -> Option<IoPressure> {
    let avg10 = |kind| {
        let mut fields = input.lines().find_map(|line| {
            let mut fields = line.split_whitespace();
            (fields.next()? == kind).then_some(fields)
        })?;
        let value = fields
            .find_map(|field| field.strip_prefix("avg10="))?
            .parse::<f32>()
            .ok()?;
        (0.0..=100.0).contains(&value).then_some(value)
    };
    Some(IoPressure {
        some_avg10: avg10("some")?,
        full_avg10: avg10("full")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn io_pressure_uses_the_ten_second_averages() {
        assert_eq!(
            parse_io_pressure(
                "some avg10=37.67 avg60=48.05 avg300=45.34 total=2036872021\n\
                 full avg10=33.98 avg60=44.72 avg300=42.50 total=1935921918\n"
            ),
            Some(IoPressure {
                some_avg10: 37.67,
                full_avg10: 33.98,
            })
        );
        assert!(parse_io_pressure("some avg10=0.00").is_none());
        assert!(parse_io_pressure("some avg10=NaN\nfull avg10=0.00").is_none());
    }
}
