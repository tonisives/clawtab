//! Text for the tmux pane border: a shortened directory on the left and the open file or
//! agent title in the center.

const EDITORS: [&str; 7] = ["vim", "nvim", "vi", "view", "nview", "vimdiff", "nvimdiff"];
/// Room for the longest age label, "just now".
const AGE_WIDTH: usize = 8;

pub(super) struct BorderPane<'a> {
    pub pane_id: &'a str,
    pub width: usize,
    pub command: &'a str,
    pub path: &'a str,
    pub home: &'a str,
    pub editor_file: &'a str,
    pub auto_yes: bool,
    /// Pane name, session title or first message. Empty for a plain shell.
    pub title: &'a str,
    pub has_session: bool,
}

/// Values for the pane options. tmux expands `info` as a format, so its text is escaped.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct BorderText {
    pub path: String,
    pub info: String,
    pub has_info: bool,
}

pub(super) fn border_text(pane: &BorderPane<'_>) -> BorderText {
    let path = with_tilde(pane.path, pane.home);
    if EDITORS.contains(&pane.command) {
        let (path, file) = fit_editor(pane, &path);
        let file = file.replace('#', "##");
        return BorderText {
            path: path.replace('#', "##"),
            has_info: !file.is_empty(),
            info: with_age(&file),
        };
    }

    let path = if pane.width < 100 {
        initials(&path)
    } else {
        path
    };
    let path = compact_path(&path, (pane.width / 3).clamp(24, 60));
    let title = fit_title(pane, length(&path));
    let has_info = pane.has_session || !title.is_empty();
    // The border renders this text twice: once as an option, then as a styled line.
    let title = title.replace('#', "####");
    BorderText {
        path: path.replace('#', "##"),
        info: if has_info {
            with_age(&title)
        } else {
            String::new()
        },
        has_info,
    }
}

fn length(text: &str) -> usize {
    text.chars().count()
}

fn start(text: &str, count: usize) -> String {
    text.chars().take(count).collect()
}

fn end(text: &str, count: usize) -> String {
    text.chars()
        .skip(length(text).saturating_sub(count))
        .collect()
}

fn with_tilde(path: &str, home: &str) -> String {
    match path.strip_prefix(home) {
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => {
            format!("~{rest}")
        }
        _ => path.to_string(),
    }
}

/// `~/workspace/app/src` becomes `~/w/a/src`.
fn initials(path: &str) -> String {
    let parts: Vec<_> = path.trim_end_matches('/').split('/').collect();
    if parts.len() <= 2 {
        return path.to_string();
    }
    let last = parts.len() - 1;
    let short: Vec<_> = parts
        .iter()
        .enumerate()
        .map(|(index, part)| {
            if index == 0 || index == last {
                (*part).to_string()
            } else {
                start(part, 1)
            }
        })
        .collect();
    short.join("/")
}

