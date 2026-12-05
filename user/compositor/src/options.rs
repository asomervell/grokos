//! Configuration: boot options (forwarded by init from the kernel command line) and the
//! launcher's app list (`/etc/apps.conf`).

use alloc::vec::Vec;

use vibe_rt::println;
use vibe_wm::AppEntry;

/// Where the launcher's app list lives in the system image.
pub const APPS_CONF: &str = "/etc/apps.conf";

/// Desktop options. Unknown tokens are ignored (init forwards the whole kernel command line).
/// The desktop *settings* tokens (`kbd=`, `theme=`, `tz=`, `hosttz=`, `reducemotion`,
/// `clock=`, `scale=`, `res=`) are read by [`vibe_wm::prefs::Overrides`]: they override the preferences file
/// for this boot (see `prefs.rs`).
///
/// | token | effect |
/// |---|---|
/// | `swcursor` | draw the pointer into the framebuffer (screenshots show it) |
/// | `perf` | log frame / latency statistics every few seconds |
/// | `perfpanel` | (measurement) offset every other CPU sample so each status period repaints the panel's gauges: with `perf`, one panel-tick frame per 2 s window |
/// | `wmlog` | log the window list (geometry, state) whenever it changes (tests) |
/// | `debugkeys` | Ctrl+Alt+Shift+F12 crashes the compositor on purpose (restart tests) |
/// | `autostart=COMMAND` | launch a registered app once after desktop startup |
#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub sw_cursor: bool,
    pub perf: bool,
    pub perf_panel: bool,
    pub wmlog: bool,
    pub debug_keys: bool,
}

impl Options {
    pub fn parse<'a>(args: impl Iterator<Item = &'a str>) -> Options {
        let mut o = Options::default();
        for a in args {
            match a.split_once('=') {
                Some(("cursor", "sw")) => o.sw_cursor = true,
                _ => match a {
                    "swcursor" => o.sw_cursor = true,
                    "perf" => o.perf = true,
                    "perfpanel" => o.perf_panel = true,
                    "wmlog" => o.wmlog = true,
                    "debugkeys" => o.debug_keys = true,
                    _ => {}
                },
            }
        }
        o
    }
}

pub use vibe_wm::apps::{Grant, caps};

/// Reads the launcher's app list (empty, with a log line, if the file is missing); problems
/// are logged one line each.
pub fn load_apps() -> (Vec<AppEntry>, Vec<Grant>) {
    match vibe_rt::fs::map_static(APPS_CONF) {
        Ok(b) => {
            let a = vibe_wm::apps::parse(core::str::from_utf8(b).unwrap_or(""));
            for p in &a.problems {
                println!("compositor: {}:{}", APPS_CONF, p);
            }
            (a.entries, a.grants)
        }
        Err(e) => {
            println!("compositor: no {}: {:?}", APPS_CONF, e);
            (Vec::new(), Vec::new())
        }
    }
}

/// Selects only an existing launcher entry; boot arguments cannot invent new grants.
pub fn autostart<'a, 'b>(
    args: impl Iterator<Item = &'a str>,
    apps: &'b [AppEntry],
) -> Option<&'b str> {
    let requested = args
        .filter_map(|arg| arg.strip_prefix("autostart="))
        .next()?;
    apps.iter()
        .find(|app| app.command == requested)
        .map(|app| app.command.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibe_ui::Icon;

    #[test]
    fn autostart_requires_an_exact_registered_command() {
        let apps = [AppEntry::new("Grok", Icon::Chat, "/bin/grok")];
        assert_eq!(
            autostart(["hosttz=-480", "autostart=/bin/grok"].into_iter(), &apps),
            Some("/bin/grok")
        );
        for command in [
            "autostart=",
            "autostart=/bin/sh",
            "autostart=/bin/grok --extra",
            "other=/bin/grok",
        ] {
            assert_eq!(autostart([command].into_iter(), &apps), None);
        }
    }
}
