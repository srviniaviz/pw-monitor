//! Leitura de contadores de desempenho do Windows (PDH), sempre pelos nomes em
//! inglês para funcionar em qualquer idioma do sistema.
use std::ptr::{null, null_mut};
use windows_sys::Win32::System::Performance::*;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

const FMT_NOCAP100: u32 = 0x8000;

pub struct Counter(PDH_HCOUNTER);

pub struct Query {
    handle: PDH_HQUERY,
    buf: Vec<u64>, // u64 garante o alinhamento exigido pela estrutura
}

impl Query {
    pub fn new() -> Self {
        let mut handle = null_mut();
        unsafe { PdhOpenQueryW(null(), 0, &mut handle) };
        Self { handle, buf: vec![0; 8192] }
    }

    /// Contador inexistente nesta máquina vira um handle nulo e nunca retorna valores.
    pub fn add(&self, path: &str) -> Counter {
        let mut c = null_mut();
        let r = unsafe { PdhAddEnglishCounterW(self.handle, wide(path).as_ptr(), 0, &mut c) };
        Counter(if r == 0 { c } else { null_mut() })
    }

    pub fn collect(&self) {
        unsafe { PdhCollectQueryData(self.handle) };
    }

    /// Chama `f(instância, valor)` para cada instância com dado válido.
    pub fn each(&mut self, c: &Counter, mut f: impl FnMut(&str, f64)) {
        if c.0.is_null() {
            return;
        }
        const MORE_DATA: u32 = 0x8000_07D2;
        for _ in 0..4 {
            let mut bytes = (self.buf.len() * 8) as u32;
            let mut count = 0;
            let r = unsafe {
                PdhGetFormattedCounterArrayW(c.0, PDH_FMT_DOUBLE | FMT_NOCAP100, &mut bytes, &mut count, self.buf.as_mut_ptr().cast())
            };
            if r == MORE_DATA {
                self.buf.resize(bytes as usize / 8 + 512, 0);
                continue;
            }
            if r != 0 {
                return;
            }
            let items = unsafe { std::slice::from_raw_parts(self.buf.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W, count as usize) };
            for it in items {
                // 0 = dado válido, 1 = dado novo
                if it.FmtValue.CStatus > 1 {
                    continue;
                }
                let name = unsafe { from_pwstr(it.szName) };
                f(&name, unsafe { it.FmtValue.Anonymous.doubleValue });
            }
            return;
        }
    }

    pub fn one(&mut self, c: &Counter) -> f64 {
        let mut v = 0.0;
        self.each(c, |_, x| v = x);
        v
    }
}

impl Drop for Query {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.handle) };
    }
}

pub unsafe fn from_pwstr(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe {
        let mut n = 0;
        while *p.add(n) != 0 {
            n += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
    }
}
