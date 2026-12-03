use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

pub const MIB: u64 = 1024 * 1024;
pub const DEFAULT_TEMPERATURE: f32 = 0.1;
pub const TEMPERATURE_RANGE: std::ops::RangeInclusive<f32> = 0.0..=2.0;
pub const TOP_P_RANGE: std::ops::RangeInclusive<f32> = 0.0..=1.0;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default = "api_port")]
    pub port: u16,
    pub backend_dir: PathBuf,
    pub backend_files: BTreeMap<String, Digest>,
    pub models_dir: PathBuf,
    #[serde(default = "memory_budget")]
    pub memory_budget_mib: u32,
    #[serde(default = "one")]
    pub max_loaded: usize,
    pub models: Vec<Model>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    pub id: String,
    pub weights: Artifact,
    pub projector: Option<Artifact>,
    #[serde(default)]
    pub device: Device,
    pub gpu_layers: Option<u16>,
    pub vram_reserve_mib: Option<u32>,
    #[serde(default)]
    pub kv_cache_on_cpu: bool,
    #[serde(default)]
    pub template: Template,
    #[serde(default)]
    pub kv_cache: KvCache,
    #[serde(default = "context")]
    pub context: u32,
    #[serde(default = "threads")]
    pub threads: u16,
    #[serde(default = "overhead")]
    pub overhead_mib: u32,
    #[serde(default)]
    pub generation: Generation,
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Generation {
    pub max_tokens: u32,
    pub max_tokens_limit: u32,
    pub temperature: Option<f32>,
    pub top_p: Option<f32>,
}

impl Default for Generation {
    fn default() -> Self {
        Self {
            max_tokens: 128,
            max_tokens_limit: 2048,
            temperature: None,
            top_p: None,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub file: String,
    pub sha256: Digest,
}

#[derive(Deserialize, Clone, Copy, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Device {
    #[default]
    Cpu,
    Auto,
    Hybrid,
    Gpu,
}

#[derive(Deserialize, Clone, Copy, Default, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Template {
    #[default]
    Auto,
    Chatml,
    Llama2,
    Llama3,
    Gemma,
    Deepseek3,
    Phi3,
    Phi4,
    #[serde(rename = "mistral-v7")]
    MistralV7,
    Smolvlm,
}

impl Template {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Chatml => "chatml",
            Self::Llama2 => "llama2",
            Self::Llama3 => "llama3",
            Self::Gemma => "gemma",
            Self::Deepseek3 => "deepseek3",
            Self::Phi3 => "phi3",
            Self::Phi4 => "phi4",
            Self::MistralV7 => "mistral-v7",
            Self::Smolvlm => "smolvlm",
        }
    }

    pub fn detect(embedded: &str) -> Option<Self> {
        // Read prompt delimiters without evaluating the embedded template.
        let matches = |markers: &[&str]| markers.iter().all(|marker| embedded.contains(marker));
        let candidates: &[(Self, &[&str])] = &[
            (
                Self::Deepseek3,
                &["<｜User｜>", "<｜Assistant｜>", "<｜end▁of▁sentence｜>"],
            ),
            (
                Self::Llama3,
                &["<|start_header_id|>", "<|end_header_id|>", "<|eot_id|>"],
            ),
            (Self::Gemma, &["<start_of_turn>", "<end_of_turn>"]),
            (Self::MistralV7, &["[INST]", "[/INST]", "[SYSTEM_PROMPT]"]),
            (Self::Llama2, &["[INST]", "[/INST]", "<<SYS>>"]),
            (Self::Smolvlm, &["<end_of_utterance>"]),
            (Self::Phi3, &["<|end|>", "<|assistant|>"]),
            (Self::Phi4, &["<|im_start|>", "<|im_sep|>", "<|im_end|>"]),
        ];
        let chatml = matches(&["<|im_start|>", "<|im_end|>"]);
        let mut found = candidates.iter().filter(|(_, markers)| matches(markers));
        match (found.next(), found.next()) {
            (Some((template, _)), None)
                if !chatml || matches!(template, Self::Phi4 | Self::Smolvlm) =>
            {
                Some(*template)
            }
            (None, None) if chatml => Some(Self::Chatml),
            _ => None,
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum KvCache {
    #[default]
    F16,
    Q8_0,
    Q4_0,
}

impl KvCache {
    pub fn name(&self) -> &'static str {
        match self {
            Self::F16 => "f16",
            Self::Q8_0 => "q8_0",
            Self::Q4_0 => "q4_0",
        }
    }
}

#[derive(Clone, Copy)]
pub struct Digest(pub [u8; 32]);

impl<'de> Deserialize<'de> for Digest {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = String::deserialize(d)?;
        parse_hex(&value)
            .map(Self)
            .ok_or_else(|| serde::de::Error::custom("expected a 64-character lowercase SHA-256"))
    }
}

