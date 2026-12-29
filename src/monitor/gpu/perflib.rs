use std::collections::HashMap;

use windows::Win32::Foundation::{
    ERROR_INSUFFICIENT_BUFFER, ERROR_MORE_DATA, ERROR_NOT_ENOUGH_MEMORY, HANDLE,
};
use windows::Win32::System::Performance::{
    PERF_COUNTER_DATA, PERF_COUNTER_HEADER, PERF_COUNTER_IDENTIFIER, PERF_DATA_HEADER,
    PERF_INSTANCE_HEADER, PERF_MULTI_INSTANCES, PERF_MULTIPLE_INSTANCES, PERF_NO_UNIQUE_ID,
    PerfAddCounters, PerfCloseQueryHandle, PerfOpenQueryHandle, PerfQueryCounterData,
};
use windows::core::{GUID, PCWSTR};

// GPU Engine / Utilization Percentage, the same PERF_100NSEC_TIMER used by PDH.
// The provider uses unique IDs for individual process/adapter/engine instances.
const GPU_ENGINE: GUID = GUID::from_u128(0x978c167d_4764_4d9c_9824_14747351dc81);
const UTILIZATION: u32 = 2;

#[repr(C)]
struct Request {
    counter: PERF_COUNTER_IDENTIFIER,
    // The wildcard instance name immediately follows the identifier, padded to 8 bytes.
    name: [u16; 4],
}

pub(super) struct Counters {
    handle: HANDLE,
    buffer: Vec<u64>,
    previous: HashMap<u32, (i64, u64)>,
}

impl Drop for Counters {
    fn drop(&mut self) {
        unsafe { PerfCloseQueryHandle(self.handle) };
    }
}

impl Counters {
    pub(super) fn open() -> Option<Self> {
        let mut handle = HANDLE::default();
        if unsafe { PerfOpenQueryHandle(PCWSTR::null(), &mut handle) } != 0 {
            return None;
        }
        let query = Self {
            handle,
            buffer: Vec::new(),
            previous: HashMap::new(),
        };
        let mut request = Request {
            counter: PERF_COUNTER_IDENTIFIER {
                CounterSetGuid: GPU_ENGINE,
                Size: size_of::<Request>() as u32,
                CounterId: UTILIZATION,
                InstanceId: PERF_NO_UNIQUE_ID as u32,
                ..Default::default()
            },
            name: [b'*' as u16, 0, 0, 0],
        };
        let status = unsafe {
            PerfAddCounters(
                handle,
                &raw mut request.counter,
                size_of::<Request>() as u32,
            )
        };
        (status == 0 && request.counter.Status == 0).then_some(query)
    }

    pub(super) fn sample(&mut self, add: impl FnMut(&[u16], f64)) -> Option<()> {
        let data = collect(self.handle, &mut self.buffer)?;
        let mut bytes = data;
        // SAFETY: These PerfLib headers contain only integers and integer newtypes.
        let header = unsafe { take::<PERF_DATA_HEADER>(&mut bytes)? };
        let counter = unsafe { take::<PERF_COUNTER_HEADER>(&mut bytes)? };
        if header.dwNumCounters != 1
            || header.dwTotalSize as usize != data.len()
            || counter.dwSize as usize != data.len() - size_of::<PERF_DATA_HEADER>()
            || counter.dwStatus != 0
            || counter.dwType != PERF_MULTIPLE_INSTANCES
        {
            return None;
        }
        let instances = unsafe { take::<PERF_MULTI_INSTANCES>(&mut bytes)? };
        if instances.dwTotalSize as usize != bytes.len() + size_of::<PERF_MULTI_INSTANCES>() {
            return None;
        }
        accumulate(
            &mut self.previous,
            bytes,
            instances.dwInstances,
            header.PerfTime100NSec,
            add,
        )
    }
}

fn accumulate(
    previous: &mut HashMap<u32, (i64, u64)>,
    mut bytes: &[u8],
    count: u32,
    now: i64,
    mut add: impl FnMut(&[u16], f64),
) -> Option<()> {
    for _ in 0..count {
        let (id, name, ticks) = instance(&mut bytes)?;
        if id == PERF_NO_UNIQUE_ID as u32 {
            return None;
        }
        if let Some((last, previous)) = previous.insert(id, (now, ticks)) {
            if last == now {
                // Duplicate instance IDs cannot be matched reliably across samples.
                return None;
            }
            if now > last && ticks > previous {
                let elapsed = now.abs_diff(last);
                add(
                    name,
                    100.0 * (ticks - previous).min(elapsed) as f64 / elapsed as f64,
                );
            }
        }
    }
    // Match PDH's two-sample semantics. Never carry a departed process into a new interval.
    previous.retain(|_, (time, _)| *time == now);
    bytes.is_empty().then_some(())
}

