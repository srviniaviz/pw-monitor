//! Acesso direto ao Windows: processos, pool do kernel, SMBIOS, topologia e ações.
use crate::pdh::{from_pwstr, wide};
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Services::*;
use windows_sys::Win32::System::SystemInformation::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Shell::*;

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(class: u32, buf: *mut c_void, len: u32, ret: *mut u32) -> i32;
    fn NtQueryInformationProcess(h: HANDLE, class: u32, buf: *mut c_void, len: u32, ret: *mut u32) -> i32;
}

const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004u32 as i32;

fn nt_query(class: u32, buf: &mut Vec<u64>) -> bool {
    if buf.is_empty() {
        buf.resize(1 << 16, 0);
    }
    for _ in 0..8 {
        let mut need = 0;
        let r = unsafe { NtQuerySystemInformation(class, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32, &mut need) };
        if r == STATUS_INFO_LENGTH_MISMATCH {
            let n = (need as usize / 8 + 8192).max(buf.len() * 2);
            buf.resize(n, 0);
            continue;
        }
        return r >= 0;
    }
    false
}

#[repr(C)]
#[derive(Clone, Copy)]
struct UnicodeString {
    len: u16,
    max: u16,
    ptr: *const u16,
}

/// SYSTEM_PROCESS_INFORMATION (x64)
#[repr(C)]
struct Spi {
    next: u32,
    threads: u32,
    ws_private: i64,
    hard_faults: u32,
    threads_peak: u32,
    cycles: u64,
    create_time: i64,
    user_time: i64,
    kernel_time: i64,
    name: UnicodeString,
    base_priority: i32,
    pid: usize,
    parent: usize,
    handles: u32,
    session: u32,
    key: usize,
    peak_virtual: usize,
    virtual_size: usize,
    page_faults: u32,
    peak_ws: usize,
    ws: usize,
    peak_paged: usize,
    paged: usize,
    peak_nonpaged: usize,
    nonpaged: usize,
    pagefile: usize,
    peak_pagefile: usize,
    private: usize,
    io: [i64; 6],
}
const _: () = assert!(size_of::<Spi>() == 256);

#[derive(Clone, Default, Debug)]
pub struct RawProc {
    pub pid: u32,
    pub parent: u32,
    pub name: String,
    pub threads: u32,
    pub handles: u32,
    pub create_time: i64,
    pub cpu_time: i64,
    pub ws: u64,
    pub ws_private: u64,
    pub ws_peak: u64,
    pub commit: u64,
    pub read: u64,
    pub written: u64,
}

pub fn processes(buf: &mut Vec<u64>) -> Vec<RawProc> {
    let mut out = Vec::with_capacity(400);
    if !nt_query(5, buf) {
        return out;
    }
    let base = buf.as_ptr() as *const u8;
    let mut off = 0usize;
    loop {
        let p = unsafe { &*(base.add(off) as *const Spi) };
        if p.pid != 0 {
            let name = if p.name.ptr.is_null() {
                format!("pid {}", p.pid)
            } else {
                String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p.name.ptr, p.name.len as usize / 2) })
            };
            out.push(RawProc {
                pid: p.pid as u32,
                parent: p.parent as u32,
                name,
                threads: p.threads,
                handles: p.handles,
                create_time: p.create_time,
                cpu_time: p.user_time + p.kernel_time,
                ws: p.ws as u64,
                ws_private: p.ws_private.max(0) as u64,
                ws_peak: p.peak_ws as u64,
                commit: p.private as u64,
                read: p.io[3] as u64,
                written: p.io[4] as u64,
            });
        }
        if p.next == 0 {
            break;
        }
        off += p.next as usize;
    }
    out
}

#[derive(Clone, Debug)]
pub struct PoolTag {
    pub tag: [u8; 4],
    pub paged: u64,
    pub nonpaged: u64,
}

#[repr(C)]
struct RawTag {
    tag: [u8; 4],
    p_allocs: u32,
    p_frees: u32,
    p_used: usize,
    n_allocs: u32,
    n_frees: u32,
    n_used: usize,
}

