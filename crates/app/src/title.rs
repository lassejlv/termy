//! Tab titles (`[tabs] tab_title_*`): the first source in `TabsConfig::title_sources` with a
//! title wins. Explicit titles are OSC 0/2 titles that start with `tab_title_explicit_prefix`;
//! the shell's title is, under OSC 133 marks with `tab_title_shell_integration`,
//! `tab_title_prompt_format` at the prompt (`{cwd}`) and `tab_title_command_format` while a
//! command runs (`{command}`, the title the shell set for it), else what the program set.

use std::path::Path;

use termy_engine::config::{TabTitleSource, TabsConfig};

use crate::pane::Pane;
use crate::tabs::Tab;

/// Most characters a tab title keeps.
const MAX_CHARS: usize = 120;

/// What tab `tab` is called: the name it was given (`rename_tab`), else its focused pane's
/// title, in the order `[tabs]` puts them.
pub fn tab(tab: &Tab, tabs: &TabsConfig) -> String {
    titled(tab.name.as_deref(), tab.focused(), tabs)
}

/// What pane `pane` is called among its tab's panes: its title, as for a tab without a name.
pub fn pane(pane: &Pane, tabs: &TabsConfig) -> String {
    titled(None, pane, tabs)
}

fn titled(name: Option<&str>, pane: &Pane, tabs: &TabsConfig) -> String {
    tabs.title_sources()
        .into_iter()
        .find_map(|source| {
            let title = match source {
                TabTitleSource::Manual => name.map(str::to_owned),
                TabTitleSource::Explicit => pane.explicit.clone(),
                TabTitleSource::Shell => shell(pane, tabs),
                TabTitleSource::Fallback => Some(fallback(tabs).to_owned()),
            }?;
            let title = title.trim();
            (!title.is_empty()).then(|| title.chars().take(MAX_CHARS).collect())
        })
        .unwrap_or_else(|| fallback(tabs).to_owned())
}

/// Sorts an OSC 0/2 title: the explicit tab title (prefix removed), or the program's own.
pub fn set(pane: &mut Pane, title: String, tabs: &TabsConfig) {
    let prefix = tabs.tab_title_explicit_prefix.as_str();
    match title.strip_prefix(prefix).filter(|_| !prefix.is_empty()) {
        Some(explicit) => pane.explicit = Some(explicit.to_owned()),
        None => pane.title = title,
    }
}

fn shell(pane: &Pane, tabs: &TabsConfig) -> Option<String> {
    match pane.command_running {
        Some(running) if tabs.tab_title_shell_integration => Some(if running {
            let command = pane
                .command_line
                .as_deref()
                .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "));
            resolve(
                pane,
                &tabs.tab_title_command_format,
                "",
                command.as_deref().unwrap_or(&pane.title),
            )
        } else {
            let cwd = pane.cwd.as_deref().map(short).unwrap_or_default();
            resolve(pane, &tabs.tab_title_prompt_format, &cwd, "")
        }),
        _ => Some(pane.title.clone()),
    }
}

fn fallback(tabs: &TabsConfig) -> &str {
    match tabs.tab_title_fallback.trim() {
        "" => "Terminal",
        title => title,
    }
}

fn resolve(pane: &Pane, mut template: &str, cwd: &str, command: &str) -> String {
    let mut out = String::new();
    while let Some((prefix, rest)) = template.split_once('{')
        && let Some((key, tail)) = rest.split_once('}')
    {
        out.push_str(prefix);
        let value = match key {
            "cwd" => cwd,
            "command" => command,
            "remote_host" => &pane.remote_host,
            "app_id" => &pane.program_id,
            "context" => &pane.context,
            _ if key.starts_with("user.") => pane
                .user_vars
                .iter()
                .find(|(name, _)| name == &key[5..])
                .map_or("", |(_, value)| value.as_str()),
            _ => {
                out.push('{');
                out.push_str(key);
                "}"
            }
        };
        out.push_str(value);
        if out.len() >= MAX_CHARS * 4 {
            return out;
        }
        template = tail;
    }
    out.push_str(template);
    out
}

/// A directory as a prompt shows it: under the home directory with `~`.
fn short(dir: &Path) -> String {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    match home.as_deref().and_then(|home| dir.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~/{}", rest.display()),
        None => dir.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use termy_engine::config::TabTitleMode;

    use super::*;

    fn label(pane: &Pane, tabs: &TabsConfig) -> String {
        titled(None, pane, tabs)
    }

    fn pane(title: &str, running: Option<bool>) -> Pane {
        let config = termy_engine::Config::default();
        let metrics = crate::metrics::Metrics::measure(&config, 1.0);
        let mut pane = Pane::new(1, Some("/srv/www".into()), &metrics);
        pane.title = title.to_owned();
        pane.command_running = running;
        pane
    }

    #[test]
    fn the_shell_title_follows_the_prompt_and_the_command() {
        let tabs = TabsConfig::default();
        assert_eq!(label(&pane("ignored", Some(false)), &tabs), "/srv/www");
        assert_eq!(label(&pane("cargo test", Some(true)), &tabs), "cargo test");
        assert_eq!(
            label(&pane("vim", None), &tabs),
            "vim",
            "no marks: the program's title"
        );
        assert_eq!(label(&pane("", None), &tabs), "Terminal");
        let tabs = TabsConfig {
            tab_title_prompt_format: "in {cwd}".into(),
            tab_title_command_format: "{command}!".into(),
            ..TabsConfig::default()
        };
        assert_eq!(label(&pane("", Some(false)), &tabs), "in /srv/www");
        assert_eq!(label(&pane("make", Some(true)), &tabs), "make!");
        let mut p = pane("zsh", Some(true));
        p.command_line = Some("cargo test --all".into());
        assert_eq!(
            label(&p, &tabs),
            "cargo test --all!",
            "the command line the shell sent"
        );
    }

    #[test]
    fn explicit_titles_win_under_smart_and_static_keeps_the_fallback() {
        let mut tabs = TabsConfig::default();
        let mut p = pane("", None);
        set(&mut p, "termy:tab:Deploy".into(), &tabs);
        set(&mut p, "zsh".into(), &tabs);
        assert_eq!(p.explicit.as_deref(), Some("Deploy"));
        assert_eq!(label(&p, &tabs), "Deploy");
        tabs.tab_title_mode = TabTitleMode::Shell;
        assert_eq!(label(&p, &tabs), "zsh");
        tabs.tab_title_mode = TabTitleMode::Static;
        tabs.tab_title_fallback = "Work".into();
        assert_eq!(label(&p, &tabs), "Work");
    }

    #[test]
    fn home_is_a_tilde() {
        let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) else {
            return;
        };
        assert_eq!(short(&home), "~");
        assert_eq!(short(&home.join("src/termy")), "~/src/termy");
        assert_eq!(short(Path::new("/etc")), "/etc");
    }
}
