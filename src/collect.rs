//! Thread de coleta: a cada intervalo monta um `Snapshot` completo e o histórico.
use crate::cputemp::*;
use crate::gpu::*;
use crate::pdh::*;
use crate::sys::*;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const HISTORY: usize = 180;

#[derive(Clone, Default, Debug)]
pub struct Cpu {
    pub load: f64,
    pub kernel: f64,
    pub interrupt: f64,
    pub interrupts: f64,
    pub dpc: f64,
    /// Por CPU lógica: carga (%), clock efetivo (MHz)
    pub threads: Vec<(f64, f64)>,
    pub base_mhz: f64,
    pub ctx_switches: f64,
    pub queue: f64,
    pub temp: Option<f64>,
    pub watts: Option<f64>,
}

impl Cpu {
    /// Clock do núcleo: a maior leitura entre as suas threads.
    pub fn core_mhz(&self, c: &Core) -> f64 {
        c.threads.iter().filter_map(|t| self.threads.get(*t)).fold(0.0, |m, t| m.max(t.1))
    }
}

#[derive(Clone, Default, Debug)]
pub struct Mem {
    pub total: u64,
    pub installed: u64,
    pub in_use: u64,
    pub modified: u64,
    pub standby: u64,
    pub free: u64,
    pub processes: u64,
    pub compressed: u64,
    pub nonpaged: u64,
    pub paged: u64,
    pub sys_cache: u64,
    pub drivers: u64,
    /// O que sobra: páginas compartilhadas, tabelas de páginas e memória travada por drivers
    pub other: u64,
    pub commit: u64,
    pub commit_limit: u64,
    pub hard_faults: f64,
}

#[derive(Clone, Default, Debug)]
pub struct Proc {
    pub raw: RawProc,
    pub cpu: f64,
    pub gpu: f64,
    pub vram: u64,
    pub io: f64,
}

impl Proc {
    /// RAM que voltaria se o processo fechasse. O processo de compressão guarda
    /// páginas de outros, e o Windows só o contabiliza no working set total.
    pub fn ram(&self) -> u64 {
        if self.raw.name == "Memory Compression" { self.raw.ws } else { self.raw.ws_private }
    }
}

#[derive(Clone, Default, Debug)]
pub struct Disk {
    pub name: String,
    pub active: f64,
    pub read: f64,
    pub write: f64,
    pub latency_ms: f64,
}

#[derive(Clone, Default, Debug)]
pub struct Net {
    pub name: String,
    pub down: f64,
    pub up: f64,
    pub link_bits: f64,
}

#[derive(Clone, Default, Debug)]
pub struct Snapshot {
    pub cpu: Cpu,
    pub mem: Mem,
    pub gpus: Vec<GpuSample>,
    /// Uso por tipo de motor da GPU (3D, Copy, VideoDecode...)
    pub engines: Vec<(String, f64)>,
    pub gpu_shared: u64,
    pub procs: Vec<Proc>,
    pub disks: Vec<Disk>,
    pub nets: Vec<Net>,
    pub pool: Vec<PoolTag>,
    pub services: Arc<HashMap<u32, Vec<String>>>,
    pub cost_ms: f64,
}

#[derive(Default, Debug)]
pub struct Static {
    pub topo: Topology,
    pub sticks: Vec<Stick>,
    pub gpus: Vec<GpuStatic>,
    /// Por que não há temperatura da CPU, quando não há
    pub cpu_sensor_off: Option<SensorOff>,
    /// número do disco -> barramento e modelo
    pub disks: HashMap<u32, String>,
}

#[derive(Default)]
pub struct Shared {
    pub snap: Arc<Snapshot>,
    pub hist: HashMap<String, VecDeque<f32>>,
    pub info: Arc<Static>,
}

impl Shared {
    fn push(&mut self, key: String, v: f64) {
        let q = self.hist.entry(key).or_default();
        if q.len() == HISTORY {
            q.pop_front();
        }
        q.push_back(v as f32);
    }