fn collect(handle: HANDLE, buffer: &mut Vec<u64>) -> Option<&[u8]> {
    for _ in 0..3 {
        let mut actual = 0;
        let capacity = u32::try_from(size_of_val(buffer.as_slice())).ok()?;
        let pointer = (!buffer.is_empty()).then_some(buffer.as_mut_ptr().cast());
        let status = unsafe { PerfQueryCounterData(handle, pointer, capacity, &mut actual) };
        if status == 0 && actual <= capacity && actual != 0 {
            // The aligned backing store is initialized and the OS returned this many bytes.
            return Some(unsafe {
                std::slice::from_raw_parts(buffer.as_ptr().cast(), actual as usize)
            });
        }
        if ![
            ERROR_INSUFFICIENT_BUFFER.0,
            ERROR_NOT_ENOUGH_MEMORY.0,
            ERROR_MORE_DATA.0,
        ]
        .contains(&status)
            || actual <= capacity
        {
            return None;
        }
        let words = (actual as usize).div_ceil(size_of::<u64>());
        buffer.try_reserve_exact(words - buffer.len()).ok()?;
        buffer.resize(words, 0);
    }
    None
}

// Only for PerfLib POD records with no invalid bit patterns. Variable-sized records
// include their header in Size. Validate lengths before advancing to the next field.
unsafe fn take<T: Copy>(bytes: &mut &[u8]) -> Option<T> {
    let header = bytes.split_off(..size_of::<T>())?;
    Some(unsafe { header.as_ptr().cast::<T>().read_unaligned() })
}

fn instance<'a>(bytes: &mut &'a [u8]) -> Option<(u32, &'a [u16], u64)> {
    // SAFETY: Both record headers consist exclusively of DWORDs.
    let info = unsafe { take::<PERF_INSTANCE_HEADER>(bytes)? };
    let length = (info.Size as usize).checked_sub(size_of::<PERF_INSTANCE_HEADER>())?;
    let name = bytes.split_off(..length)?;
    // SAFETY: All bit patterns are valid UTF-16 code units. Reject any misalignment.
    let (prefix, units, suffix) = unsafe { name.align_to::<u16>() };
    if !prefix.is_empty() || !suffix.is_empty() {
        return None;
    }
    let name = &units[..units.iter().position(|&ch| ch == 0)?];
    let data = unsafe { take::<PERF_COUNTER_DATA>(bytes)? };
    if data.dwDataSize != 8 || data.dwSize as usize != size_of::<PERF_COUNTER_DATA>() + 8 {
        return None;
    }
    let ticks = u64::from_ne_bytes(bytes.split_off(..8)?.try_into().ok()?);
    Some((info.InstanceId, name, ticks))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: u32, ticks: u64) -> [u64; 4] {
        // Header + UTF-16 "3D" + data header + 100 ns timer.
        [
            16 | (u64::from(id) << 32),
            0x0044_0033,
            8 | (16 << 32),
            ticks,
        ]
    }

    fn as_bytes(words: &[u64]) -> &[u8] {
        unsafe { std::slice::from_raw_parts(words.as_ptr().cast(), size_of_val(words)) }
    }

    #[test]
    fn timers_follow_instances_across_reordering_exits_and_resets() {
        let mut history = HashMap::new();
        let mut sample = |time, records: &[[u64; 4]]| {
            let mut total = 0.0;
            accumulate(
                &mut history,
                as_bytes(records.as_flattened()),
                records.len() as u32,
                time,
                |name, value| {
                    assert_eq!(name, &[51, 68]);
                    total += value;
                },
            )
            .unwrap();
            total
        };
        assert_eq!(sample(100, &[record(1, 100), record(2, 50)]), 0.0);
        assert_eq!(sample(300, &[record(2, 100), record(1, 120)]), 35.0);
        assert_eq!(sample(400, &[record(1, 0)]), 0.0);
        assert_eq!(sample(500, &[record(1, 180), record(2, 200)]), 100.0);
        assert_eq!(sample(100, &[record(1, 200)]), 0.0);
        assert_eq!(sample(200, &[record(1, 211)]), 11.0);
    }

    #[test]
    fn rejects_partial_or_ambiguous_instance_data() {
        let one = record(7, 80);
        let bytes = as_bytes(&one);
        for length in 0..bytes.len() {
            assert!(instance(&mut &bytes[..length]).is_none());
        }
        let mut invalid = one;
        invalid[0] = 1;
        assert!(instance(&mut as_bytes(&invalid)).is_none());
        let duplicate = [one, one];
        assert!(
            accumulate(
                &mut HashMap::new(),
                as_bytes(duplicate.as_flattened()),
                2,
                100,
                |_, _| {}
            )
            .is_none()
        );
    }
}