/// Memória que os drivers alocaram no kernel, por etiqueta. Vazio se o Windows negar.
pub fn pool_tags(buf: &mut Vec<u64>) -> Vec<PoolTag> {
    if !nt_query(22, buf) {
        return vec![];
    }
    let n = buf[0] as u32 as usize;
    let raw = unsafe { std::slice::from_raw_parts(buf.as_ptr().add(1) as *const RawTag, n) };
    let mut v: Vec<_> = raw.iter().map(|t| PoolTag { tag: t.tag, paged: t.p_used as u64, nonpaged: t.n_used as u64 }).collect();
    v.sort_by_key(|t| std::cmp::Reverse(t.paged + t.nonpaged));
    v.truncate(60);
    v
}

/// Caminhos dos drivers carregados agora (SystemModuleInformation).
fn loaded_drivers() -> Vec<String> {
    const ENTRY: usize = 296;
    const PATH: usize = 40;
    let mut buf = vec![];
    if !nt_query(11, &mut buf) {
        return vec![];
    }
    let root = std::env::var("SystemRoot").unwrap_or("C:\\Windows".into());
    let b = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const u8, buf.len() * 8) };
    let n = buf[0] as u32 as usize;
    b[8..]
        .as_chunks::<ENTRY>()
        .0
        .iter()
        .take(n)
        .map(|m| {
            let p = &m[PATH..];
            let p = String::from_utf8_lossy(&p[..p.iter().position(|c| *c == 0).unwrap_or(p.len())]).to_string();
            match p.strip_prefix("\\SystemRoot") {
                Some(rest) => format!("{root}{rest}"),
                None => p.trim_start_matches("\\??\\").to_string(),
            }
        })
        .collect()
}

/// Procura cada etiqueta dentro dos drivers carregados: quem a contém provavelmente é o dono.
pub fn tag_owners(tags: &[[u8; 4]]) -> HashMap<[u8; 4], Vec<String>> {
    let mut out: HashMap<[u8; 4], Vec<String>> = tags.iter().map(|t| (*t, vec![])).collect();
    // Filtro pelos dois primeiros bytes, para só consultar o mapa quando vale a pena.
    let mut first = vec![false; 1 << 16];
    for t in tags {
        first[u16::from_le_bytes([t[0], t[1]]) as usize] = true;
    }
    for f in loaded_drivers() {
        let Ok(data) = std::fs::read(&f) else { continue };
        let name = f.rsplit('\\').next().unwrap_or("").to_lowercase();
        for w in data.windows(4) {
            if first[u16::from_le_bytes([w[0], w[1]]) as usize]
                && let Some(v) = out.get_mut(w)
                && v.last() != Some(&name)
            {
                v.push(name.clone());
            }
        }
    }
    out
}

/// pid -> serviços hospedados
pub fn services() -> HashMap<u32, Vec<String>> {
    let mut out: HashMap<u32, Vec<String>> = HashMap::new();
    unsafe {
        let scm = OpenSCManagerW(null(), null(), SC_MANAGER_ENUMERATE_SERVICE);
        if scm.is_null() {
            return out;
        }
        let mut buf = vec![0u64; 32 * 1024]; // 256 KB, o máximo aceito pela API
        let mut resume = 0;
        loop {
            let (mut need, mut n) = (0, 0);
            let ok = EnumServicesStatusExW(
                scm,
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32,
                SERVICE_ACTIVE,
                buf.as_mut_ptr().cast(),
                (buf.len() * 8) as u32,
                &mut need,
                &mut n,
                &mut resume,
                null(),
            );
            let more = ok == 0 && GetLastError() == ERROR_MORE_DATA;
            if ok == 0 && !more {
                break;
            }
            let items = std::slice::from_raw_parts(buf.as_ptr() as *const ENUM_SERVICE_STATUS_PROCESSW, n as usize);
            for s in items {
                out.entry(s.ServiceStatusProcess.dwProcessId).or_default().push(from_pwstr(s.lpDisplayName));
            }
            if !more || n == 0 {
                break;
            }
        }
        CloseServiceHandle(scm);
    }
    out
}