    fn record(&mut self, s: Snapshot, info: &Arc<Static>) {
        self.info = info.clone();
        self.push("cpu".into(), s.cpu.load);
        let mut sum = 0.0;
        for (i, c) in info.topo.cores.iter().enumerate() {
            let mhz = s.cpu.core_mhz(c);
            sum += mhz;
            self.push(format!("ghz{i}"), mhz / 1000.0);
        }
        self.push("ghz".into(), sum / 1000.0 / info.topo.cores.len().max(1) as f64);
        for (k, v) in [("cpu.temp", s.cpu.temp), ("cpu.watts", s.cpu.watts)] {
            if let Some(v) = v {
                self.push(k.into(), v);
            }
        }
        self.push("mem".into(), s.mem.in_use as f64);
        self.push("commit".into(), s.mem.commit as f64);
        for (i, g) in s.gpus.iter().enumerate() {
            for (k, v) in [
                ("util", g.util.map(f64::from)),
                ("core", g.core.map(f64::from)),
                ("mem", g.mem.map(f64::from)),
                ("temp", g.temp.map(f64::from)),
                ("watts", g.watts),
                ("vram", Some(g.vram_used as f64)),
            ] {
                if let Some(v) = v {
                    self.push(format!("gpu{i}.{k}"), v);
                }
            }
        }
        for d in &s.disks {
            self.push(format!("disk.a.{}", d.name), d.active);
            self.push(format!("disk.r.{}", d.name), d.read);
            self.push(format!("disk.w.{}", d.name), d.write);
        }
        for n in &s.nets {
            self.push(format!("net.d.{}", n.name), n.down);
            self.push(format!("net.u.{}", n.name), n.up);
        }
        self.push("net".into(), s.nets.iter().map(|n| n.down + n.up).sum());
        self.push("procs".into(), s.procs.len() as f64);
        self.snap = Arc::new(s);
    }
}

pub struct Collector {
    q: Query,
    c: HashMap<&'static str, Counter>,
    gpu: Option<Gpu>,
    sensor: Option<CpuSensor>,
    pub info: Arc<Static>,
    buf: Vec<u64>,
    prev: HashMap<(u32, i64), (i64, u64)>,
    prev_at: Instant,
    pool: Vec<PoolTag>,
    services: Arc<HashMap<u32, Vec<String>>>,
    tick: u64,
}

const COUNTERS: &[&str] = &[
    r"\Processor Information(*)\% Processor Time",
    r"\Processor Information(*)\% Processor Performance",
    r"\Processor Information(*)\Processor Frequency",
    r"\Processor Information(_Total)\% Privileged Time",
    r"\Processor Information(_Total)\% Interrupt Time",
    r"\Processor Information(_Total)\% DPC Time",
    r"\System\Context Switches/sec",
    r"\System\Processor Queue Length",
    r"\Memory\Standby Cache Core Bytes",
    r"\Memory\Standby Cache Normal Priority Bytes",
    r"\Memory\Standby Cache Reserve Bytes",
    r"\Memory\Free & Zero Page List Bytes",
    r"\Memory\Modified Page List Bytes",
    r"\Memory\Pool Nonpaged Bytes",
    r"\Memory\Pool Paged Resident Bytes",
    r"\Memory\System Cache Resident Bytes",
    r"\Memory\System Driver Resident Bytes",
    r"\Memory\System Code Resident Bytes",
    r"\Memory\Committed Bytes",
    r"\Memory\Commit Limit",
    r"\Memory\Pages Input/sec",
    r"\GPU Engine(*)\Utilization Percentage",
    r"\GPU Process Memory(*)\Local Usage",
    r"\GPU Adapter Memory(*)\Shared Usage",
    r"\PhysicalDisk(*)\% Idle Time",
    r"\PhysicalDisk(*)\Disk Read Bytes/sec",
    r"\PhysicalDisk(*)\Disk Write Bytes/sec",
    r"\PhysicalDisk(*)\Avg. Disk sec/Transfer",
    r"\PhysicalDisk(*)\Current Disk Queue Length",
    r"\Network Interface(*)\Bytes Received/sec",
    r"\Network Interface(*)\Bytes Sent/sec",
    r"\Network Interface(*)\Current Bandwidth",
    r"\Processor Information(_Total)\Interrupts/sec",
];

