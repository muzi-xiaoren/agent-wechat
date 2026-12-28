//! Synthetic WeChat ClawBot (`@weclaw`) chat in the simulator, seeded only on
//! request via [`Control::SeedClawbot`] so default worlds stay unchanged.
use super::*;

/// The synthetic ClawBot chat identity.
pub(crate) const CLAWBOT_PEER: &str = "sim_clawbot@weclaw";
pub(in crate::engine) const CLAWBOT_NICKNAME: &str = "ClawBot Helper";
const CLAWBOT_SELECTOR: u64 = 24;
const OPLOG_PIN: u64 = 4;
const OPLOG_MUTE: u64 = 5;
const CONTACT_ENTRY: u64 = 1;
const QUESTION_TEXT: &str = "Can you summarize the weekend trail checklist?";
const ANSWER_XML: &str = concat!(
    r#"<msg><appmsg appid="" sdkver="0"><title>"#,
    "Here is a short checklist: water, shell jacket, headlamp, and the ferry timetable for the return trip.",
    r#"</title><type>1</type></appmsg></msg>"#,
);

/// Whether `username` is the synthetic ClawBot peer.
pub(in crate::engine) fn is_known(username: &str) -> bool {
    username == CLAWBOT_PEER
}

/// Build the simulator's `ModContact` for the synthetic ClawBot peer, carrying
/// its display name, avatar URL, and current pin/mute bits.
pub(in crate::engine) fn contact(
    db: &Connection,
    account: &str,
    username: &str,
) -> Result<Vec<u8>> {
    ensure!(is_known(username), "unknown_synthetic_clawbot");
    let pinned: bool = db
        .query_row(
            "SELECT pinned FROM thread_pins WHERE account=?1 AND username=?2",
            params![account, username],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(false);
    let muted: bool = db
        .query_row(
            "SELECT muted FROM contact_notifications WHERE account=?1 AND username=?2",
            params![account, username],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(false);
    let flag: u64 = if muted { 0x200 } else { 0 } | if pinned { 0x800 } else { 0 };
    let (initials, quan_pin) = super::groups::pinyin_fields(CLAWBOT_NICKNAME);
    p::message(&[
        p::bytes(1, &p::bytes(1, username.as_bytes())),
        p::bytes(2, &p::bytes(1, CLAWBOT_NICKNAME.as_bytes())),
        p::bytes(3, &p::bytes(1, initials.as_bytes())),
        p::bytes(4, &p::bytes(1, quan_pin.as_bytes())),
        p::uint(5, 0),
        p::bytes(6, &p::buffer(b"")),
        p::uint(7, u64::from(u32::MAX)),
        p::uint(8, flag),
        p::uint(9, 0),
        p::bytes(10, &p::bytes(1, b"")),
        p::bytes(11, &p::bytes(1, b"")),
        p::bytes(12, &p::bytes(1, b"")),
        p::uint(13, 0),
        p::uint(14, 0),
        p::bytes(
            40,
            format!("agentwechat-simulator://avatar/{username}").as_bytes(),
        ),
        p::uint(82, u64::MAX),
        p::uint(83, 0),
    ])
}

/// Seed the synthetic ClawBot contact record and a short exchange (outgoing
/// plain text and an incoming type-49/subtype-1 text reply).
pub(super) fn seed_clawbot(db: &mut Connection, account: &str) -> Result<Value> {
    super::super::seed(db, account)?;
    let tx = db.transaction()?;
    let now = super::super::clock(&tx)?;
    let payload = contact(&tx, account, CLAWBOT_PEER)?;
    super::super::append(&tx, account, &SyncCommand { id: 2, payload })?;
    let self_user = super::super::own(account);
    let (question_sid, question_cmd) = super::super::store_message(
        &tx,
        account,
        1,
        &self_user,
        CLAWBOT_PEER,
        (QUESTION_TEXT.as_bytes(), ""),
        now.saturating_add(10),
    )?;
    super::super::append(&tx, account, &question_cmd)?;
    let (answer_sid, answer_cmd) = super::super::store_message(
        &tx,
        account,
        49,
        CLAWBOT_PEER,
        &self_user,
        (ANSWER_XML.as_bytes(), ""),
        now.saturating_add(25),
    )?;
    super::super::append(&tx, account, &answer_cmd)?;
    super::super::notify(&tx, account, 1)?;
    tx.commit()?;
    Ok(json!({
        "ok": true,
        "clawbot": CLAWBOT_PEER,
        "messages": [question_sid, answer_sid],
    }))
}

/// Handle `bypgetcontact` (CGI 15915) for the synthetic ClawBot peer.
pub(super) fn contacts(db: &Connection, account: &str, fields: &[p::Field]) -> Result<Vec<u8>> {
    ensure!(
        p::scalar(fields, 2)? == CLAWBOT_SELECTOR,
        "invalid_simulator_clawbot_request"
    );
    let mut ids = Vec::new();
    for field in fields.iter().filter(|field| field.number == 3) {
        let p::Value::Bytes(raw) = &field.value else {
            bail!("invalid_simulator_clawbot_request");
        };
        let item = p::decode(raw)?;
        ids.push(std::str::from_utf8(p::data(&item, 1)?)?.to_owned());
    }
    ensure!(
        !ids.is_empty() && ids.len() <= wechat_protocol::clawbot::CONTACT_LIMIT,
        "invalid_simulator_clawbot_request"
    );
    let mut reply = vec![p::bytes(1, &p::int32(1, 0))];
    for id in ids {
        if is_known(&id) {
            let record = contact(db, account, &id)?;
            reply.push(p::bytes(
                2,
                &p::message(&[p::uint(1, CONTACT_ENTRY), p::bytes(2, &record)])?,
            ));
        }
    }
    p::message(&reply)
}

/// Handle `bypoplog` (CGI 12607) pin/mute changes for the synthetic ClawBot peer.
pub(super) fn oplog(tx: &Connection, account: &str, fields: &[p::Field]) -> Result<Vec<u8>> {
    ensure!(
        p::scalar(fields, 2)? == CLAWBOT_SELECTOR,
        "invalid_simulator_clawbot_request"
    );
    let command = p::scalar(fields, 3)?;
    let change = p::decode(p::data(fields, 4)?)?;
    let chat = std::str::from_utf8(p::data(&change, 1)?)?;
    ensure!(is_known(chat), "unknown_synthetic_clawbot");
    let on = match p::scalar(&change, 2)? {
        0 => false,
        1 => true,
        _ => bail!("invalid_simulator_clawbot_setting"),
    };
    match command {
        OPLOG_PIN => {
            tx.execute(
                "INSERT INTO thread_pins(account, username, pinned) VALUES(?1,?2,?3) \
                 ON CONFLICT(account,username) DO UPDATE SET pinned=excluded.pinned",
                params![account, chat, on],
            )?;
        }
        OPLOG_MUTE => {
            tx.execute(
                "INSERT INTO contact_notifications(account, username, muted) VALUES(?1,?2,?3) \
                 ON CONFLICT(account,username) DO UPDATE SET muted=excluded.muted",
                params![account, chat, on],
            )?;
        }
        _ => bail!("unsupported_simulator_clawbot_oplog"),
    }
    p::message(&[p::bytes(1, &p::int32(1, 0))])
}

#[cfg(test)]
mod tests {
    use super::*;
    use wechat_protocol::clawbot::{
        contacts_request, decode_contacts_response, setting_request, ClawBotChatSetting,
    };

    fn test_state(session: &Session) -> AccountState {
        super::super::super::authorization(
            &session.account,
            session.generation,
            DeviceProfile {
                device_id: vec![b'A'; 16],
                device_type: "UnifiedPCLinux x86_64".into(),
                client_version: -227271398,
            },
        )
        .unwrap()
    }

    fn flag_of(raw: &[u8]) -> u64 {
        p::scalar(&p::decode(raw).unwrap(), 8).unwrap()
    }

    #[test]
    fn seeds_synthetic_clawbot_chat_and_persists_pin_and_mute_across_lookups() {
        let dir = wechat_platform::private_tempdir("simulator-clawbot-").unwrap();
        let engine = super::super::super::Engine::open(&dir.path().join("sim.sqlite")).unwrap();
        let session = super::super::super::tests::login(&engine, "acc");
        let seeded = engine
            .control(Control::SeedClawbot {
                account: "acc".into(),
            })
            .unwrap();
        assert_eq!(seeded["ok"], true);
        assert_eq!(seeded["clawbot"], CLAWBOT_PEER);
        assert_eq!(seeded["messages"].as_array().unwrap().len(), 2);

        let state = test_state(&session);
        assert_eq!(super::super::groups::label(CLAWBOT_PEER), CLAWBOT_NICKNAME);

        let read_byp = || {
            let request = contacts_request(&state, &[CLAWBOT_PEER.into()]).unwrap();
            let raw: Vec<u8> = serde_json::from_value(
                engine
                    .request(Request::ContactMutation {
                        session: session.clone(),
                        request,
                    })
                    .unwrap(),
            )
            .unwrap();
            let mut records = decode_contacts_response(&raw).unwrap();
            assert_eq!(records.len(), 1);
            records.pop().unwrap()
        };

        let read_ordinary = || {
            let ids = vec![CLAWBOT_PEER.to_owned()];
            let raw: Vec<u8> = serde_json::from_value(
                engine
                    .request(Request::Contacts {
                        session: session.clone(),
                        ids: ids.clone(),
                    })
                    .unwrap(),
            )
            .unwrap();
            wechat_protocol::wire::decode_contacts(&raw, &ids)
                .unwrap()
                .contacts
                .remove(0)
        };

        let initial = read_byp();
        assert_eq!(initial.username, CLAWBOT_PEER);
        assert_eq!(initial.nickname.as_deref(), Some(CLAWBOT_NICKNAME));
        assert_eq!(
            initial.small_avatar_url.as_deref(),
            Some("agentwechat-simulator://avatar/sim_clawbot@weclaw")
        );
        assert_eq!(flag_of(&initial.raw), 0);

        let initial_ordinary = read_ordinary();
        assert_eq!(initial_ordinary.nickname.as_deref(), Some(CLAWBOT_NICKNAME));
        assert_eq!(flag_of(&initial_ordinary.raw), 0);

        let apply_setting = |setting, on| {
            let request = setting_request(&state, CLAWBOT_PEER, setting, on).unwrap();
            let raw: Vec<u8> = serde_json::from_value(
                engine
                    .request(Request::ContactMutation {
                        session: session.clone(),
                        request,
                    })
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(p::base_code(&p::decode(&raw).unwrap()).unwrap(), 0);
        };

        apply_setting(ClawBotChatSetting::Pin, true);
        apply_setting(ClawBotChatSetting::Mute, true);
        assert_eq!(flag_of(&read_byp().raw), 0x800 | 0x200);
        assert_eq!(flag_of(&read_ordinary().raw), 0x800 | 0x200);

        apply_setting(ClawBotChatSetting::Pin, false);
        assert_eq!(flag_of(&read_byp().raw), 0x200);
        assert_eq!(flag_of(&read_ordinary().raw), 0x200);

        apply_setting(ClawBotChatSetting::Mute, false);
        assert_eq!(flag_of(&read_byp().raw), 0);
        assert_eq!(flag_of(&read_ordinary().raw), 0);
    }
}
