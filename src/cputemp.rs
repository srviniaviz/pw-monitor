//! Temperatura e consumo de processadores Ryzen, pelo driver assinado PawnIO.
//! O módulo embutido só é usado para leitura; nada é gravado na configuração da CPU.
use crate::pdh::wide;
use crate::sys;
use std::ffi::c_char;
use std::ptr::{null, null_mut};
use std::time::Instant;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::LibraryLoader::*;
use windows_sys::Win32::System::Threading::*;

/// Módulo oficial assinado (namazso/PawnIO.Modules 0.2.12, LGPL-2.1).
static MODULE: &[u8] = include_bytes!("../assets/pawnio/AMDFamily17.bin");

type Open = unsafe extern "system" fn(*mut HANDLE) -> i32;
type Load = unsafe extern "system" fn(HANDLE, *const u8, usize) -> i32;
type Exec = unsafe extern "system" fn(HANDLE, *const c_char, *const u64, usize, *mut u64, usize, *mut usize) -> i32;
type Close = unsafe extern "system" fn(HANDLE) -> i32;

const THM_CUR_TMP: u64 = 0x59800;
const MSR_PWR_UNIT: u64 = 0xC001_0299;
const MSR_PKG_ENERGY: u64 = 0xC001_029B;

pub struct CpuSensor {
    handle: HANDLE,
    exec: Exec,
    close: Close,
    pci_lock: HANDLE,
    joules_per_unit: Option<f64>,
    last: Option<(u32, Instant)>,
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Reading {
    pub temp: Option<f64>,
    pub watts: Option<f64>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SensorOff {
    NoDriver,
    NeedAdmin,
    Unsupported,
}

impl CpuSensor {
    pub fn new() -> Result<Self, SensorOff> {
        let dir = std::env::var("ProgramFiles").unwrap_or("C:\\Program Files".into());
        unsafe {
            // Caminho absoluto: uma DLL plantada na pasta do programa não é carregada.
            let lib = LoadLibraryExW(
                wide(&format!("{dir}\\PawnIO\\PawnIOLib.dll")).as_ptr(),
                null_mut(),
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            );
            if lib.is_null() {
                return Err(SensorOff::NoDriver);
            }
            let get = |n: &[u8]| GetProcAddress(lib, n.as_ptr()).ok_or(SensorOff::NoDriver);
            let open: Open = std::mem::transmute(get(b"pawnio_open\0")?);
            let load: Load = std::mem::transmute(get(b"pawnio_load\0")?);
            let exec: Exec = std::mem::transmute(get(b"pawnio_execute\0")?);
            let close: Close = std::mem::transmute(get(b"pawnio_close\0")?);
            let mut handle = null_mut();
            if open(&mut handle) < 0 {
                return Err(if sys::is_admin() { SensorOff::NoDriver } else { SensorOff::NeedAdmin });
            }
            if load(handle, MODULE.as_ptr(), MODULE.len()) < 0 {
                close(handle);
                return Err(SensorOff::Unsupported);
            }
            let pci_lock = CreateMutexW(null(), 0, wide("Global\\Access_PCI").as_ptr());
            let mut s = Self { handle, exec, close, pci_lock, joules_per_unit: None, last: None };
            s.joules_per_unit = s.call(c"ioctl_read_msr", MSR_PWR_UNIT).map(|v| 0.5f64.powi((v >> 8 & 0x1F) as i32));
            Ok(s)
        }
    }

    fn call(&self, name: &std::ffi::CStr, arg: u64) -> Option<u64> {
        let (mut out, mut n) = (0u64, 0usize);
        let r = unsafe { (self.exec)(self.handle, name.as_ptr(), &arg, 1, &mut out, 1, &mut n) };
        (r >= 0 && n == 1).then_some(out)
    }

    /// O acesso SMN usa um par índice/dado global; o mutex é o combinado entre
    /// os programas de monitoramento para um não atropelar o outro.
    fn smn(&self, addr: u64) -> Option<u32> {
        if self.pci_lock.is_null() {
            return None;
        }
        let w = unsafe { WaitForSingleObject(self.pci_lock, 50) };
        if w != WAIT_OBJECT_0 && w != WAIT_ABANDONED {
            return None;
        }
        let v = self.call(c"ioctl_read_smn", addr);
        unsafe { ReleaseMutex(self.pci_lock) };
        v.map(|v| v as u32)
    }

    pub fn read(&mut self) -> Reading {
        let temp = self.smn(THM_CUR_TMP).and_then(decode_temp);
        let mut watts = None;
        if let (Some(unit), Some(e)) = (self.joules_per_unit, self.call(c"ioctl_read_msr", MSR_PKG_ENERGY)) {
            let (e, now) = (e as u32, Instant::now());
            if let Some((e0, t0)) = self.last {
                // contador de 32 bits: wrapping_sub cobre a virada
                watts = Some(e.wrapping_sub(e0) as f64 * unit / (now - t0).as_secs_f64().max(1e-3));
            }
            self.last = Some((e, now));
        }
        Reading { temp, watts }
    }
}

/// THM_TCON_CUR_TMP: bits 31..21 em passos de 0,125 °C; em certas faixas há um deslocamento de 49 °C.
fn decode_temp(raw: u32) -> Option<f64> {
    let mut t = (raw >> 21) as f64 * 0.125;
    if raw & 0x80000 != 0 || raw & 0x30000 == 0x30000 {
        t -= 49.0;
    }
    (raw != 0 && raw != u32::MAX && (-40.0..150.0).contains(&t)).then_some(t)
}

impl Drop for CpuSensor {
    fn drop(&mut self) {
        unsafe {
            (self.close)(self.handle);
            if !self.pci_lock.is_null() {
                CloseHandle(self.pci_lock);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::decode_temp;
    #[test]
    fn decodes_ryzen_temperature() {
        assert_eq!(decode_temp((60 * 8) << 21), Some(60.0));
        assert_eq!(decode_temp((109 * 8) << 21 | 0x80000), Some(60.0));
        assert_eq!(decode_temp((109 * 8) << 21 | 0x30000), Some(60.0));
        assert_eq!(decode_temp(0), None);
        assert_eq!(decode_temp(u32::MAX), None);
    }
}