/// "0,13" -> (0, 13); ignora os agregados "_Total"
fn cpu_index(inst: &str) -> Option<(usize, usize)> {
    let (g, n) = inst.split_once(',')?;
    Some((g.parse().ok()?, n.parse().ok()?))
}

fn gpu_pid(inst: &str) -> Option<u32> {
    inst.strip_prefix("pid_")?.split('_').next()?.parse().ok()
}

impl Collector {
    pub fn new() -> Self {
        let q = Query::new();
        let c = COUNTERS.iter().map(|p| (*p, q.add(p))).collect();
        q.collect();
        let gpu = Gpu::new();
        let (sensor, cpu_sensor_off) = match CpuSensor::new() {
            Ok(s) => (Some(s), None),
            Err(e) => (None, Some(e)),
        };
        let info = Arc::new(Static {
            cpu_sensor_off,
            disks: (0..16).filter_map(|n| Some((n, disk_model(n)?))).collect(),
            topo: topology(),
            sticks: sticks(),
            gpus: gpu.as_ref().map(|g| (0..g.count).map(|i| g.info(i)).collect()).unwrap_or_default(),
        });
        let mut s = Self {
            q,
            c,
            gpu,
            sensor,
            info,
            buf: vec![],
            prev: HashMap::new(),
            prev_at: Instant::now(),
            pool: vec![],
            services: Default::default(),
            tick: 0,
        };
        s.procs(&HashMap::new(), &HashMap::new()); // linha de base para os deltas
        s
    }

    fn one(&mut self, k: &str) -> f64 {
        self.q.one(&self.c[k])
    }

    fn by_name(&mut self, k: &str) -> HashMap<String, f64> {
        let mut m = HashMap::new();
        self.q.each(&self.c[k], |n, v| {
            m.insert(n.to_string(), v);
        });
        m
    }

    fn cpu(&mut self) -> Cpu {
        // No Windows cada grupo tem até 64 CPUs lógicas; usamos o mesmo índice da topologia.
        let slots = self.info.topo.cores.iter().flat_map(|c| &c.threads).max().map_or(0, |m| m + 1);
        let mut threads = vec![(0.0, 0.0); slots];
        let mut perf = vec![0.0; slots];
        let mut cpu = Cpu::default();
        self.q.each(&self.c[COUNTERS[0]], |n, v| match cpu_index(n) {
            Some((g, i)) => {
                if let Some(t) = threads.get_mut(g * 64 + i) {
                    t.0 = v.clamp(0.0, 100.0);
                }
            }
            None if n == "_Total" => cpu.load = v.clamp(0.0, 100.0),
            None => {}
        });
        self.q.each(&self.c[COUNTERS[1]], |n, v| {
            if let Some((g, i)) = cpu_index(n)
                && let Some(p) = perf.get_mut(g * 64 + i)
            {
                *p = v;
            }
        });
        self.q.each(&self.c[COUNTERS[2]], |n, v| {
            if let Some((g, i)) = cpu_index(n)
                && let Some(t) = threads.get_mut(g * 64 + i)
            {
                t.1 = v * perf[g * 64 + i] / 100.0;
                cpu.base_mhz = cpu.base_mhz.max(v);
            }
        });
        cpu.threads = threads;
        cpu.kernel = self.one(COUNTERS[3]);
        cpu.interrupt = self.one(COUNTERS[4]);
        cpu.dpc = self.one(COUNTERS[5]);
        cpu.interrupts = self.one(r"\Processor Information(_Total)\Interrupts/sec");
        cpu.ctx_switches = self.one(COUNTERS[6]);
        cpu.queue = self.one(COUNTERS[7]);
        if let Some(s) = &mut self.sensor {
            let r = s.read();
            cpu.temp = r.temp;
            cpu.watts = r.watts;
        }
        cpu
    }

