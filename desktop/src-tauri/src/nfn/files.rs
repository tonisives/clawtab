//! Local files an agent mentioned in its reply. Clients list them and fetch one when it is opened.
use super::NfnRequest;
use base64::{engine::general_purpose::STANDARD, Engine};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const MAX_FILES: usize = 20;
const MAX_FILE: u64 = 128 * 1024 * 1024;
const MAX_EMBEDDED: u64 = 20 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MessageFile {
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
}

/// Lists the files on the message. `reply` is the agent's text when the body does not carry it.
pub fn attach(request: &mut NfnRequest, reply: Option<&str>) {
    let cwd = request.source.cwd.as_deref().map(Path::new);
    let mut files = discover(reply.unwrap_or_default(), cwd);
    for file in discover(&request.body, cwd) {
        if files.len() < MAX_FILES && !files.iter().any(|known| known.path == file.path) {
            files.push(file);
        }
    }
    let Some(data) = request.data.as_object_mut() else {
        return;
    };
    // Only paths found here may be read by a remote client.
    data.remove("files");
    if !files.is_empty() {
        data.insert("files".into(), json!(files));
    }
}

pub fn get(data: &Value, index: usize) -> Result<MessageFile, String> {
    let file: MessageFile =
        serde_json::from_value(data["files"][index].clone()).map_err(|_| "File not found")?;
    readable(&file.path)
        .ok_or_else(|| format!("{} is no longer on this computer", file.path.display()))
}

/// One piece of a file, as base64. A page is sent with its own images, styles and scripts inside.
pub fn range(data: &Value, index: usize, offset: u64, length: u64) -> Result<Value, String> {
    let file = get(data, index)?;
    let mime = mime(&file.path).ok_or("Unsupported file format")?;
    if mime != "text/html" {
        return super::remote::file_range(&file.path, mime, offset, length);
    }
    // Later pieces must come from the same page, so keep it until the last one is sent.
    static PAGE: Mutex<Option<(PathBuf, Arc<Vec<u8>>)>> = Mutex::new(None);
    let kept = PAGE
        .lock()
        .as_ref()
        .filter(|(path, _)| offset > 0 && *path == file.path)
        .map(|(_, page)| page.clone());
    let page = match kept {
        Some(page) => page,
        None => {
            let page = Arc::new(page(&file.path)?);
            *PAGE.lock() = Some((file.path.clone(), page.clone()));
            page
        }
    };
    let size = page.len() as u64;
    if offset > size {
        return Err("File range starts beyond the file".into());
    }
    let end = size.min(offset + length);
    if end == size {
        *PAGE.lock() = None;
    }
    Ok(json!({
        "mime": mime, "size": size, "offset": offset,
        "data": STANDARD.encode(&page[offset as usize..end as usize]), "eof": end == size,
    }))
}

fn mime(path: &Path) -> Option<&'static str> {
    Some(match extension(path).as_str() {
        "html" | "htm" => "text/html",
        "md" | "markdown" => "text/markdown",
        "pdf" => "application/pdf",
        "txt" => "text/plain",
        "csv" => "text/csv",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        _ => return None,
    })
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn discover(text: &str, cwd: Option<&Path>) -> Vec<MessageFile> {
    let mut files: Vec<MessageFile> = Vec::new();
    for target in targets(text) {
        if files.len() == MAX_FILES {
            break;
        }
        if let Some(file) = resolve(target, cwd) {
            if !files.iter().any(|known| known.path == file.path) {
                files.push(file);
            }
        }
    }
    files
}

