use crate::{
    cache,
    config::CONFIG,
    mpd::{SongInfo, get_image},
};
use anyhow::{Context, Result};
use async_channel::{Receiver, Sender};
use bytes::BytesMut;
use image::{DynamicImage, codecs::jpeg::JpegEncoder, imageops::FilterType};
use mpd_client::Client as MpdClient;
use notify_rust::{Hint, Image, Notification, NotificationHandle};
use std::path::Path;
use tempfile::NamedTempFile;
use tracing::{info, warn};
use url::Url;

pub struct NotificationEvent {
    pub client: MpdClient,
    pub song: SongInfo,
}

pub type NotificationSender = Sender<NotificationEvent>;
type NotificationReceiver = Receiver<NotificationEvent>;

pub fn spawn() -> Option<NotificationSender> {
    if !CONFIG.notification.enable {
        return None;
    }

    let (notification_tx, notification_rx) = async_channel::bounded(1);

    tokio::spawn(async move { run(notification_rx).await });

    Some(notification_tx)
}

pub async fn run(rx: NotificationReceiver) -> Result<()> {
    match cache::prune_images() {
        Ok(0) => (),
        Ok(count) => info!("Pruned {count} cached images"),
        Err(e) => warn!("Failed to prune image cache: {e}"),
    }

    let mut handle = None;

    while let Ok(event) = rx.recv().await {
        let art = get_image(&event.client, &event.song.url)
            .await
            .ok()
            .flatten();

        if let Some(h) = &mut handle {
            update(h, &event.song, art).await?;
        } else {
            handle = Some(init(&event.song, art).await?.show()?);
        }
    }

    Ok(())
}

pub async fn init(song: &SongInfo, art: Option<BytesMut>) -> Result<Notification> {
    let text = CONFIG.notification.text_for(song.state);

    let mut n = Notification::new()
        .summary(&text.summary.render(song))
        .body(&text.body.render(song))
        .timeout(CONFIG.notification.timeout)
        .urgency(CONFIG.notification.urgency.into())
        .hint(Hint::SuppressSound(true))
        .hint(Hint::Transient(true))
        .finalize();

    if !song.url.is_empty()
        && let Some(art) = art
    {
        n.hint(image_to_hint(&art)?);
    }

    Ok(n)
}

pub async fn update(
    handle: &mut NotificationHandle,
    song: &SongInfo,
    art: Option<BytesMut>,
) -> Result<()> {
    **handle = init(song, art).await?;
    handle.update();

    Ok(())
}

fn image_to_hint(bytes: &BytesMut) -> Result<Hint> {
    let cached = cache::get_cached_image_path(bytes);

    if let Ok(path) = &cached
        && path.exists()
    {
        return image_path_hint(path);
    }

    let mut image = image::load_from_memory(bytes)?;
    image = image.resize(128, 128, FilterType::Gaussian);

    if let Ok(path) = cached {
        write_cached_image(&image, &path)?;
        image_path_hint(&path)
    } else {
        image_data_hint(image)
    }
}

/// Writes to a temporary file first, so a failed write never leaves a
/// broken image at `path` for later lookups to pick up.
fn write_cached_image(image: &DynamicImage, path: &Path) -> Result<()> {
    let dir = path
        .parent()
        .with_context(|| format!("{} has no parent directory", path.display()))?;
    let mut file = NamedTempFile::new_in(dir)?;

    image.write_with_encoder(JpegEncoder::new_with_quality(&mut file, 90))?;
    file.persist(path)?;

    Ok(())
}

fn image_data_hint(image: DynamicImage) -> Result<Hint> {
    Ok(Hint::ImageData(Image::try_from(image.into_rgba8())?))
}

/// The notification spec expects `image-path` to be a `file://` URI or an
/// icon name, not a bare path.
fn image_path_hint(path: &Path) -> Result<Hint> {
    let uri = Url::from_file_path(path)
        .map_err(|()| anyhow::anyhow!("{} is not an absolute path", path.display()))?;

    Ok(Hint::ImagePath(uri.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_path_hint_is_a_percent_encoded_file_uri() {
        let hint = image_path_hint(Path::new("/cache/mpd herald/cover#1.jpg")).unwrap();

        assert_eq!(
            hint,
            Hint::ImagePath("file:///cache/mpd%20herald/cover%231.jpg".into())
        );
    }

    #[test]
    fn failed_cache_write_leaves_no_file_behind() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cover.jpg");
        // JPEG can't encode images wider than 65535 pixels.
        let image = DynamicImage::new_rgb8(65_536, 1);

        assert!(write_cached_image(&image, &path).is_err());
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn image_data_hint_accepts_images_with_alpha() {
        let hint = image_data_hint(DynamicImage::new_rgba8(2, 2)).unwrap();

        assert!(matches!(hint, Hint::ImageData(_)));
    }
}