pub fn parse_hex(value: &str) -> Option<[u8; 32]> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    let mut out = [0; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(value.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(out)
}

fn api_port() -> u16 {
    8040
}
fn one() -> usize {
    1
}
fn context() -> u32 {
    2048
}
fn threads() -> u16 {
    4
}
fn overhead() -> u32 {
    256
}
fn memory_budget() -> u32 {
    4096
}

pub const BACKEND_NAME: &str = if cfg!(windows) {
    "llama-server.exe"
} else {
    "llama-server"
};

pub fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn file_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 160
        && !value.starts_with('.')
        && !value.ends_with('.')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        && !matches!(
            value
                .split('.')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str(),
            "con"
                | "nul"
                | "prn"
                | "aux"
                | "com1"
                | "com2"
                | "com3"
                | "com4"
                | "com5"
                | "com6"
                | "com7"
                | "com8"
                | "com9"
                | "lpt1"
                | "lpt2"
                | "lpt3"
                | "lpt4"
                | "lpt5"
                | "lpt6"
                | "lpt7"
                | "lpt8"
                | "lpt9"
        )
}

pub fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
    }
    #[cfg(not(windows))]
    metadata.file_type().is_symlink()
}

fn local_dir(parent: &Path, path: &Path) -> io::Result<PathBuf> {
    let mut resolved = parent.to_path_buf();
    let mut parts = path.components().peekable();
    if parts.peek().is_none() {
        return Err(invalid(
            "artifact directories must be relative to the configuration",
        ));
    }
    for part in parts {
        let Component::Normal(part) = part else {
            return Err(invalid(
                "artifact directories must be relative to the configuration",
            ));
        };
        resolved.push(part);
        let metadata = fs::symlink_metadata(&resolved)?;
        if !metadata.is_dir() || is_link(&metadata) {
            return Err(invalid(
                "artifact directory must be a local non-link directory",
            ));
        }
    }
    Ok(resolved)
}

pub fn open_file(path: &Path) -> io::Result<File> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || is_link(&metadata) {
        return Err(invalid("expected a regular file"));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1); // FILE_SHARE_READ, deny write/delete while in use
        options.custom_flags(0x00200000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || is_link(&metadata) {
        return Err(invalid("expected a regular file"));
    }
    Ok(file)
}

impl Config {
    pub fn load(path: &Path) -> io::Result<Self> {
        let mut bytes = Vec::new();
        open_file(path)?.take(131_073).read_to_end(&mut bytes)?;
        if bytes.len() > 131_072 {
            return Err(invalid("configuration exceeds 128 KiB"));
        }
        let mut config: Self = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
        let absolute = fs::canonicalize(path)?;
        let parent = absolute
            .parent()
            .ok_or_else(|| invalid("configuration requires a parent directory"))?;
        config.backend_dir = local_dir(parent, &config.backend_dir)?;
        config.models_dir = local_dir(parent, &config.models_dir)?;
        if config.port < 1024
            || !(1..=8).contains(&config.max_loaded)
            || !(128..=1_048_576).contains(&config.memory_budget_mib)
            || !(1..=32).contains(&config.models.len())
            || !(1..=64).contains(&config.backend_files.len())
            || !config.backend_files.contains_key(BACKEND_NAME)
            || !config.backend_files.keys().all(|name| file_name(name))
        {
            return Err(invalid("invalid server limits or backend manifest"));
        }
        let mut ids = std::collections::HashSet::new();
        for model in &config.models {
            if !file_name(&model.id)
                || !ids.insert(&model.id)
                || !(256..=32_768).contains(&model.context)
                || !(1..=64).contains(&model.threads)
                || model.overhead_mib < 64
            {
                return Err(invalid(
                    "invalid or duplicate model ID, or invalid model limits",
                ));
            }
            model.validate_options()?;
            for artifact in std::iter::once(&model.weights).chain(model.projector.iter()) {
                if !file_name(&artifact.file) || !artifact.file.ends_with(".gguf") {
                    return Err(invalid("expected a local .gguf filename"));
                }
            }
        }
        Ok(config)
    }
}

