//! Content-addressed image copies and workspace-relative Markdown references.
use crate::{
    commands,
    dialog::{Dialog, start_dialog},
    state::State,
};
use image::ImageDecoder;
use pulldown_cmark::{Event, Parser, Tag};
use rune::{ClipboardContent, FileDialogOptions, Image, ImageCache, Tx, Waker};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

pub const DIR: &str = ".munin-attachments";
pub const MAX_BYTES: usize = 8 * 1024 * 1024;
pub const WORKSPACE_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_FILES: usize = 256;
const MAX_DIMENSION: u32 = 4096;
const MAX_PREVIEW_PIXELS: u64 = 64 * 1024 * 1024;

pub type Images = BTreeMap<String, Arc<[u8]>>;

fn error(reason: impl Into<String>) -> io::Error {
    io::Error::other(reason.into())
}

struct CachedPreview {
    stamp: SystemTime,
    pixels: u64,
    image: Image,
}

#[derive(Default)]
struct NotePreviews {
    note: PathBuf,
    entries: BTreeMap<String, CachedPreview>,
}

#[derive(Default)]
pub struct Preview {
    cache: Option<ImageCache>,
    current: RefCell<NotePreviews>,
}

impl Preview {
    pub fn setup(&mut self, waker: Waker) {
        self.cache = Some(ImageCache::new(waker));
    }

    pub fn images(&self, root: &Path, note: &Path, markdown: &str) -> BTreeMap<String, Image> {
        let mut shown = BTreeMap::new();
        let Some(cache) = &self.cache else {
            return shown;
        };
        let mut current = self.current.borrow_mut();
        let identity = root.join(note);
        if current.note != identity {
            *current = NotePreviews {
                note: identity,
                entries: BTreeMap::new(),
            };
        }
        let mut pixels = 0;
        let mut displayed = BTreeSet::new();
        for (url, key) in references(note, markdown) {
            if shown.len() >= MAX_FILES {
                break;
            }
            let Ok(path) = image_path(root, &key, false) else {
                continue;
            };
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.is_file() || meta.len() > MAX_BYTES as u64 {
                continue;
            }
            let Ok(stamp) = meta.modified() else { continue };
            let cached = current
                .entries
                .get(&key)
                .filter(|cached| cached.stamp == stamp);
            let (image, size) = if let Some(cached) = cached {
                if displayed.contains(&key) || pixels + cached.pixels <= MAX_PREVIEW_PIXELS {
                    (cached.image.clone(), cached.pixels)
                } else {
                    continue;
                }
            } else if let Ok(bytes) = read_bounded(&path)
                && let Ok(size) = verify_details(&key, &bytes)
                && pixels + size <= MAX_PREVIEW_PIXELS
            {
                let image = cache.load(bytes);
                current.entries.insert(
                    key.clone(),
                    CachedPreview {
                        stamp,
                        pixels: size,
                        image: image.clone(),
                    },
                );
                (image, size)
            } else {
                continue;
            };
            if displayed.insert(key) {
                pixels += size;
            }
            shown.insert(url, image);
        }
        current.entries.retain(|key, _| displayed.contains(key));
        shown
    }
}

pub fn choose(s: &mut State, tx: &mut Tx) {
    let Some(origin) = s.workspace.clone().zip(s.current.clone()) else {
        return;
    };
    tx.open_file(
        FileDialogOptions {
            title: "Insert image".into(),
            ..Default::default()
        }
        .filter("PNG and JPEG images", &["png", "jpg", "jpeg"]),
        move |s: &mut State, answer, tx| {
            let result = match answer {
                Ok(Some(path))
                    if s.workspace.as_ref().zip(s.current.as_ref())
                        == Some((&origin.0, &origin.1)) =>
                {
                    let alt = path
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        .unwrap_or("Attached image");
                    read_bounded(&path).and_then(|bytes| insert(s, &bytes, alt, tx))
                }
                Ok(Some(_)) => Err(error(
                    "The active note changed before the image was selected",
                )),
                Ok(None) => return,
                Err(e) => Err(error(e.to_string())),
            };
            s.error = result.err().map(|e| e.to_string());
        },
    );
}

pub fn paste(s: &mut State, content: &ClipboardContent, tx: &mut Tx) -> bool {
    let Some(image) = content.image() else {
        return false;
    };
    if s.current.is_none() || s.settings || s.dialog.is_some() || s.launcher.open {
        return false;
    }
    let result = insert(s, image.png(), "Pasted image", tx);
    s.error = result.err().map(|e| e.to_string());
    true
}

