//! Short-lived proof of the bytes returned to the operator. Never put the
//! advertised URL or the backup in the database or a diagnostic.
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

const TTL: Duration = Duration::from_secs(600);
static LAST: Mutex<Option<Arc<Backup>>> = Mutex::new(None);

pub(super) struct Current {
    pub bytes: Vec<u8>,
    pub source: [u8; 32],
}

struct Backup {
    source: [u8; 32],
    hash: String,
    expires: Instant,
    jpeg: Zeroizing<Vec<u8>>,
}

impl Backup {
    fn matches(&self, current: &Current, hash: &str) -> bool {
        self.hash == hash
            && self.source == current.source
            && Instant::now() < self.expires
            && close_jpegs(&self.jpeg, &current.bytes)
    }
}

pub(super) fn remember(account: &str, current: &Current) {
    if std::env::var("WX_AVATAR_LAB_ACCOUNT").as_deref() != Ok(account)
        || !current.bytes.starts_with(&[0xff, 0xd8])
    {
        return;
    }
    let proof = Arc::new(Backup {
        source: current.source,
        hash: format!("{:x}", Sha256::digest(&current.bytes)),
        expires: Instant::now() + TTL,
        jpeg: Zeroizing::new(current.bytes.clone()),
    });
    let weak = Arc::downgrade(&proof);
    if let Ok(mut slot) = LAST.lock() {
        *slot = Some(proof);
    }
    tokio::spawn(async move {
        tokio::time::sleep(TTL).await;
        if let Ok(mut slot) = LAST.lock() {
            if slot
                .as_ref()
                .is_some_and(|p| weak.ptr_eq(&Arc::downgrade(p)))
            {
                *slot = None;
            }
        }
    });
}

pub(super) async fn verify(current: Current, hash: &str) -> bool {
    if format!("{:x}", Sha256::digest(&current.bytes)) == hash {
        return true;
    }
    let Some(proof) = LAST.lock().ok().and_then(|s| s.clone()) else {
        return false;
    };
    let hash = hash.to_owned();
    tokio::task::spawn_blocking(move || proof.matches(&current, &hash))
        .await
        .unwrap_or(false)
}

// A small encoding difference is acceptable only for the same advertised
// resource. Compare every RGB channel, keeping both local and global bounds.
fn close_jpegs(before: &[u8], after: &[u8]) -> bool {
    fn decode(bytes: &[u8]) -> Option<image::RgbImage> {
        let reader =
            image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Jpeg);
        let (w, h) = reader.into_dimensions().ok()?;
        if !(1..=2048).contains(&w) || !(1..=2048).contains(&h) {
            return None;
        }
        image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg)
            .ok()
            .map(|i| i.into_rgb8())
    }
    let Some(a) = decode(before) else {
        return false;
    };
    let Some(b) = decode(after) else { return false };
    a.dimensions() == b.dimensions() && close_rgb(a.as_raw(), b.as_raw())
}

fn close_rgb(a: &[u8], b: &[u8]) -> bool {
    if a.is_empty() || a.len() != b.len() {
        return false;
    }
    let mut total = 0u64;
    let mut outliers = 0usize;
    for (left, right) in a.iter().zip(b) {
        let delta = left.abs_diff(*right);
        if delta > 24 {
            return false;
        }
        outliers += usize::from(delta > 16);
        total += u64::from(delta);
    }
    // Allow isolated JPEG outliers on at most 0.05% of the channel samples.
    outliers <= a.len() / 2000 && total * 4 <= a.len() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    fn jpeg(edge: u32, brightness: u8) -> Vec<u8> {
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut bytes)
            .encode_image(&image::RgbImage::from_pixel(
                edge,
                edge,
                image::Rgb([brightness; 3]),
            ))
            .unwrap();
        bytes
    }

    #[test]
    fn avatar_backup_allows_metadata_drift_only_with_matching_proof() {
        let original = jpeg(32, 80);
        let mut next = original.clone();
        // Hand-written JPEG comment segment, same decoded pixels.
        next.splice(2..2, [0xff, 0xfe, 0, 4, 65, 66]);
        let mut current = Current {
            source: [1; 32],
            bytes: next,
        };
        let hash = format!("{:x}", Sha256::digest(&original));
        let mut backup = Backup {
            source: current.source,
            hash: hash.clone(),
            expires: Instant::now() + TTL,
            jpeg: Zeroizing::new(original),
        };
        assert_ne!(format!("{:x}", Sha256::digest(&current.bytes)), hash);
        assert!(backup.matches(&current, &hash));
        assert!(!backup.matches(&current, "wrong"));
        current.source = [2; 32];
        assert!(!backup.matches(&current, &hash));
        current.source = [1; 32];
        backup.expires = Instant::now();
        assert!(!backup.matches(&current, &hash));
    }

    #[test]
    fn avatar_backup_tolerates_only_sparse_channel_outliers() {
        let before = vec![0; 256 * 256 * 3];
        let mut after = before.clone();
        let limit = before.len() / 2000;
        after[0] = 17;
        assert!(close_rgb(&before, &after));
        after[..limit].fill(24);
        assert!(close_rgb(&before, &after));
        after[limit] = 17;
        assert!(!close_rgb(&before, &after));
        after.fill(0);
        after[0] = 25;
        assert!(!close_rgb(&before, &after));
        after.fill(1);
        assert!(!close_rgb(&before, &after));
    }

    #[test]
    fn avatar_backup_rejects_replacements_and_large_local_changes() {
        let original = jpeg(32, 80);
        for other in [jpeg(31, 80), jpeg(32, 81), jpeg(32, 220), vec![0; 10]] {
            assert!(!close_jpegs(&original, &other));
        }
        let mut changed = [0; 120];
        changed[0] = 16;
        assert!(close_rgb(&[0; 120], &changed));
        changed[0] = 17;
        assert!(!close_rgb(&[0; 120], &changed));
        assert!(!close_rgb(&[1; 120], &[0; 120]));
    }
}
