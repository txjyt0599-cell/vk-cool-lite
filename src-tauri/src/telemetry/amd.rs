//! Read-only ADL2 PMLog telemetry. No SDK or driver is required at link time.
use super::GpuSample;
use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::null_mut;

#[repr(C)]
#[derive(Clone, Copy)]
struct AdapterInfo {
    size: i32,
    index: i32,
    udid: [u8; 256],
    bus: i32,
    device: i32,
    function: i32,
    vendor: i32,
    adapter_name: [u8; 256],
    display_name: [u8; 256],
    present: i32,
    exists: i32,
    driver_path: [u8; 256],
    driver_path_ext: [u8; 256],
    pnp_string: [u8; 256],
    os_display_index: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Sensor {
    supported: i32,
    value: i32,
}

#[repr(C)]
struct PmLog {
    size: i32,
    sensors: [Sensor; 256],
}

const _: () = assert!(size_of::<AdapterInfo>() == 1572);
const _: () = assert!(size_of::<PmLog>() == 2052);

impl PmLog {
    fn new() -> Self {
        Self {
            size: size_of::<Self>() as i32,
            sensors: [Sensor::default(); 256],
        }
    }

    fn sample(&self) -> GpuSample {
        let read = |id: usize, min, max| {
            let s = self.sensors[id];
            (s.supported == 1 && (min..=max).contains(&s.value)).then_some(s.value as u32)
        };
        GpuSample {
            freq_mhz: read(1, 0, 10000),
            temp: read(8, 1, 150),
            usage: read(19, 0, 100),
            hotspot: read(27, 1, 150),
            // Total board power is already in watts. sensor 23 is ASIC-only.
            power_w: read(73, 0, 3000),
        }
    }
}

type Handle = *mut c_void;
type Alloc = unsafe extern "system" fn(i32) -> Handle;
type Create = unsafe extern "C" fn(Alloc, i32, *mut Handle) -> i32;
type Destroy = unsafe extern "C" fn(Handle) -> i32;
type Count = unsafe extern "C" fn(Handle, *mut i32) -> i32;
type Info = unsafe extern "C" fn(Handle, *mut AdapterInfo, i32) -> i32;
type Family = unsafe extern "C" fn(Handle, i32, *mut i32, *mut i32) -> i32;
type Query = unsafe extern "C" fn(Handle, i32, *mut PmLog) -> i32;

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(name: *const u16, file: Handle, flags: u32) -> Handle;
    fn GetProcAddress(module: Handle, name: *const u8) -> Handle;
    fn FreeLibrary(module: Handle) -> i32;
}

extern "C" {
    fn malloc(size: usize) -> Handle;
}

unsafe extern "system" fn allocate(bytes: i32) -> Handle {
    if bytes <= 0 {
        null_mut()
    } else {
        unsafe { malloc(bytes as usize) }
    }
}

struct Library(Handle);

impl Drop for Library {
    fn drop(&mut self) {
        unsafe { FreeLibrary(self.0) };
    }
}

pub(super) struct Adl {
    _library: Library,
    context: Handle,
    destroy: Destroy,
    query: Query,
    index: i32,
    pub(super) discrete: bool,
}

impl Drop for Adl {
    fn drop(&mut self) {
        // Keep the module loaded until the context is gone, including early returns.
        unsafe { (self.destroy)(self.context) };
    }
}