fn compact_path(path: &str, limit: usize) -> String {
    if length(path) <= limit {
        return path.to_string();
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    if length(name) + 4 >= limit {
        return format!("{}...", start(path, limit - 3));
    }
    let prefix = start(path, limit - length(name) - 4);
    format!("{}.../{name}", prefix.strip_suffix('/').unwrap_or(&prefix))
}

fn fit_title(pane: &BorderPane<'_>, path_length: usize) -> String {
    let title = pane.title.split_whitespace().collect::<Vec<_>>().join(" ");
    let title: String = title.chars().filter(|ch| !ch.is_control()).collect();
    let agent_command = pane.command.contains("codex")
        || pane.command.contains("claude")
        || pane.command.split('.').count() > 2;
    let marker = if pane.auto_yes || agent_command { 4 } else { 0 };
    let age = if pane.has_session { AGE_WIDTH + 3 } else { 0 };
    // Path, marker and pane ID with their padding, separators and two spare cells.
    let used = path_length + marker + length(pane.pane_id) + 10 + age;
    let limit = pane.width.saturating_sub(used);
    if length(&title) <= limit {
        return title;
    }
    let title = shorten_urls(&title, limit);
    if length(&title) <= limit {
        title
    } else if limit > 3 {
        format!("{}...", start(&title, limit - 3))
    } else {
        start(&title, limit)
    }
}

fn shorten_urls(text: &str, limit: usize) -> String {
    let shorten = |word: &str| {
        let Some(at) = word.find("https://").or_else(|| word.find("http://")) else {
            return word.to_string();
        };
        let (prefix, url) = word.split_at(at);
        if limit <= 3 || length(url) <= limit {
            return word.to_string();
        }
        let base = url.trim_end_matches([')', ']', '}', ',', '.', ';', ':']);
        format!(
            "{prefix}{}...{}",
            start(base, limit - 3),
            &url[base.len()..]
        )
    };
    text.split(' ').map(shorten).collect::<Vec<_>>().join(" ")
}

/// Shorten the directory first and keep the file name for as long as it fits.
fn fit_editor(pane: &BorderPane<'_>, path: &str) -> (String, String) {
    let file = if pane.editor_file.is_empty() {
        "[No Name]"
    } else {
        pane.editor_file
    };
    let file: String = relative_file(pane.path, file)
        .chars()
        .map(|ch| {
            if matches!(ch, '\r' | '\n' | '\t') {
                ' '
            } else {
                ch
            }
        })
        .filter(|ch| !ch.is_control())
        .collect();
    let marker = if pane.auto_yes { 4 } else { 0 };
    let available = pane
        .width
        .saturating_sub(length(pane.pane_id) + 10 + marker);
    let path_budget = available
        .saturating_sub(length(&file))
        .min((pane.width / 4).clamp(12, 32))
        .max(1);
    let mut short_path = fit_directory(path, path_budget, false);
    if length(&short_path) > path_budget {
        short_path = fit_directory(path, path_budget, true);
    }
    let mut file_budget = available.saturating_sub(length(&short_path));
    if file_budget == 0 {
        // At extreme widths the file name takes priority over the directory.
        short_path.clear();
        file_budget = available;
    }
    let mut short_file = fit_directory(&file, file_budget, false);
    if length(&short_file) > file_budget {
        short_file = short_file.rsplit('/').next().unwrap_or("").to_string();
    }
    if length(&short_file) > file_budget {
        short_file = if file_budget > 3 {
            format!("...{}", end(&short_file, file_budget - 3))
        } else {
            start(&short_file, file_budget)
        };
    }
    (short_path, short_file)
}

fn relative_file(base: &str, file: &str) -> String {
    if !file.starts_with('/') {
        return file.to_string();
    }
    let parts = |path: &str| -> Vec<String> {
        path.split('/')
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect()
    };
    let (base, file) = (parts(base), parts(file));
    let shared = base.iter().zip(&file).take_while(|(a, b)| a == b).count();
    let mut result = vec!["..".to_string(); base.len() - shared];
    result.extend_from_slice(&file[shared..]);
    result.join("/")
}

/// Shorten directory names together, one character at a time, until the path fits.
fn fit_directory(path: &str, limit: usize, include_last: bool) -> String {
    let parts: Vec<_> = path.split('/').collect();
    let last = parts.len() - usize::from(!include_last);
    let mut result = path.to_string();
    for size in (1..=length(path)).rev() {
        if length(&result) <= limit {
            break;
        }
        let short: Vec<_> = parts
            .iter()
            .enumerate()
            .map(|(index, part)| {
                if index < last && *part != "~" && *part != ".." {
                    start(part, size)
                } else {
                    (*part).to_string()
                }
            })
            .collect();
        result = short.join("/");
    }
    result
}

/// Add the time since the last user message. tmux computes it, so the age stays current
/// without another update, and hides it in panes without an agent.
fn with_age(text: &str) -> String {
    if text.is_empty() {
        return age_label("", 0);
    }
    format!("{text}{}", age_label(" | ", length(text)))
}

fn age_label(separator: &str, text_length: usize) -> String {
    let age = "#{e|-:#{T:#{l:%s}},#{@clawtab-agent-pane-last-action-at}}";
    let units = |now: &str, minutes: &str, hours: &str, days: &str| {
        format!(
            "#{{?#{{e|<:{age},60}},{now},\
             #{{?#{{e|<:{age},3600}},#{{e|/:{age},60}}{minutes},\
             #{{?#{{e|<:{age},86400}},#{{e|/:{age},3600}}{hours},\
             #{{e|/:{age},86400}}{days}}}}}}}"
        )
    };
    let long = units("just now", "m ago", "h ago", "d ago");
    let short = units("jn", "m", "h", "d");
    let threshold = (text_length + 45).max(80);
    let label = format!("#{{?#{{e|<:#{{pane_width}},{threshold}}},{short},{long}}}");
    let color =
        format!("#{{?#{{e|<:{age},3600}},#a7c88d,#{{?#{{e|<:{age},86400}},#e5c07b,#e88b8b}}}}");
    format!(
        "#{{?#{{@clawtab-agent-pane-last-action-at}},{separator}#[fg={color}]{label}#[default],}}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "/Users/me";

    fn editor(width: usize) -> BorderPane<'static> {
        BorderPane {
            pane_id: "%123",
            width,
            command: "nvim",
            path: "/Users/me/workspace/tgs/clawtab",
            home: HOME,
            editor_file: "/Users/me/workspace/tgs/clawtab/public/shared/src/util/format.ts",
            auto_yes: false,
            title: "Existing agent query",
            has_session: true,
        }
    }

    fn agent(width: usize, title: &'static str) -> BorderPane<'static> {
        BorderPane {
            command: "claude",
            title,
            ..editor(width)
        }
    }

    fn center(text: &BorderText) -> &str {
        text.info
            .split("#{?#{@clawtab-agent-pane-last-action-at}")
            .next()
            .unwrap()
    }

    #[test]
    fn editor_shows_the_file_relative_to_the_directory() {
        let text = border_text(&editor(186));
        assert_eq!(text.path, "~/workspace/tgs/clawtab");
        assert_eq!(center(&text), "public/shared/src/util/format.ts");
        for (file, shown) in [
            (
                "/Users/me/workspace/tgs/other/src/main.rs",
                "../other/src/main.rs",
            ),
            ("", "[No Name]"),
            ("[neo-tree]", "[neo-tree]"),
            (
                "/Users/me/workspace/tgs/clawtab/some  file #1.txt",
                "some  file ##1.txt",
            ),
        ] {
            let pane = BorderPane {
                editor_file: file,
                ..editor(186)
            };
            assert_eq!(center(&border_text(&pane)), shown);
        }
        let root = BorderPane {
            path: "/",
            editor_file: "/tmp/main.rs",
            ..editor(186)
        };
        assert_eq!(center(&border_text(&root)), "tmp/main.rs");
    }

    #[test]
    fn narrow_editor_fits_and_shortens_the_directory_first() {
        for width in [80, 60, 50, 40, 30, 20, 15] {
            let text = border_text(&editor(width));
            let used = length(&text.path) + length(center(&text)) + "%123".len() + 10;
            assert!(used <= width, "{width}: {text:?}");
            if width >= 30 {
                assert!(center(&text).ends_with("format.ts"), "{width}: {text:?}");
            }
        }
        let text = border_text(&editor(60));
        assert_eq!(center(&text), "public/shared/src/util/format.ts");
        assert_ne!(text.path, "~/workspace/tgs/clawtab");
        for (width, limit) in [(186, 32), (80, 20)] {
            let pane = BorderPane {
                path: "/Users/me/workspace/projects/very-long-project/packages/frontend",
                editor_file:
                    "/Users/me/workspace/projects/very-long-project/packages/frontend/src/main.ts",
                ..editor(width)
            };
            let text = border_text(&pane);
            assert!(length(&text.path) <= limit, "{text:?}");
            assert_eq!(center(&text), "src/main.ts");
        }
    }

    #[test]
    fn agent_title_is_cut_before_it_reaches_the_age() {
        let text = border_text(&agent(186, "Fix\n the   tests"));
        assert_eq!(text.path, "~/workspace/tgs/clawtab");
        assert_eq!(center(&text), "Fix the tests");
        let long =
            "Compare every option before choosing the one that needs the fewest plugin changes";
        let text = border_text(&agent(90, long));
        assert_eq!(text.path, "~/w/t/clawtab");
        assert!(center(&text).ends_with("..."));
        assert!(length(&text.path) + length(center(&text)) + 4 + 4 + 10 + 11 <= 90);
        let text = border_text(&agent(
            100,
            "See (https://example.com/a/very/long/link?with=many&query=parameters&reads=1).",
        ));
        assert!(center(&text).starts_with("See (https://example.com"));
        let text = border_text(&agent(186, "Issue #{pane_id}"));
        assert_eq!(center(&text), "Issue ####{pane_id}");
    }

    #[test]
    fn shell_shows_only_its_directory() {
        let shell = |path| BorderPane {
            command: "zsh",
            title: "",
            has_session: false,
            path,
            ..editor(186)
        };
        let text = border_text(&shell(HOME));
        assert_eq!((text.info.as_str(), text.has_info), ("", false));
        assert_eq!(text.path, "~");
        assert_eq!(border_text(&shell("/Users/meg/src")).path, "/Users/meg/src");
    }

    #[test]
    fn long_directories_keep_their_last_name() {
        assert_eq!(
            compact_path("~/workspace/tgs/deployments/k3s/worker", 24),
            "~/workspace/tg.../worker"
        );
        assert_eq!(
            compact_path("/a-directory-name-that-is-too-long-to-fit", 24),
            "/a-directory-name-tha..."
        );
    }
}