impl Model {
    fn validate_options(&self) -> io::Result<()> {
        match (self.device, self.gpu_layers) {
            (Device::Hybrid, Some(1..=512)) => {}
            (Device::Hybrid, _) => {
                return Err(invalid(&format!(
                    "model '{}': hybrid requires gpu_layers between 1 and 512",
                    self.id
                )));
            }
            (_, Some(_)) => {
                return Err(invalid(&format!(
                    "model '{}': gpu_layers requires device hybrid",
                    self.id
                )));
            }
            (_, None) => {}
        }
        if self
            .vram_reserve_mib
            .is_some_and(|v| self.device != Device::Auto || v > 65_536)
        {
            return Err(invalid(&format!(
                "model '{}': vram_reserve_mib requires device auto and a value from 0 to 65536",
                self.id
            )));
        }
        let generation = &self.generation;
        if !(1..=8192).contains(&generation.max_tokens_limit)
            || !(1..self.context).contains(&generation.max_tokens)
            || generation.max_tokens > generation.max_tokens_limit
            || generation
                .temperature
                .is_some_and(|v| !TEMPERATURE_RANGE.contains(&v))
            || generation.top_p.is_some_and(|v| !TOP_P_RANGE.contains(&v))
        {
            return Err(invalid(&format!(
                "model '{}': invalid generation options (max_tokens must be below context and within max_tokens_limit, limit 1..=8192, temperature 0..=2, top_p 0..=1)",
                self.id
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_known_template_delimiters_and_rejects_ambiguous_metadata() {
        let deepseek = "<｜User｜>{{ message.content }}<｜Assistant｜><｜end▁of▁sentence｜>";
        let chatml = "<|im_start|>{{ message.role }}\n{{ message.content }}<|im_end|>";
        assert_eq!(Template::detect(deepseek), Some(Template::Deepseek3));
        assert_eq!(Template::detect(chatml), Some(Template::Chatml));
        assert_eq!(Template::detect(&format!("{deepseek} {chatml}")), None);
        assert_eq!(Template::detect("{{ message.content }}"), None);
    }

    #[test]
    fn validates_device_options_and_preserves_legacy_defaults() {
        let mut settings = serde_json::json!({
            "id": "tiny",
            "weights": {"file": "tiny.gguf", "sha256": "0".repeat(64)},
            "template": "chatml",
            "context": 256
        });
        let model: Model = serde_json::from_value(settings.clone()).unwrap();
        assert!(model.validate_options().is_ok());
        assert_eq!(model.generation.max_tokens, 128);
        assert_eq!(model.generation.max_tokens_limit, 2048);
        assert!(model.generation.temperature.is_none());
        assert!(model.generation.top_p.is_none());

        settings["device"] = "hybrid".into();
        let model: Model = serde_json::from_value(settings.clone()).unwrap();
        assert!(model.validate_options().is_err());
        settings["gpu_layers"] = 8.into();
        let model: Model = serde_json::from_value(settings.clone()).unwrap();
        assert!(model.validate_options().is_ok());
        settings["device"] = "auto".into();
        let model: Model = serde_json::from_value(settings.clone()).unwrap();
        assert!(model.validate_options().is_err());
        settings.as_object_mut().unwrap().remove("gpu_layers");
        settings["vram_reserve_mib"] = 768.into();
        settings["generation"] = serde_json::json!({"max_tokens": 256});
        let model: Model = serde_json::from_value(settings.clone()).unwrap();
        assert!(model.validate_options().is_err());
        settings["generation"]["max_tokens"] = 255.into();
        let model: Model = serde_json::from_value(settings).unwrap();
        assert!(model.validate_options().is_ok());
    }
}