fn insert(s: &mut State, bytes: &[u8], alt: &str, tx: &mut Tx) -> io::Result<()> {
    crate::sync::settle(s)?;
    let root = s
        .workspace
        .as_deref()
        .ok_or_else(|| error("Open a workspace first"))?;
    let note = s
        .current
        .as_deref()
        .ok_or_else(|| error("Open a note first"))?;
    let key = format!("{}.{}", blake3::hash(bytes).to_hex(), inspect(bytes)?.0);
    install(root, &key, bytes)?;
    let parent_depth = note.parent().map_or(0, |p| p.components().count());
    let relative = format!("{}{DIR}/{key}", "../".repeat(parent_depth));
    let mut label = String::new();
    for ch in alt.chars().filter(|ch| !ch.is_control()).take(80) {
        if matches!(ch, '[' | ']' | '\\') {
            label.push('\\');
        }
        label.push(ch);
    }
    let label = if label.is_empty() {
        "Attached image"
    } else {
        &label
    };
    commands::mutate(s, tx, |editor| {
        editor.insert(&format!("![{label}]({relative})"))
    });
    Ok(())
}

fn inspect(bytes: &[u8]) -> io::Result<(&'static str, u64)> {
    if bytes.len() > MAX_BYTES {
        return Err(error("Images must be 8 MiB or smaller"));
    }
    let format = image::guess_format(bytes).map_err(|_| error("Choose a PNG or JPEG image"))?;
    let damaged = |_| error("The image is damaged or unreadable");
    let (ext, (width, height)) = match format {
        image::ImageFormat::Png => {
            let decoder =
                image::codecs::png::PngDecoder::new(io::Cursor::new(bytes)).map_err(damaged)?;
            if decoder.is_apng().map_err(damaged)? {
                return Err(error("Choose a still PNG or JPEG image"));
            }
            ("png", decoder.dimensions())
        }
        image::ImageFormat::Jpeg => (
            "jpg",
            image::ImageReader::with_format(io::Cursor::new(bytes), format)
                .into_dimensions()
                .map_err(damaged)?,
        ),
        _ => return Err(error("Choose a PNG or JPEG image")),
    };
    if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(error("Images must fit within 4096 × 4096 pixels"));
    }
    Ok((ext, u64::from(width) * u64::from(height)))
}

pub fn valid_key(key: &str) -> bool {
    key.split_once('.').is_some_and(|(hash, extension)| {
        hash.len() == 64
            && hash
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            && matches!(extension, "png" | "jpg")
    })
}

pub fn verify(key: &str, bytes: &[u8]) -> io::Result<()> {
    verify_details(key, bytes).map(|_| ())
}

fn verify_details(key: &str, bytes: &[u8]) -> io::Result<u64> {
    let (extension, pixels) = inspect(bytes)?;
    if !valid_key(key)
        || !key.ends_with(extension)
        || &key[..64] != blake3::hash(bytes).to_hex().as_str()
    {
        return Err(error("Attachment does not match its reference"));
    }
    Ok(pixels)
}

pub(crate) fn read_bounded(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if !fs::metadata(path)?.is_file() {
        return Err(error("Select an image file"));
    }
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(error("Select an image file"));
    }
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES {
        return Err(error("Images must be 8 MiB or smaller"));
    }
    Ok(bytes)
}

pub(crate) fn image_path(root: &Path, key: &str, create: bool) -> io::Result<PathBuf> {
    if !valid_key(key) {
        return Err(error("Invalid attachment filename"));
    }
    let directory = root.join(DIR);
    match fs::symlink_metadata(&directory) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound && create => fs::create_dir(&directory)?,
        Ok(_) => return Err(error("Attachment folder must be a real directory")),
        Err(e) => return Err(e),
    }
    Ok(directory.join(key))
}

