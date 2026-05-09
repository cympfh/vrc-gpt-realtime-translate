use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub device: Option<String>,
    #[serde(default = "default_alpha")]
    pub alpha: f32,
    #[serde(default = "default_silence_time")]
    pub silence_time: f32,
    #[serde(default = "default_beta")]
    pub beta: f32,
    #[serde(default = "default_osc_port")]
    pub osc_port: u16,
    #[serde(default = "default_target_lang")]
    pub target_lang: String,
}

fn default_alpha() -> f32 {
    -40.0
}
fn default_silence_time() -> f32 {
    1800.0
}
fn default_beta() -> f32 {
    -20.0
}
fn default_osc_port() -> u16 {
    9000
}
fn default_target_lang() -> String {
    "en".to_string()
}

impl Default for Config {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            device: None,
            alpha: default_alpha(),
            silence_time: default_silence_time(),
            beta: default_beta(),
            osc_port: default_osc_port(),
            target_lang: default_target_lang(),
        }
    }
}

impl Config {
    pub fn config_path() -> Result<PathBuf, String> {
        let config_dir = dirs::config_dir().ok_or("Failed to get config directory")?;
        let app_dir = config_dir.join(".vrc_gpt_realtime_translate");
        if !app_dir.exists() {
            fs::create_dir_all(&app_dir)
                .map_err(|e| format!("Failed to create config directory: {}", e))?;
        }
        Ok(app_dir.join("config.toml"))
    }

    pub fn load() -> Self {
        match Self::config_path() {
            Ok(path) => {
                if path.exists() {
                    match fs::read_to_string(&path) {
                        Ok(content) => match toml::from_str::<Self>(&content) {
                            Ok(config) => {
                                println!("[Config] Loaded from {:?}", path);
                                println!(
                                    "[Config] alpha={:.1}dB, beta={:.1}dB, silence_time={:.1}s, osc_port={}, dst={}",
                                    config.alpha, config.beta, config.silence_time,
                                    config.osc_port, config.target_lang
                                );
                                return config;
                            }
                            Err(e) => eprintln!("[Config] Failed to parse: {}", e),
                        },
                        Err(e) => eprintln!("[Config] Failed to read: {}", e),
                    }
                } else {
                    println!("[Config] No config file found, using defaults");
                }
            }
            Err(e) => eprintln!("[Config] Failed to get config path: {}", e),
        }
        Self::default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::config_path()?;
        let s = toml::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize config: {}", e))?;
        fs::write(&path, s).map_err(|e| format!("Failed to write config: {}", e))?;
        println!("[Config] Saved to {:?}", path);
        Ok(())
    }

    /// dBFS → 振幅 (0.0-1.0)
    pub fn alpha_amplitude(&self) -> f32 {
        dbfs_to_amplitude(self.alpha)
    }

    pub fn beta_amplitude(&self) -> f32 {
        dbfs_to_amplitude(self.beta)
    }
}

pub fn dbfs_to_amplitude(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}
