//! Live self-avatar reads and a single opt-in update. No contact cache writes.
use super::*;
#[path = "avatar_backup.rs"]
mod avatar_backup;
use std::sync::atomic::{AtomicBool, Ordering};
use wechat_protocol::NativeClient;

static SUBMITTED: AtomicBool = AtomicBool::new(false);

fn secure_url(source: &str) -> Result<String> {
    let mut url = wechat_protocol::media::validate_avatar_url(source)?;
    if url.scheme() == "http" {
        url.set_scheme("https")
            .map_err(|_| anyhow::anyhow!(codes::AVATAR_NOT_ADVERTISED))?;
    }
    Ok(url.into())
}

async fn original(
    core: &Core,
    client: &NativeClient,
    account: &str,
    epoch: &Option<Vec<u8>>,
) -> Result<avatar_backup::Current> {
    let lease = client.account_lease()?;
    let own = client.account_identity()?.own_username;
    let lookup = client
        .lookup_contacts_receipt(std::slice::from_ref(&own))
        .await?
        .value;
    let [contact] = lookup.contacts.as_slice() else {
        bail!(codes::AVATAR_NOT_ADVERTISED);
    };
    ensure!(
        contact.username == own && lookup.results.iter().all(|v| *v == 0),
        codes::AVATAR_NOT_ADVERTISED
    );
    let source = contact
        .large_avatar_url
        .as_deref()
        .context(codes::AVATAR_NOT_ADVERTISED)?;
    let source = secure_url(source)?;
    let http = crate::upstream::public_media_http(&*core.upstream)?;
    let image = wechat_protocol::media::download_advertised_avatar_async(&source, &*http).await?;
    ensure!(lease.current(), codes::SESSION_SUPERSEDED);
    let resource = serde_json::to_vec(&(account, epoch, own, source))?;
    Ok(avatar_backup::Current {
        bytes: image,
        source: Sha256::digest(&resource).into(),
    })
}

fn claim(used: &AtomicBool, verified: bool, matches_current: bool) -> Result<()> {
    ensure!(verified, codes::AVATAR_BACKUP_CHANGED);
    ensure!(!matches_current, codes::AVATAR_ALREADY_CURRENT);
    ensure!(!used.swap(true, Ordering::AcqRel), codes::AVATAR_TRIAL_USED);
    Ok(())
}

impl Core {
    /// Validate a candidate before making any contact request.
    pub fn valid_trial_avatar(bytes: &[u8]) -> bool {
        bytes.len() <= 30_000
            && wechat_media::inspect_image(bytes).is_ok_and(|info| {
                info.content_type == "image/jpeg" && info.width == info.height && info.width <= 1024
            })
    }

    /// Retrieve the large profile picture advertised for this connected account.
    pub async fn own_avatar(&self, account: &str) -> Result<Vec<u8>> {
        let (_, epoch) = self.authorized_contact_admission(account)?;
        let client = self.native_account(account, NativeOptions::default())?;
        let current = original(self, &client, account, &epoch).await?;
        ensure!(
            self.authorized_contact_admission(account)?.1 == epoch,
            codes::SESSION_SUPERSEDED
        );
        avatar_backup::remember(account, &current);
        Ok(current.bytes)
    }

    /// Attempt at most one avatar write per daemon process, bound to an expected backup.
    pub async fn try_own_avatar(
        self: &Arc<Self>,
        account: &str,
        image: Vec<u8>,
        backup: &str,
    ) -> Result<()> {
        let (_, epoch) = self.authorized_contact_admission(account)?;
        let client = self.native_account(account, NativeOptions::default())?;
        let lease = client.account_lease()?;
        ensure!(!SUBMITTED.load(Ordering::Acquire), codes::AVATAR_TRIAL_USED);
        let current = original(self, &client, account, &epoch).await?;
        let core = self.clone();
        let account = account.to_owned();
        let matches_current = current.bytes == image;
        let verified = avatar_backup::verify(current, backup).await;
        ensure!(verified, codes::AVATAR_BACKUP_CHANGED);
        client
            .upload_own_avatar_guarded(image, move || {
                ensure!(
                    lease.current() && core.authorized_contact_admission(&account)?.1 == epoch,
                    codes::SESSION_SUPERSEDED
                );
                claim(&SUBMITTED, verified, matches_current)
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn own_avatar_only_fetches_secure_advertised_sources() {
        assert_eq!(
            secure_url("http://wx.qlogo.cn/example/0").unwrap(),
            "https://wx.qlogo.cn/example/0"
        );
        assert!(secure_url("https://example.org/not-allowed").is_err());
    }

    #[test]
    fn own_avatar_claim_needs_matching_backup_and_never_replays() {
        let used = AtomicBool::new(false);
        assert!(claim(&used, false, false).is_err());
        assert!(claim(&used, true, true).is_err());
        claim(&used, true, false).unwrap();
        assert!(claim(&used, true, false).is_err());
    }
}
