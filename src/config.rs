//! Configuration loading and the layered merge between global defaults and
//! per-folder `ferricacheconfig.toml` overrides.
//!
//! Precedence for every key is:
//!   per-folder `ferricacheconfig.toml` → global `[defaults]` → built-in defaults.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::error::{Error, Result};

/// The name of the optional per-folder override file.
pub const FOLDER_CONFIG_FILE: &str = "ferricacheconfig.toml";

/// Top-level global configuration, parsed from `ferricache.toml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlobalConfig {
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub cache: CacheConfig,
    #[serde(default)]
    pub defaults: Defaults,
    #[serde(default)]
    pub folders: Vec<FolderConfig>,
}

/// `[server]` section.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    #[serde(default = "ServerConfig::default_host")]
    pub host: String,
    #[serde(default = "ServerConfig::default_port")]
    pub port: u16,
}

impl ServerConfig {
    fn default_host() -> String {
        "0.0.0.0".to_string()
    }
    fn default_port() -> u16 {
        8080
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: Self::default_host(),
            port: Self::default_port(),
        }
    }
}

/// `[cache]` section.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CacheConfig {
    #[serde(default = "CacheConfig::default_refresh_interval_secs")]
    pub refresh_interval_secs: u64,
    #[serde(default = "CacheConfig::default_watch")]
    pub watch: bool,
    #[serde(default = "CacheConfig::default_max_cached_file_bytes")]
    pub max_cached_file_bytes: u64,
}

impl CacheConfig {
    fn default_refresh_interval_secs() -> u64 {
        30
    }
    fn default_watch() -> bool {
        true
    }
    fn default_max_cached_file_bytes() -> u64 {
        10 * 1024 * 1024
    }
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            refresh_interval_secs: Self::default_refresh_interval_secs(),
            watch: Self::default_watch(),
            max_cached_file_bytes: Self::default_max_cached_file_bytes(),
        }
    }
}

/// `[defaults]` section — the baseline applied to every folder.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Defaults {
    #[serde(default = "Defaults::default_mimetypes")]
    pub mimetypes: Vec<String>,
    #[serde(default = "Defaults::default_cache_control")]
    pub cache_control: String,
    #[serde(default = "Defaults::default_compress")]
    pub compress: bool,
}

impl Defaults {
    fn default_mimetypes() -> Vec<String> {
        vec![
            "text/html".to_string(),
            "text/css".to_string(),
            "application/javascript".to_string(),
            "image/png".to_string(),
            "image/svg+xml".to_string(),
        ]
    }
    fn default_cache_control() -> String {
        "public, max-age=3600".to_string()
    }
    fn default_compress() -> bool {
        true
    }
}

impl Default for Defaults {
    fn default() -> Self {
        Self {
            mimetypes: Self::default_mimetypes(),
            cache_control: Self::default_cache_control(),
            compress: Self::default_compress(),
        }
    }
}

/// A single `[[folders]]` entry. The optional override keys (`mimetypes`,
/// `cache_control`, `compress`) mirror the per-folder file and, when present,
/// win over the global defaults.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FolderConfig {
    pub name: String,
    pub path: PathBuf,
    pub route: String,
    #[serde(default)]
    pub mimetypes: Option<Vec<String>>,
    #[serde(default)]
    pub cache_control: Option<String>,
    #[serde(default)]
    pub compress: Option<bool>,
}

/// The per-folder `ferricacheconfig.toml`. Every key is optional; absent keys
/// inherit from the global defaults.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FolderOverride {
    #[serde(default)]
    pub mimetypes: Option<Vec<String>>,
    #[serde(default)]
    pub cache_control: Option<String>,
    #[serde(default)]
    pub compress: Option<bool>,
}

/// A fully resolved folder configuration with all inheritance applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedFolder {
    pub name: String,
    pub path: PathBuf,
    pub route: String,
    pub mimetypes: Vec<String>,
    pub cache_control: String,
    pub compress: bool,
}

impl ResolvedFolder {
    /// Normalize the route so it always starts with `/` and never ends with a
    /// trailing `/` (the root route `/` stays `/`).
    pub fn normalized_route(&self) -> String {
        normalize_route(&self.route)
    }
}