pub fn install(root: &Path, key: &str, bytes: &[u8]) -> io::Result<()> {
    verify(key, bytes)?;
    let path = image_path(root, key, true)?;
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => {
            return verify(key, &read_bounded(&path)?).map_err(|_| {
                error("An attachment changed on disk; remove the damaged copy and retry")
            });
        }
        Ok(_) => {
            return Err(error(
                "Attachment path is blocked by a directory or symlink",
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let directory = path.parent().unwrap();
    let mut count = 0;
    let mut retained = 0u64;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if valid_key(&entry.file_name().to_string_lossy()) && entry.file_type()?.is_file() {
            count += 1;
            retained = retained.saturating_add(entry.metadata()?.len());
        }
    }
    if count >= MAX_FILES || retained.saturating_add(bytes.len() as u64) > WORKSPACE_BYTES as u64 {
        return Err(error("Attachment folder is full (256 images or 32 MiB)"));
    }
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path).map_err(|e| e.error)?;
    Ok(())
}

pub(crate) fn key_for(note: &Path, url: &str) -> Option<String> {
    if url.contains(['\\', ':', '?', '#']) {
        return None;
    }
    let mut joined = note.parent()?.to_path_buf();
    for part in Path::new(url).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir if joined.pop() => {}
            Component::Normal(segment) => joined.push(segment),
            _ => return None,
        }
    }
    let key = joined.file_name()?.to_str()?;
    (joined.parent() == Some(Path::new(DIR)) && valid_key(key)).then(|| key.to_owned())
}

#[derive(Clone, Default)]
pub struct Cleanup {
    pub files: Vec<(String, u64)>,
    pub bytes: u64,
}

pub fn unused(root: &Path) -> io::Result<Vec<(String, u64)>> {
    let mut used = BTreeSet::new();
    for note in crate::fs::scan_workspace_all(root)? {
        let markdown = crate::fs::read_markdown(root, &note)?;
        used.extend(references(&note, &markdown).map(|(_, key)| key));
    }
    let directory = root.join(DIR);
    match fs::symlink_metadata(&directory) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
        Ok(_) => return Err(error("Attachment folder must be a real directory")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    }
    let mut unused = Vec::new();
    for entry in fs::read_dir(&directory)? {
        let entry = entry?;
        let key = entry.file_name().to_string_lossy().into_owned();
        if valid_key(&key) && entry.file_type()?.is_file() && !used.contains(&key) {
            unused.push((key, entry.metadata()?.len()));
        }
    }
    unused.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(unused)
}

pub fn start_cleanup(s: &mut State) {
    let result: io::Result<()> = (|| {
        s.save()?;
        crate::sync::settle(s)?;
        let root = s
            .workspace
            .as_deref()
            .ok_or_else(|| error("Open a workspace first"))?;
        let files = unused(root)?;
        let bytes = files.iter().map(|(_, size)| *size).sum();
        start_dialog(s, Dialog::CleanUnusedAttachments);
        s.cleanup = Some(Cleanup { files, bytes });
        Ok(())
    })();
    if let Err(err) = result {
        s.error = Some(err.to_string());
    }
}

pub fn cleanup(s: &mut State) -> io::Result<()> {
    s.save()?;
    crate::sync::settle(s)?;
    let root = s
        .workspace
        .as_deref()
        .ok_or_else(|| error("Open a workspace first"))?;
    for (key, _) in unused(root)? {
        let path = image_path(root, &key, false)?;
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_file() || meta.file_type().is_symlink() {
            continue;
        }
        let bytes = read_bounded(&path)?;
        verify(&key, &bytes)?;
        crate::history::archive_attachment(root, &key, &bytes)?;
        fs::remove_file(&path)?;
    }
    Ok(())
}

fn references<'a>(
    note: &'a Path,
    markdown: &'a str,
) -> impl Iterator<Item = (String, String)> + 'a {
    markdown
        .contains(DIR)
        .then(|| Parser::new_ext(markdown, pulldown_cmark::Options::ENABLE_TABLES))
        .into_iter()
        .flatten()
        .filter_map(move |event| {
            let Event::Start(Tag::Image { dest_url, .. }) = event else {
                return None;
            };
            let key = key_for(note, &dest_url)?;
            Some((dest_url.into_string(), key))
        })
}

pub fn referenced(notes: &BTreeMap<String, crate::sync::store::Note>) -> BTreeSet<String> {
    notes
        .iter()
        .flat_map(|(path, note)| references(Path::new(path), &note.text).map(|(_, key)| key))
        .collect()
}

pub fn local_images(root: &Path, referenced: &BTreeSet<String>) -> Images {
    let mut total = 0;
    let mut images = Images::new();
    for key in referenced {
        if images.len() >= MAX_FILES {
            break;
        }
        let Ok(path) = image_path(root, key, false) else {
            continue;
        };
        if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= MAX_BYTES as u64) {
            continue;
        }
        let Ok(bytes) = read_bounded(&path) else {
            continue;
        };
        if total + bytes.len() <= WORKSPACE_BYTES && verify(key, &bytes).is_ok() {
            total += bytes.len();
            images.insert(key.clone(), bytes.into());
        }
    }
    images
}

