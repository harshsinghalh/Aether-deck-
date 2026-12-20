//! Strict clamshell policy requires both thermal zone and discrete GPU readings.
//! ACPI zones are firmware-defined. They cannot be assumed to be CPU die sensors.
use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library};
use std::{ffi::c_void, io, ptr};
use windows_sys::{Win32::System::Performance::*, core::w};
type Init = unsafe extern "C" fn() -> i32;
type Count = unsafe extern "C" fn(*mut u32) -> i32;
type Handle = unsafe extern "C" fn(u32, *mut *mut c_void) -> i32;
type Temperature = unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32;

fn nv_ok(status: i32) -> io::Result<()> {
    if status != 0 {
        Err(io::Error::other(format!("NVML error {status}")))
    } else {
        Ok(())
    }
}
fn pdh_ok(status: u32) -> io::Result<()> {
    if status != 0 {
        Err(io::Error::other(format!("PDH error {status:#x}")))
    } else {
        Ok(())
    }
}

struct Nvml {
    shutdown: Init,
    count: Count,
    handle: Handle,
    temperature: Temperature,
    _lib: Library,
}
impl Nvml {
    fn open() -> io::Result<Self> {
        // SAFETY: Load NVIDIA's native NVML library only from the system directory.
        // Copied C ABI function pointers are used only while the library is live.
        unsafe {
            let lib = Library::load_with_flags("nvml.dll", LOAD_LIBRARY_SEARCH_SYSTEM32)
                .map_err(io::Error::other)?;
            let init = *lib.get::<Init>(c"nvmlInit_v2").map_err(io::Error::other)?;
            let shutdown = *lib.get::<Init>(c"nvmlShutdown").map_err(io::Error::other)?;
            let count = *lib
                .get::<Count>(c"nvmlDeviceGetCount_v2")
                .map_err(io::Error::other)?;
            let handle = *lib
                .get::<Handle>(c"nvmlDeviceGetHandleByIndex_v2")
                .map_err(io::Error::other)?;
            let temperature = *lib
                .get::<Temperature>(c"nvmlDeviceGetTemperature")
                .map_err(io::Error::other)?;
            nv_ok(init())?;
            Ok(Self {
                shutdown,
                count,
                handle,
                temperature,
                _lib: lib,
            })
        }
    }
    fn max_temperature(&self) -> io::Result<u8> {
        let mut count = 0;
        let mut highest = 0;
        // SAFETY: All pointers designate local writable storage. A device handle returned
        // by NVML is valid for subsequent calls through the same initialized library.
        unsafe {
            nv_ok((self.count)(&mut count))?;
            if !(1..=64).contains(&count) {
                return Err(io::Error::other("no supported GPU sensor"));
            }
            for i in 0..count {
                let mut handle = ptr::null_mut();
                nv_ok((self.handle)(i, &mut handle))?;
                if handle.is_null() {
                    return Err(io::Error::other("GPU sensor unavailable"));
                }
                let mut t = 0;
                nv_ok((self.temperature)(handle, 0, &mut t))?;
                if !(1..=150).contains(&t) {
                    return Err(io::Error::other("invalid GPU temperature"));
                }
                highest = highest.max(t as u8);
            }
        }
        Ok(highest)
    }
}
impl Drop for Nvml {
    fn drop(&mut self) {
        // SAFETY: Exactly balances a successful nvmlInit_v2 before unloading the DLL.
        unsafe {
            (self.shutdown)();
        }
    }
}

struct Zones {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}
impl Zones {
    fn new() -> io::Result<Self> {
        let mut query = ptr::null_mut();
        // SAFETY: Null data source selects live counters. All out pointers are writable.
        unsafe {
            pdh_ok(PdhOpenQueryW(ptr::null(), 0, &mut query))?;
            let mut zones = Self {
                query,
                counter: ptr::null_mut(),
            };
            pdh_ok(PdhAddEnglishCounterW(
                query,
                w!(r"\Thermal Zone Information(*)\Temperature"),
                0,
                &mut zones.counter,
            ))?;
            pdh_ok(PdhCollectQueryData(query))?;
            Ok(zones)
        }
    }
    fn max_temperature(&self) -> io::Result<u8> {
        let mut items = [PDH_FMT_COUNTERVALUE_ITEM_W::default(); 256];
        let mut bytes = size_of_val(&items) as u32;
        let mut n = 0;
        // SAFETY: The fixed buffer is aligned for PDH items and includes space for names.
        // Reject truncation, unexpected counts, invalid instances and missing samples.
        unsafe {
            pdh_ok(PdhCollectQueryData(self.query))?;
            pdh_ok(PdhGetFormattedCounterArrayW(
                self.counter,
                PDH_FMT_LONG,
                &mut bytes,
                &mut n,
                items.as_mut_ptr(),
            ))?;
            if n == 0 || n as usize > items.len() {
                return Err(io::Error::other("missing ACPI zones"));
            }
            let mut highest = 0;
            for item in &items[..n as usize] {
                let value = &item.FmtValue;
                if !matches!(value.CStatus, PDH_CSTATUS_NEW_DATA | PDH_CSTATUS_VALID_DATA) {
                    return Err(io::Error::other("invalid ACPI sample"));
                }
                // This counter reports whole Kelvin. Conservatively round Celsius up.
                let k = value.Anonymous.longValue;
                if !(274..=423).contains(&k) {
                    return Err(io::Error::other("implausible ACPI temperature"));
                }
                highest = highest.max((k - 273) as u8);
            }
            Ok(highest)
        }
    }
}
impl Drop for Zones {
    fn drop(&mut self) {
        // SAFETY: The successfully opened query owns its counters. Close them together.
        unsafe {
            PdhCloseQuery(self.query);
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Temperatures {
    pub gpu_c: u8,
    pub hottest_zone_c: u8,
}
impl Temperatures {
    pub fn hottest(self) -> u8 {
        self.gpu_c.max(self.hottest_zone_c)
    }
}
pub struct ThermalProbe {
    gpu: Nvml,
    zones: Zones,
}
impl ThermalProbe {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            gpu: Nvml::open()?,
            zones: Zones::new()?,
        })
    }
    pub fn sample(&self) -> io::Result<Temperatures> {
        Ok(Temperatures {
            gpu_c: self.gpu.max_temperature()?,
            hottest_zone_c: self.zones.max_temperature()?,
        })
    }
}
