#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod collect;
mod cputemp;
mod gpu;
mod memmap;
mod pdh;
mod sys;
mod theme;
mod ui;
mod update;
mod widgets;
use std::io::Write;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--dump") {
        let mut out: Box<dyn Write> = match args.get(i + 1) {
            Some(f) => Box::new(std::fs::File::create(f).expect("não foi possível criar o arquivo")),
            None => Box::new(std::io::stdout()),
        };
        return dump(&mut out).unwrap();
    }
    if args.iter().any(|a| a == "--check-update") {
        return match update::check() {
            Ok(None) => println!("Já é a versão mais nova."),
            Ok(Some(r)) => match update::download(&r, |_| {}) {
                Ok(p) => println!("Versão {} baixada e conferida: {}", r.version, p.display()),
                Err(e) => println!("Versão {} disponível, mas o download falhou: {e}", r.version),
            },
            Err(e) => println!("Não foi possível verificar: {e}"),
        };
    }
    if sys::is_admin() {
        sys::enable_debug_privilege();
    }
    ui::run().expect("não foi possível abrir a janela");
}

/// Modo texto, para conferir os números contra outras ferramentas.
fn dump(o: &mut dyn Write) -> std::io::Result<()> {
    let mut c = collect::Collector::new();
    std::thread::sleep(std::time::Duration::from_secs(1));
    c.sample();
    std::thread::sleep(std::time::Duration::from_secs(1));
    let mut s = c.sample();
    writeln!(o, "{:#?}", c.info)?;
    writeln!(o, "{:#?}\n{:#?}\n{:#?}\n{:?}", s.cpu, s.mem, s.gpus, s.engines)?;
    writeln!(o, "gpu_shared {} disks {:#?} nets {:#?}", s.gpu_shared, s.disks, s.nets)?;
    s.procs.sort_by_key(|p| std::cmp::Reverse(p.ram()));
    writeln!(o, "{} processos, soma cpu {:.1}%", s.procs.len(), s.procs.iter().map(|p| p.cpu).sum::<f64>())?;
    for p in s.procs.iter().take(12) {
        writeln!(
            o,
            "{:>6} {:<28} ram {:>6} MB ws {:>6} MB cpu {:>5.1} gpu {:>5.1} vram {:>5} MB",
            p.raw.pid,
            p.raw.name,
            p.ram() >> 20,
            p.raw.ws >> 20,
            p.cpu,
            p.gpu,
            p.vram >> 20
        )?;
    }
    let t = std::time::Instant::now();
    let tags: Vec<_> = s.pool.iter().map(|t| t.tag).collect();
    let own = sys::tag_owners(&tags);
    writeln!(o, "busca de drivers {:?}", t.elapsed())?;
    for t in s.pool.iter().take(15) {
        writeln!(o, "{:?} np {} KB pg {} KB {:?}", String::from_utf8_lossy(&t.tag), t.nonpaged >> 10, t.paged >> 10, own.get(&t.tag))?;
    }
    writeln!(o, "servicos em {} pids; custo {:.1} ms", s.services.len(), s.cost_ms)?;
    for p in s.procs.iter().take(6).map(|p| p.raw.pid).chain([std::process::id()]) {
        let t = std::time::Instant::now();
        match memmap::analyze(p) {
            Ok(r) => writeln!(
                o,
                "pid {p}: priv {} MB comp {} MB em {:?}: {:?}",
                r.private >> 20,
                r.shared >> 20,
                t.elapsed(),
                r.items.iter().take(6).map(|i| (&i.name, i.kind, (i.private + i.shared) >> 20)).collect::<Vec<_>>()
            )?,
            Err(e) => writeln!(o, "pid {p}: {e}")?,
        }
    }
    Ok(())
}