pub struct Handle(pub HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

pub fn open(pid: u32, access: u32) -> Result<Handle, String> {
    let h = unsafe { OpenProcess(access, 0, pid) };
    if h.is_null() { Err(last_error()) } else { Ok(Handle(h)) }
}

pub fn last_error() -> String {
    let e = std::io::Error::last_os_error();
    if e.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) {
        "acesso negado pelo Windows (processo protegido ou de outro usuário)".into()
    } else {
        e.to_string()
    }
}

fn created_at(h: &Handle) -> i64 {
    unsafe {
        let mut t: [FILETIME; 4] = std::mem::zeroed();
        let p = t.as_mut_ptr();
        GetProcessTimes(h.0, p, p.add(1), p.add(2), p.add(3));
        ((t[0].dwHighDateTime as i64) << 32) | t[0].dwLowDateTime as i64
    }
}

/// Encerra o processo, garantindo que o PID ainda é do mesmo processo mostrado na tela.
pub fn kill(pid: u32, create_time: i64) -> Result<(), String> {
    let h = open(pid, PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION)?;
    if created_at(&h) != create_time {
        return Err("o processo já tinha terminado".into());
    }
    let mut critical = 0;
    unsafe { IsProcessCritical(h.0, &mut critical) };
    if critical != 0 {
        return Err("processo crítico: encerrar causaria tela azul".into());
    }
    if unsafe { TerminateProcess(h.0, 1) } == 0 { Err(last_error()) } else { Ok(()) }
}

#[derive(Clone, Default)]
pub struct ProcInfo {
    pub path: Option<String>,
    pub cmdline: Option<String>,
}

pub fn proc_info(pid: u32) -> ProcInfo {
    let Ok(h) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION) else { return ProcInfo::default() };
    let mut info = ProcInfo::default();
    unsafe {
        let mut b = vec![0u16; 32768];
        let mut n = b.len() as u32;
        if QueryFullProcessImageNameW(h.0, 0, b.as_mut_ptr(), &mut n) != 0 {
            info.path = Some(String::from_utf16_lossy(&b[..n as usize]));
        }
        let mut b = vec![0u64; 9000];
        let mut ret = 0;
        // ProcessCommandLineInformation
        if NtQueryInformationProcess(h.0, 60, b.as_mut_ptr().cast(), (b.len() * 8) as u32, &mut ret) >= 0 {
            let u = *(b.as_ptr() as *const UnicodeString);
            if !u.ptr.is_null() {
                let s = std::slice::from_raw_parts(u.ptr, u.len as usize / 2);
                info.cmdline = Some(String::from_utf16_lossy(s));
            }
        }
    }
    info
}

pub fn reveal(path: &str) {
    let args = wide(&format!("/select,\"{path}\""));
    unsafe { ShellExecuteW(null_mut(), wide("open").as_ptr(), wide("explorer.exe").as_ptr(), args.as_ptr(), null(), 1) };
}

pub fn is_admin() -> bool {
    unsafe { IsUserAnAdmin() != 0 }
}

/// Reabre o próprio programa elevado. `false` se o usuário recusar o UAC.
pub fn relaunch_as_admin() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let r = unsafe { ShellExecuteW(null_mut(), wide("runas").as_ptr(), wide(&exe.to_string_lossy()).as_ptr(), null(), null(), 1) };
    r as isize > 32
}

/// Com admin, SeDebugPrivilege permite inspecionar processos de outros usuários.
pub fn enable_debug_privilege() {
    unsafe {
        let mut tok = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut tok) == 0 {
            return;
        }
        let tok = Handle(tok);
        let mut tp: TOKEN_PRIVILEGES = std::mem::zeroed();
        tp.PrivilegeCount = 1;
        tp.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
        if LookupPrivilegeValueW(null(), wide("SeDebugPrivilege").as_ptr(), &mut tp.Privileges[0].Luid) != 0 {
            AdjustTokenPrivileges(tok.0, 0, &tp, 0, null_mut(), null_mut());
        }
    }
}

