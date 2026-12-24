//! Downloading the OCR model files (about 12 MB, once).

use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result};
use ureq::tls::{RootCerts, TlsConfig};

use crate::ocr::{DETECTION_MODEL, RECOGNITION_MODEL};

const URL: &str = "https://ocrs-models.s3-accelerate.amazonaws.com";

/// Where downloads go: `models` next to the executable, one of the places
/// `ocr::models_dir` looks.
pub fn default_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("models")))
        .unwrap_or_else(|| PathBuf::from("models"))
}

/// Downloads the model files missing from `dir`. `progress` gets the file
/// name, the bytes received and the file size when known.
pub fn download(dir: &Path, mut progress: impl FnMut(&str, u64, Option<u64>)) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    // ring rather than aws-lc: it cross-compiles to Windows with MinGW alone.
    // (Its lack of post-quantum key exchange doesn't matter for public files.)
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let tls = TlsConfig::builder()
        .root_certs(RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(Arc::new(provider))
        .build();
    let agent = ureq::Agent::config_builder().tls_config(tls).build().new_agent();
    for name in [DETECTION_MODEL, RECOGNITION_MODEL] {
        let out = dir.join(name);
        if out.is_file() {
            continue;
        }
        let response = agent.get(&format!("{URL}/{name}")).call().with_context(|| format!("downloading {name}"))?;
        let size = response.body().content_length();
        let mut body = response.into_body().into_reader();
        let part = dir.join(format!("{name}.part"));
        let mut file = File::create(&part).with_context(|| format!("creating {}", part.display()))?;
        let mut buf = vec![0; 64 * 1024];
        let mut got = 0u64;
        loop {
            let n = body.read(&mut buf).with_context(|| format!("downloading {name}"))?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])?;
            got += n as u64;
            progress(name, got, size);
        }
        drop(file);
        fs::rename(&part, &out)?;
    }
    Ok(())
}