#[cfg(test)]
pub(crate) fn test_png(red: u8) -> (String, Vec<u8>) {
    use image::ImageEncoder;
    let mut bytes = Vec::new();
    image::codecs::png::PngEncoder::new(&mut bytes)
        .write_image(&[red, 0, 0, 255], 1, 1, image::ExtendedColorType::Rgba8)
        .unwrap();
    let key = format!("{}.png", blake3::hash(&bytes).to_hex());
    (key, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime, clipboard::ClipboardImage};
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn pastes_image_in_a_nested_note_and_previews_the_managed_copy() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("nested")).unwrap();
        let note = Path::new("nested/note.md");
        fs::write(root.path().join(note), "").unwrap();
        let mut state = State::restore(Some(root.path().into()), Some(note.into()));
        let (notify, woke) = mpsc::channel();
        state.attachment_preview.setup(Arc::new(move || {
            let _ = notify.send(());
        }));
        let mut rt = Runtime::new(state, crate::view, (1000.0, 700.0), Env::new(false, 1.0));
        rt.frame(0.0);
        let (key, png) = test_png(127);
        rt.paste_content(
            ClipboardContent::new("").with_image(ClipboardImage::from_png(png.clone()).unwrap()),
        );
        rt.frame(0.1);
        let url = format!("../{DIR}/{key}");
        assert_eq!(rt.state.edit.text, format!("![Pasted image]({url})"));
        assert_eq!(fs::read(root.path().join(DIR).join(&key)).unwrap(), png);

        rt.update(|state, _| crate::live::blur(state));
        rt.frame(0.2);
        woke.recv_timeout(Duration::from_secs(5)).unwrap();
        let resolved = rt
            .state
            .attachment_preview
            .images(root.path(), note, &rt.state.edit.text);
        assert_eq!(resolved[&url].size(), Some([1, 1]));
        fs::remove_file(root.path().join(DIR).join(&key)).unwrap();
        assert!(
            rt.state
                .attachment_preview
                .images(root.path(), note, &rt.state.edit.text)
                .is_empty()
        );
        assert!(key_for(note, &format!("../../{DIR}/{key}")).is_none());
    }

    #[test]
    fn cleanup_moves_only_unreferenced_images_to_workspace_history() {
        let root = tempfile::tempdir().unwrap();
        let (used, used_bytes) = test_png(10);
        let (spare, spare_bytes) = test_png(20);
        install(root.path(), &used, &used_bytes).unwrap();
        install(root.path(), &spare, &spare_bytes).unwrap();
        fs::write(
            root.path().join("note.md"),
            format!("![Used]({DIR}/{used})"),
        )
        .unwrap();
        assert_eq!(
            unused(root.path()).unwrap(),
            vec![(spare.clone(), spare_bytes.len() as u64)]
        );
        let mut state = State::restore(Some(root.path().into()), Some("note.md".into()));
        start_cleanup(&mut state);
        assert_eq!(state.dialog, Some(Dialog::CleanUnusedAttachments));
        assert_eq!(state.cleanup.as_ref().unwrap().files.len(), 1);
        cleanup(&mut state).unwrap();
        assert!(root.path().join(DIR).join(&used).exists());
        assert!(!root.path().join(DIR).join(&spare).exists());
        let archived = root
            .path()
            .join(crate::sync::store::META)
            .join("history")
            .join("attachments")
            .join(&spare);
        assert_eq!(fs::read(archived).unwrap(), spare_bytes);
        state.purge_history().unwrap();
        assert!(
            !root
                .path()
                .join(crate::sync::store::META)
                .join("history")
                .exists()
        );
        assert!(root.path().join(DIR).join(&used).exists());
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_keeps_images_used_by_notes_in_ignored_folders() {
        let root = tempfile::tempdir().unwrap();
        let (key, bytes) = test_png(64);
        install(root.path(), &key, &bytes).unwrap();
        assert_eq!(unused(root.path()).unwrap().len(), 1);
        fs::create_dir(root.path().join("vendor")).unwrap();
        fs::write(
            root.path().join("vendor/note.md"),
            format!("![Image](../{DIR}/{key})"),
        )
        .unwrap();
        assert!(unused(root.path()).unwrap().is_empty());
    }

    #[test]
    fn refuses_attachment_directory_symlinks() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join(DIR)).unwrap();
        let (key, bytes) = test_png(255);
        assert!(install(root.path(), &key, &bytes).is_err());
        assert!(!outside.path().join(key).exists());
    }
}
