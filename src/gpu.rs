//! Sensores da GPU NVIDIA via NVML (a mesma biblioteca do nvidia-smi).
use nvml_wrapper::Nvml;
use nvml_wrapper::bitmasks::device::ThrottleReasons;
use nvml_wrapper::enum_wrappers::device::{Clock, PcieUtilCounter, TemperatureSensor};

#[derive(Clone, Default, Debug)]
pub struct GpuStatic {
    pub name: String,
    pub driver: String,
    pub vbios: String,
    pub cuda_cores: Option<u32>,
    pub bus_width: Option<u32>,
    pub max_core: Option<u32>,
    pub max_mem: Option<u32>,
    pub pcie_max: Option<(u32, u32)>,
    pub power_limit: Option<f64>,
}

/// `None` significa que a placa não expõe aquele sensor.
#[derive(Clone, Default, Debug)]
pub struct GpuSample {
    pub core: Option<u32>,
    pub shader: Option<u32>,
    pub mem: Option<u32>,
    pub video: Option<u32>,
    pub temp: Option<u32>,
    pub watts: Option<f64>,
    pub fans: Vec<(u32, Option<u32>)>,
    pub util: Option<u32>,
    pub mem_util: Option<u32>,
    pub enc: Option<u32>,
    pub dec: Option<u32>,
    pub vram_used: u64,
    pub vram_total: u64,
    pub pstate: String,
    pub pcie: Option<(u32, u32)>,
    pub pcie_rx: Option<f64>,
    pub pcie_tx: Option<f64>,
    pub limits: Vec<&'static str>,
}

pub struct Gpu {
    nvml: Nvml,
    pub count: u32,
}

impl Gpu {
    pub fn new() -> Option<Self> {
        let nvml = Nvml::init().ok()?;
        let count = nvml.device_count().ok()?;
        (count > 0).then_some(Self { nvml, count })
    }

    pub fn info(&self, i: u32) -> GpuStatic {
        let Ok(d) = self.nvml.device_by_index(i) else { return Default::default() };
        GpuStatic {
            name: d.name().unwrap_or_default(),
            driver: self.nvml.sys_driver_version().unwrap_or_default(),
            vbios: d.vbios_version().unwrap_or_default(),
            cuda_cores: d.num_cores().ok(),
            bus_width: d.memory_bus_width().ok(),
            max_core: d.max_clock_info(Clock::Graphics).ok(),
            max_mem: d.max_clock_info(Clock::Memory).ok(),
            pcie_max: d.max_pcie_link_gen().ok().zip(d.max_pcie_link_width().ok()),
            power_limit: d.enforced_power_limit().ok().map(|x| x as f64 / 1000.0),
        }
    }

    pub fn sample(&self, i: u32) -> GpuSample {
        let Ok(d) = self.nvml.device_by_index(i) else { return Default::default() };
        let util = d.utilization_rates().ok();
        let mem = d.memory_info().ok();
        let mut limits = vec![];
        if let Ok(r) = d.current_throttle_reasons() {
            for (bit, text) in [
                (ThrottleReasons::GPU_IDLE, "ociosa"),
                (ThrottleReasons::SW_POWER_CAP, "limite de energia"),
                (ThrottleReasons::SW_THERMAL_SLOWDOWN, "temperatura"),
                (ThrottleReasons::HW_THERMAL_SLOWDOWN, "temperatura crítica"),
                (ThrottleReasons::HW_POWER_BRAKE_SLOWDOWN, "corte de energia da fonte"),
                (ThrottleReasons::HW_SLOWDOWN, "proteção do hardware"),
                (ThrottleReasons::APPLICATIONS_CLOCKS_SETTING, "clock definido por aplicativo"),
                (ThrottleReasons::SYNC_BOOST, "sincronia entre GPUs"),
            ] {
                if r.contains(bit) {
                    limits.push(text);
                }
            }
        }
        GpuSample {
            core: d.clock_info(Clock::Graphics).ok(),
            shader: d.clock_info(Clock::SM).ok(),
            mem: d.clock_info(Clock::Memory).ok(),
            video: d.clock_info(Clock::Video).ok(),
            temp: d.temperature(TemperatureSensor::Gpu).ok(),
            watts: d.power_usage().ok().map(|x| x as f64 / 1000.0),
            fans: (0..d.num_fans().unwrap_or(0)).filter_map(|f| Some((d.fan_speed(f).ok()?, d.fan_speed_rpm(f).ok()))).collect(),
            util: util.as_ref().map(|u| u.gpu),
            mem_util: util.as_ref().map(|u| u.memory),
            enc: d.encoder_utilization().ok().map(|u| u.utilization),
            dec: d.decoder_utilization().ok().map(|u| u.utilization),
            vram_used: mem.as_ref().map_or(0, |m| m.used),
            vram_total: mem.as_ref().map_or(0, |m| m.total),
            pstate: d.performance_state().map(|p| format!("P{}", p.as_c())).unwrap_or_default(),
            pcie: d.current_pcie_link_gen().ok().zip(d.current_pcie_link_width().ok()),
            pcie_rx: d.pcie_throughput(PcieUtilCounter::Receive).ok().map(|k| k as f64 * 1024.0),
            pcie_tx: d.pcie_throughput(PcieUtilCounter::Send).ok().map(|k| k as f64 * 1024.0),
            limits,
        }
    }
}
