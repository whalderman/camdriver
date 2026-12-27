//! Binary entry point and CLI flag parsing for `camdriver-gui`.

mod app;
mod demo;
mod icons;
mod png;
mod preset;
mod selector;
mod sequence;
mod stage;
mod theme;
mod worker;

use std::path::PathBuf;

use iced::{Size, window};

use crate::app::App;

/// Parsed command-line options for `camdriver-gui`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CliArgs {
    pub demo: bool,
    pub webcam: bool,
    pub screenshot: Option<PathBuf>,
}

/// Parses `--demo`, `--webcam`, and `--screenshot <png_path>` from raw command-line arguments.
pub fn parse_args<I, S>(args: I) -> Result<CliArgs, String>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut parsed = CliArgs::default();
    let mut iter = args.into_iter().map(Into::into);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--demo" => parsed.demo = true,
            "--webcam" => parsed.webcam = true,
            "--screenshot" => {
                let path = iter
                    .next()
                    .ok_or_else(|| "missing path after --screenshot".to_owned())?;
                if path.trim().is_empty() {
                    return Err("--screenshot path must not be empty".to_owned());
                }
                parsed.screenshot = Some(PathBuf::from(path));
            }
            "--help" | "-h" => {
                return Err(
                    "usage: camdriver-gui [--demo] [--webcam] [--screenshot <png_path>]"
                        .to_owned(),
                );
            }
            other => {
                return Err(format!("unknown argument: {other}"));
            }
        }
    }
    Ok(parsed)
}

fn main() -> iced::Result {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(msg) => {
            eprintln!("{msg}");
            std::process::exit(if msg.starts_with("usage:") { 0 } else { 2 });
        }
    };

    let demo_mode = args.demo;
    let webcam_mode = args.webcam;
    let screenshot_path = args.screenshot;

    iced::application(
        move || App::boot(demo_mode, screenshot_path.clone(), webcam_mode),
        App::update,
        App::view,
    )
    .title("camdriver — Studio Camera Controller")
    .subscription(App::subscription)
    .theme(|_app: &App| theme::studio_theme())
    .window(window::Settings {
        size: Size::new(1380.0, 840.0),
        min_size: Some(Size::new(1080.0, 680.0)),
        icon: icons::window_icon(),
        #[cfg(target_os = "linux")]
        platform_specific: window::settings::PlatformSpecific {
            application_id: "camdriver-gui".to_owned(),
            ..window::settings::PlatformSpecific::default()
        },
        ..window::Settings::default()
    })
    .run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_demo_webcam_and_screenshot_flags() {
        assert_eq!(parse_args::<[&str; 0], _>([]), Ok(CliArgs::default()));
        assert_eq!(
            parse_args(["--demo", "--webcam", "--screenshot", "/tmp/out.png"]),
            Ok(CliArgs {
                demo: true,
                webcam: true,
                screenshot: Some(PathBuf::from("/tmp/out.png")),
            })
        );
        assert_eq!(
            parse_args(["--webcam"]),
            Ok(CliArgs {
                demo: false,
                webcam: true,
                screenshot: None,
            })
        );
        assert!(parse_args(["--screenshot"]).is_err());
        assert!(parse_args(["--screenshot", ""]).is_err());
        assert!(parse_args(["--bogus"]).is_err());
    }
}
