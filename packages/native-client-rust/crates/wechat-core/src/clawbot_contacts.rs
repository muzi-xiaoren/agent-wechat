//! The contact records of WeChat ClawBot chats, which hold their name, pin
//! and mute. They are read again when the push session starts, when a notice
//! says one changed, once a chat without a record gets a message, and on
//! explicit contact or avatar refreshes.
use super::contact_hydration::ContactHydration;
use super::*;
use wechat_protocol::{clawbot, ContactLookup, MetadataReply};

impl Core {
    /// Look up one or more ClawBot chats via `bypgetcontact` (CGI 15915),
    /// retaining the raw wire reply before decoding and retrying once after a
    /// session renewal on auth rejection.
    pub(super) fn metadata_clawbot_contact_reply(
        &self,
        account: &str,
        ids: &[String],
    ) -> Result<MetadataReply<ContactLookup>> {
        let mut state = self.account_state(account)?;
        let capture = |state: &mut AccountState| -> Result<MetadataReply<ContactLookup>> {
            let request = clawbot::contacts_request(state, ids)?;
            let raw = self
                .account_upstream(account)?
                .contact_rpc_raw(state, &request)?;
            self.retain_contact_wire(account, ids, &raw)?;
            let contacts = clawbot::decode_contacts_response(&raw)?;
            self.save_state(account, state)?;
            Ok(MetadataReply {
                value: ContactLookup {
                    contacts,
                    results: Vec::new(),
                },
                raw,
            })
        };
        match capture(&mut state) {
            Ok(reply) => Ok(reply),
            Err(error) if auth_rejected(&error) => {
                state = self
                    .account_upstream(account)?
                    .renew_session(&state, &self.computer_name())?;
                capture(&mut state)
            }
            Err(error) => Err(error),
        }
    }

    /// Refresh one or more ClawBot chats through `bypgetcontact` instead of
    /// ordinary `getcontact`, preserving saved profile rows when the reply
    /// returns no records. An accepted reply (`BaseResponse 0`) settles every
    /// requested chat even when no record is returned; a transport, session or
    /// service failure returns `Err` and settles nothing.
    pub(super) fn metadata_clawbot_contact_lookup(
        &self,
        account: &str,
        ids: &[String],
    ) -> Result<ContactHydration> {
        let mut out = ContactHydration {
            applied: 0,
            failed: 0,
            unresolved: 0,
            settled: Vec::new(),
            rejections: Vec::new(),
            unreadable: Vec::new(),
        };
        for chunk in ids.chunks(clawbot::CONTACT_LIMIT) {
            let reply = self.metadata_clawbot_contact_reply(account, chunk)?;
            let mut hydration = ContactHydration {
                applied: 0,
                failed: 0,
                unresolved: 0,
                settled: Vec::new(),
                rejections: Vec::new(),
                unreadable: Vec::new(),
            };
            for id in chunk {
                if !hydration.settled.contains(id) {
                    hydration.settled.push(id.clone());
                }
                if !reply
                    .value
                    .contacts
                    .iter()
                    .any(|record| record.username == *id)
                {
                    hydration.failed += 1;
                }
            }
            if !reply.value.contacts.is_empty() {
                let applied = self.apply_contact_reply(account, chunk.to_vec(), reply)?;
                hydration.applied = applied.count;
                hydration.take_unreadable(applied.unreadable);
            }
            out.applied += hydration.applied;
            out.failed += hydration.failed;
            out.unresolved += hydration.unresolved;
            out.settled.extend(hydration.settled);
            out.rejections.extend(hydration.rejections);
            out.unreadable.extend(hydration.unreadable);
        }
        Ok(out)
    }

    /// Resolve a ClawBot chat's advertised avatar URL via `bypgetcontact`,
    /// saving the refreshed contact record only when an avatar URL is present.
    pub(super) fn metadata_clawbot_avatar_source(
        &self,
        account: &str,
        contact_id: &str,
    ) -> Result<String> {
        let requested = vec![contact_id.to_owned()];
        let reply = self.metadata_clawbot_contact_reply(account, &requested)?;
        let source = reply
            .value
            .contacts
            .iter()
            .find(|record| record.username == contact_id)
            .and_then(|record| record.small_avatar_url.clone())
            .filter(|url| !url.is_empty())
            .context(codes::AVATAR_NOT_ADVERTISED)?;
        self.apply_contact_reply(account, requested, reply)?;
        Ok(source)
    }

    /// Read the records of the saved ClawBot chats and save them as contacts:
    /// all of them, or with `missing` only those that have none.
    pub(super) async fn refresh_clawbot_contacts(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        missing: bool,
    ) -> Result<()> {
        if self.upstream.kind() == crate::upstream::UpstreamKind::Simulator {
            return Ok(());
        }
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let account = account.to_owned();
        let fence = fence.clone();
        blocking(move || {
            let chats = core.clawbot_chats(&account, missing)?;
            if chats.is_empty() {
                return Ok(());
            }
            let mut permit = crate::account_network::AccountNetworkPermit {
                guard: Some(guard),
                runtime: tokio::runtime::Handle::current(),
            };
            let mut state = core.push_state(&account, &fence)?;
            let expected = core
                .store
                .runtime(&account, "account-state")?
                .context(codes::AUTH_REQUIRED)?;
            let request = clawbot::contacts_request(&state, &chats)?;
            let upstream = core.account_upstream(&account)?;
            let raw = permit.transfer(&core, &account, || {
                upstream.contact_rpc_raw(&mut state, &request)
            })?;
            core.save_push_state(&account, &state, &expected, &fence)?;
            let contacts = clawbot::decode_contacts_response(&raw)?;
            let lookup = ContactLookup {
                contacts,
                results: Vec::new(),
            };
            core.save_live_contacts(&account, chats, raw, lookup)
        })
        .await
    }

    /// The saved ClawBot chats, newest first, as many as one request takes.
    /// Saving a message leaves a contact without flags, so a chat is `missing`
    /// its record while its mute is unknown.
    pub(super) fn clawbot_chats(&self, account: &str, missing: bool) -> Result<Vec<String>> {
        let reader = self.profile_reader_owned(account)?;
        let query = wechat_profile::ListQuery {
            search: Some("@weclaw".into()),
            limit: Some(clawbot::CONTACT_LIMIT),
            ..Default::default()
        };
        let mut chats: Vec<String> = reader
            .threads(&query)?
            .items
            .into_iter()
            .map(|chat| chat.username)
            .filter(|id| clawbot::is_clawbot_chat(id))
            .collect();
        if missing {
            let muted = reader.thread_muted(&chats)?;
            chats.retain(|id| muted.get(id).copied().flatten().is_none());
        }
        Ok(chats)
    }
}
