mod perflib;

use std::mem::MaybeUninit;

use windows::Wdk::Graphics::Direct3D::{
    D3DKMT_ADAPTERTYPE, D3DKMT_CLOSEADAPTER, D3DKMT_OPENADAPTERFROMLUID, D3DKMT_QUERYADAPTERINFO,
    D3DKMTCloseAdapter, D3DKMTOpenAdapterFromLuid, D3DKMTQueryAdapterInfo, KMTQAITYPE_ADAPTERTYPE,
};
use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND, IDXGIFactory1,
};
use windows::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW,
};
use windows::core::{PCWSTR, Result, w};

use super::GpuEntry;

const COLLECT_FAILURE_LIMIT: u8 = 3;
const OPEN_RETRY_DELAY: u8 = 9;

struct Query {
    handle: PDH_HQUERY,
    counter: PDH_HCOUNTER,
    buffer: Vec<MaybeUninit<PDH_FMT_COUNTERVALUE_ITEM_W>>,
    consecutive_collect_failures: u8,
}

impl Drop for Query {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.handle) };
    }
}

impl Query {
    fn new_empty() -> Option<Self> {
        let mut handle = PDH_HQUERY::default();
        if unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut handle) } != 0 {
            return None;
        }
        Some(Self {
            handle,
            counter: PDH_HCOUNTER::default(),
            buffer: Vec::new(),
            consecutive_collect_failures: 0,
        })
    }

    fn open() -> Option<Self> {
        let mut query = Self::new_empty()?;
        let status = unsafe {
            PdhAddEnglishCounterW(
                query.handle,
                w!("\\GPU Engine(*)\\Utilization Percentage"),
                0,
                &mut query.counter,
            )
        };
        if status != 0 {
            return None;
        }
        query.collect();
        Some(query)
    }

    fn collect(&mut self) -> bool {
        let status = unsafe { PdhCollectQueryData(self.handle) };
        self.record_collection(status)
    }

    fn record_collection(&mut self, status: u32) -> bool {
        let collected = status == 0;
        self.consecutive_collect_failures = if collected {
            0
        } else {
            self.consecutive_collect_failures.saturating_add(1)
        };
        collected
    }

    fn sample(&mut self) -> &[PDH_FMT_COUNTERVALUE_ITEM_W] {
        if !self.collect() {
            return &[];
        }
        for _ in 0..3 {
            let mut bytes = (self.buffer.len() * size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>()) as u32;
            let mut count = 0;
            let pointer = (!self.buffer.is_empty()).then_some(self.buffer.as_mut_ptr().cast());
            let status = unsafe {
                PdhGetFormattedCounterArrayW(
                    self.counter,
                    PDH_FMT_DOUBLE,
                    &mut bytes,
                    &mut count,
                    pointer,
                )
            };
            if status == 0 {
                if count == 0 {
                    return &[];
                }
                return unsafe {
                    std::slice::from_raw_parts(self.buffer.as_ptr().cast(), count as usize)
                };
            }
            if status != PDH_MORE_DATA || bytes == 0 {
                break;
            }
            self.buffer.resize_with(
                (bytes as usize).div_ceil(size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>()),
                MaybeUninit::uninit,
            );
        }
        &[]
    }
}

struct Adapter {
    entry: GpuEntry,
    engines: Vec<(Box<[u16]>, f64)>,
}

fn add_usage(adapters: &mut [Adapter], name: &[u16], value: f64) {
    let Some((luid, engine)) = engine_key(name) else {
        return;
    };
    let Some(adapter) = adapters.iter_mut().find(|gpu| gpu.entry.luid == luid) else {
        return;
    };
    if let Some((_, sum)) = adapter
        .engines
        .iter_mut()
        .find(|(name, _)| name.as_ref() == engine)
    {
        *sum += value;
    } else {
        adapter.engines.push((engine.into(), value));
    }
}

#[derive(Default)]
pub struct Gpu {
    factory: Option<IDXGIFactory1>,
    adapters: Vec<Adapter>,
    counters: Option<perflib::Counters>,
    query: Option<Query>,
    retry_in: u8,
}

impl Gpu {
    pub fn sample(&mut self, output: &mut Vec<GpuEntry>) {
        let update_adapters = self
            .factory
            .as_ref()
            .is_none_or(|factory| !unsafe { factory.IsCurrent() }.as_bool());
        if update_adapters {
            if let Ok((factory, adapters)) = enumerate() {
                self.factory = Some(factory);
                self.adapters = adapters;
                self.counters = if self.adapters.is_empty() {
                    None
                } else {
                    perflib::Counters::open()
                };
                self.retry_in = 0;
                self.query = None;
            }
        }
        self.collect();
        if output.len() != self.adapters.len()
            || output
                .iter()
                .zip(&self.adapters)
                .any(|(entry, adapter)| entry.luid != adapter.entry.luid)
        {
            output.clear();
            output.extend(self.adapters.iter().map(|adapter| adapter.entry.clone()));
        }
        for (entry, adapter) in output.iter_mut().zip(&self.adapters) {
            entry.usage_percent = adapter
                .engines
                .iter()
                .map(|(_, value)| *value)
                .fold(0.0, f64::max)
                .min(100.0) as f32;
        }
    }

