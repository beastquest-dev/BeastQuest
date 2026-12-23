use crate::RUFFLE_VERSION;
use crate::preferences::storage::StorageBackend;
use anyhow::Error;
use clap::Parser;
#[cfg(feature = "shell-completions")]
use clap_complete::Shell;
use ruffle_core::backend::navigator::SocketMode;
use ruffle_core::config::Letterbox;
use ruffle_core::{LoadBehavior, PlayerRuntime, StageAlign, StageScaleMode};
use ruffle_render::quality::StageQuality;
use ruffle_render_wgpu::clap::{GraphicsBackend, PowerPreference};
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;
use url::Url;

// BeastQuest: its own folders (see `folders`), not the player's `ruffle` ones.
fn get_default_save_directory() -> std::path::PathBuf {
    crate::folders::saved_data_dir()
}

fn get_default_config_directory() -> std::path::PathBuf {
    crate::folders::settings_dir()
}

fn get_default_cache_directory() -> std::path::PathBuf {
    crate::folders::cache_dir()
}

#[derive(Parser, Debug, Clone)]
#[clap(
    name = "Ruffle",
    author,
    version = RUFFLE_VERSION,
    subcommand_negates_reqs = true
)]
pub struct Opt {
    /// Generate shell completions for the specified shell
    #[cfg(feature = "shell-completions")]
    #[arg(long = "completions", value_enum)]
    pub completions: Option<Shell>,

    /// Path or URL of a Flash movie (SWF) to play.
    #[clap(name = "FILE", value_parser(parse_movie_file_or_url))]
    pub movie_url: Option<Url>,

    /// A "flashvars" parameter to provide to the movie.
    /// This can be repeated multiple times, for example -Pkey=value -Pfoo=bar.
    #[clap(short = 'P', action = clap::ArgAction::Append)]
    parameters: Vec<String>,

    /// Type of graphics backend to use. Not all options may be supported by your current system.
    ///
    /// Default will attempt to pick the most supported graphics backend.
    /// This option temporarily overrides any stored preference.
    #[clap(long, short)]
    pub graphics: Option<GraphicsBackend>,

    /// Power preference for the graphics device used. High power usage tends to prefer dedicated GPUs,
    /// whereas a low power usage tends prefer integrated GPUs.
    ///
    /// Default preference is high (likely dedicated GPU).
    /// This option temporarily overrides any stored preference.
    #[clap(long, short)]
    pub power: Option<PowerPreference>,

    /// GameMode preference.
    ///
    /// This allows enabling or disabling GameMode manually.
    /// When enabled, GameMode will be requested only when a movie is loaded.
    ///
    /// The default preference enables GameMode when power preference is set to high.
    /// This option temporarily overrides any stored preference.
    ///
    /// See <https://github.com/FeralInteractive/gamemode>.
    #[clap(long)]
    #[cfg_attr(not(target_os = "linux"), clap(hide = true))]
    pub gamemode: Option<GameModePreference>,

    /// Type of storage backend to use. This determines where local storage data is saved (e.g. shared objects).
    ///
    /// This option temporarily overrides any stored preference.
    #[clap(long)]
    pub storage: Option<StorageBackend>,

    /// Width of window in pixels.
    #[clap(long, display_order = 1)]
    pub width: Option<f64>,

    /// Height of window in pixels.
    #[clap(long, display_order = 2)]
    pub height: Option<f64>,

    /// Maximum number of seconds a script can run before scripting is disabled.
    #[clap(long, short, value_parser(parse_duration_seconds))]
    pub max_execution_duration: Option<Duration>,

    /// Base directory or URL used to resolve all relative path statements in the SWF file.
    /// The default is the current directory.
    #[clap(long)]
    pub base: Option<Url>,

    /// Default quality of the movie.
    #[clap(long, short)]
    pub quality: Option<StageQuality>,

    /// The alignment of the stage.
    #[clap(long, short, value_parser(parse_align))]
    pub align: Option<StageAlign>,

    /// Prevent movies from changing the stage alignment.
    #[clap(long, action)]
    pub force_align: bool,

    /// The scale mode of the stage.
    #[clap(long, short)]
    pub scale: Option<StageScaleMode>,

    /// Audio volume as a number between 0 (muted) and 1 (full volume). Default is 1.
    #[clap(long, short)]
    pub volume: Option<f32>,

    /// Prevent movies from changing the stage scale mode.
    #[clap(long, action)]
    pub force_scale: bool,

    /// Location to store save data for games.
    ///
    /// This option has no effect if `storage` is not `disk`.
    #[clap(long, default_value_os_t=get_default_save_directory())]
    pub save_directory: std::path::PathBuf,

    /// Location of a directory to store Ruffle configuration.
    #[clap(long, default_value_os_t=get_default_config_directory())]
    pub config: std::path::PathBuf,

    /// Directory that contains non-essential files created by Ruffle.
    ///
    /// This directory can be deleted without affecting functionality.
    #[clap(long, default_value_os_t=get_default_cache_directory())]
    pub cache_directory: std::path::PathBuf,

    /// Proxy to use when loading movies via URL.
    #[clap(long)]
    pub proxy: Option<Url>,

    /// Add an endpoint (`[host]:[port]`) to the socket whitelist.
    #[clap(long = "socket-allow", number_of_values = 1, action = clap::ArgAction::Append)]
    pub socket_allow: Vec<String>,