/// Link targets and code spans can hold spaces. Everything else is read word by word.
fn targets(text: &str) -> Vec<&str> {
    let mut targets: Vec<&str> = text
        .split("](")
        .skip(1)
        .filter_map(|rest| match rest.strip_prefix('<') {
            Some(rest) => rest.split_once('>'),
            None => rest.split_once(')'),
        })
        .map(|(target, _)| target)
        .collect();
    targets.extend(text.lines().flat_map(|line| line.split('`').skip(1).step_by(2)));
    targets.extend(
        text.split(|c: char| c.is_whitespace() || "()[]<>\"'`|".contains(c))
            .map(|word| word.trim_start_matches(|c: char| "*_{".contains(c)))
            .map(|word| word.trim_end_matches(|c: char| "*_}.,;:!?".contains(c))),
    );
    targets
}

fn resolve(target: &str, cwd: Option<&Path>) -> Option<MessageFile> {
    let mut target = target.trim();
    // file.md:12 and file.md:12:3 point into the file.
    while let Some((path, line)) = target.rsplit_once(':') {
        if line.is_empty() || !line.chars().all(|c| c.is_ascii_digit() || c == '-') {
            break;
        }
        target = path;
    }
    if target.is_empty() || target.len() > 4096 || target.contains('\n') {
        return None;
    }
    if let Some(rest) = target.strip_prefix("~/") {
        return readable(&dirs::home_dir()?.join(rest));
    }
    let base = match cwd {
        Some(cwd) if cwd.is_absolute() => cwd,
        _ if target.starts_with('/') || target.starts_with("file://") => Path::new("/"),
        _ => return None,
    };
    // Links may be URLs with escaped characters and a #fragment.
    readable(&base.join(target)).or_else(|| readable(&url_path(base, target)?))
}

fn url_path(directory: &Path, target: &str) -> Option<PathBuf> {
    let base = reqwest::Url::from_directory_path(directory).ok()?;
    base.join(target).ok()?.to_file_path().ok()
}

fn readable(path: &Path) -> Option<MessageFile> {
    mime(path)?;
    // A link must not lead to a format that is not listed here.
    let path = path.canonicalize().ok()?;
    mime(&path)?;
    let metadata = path.metadata().ok()?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > MAX_FILE {
        return None;
    }
    Some(MessageFile {
        name: path.file_name()?.to_string_lossy().into_owned(),
        size: metadata.len(),
        path,
    })
}

fn page(path: &Path) -> Result<Vec<u8>, String> {
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    let directory = path.parent().ok_or("File has no folder")?;
    Ok(match String::from_utf8(bytes) {
        Ok(html) => embed_assets(&html, directory).into_bytes(),
        Err(error) => error.into_bytes(),
    })
}

fn embed_assets(html: &str, directory: &Path) -> String {
    let mut page = String::with_capacity(html.len());
    let mut rest = html;
    let mut budget = MAX_EMBEDDED;
    while let Some(at) = rest
        .as_bytes()
        .windows(2)
        .position(|pair| pair[0] == b'=' && matches!(pair[1], b'"' | b'\''))
    {
        let start = at + 2;
        let quote = rest.as_bytes()[at + 1] as char;
        let Some(length) = rest[start..].find(quote) else {
            break;
        };
        let name = rest[..at]
            .rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            .next()
            .unwrap_or_default();
        let value = &rest[start..start + length];
        page.push_str(&rest[..start]);
        page.push_str(&asset(name, value, directory, &mut budget).unwrap_or_else(|| value.into()));
        rest = &rest[start + length..];
    }
    page.push_str(rest);
    page
}

