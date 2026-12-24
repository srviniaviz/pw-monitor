//! Atualização automática pelos Releases do GitHub.
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const LATEST: &str = "https://api.github.com/repos/srviniaviz/pw-monitor/releases/latest";
const DOWNLOADS: &str = "https://github.com/srviniaviz/pw-monitor/releases/download/";
const MAX_MSI: u64 = 200 << 20;

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    url: String,
    sha256: String,
}

#[derive(Clone, Default)]
pub enum State {
    #[default]
    None,
    Available(Release),
    Downloading(f32),
    /// O assistente do Windows assumiu; o programa deve fechar.
    Installing,
    Failed(String),
}

pub type Shared = Arc<Mutex<State>>;

fn parse(v: &str) -> Option<[u32; 3]> {
    let mut it = v.trim_start_matches('v').split('.').map(|x| x.parse().ok());
    let r = [it.next()??, it.next()??, it.next()??];
    it.next().is_none().then_some(r)
}

fn newer(tag: &str, current: &str) -> bool {
    matches!((parse(tag), parse(current)), (Some(a), Some(b)) if a > b)
}

fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .user_agent(concat!("pw-monitor/", env!("CARGO_PKG_VERSION")))
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(300)))
        .build()
        .into()
}

/// `Ok(None)` quando já é a versão mais nova.
pub fn check() -> Result<Option<Release>, String> {
    let mut res = match agent().get(LATEST).header("Accept", "application/vnd.github+json").call() {
        // Nenhuma versão publicada ainda
        Err(ureq::Error::StatusCode(404)) => return Ok(None),
        r => r.map_err(|e| e.to_string())?,
    };
    let json: serde_json::Value = res.body_mut().read_json().map_err(|e| e.to_string())?;
    Ok(pick(&json, env!("CARGO_PKG_VERSION")))
}

fn pick(json: &serde_json::Value, current: &str) -> Option<Release> {
    let tag = json["tag_name"].as_str()?;
    if !newer(tag, current) {
        return None;
    }
    let msi = json["assets"].as_array()?.iter().find(|a| a["name"].as_str().is_some_and(|n| n.ends_with("-x64.msi")))?;
    let url = msi["browser_download_url"].as_str()?;
    let sha256 = msi["digest"].as_str()?.strip_prefix("sha256:")?;
    url.starts_with(DOWNLOADS).then(|| Release {
        version: tag.trim_start_matches('v').into(),
        url: url.into(),
        sha256: sha256.to_lowercase(),
    })
}

/// Baixa o MSI e só devolve o caminho se o SHA-256 publicado conferir.
pub fn download(r: &Release, mut progress: impl FnMut(f32)) -> Result<PathBuf, String> {
    let mut res = agent().get(&r.url).call().map_err(|e| e.to_string())?;
    let total = res.body().content_length().unwrap_or(0).max(1) as f32;
    let path = std::env::temp_dir().join(format!("pw-monitor-{}-x64.msi", r.version));
    let mut file = std::fs::File::create(&path).map_err(|e| e.to_string())?;
    let mut body = res.body_mut().as_reader().take(MAX_MSI);
    let (mut hash, mut buf, mut done) = (Sha256::new(), vec![0u8; 1 << 16], 0usize);
    loop {
        let n = body.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        done += n;
        progress(done as f32 / total);
    }
    drop(file);
    let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if got != r.sha256 {
        let _ = std::fs::remove_file(&path);
        return Err("o arquivo baixado não confere com o publicado".into());
    }
    Ok(path)
}

/// Só a cópia instalada se atualiza sozinha; uma cópia solta abriria uma segunda instalação.
pub fn installed() -> bool {
    let (Ok(exe), Ok(dir)) = (std::env::current_exe(), std::env::var("ProgramFiles")) else { return false };
    exe.starts_with(dir)
}

pub fn watch(state: Shared, repaint: impl Fn() + Send + 'static) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(5));
        loop {
            // Sem internet não é erro para quem usa: tenta de novo no próximo ciclo.
            if let Ok(Some(r)) = check() {
                let mut s = state.lock().unwrap();
                if matches!(*s, State::None | State::Available(_)) {
                    *s = State::Available(r);
                    drop(s);
                    repaint();
                }
            }
            std::thread::sleep(Duration::from_secs(6 * 3600));
        }
    });
}

pub fn install(r: Release, state: Shared, repaint: impl Fn() + Send + 'static) {
    *state.lock().unwrap() = State::Downloading(0.0);
    std::thread::spawn(move || {
        let result = download(&r, |p| {
            *state.lock().unwrap() = State::Downloading(p);
            repaint();
        })
        .and_then(|msi| {
            // LAUNCHAPP reabre o programa no fim da instalação.
            std::process::Command::new("msiexec.exe")
                .arg("/i")
                .arg(msi)
                .args(["/passive", "/norestart", "LAUNCHAPP=1"])
                .spawn()
                .map_err(|e| e.to_string())
        });
        *state.lock().unwrap() = match result {
            Ok(_) => State::Installing,
            Err(e) => State::Failed(e),
        };
        repaint();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions_as_numbers() {
        assert!(newer("v0.10.0", "0.9.9"));
        assert!(!newer("v0.1.0", "0.1.0"));
        assert!(!newer("v0.1.0", "0.2.0"));
        assert!(!newer("nightly", "0.1.0"));
    }

    #[test]
    fn picks_only_official_msi_with_digest() {
        let rel = |url: &str, digest: &str| {
            serde_json::json!({"tag_name": "v9.0.0", "assets": [
                {"name": "notas.txt"},
                {"name": "pw-monitor-9.0.0-x64.msi", "browser_download_url": url, "digest": digest}
            ]})
        };
        let ok = format!("{DOWNLOADS}v9.0.0/pw-monitor-9.0.0-x64.msi");
        assert_eq!(pick(&rel(&ok, "sha256:AB"), "0.1.0").unwrap().sha256, "ab");
        assert!(pick(&rel("https://exemplo.com/x-x64.msi", "sha256:ab"), "0.1.0").is_none());
        assert!(pick(&rel(&ok, ""), "0.1.0").is_none());
    }
}