impl Adl {
    pub(super) fn open() -> Option<(Self, GpuSample)> {
        const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x800;
        let name: Vec<u16> = "atiadlxx.dll\0".encode_utf16().collect();
        let module =
            unsafe { LoadLibraryExW(name.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if module.is_null() {
            return None;
        }
        let library = Library(module);
        // Each export is paired with its SDK signature; no pointers outlive Library.
        macro_rules! symbol {
            ($name:literal, $ty:ty) => {{
                let p = unsafe { GetProcAddress(module, concat!($name, "\0").as_ptr()) };
                (!p.is_null()).then(|| unsafe { std::mem::transmute::<Handle, $ty>(p) })
            }};
        }
        let create = symbol!("ADL2_Main_Control_Create", Create)?;
        let destroy = symbol!("ADL2_Main_Control_Destroy", Destroy)?;
        let count = symbol!("ADL2_Adapter_NumberOfAdapters_Get", Count)?;
        let info = symbol!("ADL2_Adapter_AdapterInfo_Get", Info)?;
        let family = symbol!("ADL2_Adapter_ASICFamilyType_Get", Family);
        let query = symbol!("ADL2_New_QueryPMLogData_Get", Query)?;
        let mut context = null_mut();
        if unsafe { create(allocate, 1, &mut context) } != 0 || context.is_null() {
            return None;
        }
        let mut adl = Self {
            _library: library,
            context,
            destroy,
            query,
            index: -1,
            discrete: false,
        };
        let mut n = 0;
        if unsafe { count(context, &mut n) } != 0 || !(1..=256).contains(&n) {
            return None;
        }
        // All fields are integers or byte arrays, for which zero is valid.
        let mut blank: AdapterInfo = unsafe { std::mem::zeroed() };
        blank.size = size_of::<AdapterInfo>() as i32;
        let mut adapters = vec![blank; n as usize];
        if unsafe { info(context, adapters.as_mut_ptr(), n * blank.size) } != 0 {
            return None;
        }

        // ADL may list multiple display endpoints for the same physical PCI function.
        // A failed endpoint must not hide a working alias. Keep one complete reading.
        let mut seen = std::collections::HashSet::new();
        let mut best = None;
        for a in adapters {
            if a.present == 0 || a.index < 0 || !matches!(a.vendor, 1002 | 0x1002) {
                continue;
            }
            let pci = (a.bus, a.device, a.function);
            let valid_pci = a.bus >= 0 && a.device >= 0 && a.function >= 0;
            if valid_pci && seen.contains(&pci) {
                continue;
            }
            let Some(sample) = adl.read(a.index) else {
                continue;
            };
            let discrete = family
                .and_then(|get| {
                    const DISCRETE: i32 = 1;
                    const INTEGRATED: i32 = 2;
                    let (mut flags, mut valid) = (0, 0);
                    if unsafe { get(context, a.index, &mut flags, &mut valid) } != 0 {
                        return None;
                    }
                    match flags & valid & (DISCRETE | INTEGRATED) {
                        DISCRETE => Some(true),
                        INTEGRATED => Some(false),
                        _ => None,
                    }
                })
                .unwrap_or(sample.power_w.is_some());
            let Some(rank) = sample.rank(discrete) else {
                continue;
            };
            if valid_pci {
                seen.insert(pci);
            }
            if best.as_ref().map_or(true, |&(old, _)| rank > old) {
                adl.index = a.index;
                adl.discrete = discrete;
                best = Some((rank, sample));
            }
        }
        best.map(|(_, sample)| (adl, sample))
    }

    fn read(&self, index: i32) -> Option<GpuSample> {
        let mut log = PmLog::new();
        let rc = unsafe { (self.query)(self.context, index, &mut log) };
        (rc == 0).then(|| log.sample())
    }

    pub(super) fn sample(&mut self) -> GpuSample {
        self.read(self.index).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensor_units_and_unsupported_board_power() {
        let mut log = PmLog::new();
        for (id, value) in [(1, 1200), (8, 42), (19, 0), (23, 99), (27, 56)] {
            log.sensors[id] = Sensor {
                supported: 1,
                value,
            };
        }
        let s = log.sample();
        assert_eq!((s.temp, s.hotspot), (Some(42), Some(56)));
        assert_eq!((s.freq_mhz, s.usage), (Some(1200), Some(0)));
        assert_eq!(s.power_w, None);
        log.sensors[73] = Sensor {
            supported: 1,
            value: 125,
        };
        assert_eq!(log.sample().power_w, Some(125));
        log.sensors[19].value = 101;
        log.sensors[8].value = -1;
        log.sensors[27].supported = 0;
        let s = log.sample();
        assert_eq!((s.temp, s.hotspot, s.usage), (None, None, None));
    }

    #[test]
    fn prefer_discrete_then_coverage_not_load() {
        let empty = GpuSample::default();
        let idle = GpuSample {
            usage: Some(0),
            ..empty
        };
        let busy = GpuSample {
            usage: Some(100),
            ..empty
        };
        let more = GpuSample {
            temp: Some(50),
            ..busy
        };
        assert_eq!(empty.rank(true), None);
        assert_eq!(idle.rank(true), busy.rank(true));
        assert!(idle.rank(true) > more.rank(false));
        assert!(more.rank(true) > idle.rank(true));
    }
}