    fn clear_engines(&mut self) {
        for adapter in &mut self.adapters {
            for (_, value) in &mut adapter.engines {
                *value = 0.0;
            }
        }
    }

    fn collect(&mut self) {
        if self.adapters.is_empty() {
            return;
        }
        self.clear_engines();
        if let Some(counters) = &mut self.counters {
            if counters
                .sample(|name, value| add_usage(&mut self.adapters, name, value))
                .is_some()
            {
                return;
            }
            // Discard partial data and let PDH handle older or incompatible providers.
            self.counters = None;
            self.clear_engines();
        }
        self.open_query_if_due(Query::open);
        if let Some(query) = &mut self.query {
            for item in query.sample() {
                // PDH_CSTATUS_VALID_DATA and PDH_CSTATUS_NEW_DATA are 0 and 1.
                if item.FmtValue.CStatus > 1 || item.szName.is_null() {
                    continue;
                }
                let value = unsafe { item.FmtValue.Anonymous.doubleValue };
                if value.is_finite() && value > 0.0 {
                    add_usage(&mut self.adapters, unsafe { item.szName.as_wide() }, value);
                }
            }
        }
        self.discard_failed_query();
    }

    fn open_query_if_due(&mut self, open: impl FnOnce() -> Option<Query>) {
        if self.query.is_some() {
            return;
        }
        if self.retry_in != 0 {
            self.retry_in -= 1;
            return;
        }
        self.query = open();
        if self.query.is_none() {
            self.retry_in = OPEN_RETRY_DELAY;
        }
    }

    fn discard_failed_query(&mut self) {
        if self
            .query
            .as_ref()
            .is_some_and(|query| query.consecutive_collect_failures >= COLLECT_FAILURE_LIMIT)
        {
            // Drop closes the native query and its wildcard counter. Prime a replacement next tick.
            self.query = None;
        }
    }
}

fn enumerate() -> Result<(IDXGIFactory1, Vec<Adapter>)> {
    let factory = unsafe { CreateDXGIFactory1::<IDXGIFactory1>()? };
    let mut adapters = Vec::new();
    for index in 0.. {
        let adapter = match unsafe { factory.EnumAdapters1(index) } {
            Ok(adapter) => adapter,
            Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(error) => return Err(error),
        };
        let desc = unsafe { adapter.GetDesc1()? };
        let name = String::from_utf16_lossy(
            &desc.Description[..desc
                .Description
                .iter()
                .position(|&character| character == 0)
                .unwrap_or(desc.Description.len())],
        );
        let driver_type = driver_adapter_type(desc.AdapterLuid);
        if driver_type.is_some_and(|flags| {
            flags & RENDER_SUPPORTED == 0 || flags & (SOFTWARE_DEVICE | INDIRECT_DISPLAY) != 0
        }) {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0
            || (desc.DedicatedVideoMemory == 0
                && !matches!(desc.VendorId, 0x10DE | 0x1002 | 0x8086))
            || ["oray", "gameviewer", "parsec", "virtual", "remote display"]
                .iter()
                .any(|term| lower.contains(term))
        {
            continue;
        }
        let name = name
            .replace("NVIDIA GeForce ", "")
            .replace("AMD ", "")
            .replace("(TM)", "")
            .replace(" Laptop GPU", "");
        adapters.push(Adapter {
            entry: GpuEntry {
                name: name.trim().into(),
                luid: ((desc.AdapterLuid.HighPart as u64) << 32)
                    | u64::from(desc.AdapterLuid.LowPart),
                usage_percent: 0.0,
                // Integrated GPUs on WDDM can report a small reserved VRAM allocation.
                is_discrete: match driver_type {
                    Some(flags) if flags & HYBRID_INTEGRATED != 0 => false,
                    Some(flags) if flags & HYBRID_DISCRETE != 0 => true,
                    _ => desc.DedicatedVideoMemory >= 1024 * 1024 * 1024,
                },
            },
            engines: Vec::new(),
        });
    }
    adapters.sort_by(|a, b| {
        b.entry
            .is_discrete
            .cmp(&a.entry.is_discrete)
            .then_with(|| a.entry.name.cmp(&b.entry.name))
    });
    Ok((factory, adapters))
}

// D3DKMT_ADAPTERTYPE bit assignments. Query the display adapter itself so indirect
// display aliases cannot inherit the render adapter's flags on hybrid systems.
const RENDER_SUPPORTED: u32 = 1 << 0;
const SOFTWARE_DEVICE: u32 = 1 << 2;
const HYBRID_DISCRETE: u32 = 1 << 4;
const HYBRID_INTEGRATED: u32 = 1 << 5;
const INDIRECT_DISPLAY: u32 = 1 << 6;

struct DriverAdapter(u32);

impl Drop for DriverAdapter {
    fn drop(&mut self) {
        let _ = unsafe { D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: self.0 }) };
    }
}

