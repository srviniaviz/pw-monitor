//! Raio-X da RAM de um processo: cada página residente é atribuída à região
//! (heap, pilha, DLL, arquivo mapeado...) a que pertence.
use crate::sys::{last_error, open};
use std::collections::HashMap;
use windows_sys::Win32::System::Memory::*;
use windows_sys::Win32::System::ProcessStatus::*;
use windows_sys::Win32::System::Threading::*;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Heap,
    Stack,
    Jit,
    Image,
    File,
    Shared,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Heap => "Heap e dados privados",
            Kind::Stack => "Pilhas de threads",
            Kind::Jit => "Código gerado (JIT)",
            Kind::Image => "Executável e DLLs",
            Kind::File => "Arquivos mapeados",
            Kind::Shared => "Memória compartilhada",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Item {
    pub kind: Kind,
    pub name: String,
    pub path: String,
    /// Bytes na RAM só deste processo
    pub private: u64,
    /// Bytes na RAM que podem ser divididos com outros processos
    pub shared: u64,
    pub regions: u32,
}

#[derive(Clone, Default, Debug)]
pub struct Report {
    pub items: Vec<Item>,
    pub private: u64,
    pub shared: u64,
    /// Processos que o Windows não deixou ler, ao somar vários
    pub denied: usize,
}

impl Report {
    /// (tipo, bytes só do programa, bytes compartilháveis), do maior para o menor
    pub fn kinds(&self) -> Vec<(Kind, u64, u64)> {
        let mut v: Vec<(Kind, u64, u64)> = vec![];
        for i in &self.items {
            match v.iter_mut().find(|x| x.0 == i.kind) {
                Some(x) => {
                    x.1 += i.private;
                    x.2 += i.shared;
                }
                None => v.push((i.kind, i.private, i.shared)),
            }
        }
        v.sort_by_key(|x| std::cmp::Reverse(x.1));
        v
    }
}

/// Soma vários processos do mesmo programa. Páginas compartilhadas se repetem entre
/// eles, então nesse caso só a parte privada tem significado.
pub fn analyze_all(pids: &[u32]) -> Result<Report, String> {
    let mut sum = Report::default();
    let mut last = String::new();
    for p in pids {
        match analyze(*p) {
            Ok(r) => {
                sum.private += r.private;
                sum.shared += r.shared;
                sum.items.extend(r.items);
            }
            Err(e) => {
                sum.denied += 1;
                last = e;
            }
        }
    }
    if sum.denied == pids.len() { Err(last) } else { Ok(sum) }
}

struct Alloc {
    kind: Kind,
    base: usize,
    guard: bool,
    exec: bool,
    private: u64,
    shared: u64,
}

pub fn analyze(pid: u32) -> Result<Report, String> {
    let h = open(pid, PROCESS_QUERY_INFORMATION | PROCESS_VM_READ)?;

    // Lista de todas as páginas residentes. Cresce enquanto o processo aloca, daí a folga.
    let mut ws = vec![0usize; 1 << 16];
    let mut ok = false;
    for _ in 0..12 {
        let bytes = (ws.len() * 8).min(u32::MAX as usize & !7) as u32;
        if unsafe { K32QueryWorkingSet(h.0, ws.as_mut_ptr().cast(), bytes) } != 0 {
            ok = true;
            break;
        }
        if std::io::Error::last_os_error().raw_os_error() != Some(24) {
            return Err(last_error()); // 24 = ERROR_BAD_LENGTH, buffer pequeno
        }
        let n = ws[0] + ws[0] / 8 + 4096;
        ws = vec![0; n.max(ws.len() + 4096)];
    }
    if !ok {
        return Err("o processo está alocando rápido demais; tente de novo".into());
    }
    let count = ws[0].min(ws.len() - 1);
    let mut pages = ws[1..=count].to_vec();
    pages.sort_unstable();

    let mut allocs: Vec<Alloc> = vec![];
    let (mut addr, mut next) = (0usize, 0usize);
    loop {
        let mut m: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { VirtualQueryEx(h.0, addr as *const _, &mut m, size_of_val(&m)) } == 0 {
            break;
        }
        let end = (m.BaseAddress as usize).saturating_add(m.RegionSize);
        if end <= addr {
            break;
        }
        addr = end;
        if m.State == MEM_FREE {
            continue;
        }
        let base = m.AllocationBase as usize;
        if allocs.last().is_none_or(|a| a.base != base) {
            let kind = match m.Type {
                MEM_IMAGE => Kind::Image,
                MEM_MAPPED => Kind::File,
                _ => Kind::Heap,
            };
            allocs.push(Alloc { kind, base, guard: false, exec: false, private: 0, shared: 0 });
        }
        let a = allocs.last_mut().unwrap();
        a.guard |= m.Protect & PAGE_GUARD != 0;
        a.exec |= m.Protect & 0xF0 != 0;
        while next < pages.len() && (pages[next] & !0xFFF) < end {
            // bit 8 = página compartilhável
            if pages[next] & 0x100 != 0 {
                a.shared += 4096
            } else {
                a.private += 4096
            }
            next += 1;
        }
    }

    let mut groups: HashMap<(Kind, String), Item> = HashMap::new();
    let mut rep = Report::default();
    let mut name_buf = [0u16; 1024];
    for a in allocs.iter().filter(|a| a.private + a.shared > 0) {
        rep.private += a.private;
        rep.shared += a.shared;
        let mut path = String::new();
        let mut kind = a.kind;
        if matches!(kind, Kind::Image | Kind::File) {
            let n = unsafe { K32GetMappedFileNameW(h.0, a.base as *const _, name_buf.as_mut_ptr(), name_buf.len() as u32) };
            path = String::from_utf16_lossy(&name_buf[..n as usize]);
            if path.is_empty() && kind == Kind::File {
                kind = Kind::Shared;
            }
        } else if a.guard {
            kind = Kind::Stack;
        } else if a.exec {
            kind = Kind::Jit;
        }
        let name = match path.rsplit('\\').next() {
            Some(n) if !n.is_empty() => n.to_string(),
            _ => kind.label().to_string(),
        };
        let it = groups.entry((kind, if path.is_empty() { name.clone() } else { path.clone() })).or_insert(Item {
            kind,
            name,
            path,
            private: 0,
            shared: 0,
            regions: 0,
        });
        it.private += a.private;
        it.shared += a.shared;
        it.regions += 1;
    }
    rep.items = groups.into_values().collect();
    rep.items.sort_by_key(|i| std::cmp::Reverse(i.private + i.shared));
    Ok(rep)
}