pub fn uptime_secs() -> u64 {
    unsafe { GetTickCount64() / 1000 }
}

/// (RAM visível ao Windows, RAM instalada, disponível)
pub fn ram() -> (u64, u64, u64) {
    unsafe {
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        GlobalMemoryStatusEx(&mut m);
        let mut kb = 0;
        GetPhysicallyInstalledSystemMemory(&mut kb);
        (m.ullTotalPhys, (kb * 1024).max(m.ullTotalPhys), m.ullAvailPhys)
    }
}

#[derive(Clone, Default, Debug)]
pub struct Stick {
    pub slot: String,
    pub part: String,
    pub kind: &'static str,
    pub bytes: u64,
    pub configured: u32,
    pub millivolts: u32,
}

/// Pentes de memória, direto das tabelas SMBIOS da BIOS.
pub fn sticks() -> Vec<Stick> {
    const RSMB: u32 = 0x5253_4D42;
    let mut b = unsafe {
        let n = GetSystemFirmwareTable(RSMB, 0, null_mut(), 0);
        let mut b = vec![0u8; n as usize];
        GetSystemFirmwareTable(RSMB, 0, b.as_mut_ptr(), n);
        b
    };
    let mut out = vec![];
    if b.len() < 8 {
        return out;
    }
    b.drain(..8);
    let mut i = 0;
    while i + 4 <= b.len() {
        let len = b[i + 1] as usize;
        if len < 4 || i + len > b.len() {
            break;
        }
        let s = &b[i..i + len];
        let mut end = i + len;
        while end + 1 < b.len() && (b[end] != 0 || b[end + 1] != 0) {
            end += 1;
        }
        let strings: Vec<String> = b[i + len..end].split(|c| *c == 0).map(|x| String::from_utf8_lossy(x).trim().to_string()).collect();
        let byte = |o: usize| s.get(o).copied().unwrap_or(0);
        let u16_ = |o: usize| byte(o) as u32 | (byte(o + 1) as u32) << 8;
        let text = |o: usize| (byte(o) as usize).checked_sub(1).and_then(|k| strings.get(k)).cloned().unwrap_or_default();
        if s[0] == 17 {
            let size = u16_(0x0C);
            let mb = match size {
                0 | 0xFFFF => 0,
                0x7FFF => (u16_(0x1C) | u16_(0x1E) << 16) as u64,
                x if x & 0x8000 != 0 => 0,
                x => x as u64,
            };
            if mb > 0 {
                out.push(Stick {
                    slot: format!("{} {}", text(0x11), text(0x10)).trim().to_string(),
                    part: text(0x1A),
                    kind: match byte(0x12) {
                        0x18 => "DDR3",
                        0x1A => "DDR4",
                        0x1E => "LPDDR4",
                        0x22 => "DDR5",
                        0x23 => "LPDDR5",
                        _ => "RAM",
                    },
                    bytes: mb << 20,
                    configured: u16_(0x20),
                    millivolts: u16_(0x26),
                });
            }
        }
        i = end + 2;
    }
    out
}

/// Velocidade anunciada no part number, quando há uma velocidade comercial conhecida nele.
pub fn advertised_speed(part: &str) -> Option<u32> {
    [
        8000, 7600, 7200, 6800, 6600, 6400, 6000, 5600, 5200, 4800, 4400, 4266, 4133, 4000, 3866, 3800, 3733, 3600, 3466, 3400, 3333, 3200,
        3000, 2933, 2666, 2400,
    ]
    .into_iter()
    .find(|s| part.contains(&s.to_string()))
}

#[derive(Clone, Default, Debug)]
pub struct Core {
    /// Índices no vetor de CPUs lógicas
    pub threads: Vec<usize>,
    pub efficiency: u8,
}