fn driver_adapter_type(luid: LUID) -> Option<u32> {
    let mut opened = D3DKMT_OPENADAPTERFROMLUID {
        AdapterLuid: luid,
        ..Default::default()
    };
    if unsafe { D3DKMTOpenAdapterFromLuid(&mut opened) }.0 < 0 {
        return None;
    }
    let adapter = DriverAdapter(opened.hAdapter);
    let mut kind = D3DKMT_ADAPTERTYPE::default();
    let mut query = D3DKMT_QUERYADAPTERINFO {
        hAdapter: adapter.0,
        Type: KMTQAITYPE_ADAPTERTYPE,
        pPrivateDriverData: (&mut kind as *mut D3DKMT_ADAPTERTYPE).cast(),
        PrivateDriverDataSize: size_of::<D3DKMT_ADAPTERTYPE>() as u32,
    };
    (unsafe { D3DKMTQueryAdapterInfo(&mut query) }.0 >= 0).then(|| unsafe { kind.Anonymous.Value })
}

fn engine_key(name: &[u16]) -> Option<(u64, &[u16])> {
    const LUID: &[u16] = &[95, 108, 117, 105, 100, 95]; // _luid_
    const ENGINE: &[u16] = &[95, 101, 110, 103, 116, 121, 112, 101, 95]; // _engtype_
    let start = name.windows(LUID.len()).position(|part| part == LUID)? + LUID.len();
    let luid = name.get(start..start + 21)?;
    if luid[10] != b'_' as u16 {
        return None;
    }
    let high = hex_word(&luid[..10])?;
    let low = hex_word(&luid[11..])?;
    let eng = name[start + 21..]
        .windows(ENGINE.len())
        .position(|part| part == ENGINE)?;
    let kind = &name[start + 21 + eng + ENGINE.len()..];
    if kind.is_empty() {
        return None;
    }
    Some(((u64::from(high) << 32) | u64::from(low), kind))
}

fn hex_word(word: &[u16]) -> Option<u32> {
    if word[0] != b'0' as u16 || !matches!(word[1], 88 | 120) {
        return None;
    }
    word[2..].iter().try_fold(0u32, |value, &digit| {
        Some((value << 4) | char::from_u32(u32::from(digit))?.to_digit(16)?)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Performance::PDH_NO_DATA;

    #[test]
    fn renews_the_query_after_consecutive_collection_failures() {
        let mut gpu = Gpu::default();
        gpu.open_query_if_due(Query::new_empty);
        for status in [PDH_NO_DATA, PDH_NO_DATA, 0, PDH_NO_DATA, PDH_NO_DATA] {
            let query = gpu.query.as_mut().unwrap();
            assert_eq!(query.record_collection(status), status == 0);
            gpu.discard_failed_query();
            assert!(gpu.query.is_some());
        }
        gpu.query.as_mut().unwrap().record_collection(PDH_NO_DATA);
        gpu.discard_failed_query();
        assert!(gpu.query.is_none());
        gpu.open_query_if_due(Query::new_empty);
        assert_eq!(gpu.query.unwrap().consecutive_collect_failures, 0);
    }

    #[test]
    fn backs_off_only_when_a_query_cannot_be_opened() {
        let mut gpu = Gpu::default();
        gpu.open_query_if_due(|| None);
        for _ in 0..OPEN_RETRY_DELAY {
            gpu.open_query_if_due(|| panic!("a failed open should wait before retrying"));
        }
        gpu.open_query_if_due(Query::new_empty);
        assert!(gpu.query.is_some());
    }

    #[test]
    fn parses_wddm_process_engine_instances() {
        let instance: Vec<_> =
            "pid_1234_luid_0x00000001_0x00012aBc_phys_0_eng_0_engtype_VideoDecode"
                .encode_utf16()
                .collect();
        let (luid, engine) = engine_key(&instance).unwrap();
        assert_eq!(luid, 0x0000_0001_0001_2ABC);
        assert_eq!(String::from_utf16_lossy(engine), "VideoDecode");
        assert!(engine_key(&instance[..35]).is_none());
    }
}