    fn procs(&mut self, gpu: &HashMap<u32, f64>, vram: &HashMap<u32, u64>) -> Vec<Proc> {
        let raws = processes(&mut self.buf);
        let now = Instant::now();
        let dt = (now - self.prev_at).as_secs_f64().max(0.001);
        self.prev_at = now;
        let ncpu = self.info.topo.cores.iter().map(|c| c.threads.len()).sum::<usize>().max(1) as f64;
        let mut next = HashMap::with_capacity(raws.len());
        let out = raws
            .into_iter()
            .map(|r| {
                let key = (r.pid, r.create_time);
                let io = r.read + r.written;
                let (c0, io0) = self.prev.get(&key).copied().unwrap_or((r.cpu_time, io));
                next.insert(key, (r.cpu_time, io));
                Proc {
                    cpu: (r.cpu_time - c0) as f64 / 1e7 / dt / ncpu * 100.0,
                    io: io.saturating_sub(io0) as f64 / dt,
                    gpu: gpu.get(&r.pid).copied().unwrap_or(0.0),
                    vram: vram.get(&r.pid).copied().unwrap_or(0),
                    raw: r,
                }
            })
            .collect();
        self.prev = next;
        out
    }

    pub fn sample(&mut self) -> Snapshot {
        let t0 = Instant::now();
        self.q.collect();
        let mut s = Snapshot { cpu: self.cpu(), ..Default::default() };

        // GPU: soma os processos dentro de cada motor e mostra o motor mais ocupado do tipo.
        let mut per_engine: HashMap<String, f64> = HashMap::new();
        let mut per_proc: HashMap<(u32, String), f64> = HashMap::new();
        self.q.each(&self.c[r"\GPU Engine(*)\Utilization Percentage"], |n, v| {
            if let (Some(pid), Some(at)) = (gpu_pid(n), n.find("luid_")) {
                *per_engine.entry(n[at..].to_string()).or_default() += v;
                *per_proc.entry((pid, n[at..].to_string())).or_default() += v;
            }
        });
        let mut types: HashMap<String, f64> = HashMap::new();
        for (e, v) in per_engine {
            let ty = e.split("engtype_").nth(1).unwrap_or("").to_string();
            if !ty.is_empty() {
                let x = types.entry(ty).or_default();
                *x = x.max(v.min(100.0));
            }
        }
        s.engines = types.into_iter().collect();
        s.engines.sort_by(|a, b| a.0.cmp(&b.0));
        let mut gpu_pct: HashMap<u32, f64> = HashMap::new();
        for ((pid, _), v) in per_proc {
            let x = gpu_pct.entry(pid).or_default();
            *x = x.max(v.min(100.0));
        }
        let mut vram: HashMap<u32, u64> = HashMap::new();
        self.q.each(&self.c[r"\GPU Process Memory(*)\Local Usage"], |n, v| {
            if let Some(pid) = gpu_pid(n) {
                *vram.entry(pid).or_default() += v as u64;
            }
        });
        self.q.each(&self.c[r"\GPU Adapter Memory(*)\Shared Usage"], |_, v| s.gpu_shared += v as u64);
        if let Some(g) = &self.gpu {
            s.gpus = (0..g.count).map(|i| g.sample(i)).collect();
        }

        s.procs = self.procs(&gpu_pct, &vram);
        s.mem = self.mem(&s.procs);

        let idle = self.by_name(r"\PhysicalDisk(*)\% Idle Time");
        let read = self.by_name(r"\PhysicalDisk(*)\Disk Read Bytes/sec");
        let write = self.by_name(r"\PhysicalDisk(*)\Disk Write Bytes/sec");
        let lat = self.by_name(r"\PhysicalDisk(*)\Avg. Disk sec/Transfer");
        let queue = self.by_name(r"\PhysicalDisk(*)\Current Disk Queue Length");
        let get = |m: &HashMap<String, f64>, k: &str| m.get(k).copied().unwrap_or(0.0);
        s.disks = queue
            .keys()
            .filter(|n| *n != "_Total")
            .map(|n| Disk {
                name: n.clone(),
                active: idle.get(n).map_or(0.0, |i| (100.0 - i).clamp(0.0, 100.0)),
                read: get(&read, n),
                write: get(&write, n),
                latency_ms: get(&lat, n) * 1000.0,
            })
            .collect();
        s.disks.sort_by(|a, b| a.name.cmp(&b.name));

        let down = self.by_name(r"\Network Interface(*)\Bytes Received/sec");
        let up = self.by_name(r"\Network Interface(*)\Bytes Sent/sec");
        let link = self.by_name(r"\Network Interface(*)\Current Bandwidth");
        s.nets = link.iter().map(|(n, l)| Net { name: n.clone(), down: get(&down, n), up: get(&up, n), link_bits: *l }).collect();
        s.nets.sort_by(|a, b| a.name.cmp(&b.name));

        if self.tick.is_multiple_of(3) {
            self.pool = pool_tags(&mut self.buf);
        }
        if self.tick.is_multiple_of(15) {
            self.services = Arc::new(services());
        }
        self.tick += 1;
        s.pool = self.pool.clone();
        s.services = self.services.clone();
        s.cost_ms = t0.elapsed().as_secs_f64() * 1000.0;
        s
    }

