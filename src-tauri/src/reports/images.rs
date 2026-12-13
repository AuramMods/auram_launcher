use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use image::{ImageFormat, ImageReader};
use serde::Deserialize;
use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
};

const MAX_IMAGE: u64 = 25 * 1024 * 1024;
const MAX_TOTAL: usize = 100 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Attachment {
    Game { name: String },
    Custom { data: String },
}

pub struct ImageFile {
    pub filename: String,
    pub bytes: Vec<u8>,
}

fn supported(name: &Path) -> bool {
    matches!(
        ImageFormat::from_path(name),
        Ok(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP)
    )
}

pub fn list(dir: &Path) -> Result<Vec<String>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e).context("Read game screenshots"),
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_file() && supported(&entry.path()) {
            if let Some(name) = entry.file_name().to_str() {
                files.push((entry.metadata()?.modified().ok(), name.to_owned()));
            }
        }
    }
    files.sort_unstable_by(|a, b| b.cmp(a));
    Ok(files.into_iter().map(|(_, name)| name).collect())
}

fn game_image(dir: &Path, name: &str) -> Result<PathBuf> {
    let name_path = Path::new(name);
    ensure!(
        name_path.file_name() == Some(name_path.as_os_str()) && supported(name_path),
        "Invalid game screenshot name"
    );
    let path = dir.join(name);
    let info = path
        .symlink_metadata()
        .with_context(|| format!("Read screenshot {name}"))?;
    ensure!(info.is_file(), "{name} is not a screenshot file");
    Ok(path)
}

pub fn thumbnail(dir: &Path, name: &str) -> Result<Vec<u8>> {
    let reader = ImageReader::open(game_image(dir, name)?)?.with_guessed_format()?;
    let thumb = reader.decode()?.thumbnail(320, 200).to_rgb8();
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 78).encode_image(&thumb)?;
    Ok(bytes)
}

pub fn load(dir: &Path, attachments: Vec<Attachment>) -> Result<Vec<ImageFile>> {
    ensure!(!attachments.is_empty(), "Select an image to upload");
    let mut total = 0usize;
    attachments
        .into_iter()
        .enumerate()
        .map(|(index, attachment)| {
            let bytes = match attachment {
                Attachment::Game { name } => {
                    let path = game_image(dir, &name)?;
                    ensure!(path.metadata()?.len() <= MAX_IMAGE, "{name} exceeds 25 MiB");
                    fs::read(path)?
                }
                Attachment::Custom { data } => {
                    ensure!(
                        data.len() <= MAX_IMAGE.div_ceil(3) as usize * 4,
                        "Images must be 25 MiB or smaller"
                    );
                    STANDARD.decode(data).context("Read attached image")?
                }
            };
            total += bytes.len();
            ensure!(
                bytes.len() <= MAX_IMAGE as usize && total <= MAX_TOTAL,
                "Select up to 100 MiB of images, at most 25 MiB each"
            );
            let format = image::guess_format(&bytes).context("Unrecognized screenshot format")?;
            let ext = match format {
                ImageFormat::Png => "png",
                ImageFormat::Jpeg => "jpg",
                ImageFormat::Gif => "gif",
                ImageFormat::WebP => "webp",
                _ => bail!("Choose a PNG, JPEG, GIF or WebP image"),
            };
            ImageReader::with_format(Cursor::new(&bytes), format)
                .into_dimensions()
                .context("Invalid image header")?;
            Ok(ImageFile {
                filename: format!("screenshot-{}.{ext}", index + 1),
                bytes,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gallery_and_upload_use_only_selected_images() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("screenshots");
        assert!(list(&path).unwrap().is_empty());
        fs::create_dir(&path).unwrap();
        let png = include_bytes!("../../icons/32x32.png");
        fs::write(path.join("shot.png"), png).unwrap();
        fs::write(path.join("log.txt"), b"log").unwrap();
        fs::create_dir(path.join("folder.png")).unwrap();
        assert_eq!(list(&path).unwrap(), ["shot.png"]);
        assert_eq!(
            image::guess_format(&thumbnail(&path, "shot.png").unwrap()).unwrap(),
            ImageFormat::Jpeg
        );
        assert!(thumbnail(&path, "../shot.png").is_err());
        let images = load(
            &path,
            vec![
                Attachment::Game {
                    name: "shot.png".into(),
                },
                Attachment::Custom {
                    data: STANDARD.encode(png),
                },
            ],
        )
        .unwrap();
        assert_eq!(images[0].filename, "screenshot-1.png");
        assert_eq!(images[1].bytes, png);
        assert!(load(
            &path,
            vec![Attachment::Custom {
                data: STANDARD.encode(b"text")
            }]
        )
        .is_err());
    }
}