    /// Define how to deal with TCP Socket connections.
    #[clap(long = "tcp-connections")]
    pub tcp_connections: Option<SocketMode>,

    /// Replace all embedded HTTP URLs with HTTPS.
    #[clap(long, action)]
    pub upgrade_to_https: bool,

    /// Start application in fullscreen.
    #[clap(long, action)]
    pub fullscreen: bool,

    #[clap(long)]
    pub load_behavior: Option<LoadBehavior>,

    /// Specify how Ruffle should handle areas outside the movie stage.
    #[clap(long)]
    pub letterbox: Option<Letterbox>,

    /// Spoofs the root SWF URL provided to ActionScript.
    #[clap(long, value_parser)]
    pub spoof_url: Option<Url>,

    /// Spoofs the HTTP referer header.
    #[clap(long, value_parser)]
    pub referer: Option<Url>,

    /// Spoofs the HTTP cookie header.
    /// This is a string of the form "name1=value1; name2=value2".
    #[clap(long)]
    pub cookie: Option<String>,

    /// The version of the player to emulate
    #[clap(long)]
    pub player_version: Option<u8>,

    /// The runtime to emulate (Flash Player or Adobe AIR)
    #[clap(long)]
    pub player_runtime: Option<PlayerRuntime>,

    /// Set and lock the player's frame rate, overriding the movie's frame rate.
    #[clap(long)]
    pub frame_rate: Option<f64>,

    /// The handling mode of links opening a new website.
    #[clap(long)]
    pub open_url_mode: Option<OpenUrlMode>,

    /// How to handle non-interactive filesystem access.
    #[clap(long, default_value = "ask")]
    pub filesystem_access_mode: FilesystemAccessMode,

    /// Provide a dummy (completely empty) External Interface to the movie.
    /// This may break some movies that expect an External Interface to be functional,
    /// but may fix others that always require an External Interface.
    #[clap(long)]
    pub dummy_external_interface: bool,

    /// Hides the menu bar (the bar at the top of the window).
    #[clap(long)]
    pub no_gui: bool,

    /// Disable AVM2 early binding optimizations.
    ///
    /// This will cause most AS3 code to run much slower, but may expose some
    /// information to help in debugging.
    #[clap(long)]
    pub disable_avm2_early_binding: bool,

    /// Disable AVM2 dead store elimination optimizations.
    #[clap(long)]
    pub disable_avm2_dse: bool,
}

fn parse_movie_file_or_url(path: &str) -> Result<Url, Error> {
    crate::util::parse_url(Path::new(path))
}

fn parse_duration_seconds(value: &str) -> Result<Duration, Error> {
    Ok(Duration::from_secs_f64(value.parse()?))
}

fn parse_align(value: &str) -> Result<StageAlign, Error> {
    value
        .parse()
        .map_err(|_| anyhow::anyhow!("Invalid stage alignment"))
}

impl Opt {
    pub fn parameters(&self) -> impl '_ + Iterator<Item = (String, String)> {
        self.parameters.iter().map(|parameter| {
            let mut split = parameter.splitn(2, '=');
            if let (Some(key), Some(value)) = (split.next(), split.next()) {
                (key.to_owned(), value.to_owned())
            } else {
                (parameter.clone(), "".to_string())
            }
        })
    }
}

#[derive(Default, Debug, Copy, Clone, PartialEq, Eq, clap::ValueEnum)]
pub enum GameModePreference {
    #[default]
    Default,
    On,
    Off,
}

impl GameModePreference {
    pub fn as_str(self) -> Option<&'static str> {
        match self {
            GameModePreference::Default => None,
            GameModePreference::On => Some("on"),
            GameModePreference::Off => Some("off"),
        }
    }
}

impl FromStr for GameModePreference {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "on" => Ok(GameModePreference::On),
            "off" => Ok(GameModePreference::Off),
            _ => Err(()),
        }
    }
}

#[derive(Default, Debug, Copy, Clone, PartialEq, Eq, clap::ValueEnum)]
pub enum OpenUrlMode {
    #[default]
    Confirm,
    Allow,
    Deny,
}

impl OpenUrlMode {
    pub fn as_str(self) -> Option<&'static str> {
        match self {
            OpenUrlMode::Confirm => None,
            OpenUrlMode::Allow => Some("allow"),
            OpenUrlMode::Deny => Some("deny"),
        }
    }
}

impl FromStr for OpenUrlMode {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "allow" => Ok(OpenUrlMode::Allow),
            "deny" => Ok(OpenUrlMode::Deny),
            _ => Err(()),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, clap::ValueEnum)]
pub enum FilesystemAccessMode {
    /// Always allow non-interactive access to the filesystem.
    Allow,

    /// Refuse all non-interactive access to the filesystem.
    Deny,

    /// Ask the user before accessing the filesystem non-interactively.
    Ask,
}

#[cfg(test)]
mod tests {
    use super::Opt;
    use clap::Parser;

    #[test]
    fn settings_saved_data_and_cache_default_to_beastquests_folders() {
        let opt = Opt::try_parse_from(["beastquest"]).expect("no arguments parse");
        assert_eq!(opt.config, crate::folders::settings_dir());
        assert_eq!(opt.save_directory, crate::folders::saved_data_dir());
        assert_eq!(opt.cache_directory, crate::folders::cache_dir());
    }
}