/// Normalize a route prefix: ensure a leading slash and strip any trailing slash
/// (except for the bare root `/`).
pub fn normalize_route(route: &str) -> String {
    let with_leading = if route.starts_with('/') {
        route.to_string()
    } else {
        format!("/{route}")
    };
    let trimmed = with_leading.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Merge global defaults, the inline folder override, and a per-folder
/// `ferricacheconfig.toml` override into a single resolved config.
///
/// Precedence (highest first): per-folder file → inline `[[folders]]` keys →
/// global `[defaults]`.
pub fn resolve(
    defaults: &Defaults,
    folder: &FolderConfig,
    file_override: &FolderOverride,
) -> ResolvedFolder {
    let mimetypes = file_override
        .mimetypes
        .clone()
        .or_else(|| folder.mimetypes.clone())
        .unwrap_or_else(|| defaults.mimetypes.clone());

    let cache_control = file_override
        .cache_control
        .clone()
        .or_else(|| folder.cache_control.clone())
        .unwrap_or_else(|| defaults.cache_control.clone());

    let compress = file_override
        .compress
        .or(folder.compress)
        .unwrap_or(defaults.compress);

    ResolvedFolder {
        name: folder.name.clone(),
        path: folder.path.clone(),
        route: folder.route.clone(),
        mimetypes,
        cache_control,
        compress,
    }
}

impl GlobalConfig {
    /// Load and parse the global config from a TOML file.
    pub fn load(path: &Path) -> Result<Self> {
        let text =
            std::fs::read_to_string(path).map_err(|e| Error::ConfigRead(path.to_path_buf(), e))?;
        let config: GlobalConfig =
            toml::from_str(&text).map_err(|e| Error::ConfigParse(path.to_path_buf(), e))?;
        Ok(config)
    }

    /// Resolve every folder, reading each folder's optional `ferricacheconfig.toml`.
    pub fn resolved_folders(&self) -> Result<Vec<ResolvedFolder>> {
        self.folders
            .iter()
            .map(|folder| {
                let file_override = load_folder_override(&folder.path)?;
                Ok(resolve(&self.defaults, folder, &file_override))
            })
            .collect()
    }
}

/// Read a folder's `ferricacheconfig.toml` if present; missing file → defaults.
pub fn load_folder_override(folder: &Path) -> Result<FolderOverride> {
    let path = folder.join(FOLDER_CONFIG_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => toml::from_str(&text).map_err(|e| Error::ConfigParse(path.clone(), e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(FolderOverride::default()),
        Err(e) => Err(Error::ConfigRead(path, e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> Defaults {
        Defaults {
            mimetypes: vec!["text/html".into(), "text/css".into()],
            cache_control: "public, max-age=3600".into(),
            compress: true,
        }
    }

    fn folder() -> FolderConfig {
        FolderConfig {
            name: "assets".into(),
            path: PathBuf::from("./public"),
            route: "/assets".into(),
            mimetypes: None,
            cache_control: None,
            compress: None,
        }
    }

    #[test]
    fn resolve_inherits_all_when_no_overrides() {
        let r = resolve(&defaults(), &folder(), &FolderOverride::default());
        assert_eq!(r.mimetypes, vec!["text/html", "text/css"]);
        assert_eq!(r.cache_control, "public, max-age=3600");
        assert!(r.compress);
    }

    #[test]
    fn per_folder_file_overrides_single_key_others_inherit() {
        let ovr = FolderOverride {
            cache_control: Some("public, max-age=86400, immutable".into()),
            ..Default::default()
        };
        let r = resolve(&defaults(), &folder(), &ovr);
        // overridden
        assert_eq!(r.cache_control, "public, max-age=86400, immutable");
        // inherited
        assert_eq!(r.mimetypes, vec!["text/html", "text/css"]);
        assert!(r.compress);
    }

    #[test]
    fn file_override_beats_inline_folder_override() {
        let mut f = folder();
        f.cache_control = Some("inline-value".into());
        f.compress = Some(false);
        let ovr = FolderOverride {
            cache_control: Some("file-value".into()),
            ..Default::default()
        };
        let r = resolve(&defaults(), &f, &ovr);
        assert_eq!(r.cache_control, "file-value"); // file wins
        assert!(!r.compress); // inline wins over default (no file value)
    }

    #[test]
    fn inline_folder_override_beats_defaults() {
        let mut f = folder();
        f.mimetypes = Some(vec!["image/webp".into()]);
        let r = resolve(&defaults(), &f, &FolderOverride::default());
        assert_eq!(r.mimetypes, vec!["image/webp"]);
    }

    #[test]
    fn global_config_parses_minimal() {
        let toml_text = r#"
            [[folders]]
            name = "assets"
            path = "./public"
            route = "/assets"
        "#;
        let cfg: GlobalConfig = toml::from_str(toml_text).unwrap();
        assert_eq!(cfg.server.port, 8080);
        assert_eq!(cfg.cache.refresh_interval_secs, 30);
        assert!(cfg.cache.watch);
        assert_eq!(cfg.folders.len(), 1);
        assert_eq!(cfg.folders[0].route, "/assets");
    }

    #[test]
    fn malformed_toml_is_rejected() {
        let res: std::result::Result<GlobalConfig, _> =
            toml::from_str("this is = not valid toml [[");
        assert!(res.is_err());
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let res: std::result::Result<GlobalConfig, _> =
            toml::from_str("[server]\nport = 9000\nbogus = true\n");
        assert!(res.is_err());
    }

    #[test]
    fn normalize_route_variants() {
        assert_eq!(normalize_route("assets"), "/assets");
        assert_eq!(normalize_route("/assets/"), "/assets");
        assert_eq!(normalize_route("/assets"), "/assets");
        assert_eq!(normalize_route("/"), "/");
        assert_eq!(normalize_route(""), "/");
    }
}