/// Only files beside or below the page, so it cannot pull in the rest of the disk.
fn asset(name: &str, value: &str, directory: &Path, budget: &mut u64) -> Option<String> {
    let link = name.eq_ignore_ascii_case("href");
    if value.is_empty()
        || !(link || name.eq_ignore_ascii_case("src") || name.eq_ignore_ascii_case("poster"))
    {
        return None;
    }
    let path = url_path(directory, value)?.canonicalize().ok()?;
    let mime = match extension(&path).as_str() {
        "css" if link => "text/css",
        _ if link => return None,
        "js" => "text/javascript",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => mime(&path).filter(|mime| mime.starts_with("image/"))?,
    };
    let size = path.metadata().ok()?.len();
    if !path.starts_with(directory) || size > *budget {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    *budget -= size;
    Some(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> (tempfile::TempDir, PathBuf) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().canonicalize().unwrap();
        (folder, path)
    }

    fn names(text: &str, cwd: &Path) -> Vec<String> {
        discover(text, Some(cwd))
            .into_iter()
            .map(|file| file.name)
            .collect()
    }

    #[test]
    fn finds_linked_quoted_and_bare_files_once() {
        let (_folder, root) = folder();
        std::fs::create_dir(root.join("out")).unwrap();
        for name in ["out/preview.html", "my report.md", "notes.md", "plan.pdf", "key.pem"] {
            std::fs::write(root.join(name), "x").unwrap();
        }
        let absolute = root.join("out/preview.html");
        let text = format!(
            "[Open the draft](out/preview.html)\n\nFull path:\n{}\n\n[Report](my%20report.md#top), `notes.md:12` and **plan.pdf**.\n\nSee missing.md, key.pem and https://example.com/notes.md",
            absolute.display()
        );
        assert_eq!(
            names(&text, &root),
            ["preview.html", "my report.md", "notes.md", "plan.pdf"]
        );
        assert_eq!(discover("notes.md", None), []);
    }

    #[test]
    fn a_link_cannot_disguise_another_format() {
        let (_folder, root) = folder();
        std::fs::write(root.join("secret.key"), "x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("secret.key"), root.join("report.md")).unwrap();
        assert!(names("report.md", &root).is_empty());
    }

    #[test]
    fn callers_cannot_supply_the_file_list() {
        let (_folder, root) = folder();
        std::fs::write(root.join("notes.md"), "x").unwrap();
        let mut request = NfnRequest {
            body: "Nothing here".into(),
            data: json!({"files": [{"name": "notes.md", "path": root.join("notes.md"), "size": 1}]}),
            ..Default::default()
        };
        attach(&mut request, None);
        assert!(request.data["files"].is_null());
        request.source.cwd = Some(root.to_string_lossy().into_owned());
        attach(&mut request, Some("Wrote notes.md"));
        assert_eq!(request.data["files"][0]["name"], "notes.md");
    }

    #[test]
    fn pages_carry_their_own_assets_and_arrive_in_pieces() {
        let (_folder, root) = folder();
        let site = root.join("site");
        std::fs::create_dir(&site).unwrap();
        std::fs::write(root.join("outside.png"), "no").unwrap();
        std::fs::write(site.join("shot.png"), "png").unwrap();
        std::fs::write(site.join("main.css"), "a{}").unwrap();
        let html = "<link href='main.css'><img src=\"shot.png\"><img src=\"../outside.png\"><a href=\"shot.png\">é</a><img src=\"https://example.com/a.png\">";
        std::fs::write(site.join("index.html"), html).unwrap();
        let expected = "<link href='data:text/css;base64,YXt9'><img src=\"data:image/png;base64,cG5n\"><img src=\"../outside.png\"><a href=\"shot.png\">é</a><img src=\"https://example.com/a.png\">";
        let data = json!({"files": discover("site/index.html", Some(&root))});
        let size = range(&data, 0, 0, 0).unwrap()["size"].as_u64().unwrap();
        assert_eq!(size, expected.len() as u64);
        let mut received = Vec::new();
        while (received.len() as u64) < size {
            let piece = range(&data, 0, received.len() as u64, 50).unwrap();
            received.extend(STANDARD.decode(piece["data"].as_str().unwrap()).unwrap());
        }
        assert_eq!(String::from_utf8(received).unwrap(), expected);
        assert!(range(&data, 1, 0, 0).is_err());
        std::fs::remove_file(site.join("index.html")).unwrap();
        assert!(range(&data, 0, 0, 0).unwrap_err().contains("no longer"));
    }
}