    fn mem(&mut self, procs: &[Proc]) -> Mem {
        let (total, installed, _) = ram();
        let mut b = |k: &str| self.q.one(&self.c[k]).max(0.0) as u64;
        let mut m = Mem {
            total,
            installed,
            standby: b(r"\Memory\Standby Cache Core Bytes")
                + b(r"\Memory\Standby Cache Normal Priority Bytes")
                + b(r"\Memory\Standby Cache Reserve Bytes"),
            free: b(r"\Memory\Free & Zero Page List Bytes"),
            modified: b(r"\Memory\Modified Page List Bytes"),
            nonpaged: b(r"\Memory\Pool Nonpaged Bytes"),
            paged: b(r"\Memory\Pool Paged Resident Bytes"),
            sys_cache: b(r"\Memory\System Cache Resident Bytes"),
            drivers: b(r"\Memory\System Driver Resident Bytes") + b(r"\Memory\System Code Resident Bytes"),
            commit: b(r"\Memory\Committed Bytes"),
            commit_limit: b(r"\Memory\Commit Limit"),
            hard_faults: b(r"\Memory\Pages Input/sec") as f64,
            ..Default::default()
        };
        for p in procs {
            if p.raw.name == "Memory Compression" {
                m.compressed += p.ram();
            } else {
                m.processes += p.ram();
            }
        }
        m.in_use = total.saturating_sub(m.standby + m.free + m.modified);
        m.other = m.in_use.saturating_sub(m.processes + m.compressed + m.nonpaged + m.paged + m.sys_cache + m.drivers);
        m
    }
}

pub fn spawn(shared: Arc<Mutex<Shared>>, interval_ms: Arc<AtomicU64>, repaint: impl Fn() + Send + 'static) {
    std::thread::spawn(move || {
        let mut c = Collector::new();
        std::thread::sleep(Duration::from_millis(400));
        loop {
            let t = Instant::now();
            let s = c.sample();
            shared.lock().unwrap().record(s, &c.info);
            repaint();
            // Dorme em fatias para que a troca de intervalo valha na hora.
            while t.elapsed() < Duration::from_millis(interval_ms.load(Ordering::Relaxed)) {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    });
}