#[derive(Clone, Default, Debug)]
pub struct Topology {
    pub name: String,
    pub cores: Vec<Core>,
    /// (nível, tipo, bytes por cache, quantidade)
    pub caches: Vec<(u8, &'static str, u32, u32)>,
}

pub fn topology() -> Topology {
    let mut t = Topology { name: cpu_brand(), ..Default::default() };
    let mut need = 0;
    let mut buf: Vec<u64>;
    unsafe {
        GetLogicalProcessorInformationEx(RelationAll, null_mut(), &mut need);
        buf = vec![0; need as usize / 8 + 1];
        if GetLogicalProcessorInformationEx(RelationAll, buf.as_mut_ptr().cast(), &mut need) == 0 {
            return t;
        }
    }
    let b = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const u8, need as usize) };
    let u32_ = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
    let mut i = 0;
    while i + 8 <= b.len() {
        let (rel, size) = (u32_(i), u32_(i + 4) as usize);
        match rel {
            0 => {
                let mask = u64::from_le_bytes(b[i + 32..i + 40].try_into().unwrap());
                let group = u16::from_le_bytes([b[i + 40], b[i + 41]]) as usize;
                t.cores
                    .push(Core { threads: (0..64).filter(|k| mask >> k & 1 == 1).map(|k| group * 64 + k).collect(), efficiency: b[i + 9] });
            }
            2 => {
                let kind = match u32_(i + 16) {
                    1 => "instruções",
                    2 => "dados",
                    _ => "",
                };
                let key = (b[i + 8], kind, u32_(i + 12));
                match t.caches.iter_mut().find(|c| (c.0, c.1, c.2) == key) {
                    Some(c) => c.3 += 1,
                    None => t.caches.push((key.0, key.1, key.2, 1)),
                }
            }
            _ => {}
        }
        if size == 0 {
            break;
        }
        i += size;
    }
    t.cores.sort_by_key(|c| c.threads.first().copied());
    t.caches.sort_by_key(|c| (c.0, c.1));
    t
}

fn cpu_brand() -> String {
    use std::arch::x86_64::__cpuid;
    let mut v = vec![];
    #[allow(unused_unsafe)]
    for leaf in 0x8000_0002u32..=0x8000_0004 {
        let r = unsafe { __cpuid(leaf) };
        for x in [r.eax, r.ebx, r.ecx, r.edx] {
            v.extend(x.to_le_bytes());
        }
    }
    String::from_utf8_lossy(&v).trim_matches(|c: char| c == '\0' || c == ' ').to_string()
}

/// Barramento e modelo do disco físico, por exemplo "NVMe, WD Blue SN570". Não exige admin.
pub fn disk_model(n: u32) -> Option<String> {
    const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x2D_1400;
    let path = wide(&format!("\\\\.\\PhysicalDrive{n}"));
    let h = unsafe { CreateFileW(path.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, 0, null_mut()) };
    if h == INVALID_HANDLE_VALUE {
        return None;
    }
    let h = Handle(h);
    let query = [0u32; 3]; // StorageDeviceProperty, PropertyStandardQuery
    let mut out = [0u32; 256];
    let mut got = 0;
    let ok = unsafe {
        DeviceIoControl(h.0, IOCTL_STORAGE_QUERY_PROPERTY, query.as_ptr().cast(), 12, out.as_mut_ptr().cast(), 1024, &mut got, null_mut())
    };
    if ok == 0 || got < 32 {
        return None;
    }
    // STORAGE_DEVICE_DESCRIPTOR: ProductIdOffset em 16, BusType em 28
    let bytes = unsafe { std::slice::from_raw_parts(out.as_ptr() as *const u8, got as usize) };
    let bus = match out[7] {
        17 => "NVMe",
        11 => "SATA",
        7 => "USB",
        8 => "RAID",
        _ => "Disco",
    };
    let model = match out[4] as usize {
        0 => String::new(),
        o => bytes.get(o..).map(|b| b.split(|c| *c == 0).next().unwrap_or(b)).map(|b| String::from_utf8_lossy(b).trim().to_string())?,
    };
    Some(if model.is_empty() { bus.to_string() } else { format!("{bus}, {model}") })
}
