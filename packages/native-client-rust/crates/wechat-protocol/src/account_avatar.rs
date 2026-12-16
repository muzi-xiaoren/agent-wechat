//! Experimental single-request profile picture updates.
use super::*;
use crate::{protobuf as p, Service, ServiceRejected};

const LIMIT: usize = 30_000;

fn encode(base: &[u8], image: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        !image.is_empty() && image.len() <= LIMIT,
        "avatar size outside trial limits"
    );
    let info = wechat_media::inspect_image(image)?;
    ensure!(
        info.content_type == "image/jpeg" && info.width == info.height && info.width <= 1024,
        "expected square JPEG up to 1024 pixels"
    );
    let hash = hex::encode(crate::crypto::md5(image));
    p::message(&[
        p::bytes(1, base),
        p::uint(2, image.len() as u64),
        p::uint(3, 0),
        p::uint(4, 1),
        p::bytes(5, &p::buffer(image)),
        p::bytes(6, hash.as_bytes()),
    ])
}

fn accepted(reply: &[u8], length: u64) -> Result<()> {
    let fields = p::decode(reply)?;
    let base = p::decode(p::data(&fields, 1)?)?;
    ServiceRejected::check_wide(Service::Avatar, p::scalar(&base, 1)? as i64)?;
    ensure!(
        p::scalar(&fields, 2)? == length && p::scalar(&fields, 3)? == length,
        "avatar completion not confirmed"
    );
    Ok(())
}

impl NativeClient {
    /// Submit a single square JPEG (at most 30,000 bytes) for this account. Experimental.
    /// An error can follow submission. Check the current picture before any further attempt.
    pub async fn upload_own_avatar_guarded<F>(&self, image: Vec<u8>, before_submit: F) -> Result<()>
    where
        F: FnOnce() -> Result<()> + crate::transport::MaybeSend + 'static,
    {
        let length = image.len() as u64;
        self.account_single_rpc_guarded(
            move |state| {
                let base = crate::wire::base_request(&state.device, state.uin, 0)?;
                Ok((
                    157,
                    Cow::Borrowed("/cgi-bin/micromsg-bin/uploadhdheadimg"),
                    encode(&base, &image)?,
                ))
            },
            move |_, reply| accepted(&reply, length),
            before_submit,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg(w: u32, h: u32) -> Vec<u8> {
        let mut data = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut data)
            .encode_image(&image::RgbImage::new(w, h))
            .unwrap();
        data
    }

    #[test]
    fn avatar_envelope_is_self_only() {
        let bytes = jpeg(32, 32);
        let fields = p::decode(&encode(b"base", &bytes).unwrap()).unwrap();
        assert_eq!(fields.len(), 6);
        assert_eq!(p::data(&fields, 1).unwrap(), b"base");
        assert_eq!(p::scalar(&fields, 2).unwrap(), bytes.len() as u64);
        assert_eq!(p::scalar(&fields, 3).unwrap(), 0);
        assert_eq!(p::scalar(&fields, 4).unwrap(), 1);
        assert_eq!(p::unbuffer(p::data(&fields, 5).unwrap()).unwrap(), bytes);
        assert_eq!(
            p::data(&fields, 6).unwrap(),
            hex::encode(crate::crypto::md5(&bytes)).as_bytes()
        );
        for bad in [vec![], vec![0; LIMIT + 1], jpeg(32, 31), b"fake".to_vec()] {
            assert!(encode(&[], &bad).is_err());
        }
    }

    #[test]
    fn avatar_requires_complete_ack() {
        // Hand-written synthetic BaseResponse and offsets, no live captures.
        let ok = [10, 2, 8, 0, 16, 100, 24, 100];
        accepted(&ok, 100).unwrap();
        for bad in [
            &ok[..6],
            &[10, 6, 8, 128, 128, 128, 128, 16, 16, 100, 24, 100],
            &[10, 2, 8, 1, 16, 100, 24, 100],
            &[10, 2, 8, 0, 16, 100, 24, 50],
            &[10, 2, 8, 0, 16, 99, 24, 100],
            &[10, 2, 8, 0, 16, 100, 24, 100, 24, 100],
        ] {
            assert!(accepted(bad, 100).is_err());
        }
    }
}
