//! ClawBot messages through the daemon: storing and events, the stream's own
//! position, a page read twice, a refused page, the read notice, and which
//! sends and forwards the ClawBot service takes. Values are made up.
use super::*;
use std::collections::VecDeque;
use std::sync::Mutex as StdMutex;
use wechat_protocol::protobuf as p;

const BOT: &str = "bot@weclaw";
const OWN: &str = "synthetic_self";
/// The server ID the fake upstream gives a sent text.
const SENT_ID: u64 = 900;

/// The flag with which the fake upstream refuses contact requests.
const REFUSED: u32 = u32::MAX;

/// Answers ClawBot pages in order, keeping the positions it was sent, and
/// accepts texts and read notices. Every other request fails, as `Upstream` does by default.
struct Bot {
    pages: StdMutex<VecDeque<Result<ClawBotSyncPage>>>,
    sent: StdMutex<Vec<Vec<u8>>>,
    texts: StdMutex<Vec<String>>,
    reads: StdMutex<Vec<(String, String, u32)>>,
    /// Contact requests and setting changes, by command number.
    contacts: StdMutex<Vec<u16>>,
    /// The flag of the chat's contact record.
    flag: std::sync::atomic::AtomicU32,
    /// Optional small avatar URL advertised in `bypgetcontact` replies.
    avatar_url: StdMutex<Option<String>>,
    /// Return an empty `bypgetcontact` entry list when true.
    empty_contacts: std::sync::atomic::AtomicBool,
    /// Fail `contact_rpc_raw` with a transport error when true.
    fail_contacts: std::sync::atomic::AtomicBool,
    /// Ordinary `(username, nickname)` records returned by CGI 182 `lookup_contacts_raw`.
    ordinary_contacts: StdMutex<Vec<(String, String)>>,
    /// Avatar URLs fetched through `download_avatar`.
    avatar_downloads: StdMutex<Vec<String>>,
}
const TEST_PNG_HEX: &str =
    "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d4944415478\
     9c63606060f80f00010401005fe5c34b0000000049454e44ae426082";

fn test_png() -> Vec<u8> {
    (0..TEST_PNG_HEX.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&TEST_PNG_HEX[i..i + 2], 16).unwrap())
        .collect()
}
impl crate::upstream::Upstream for Bot {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn clawbot_sync(&self, _: &mut AccountState, position: &[u8]) -> Result<ClawBotSyncPage> {
        self.sent.lock().unwrap().push(position.to_vec());
        self.pages
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected request")
    }
    fn contact_rpc_raw(
        &self,
        _: &mut AccountState,
        request: &wechat_protocol::ContactRpc,
    ) -> Result<Vec<u8>> {
        self.contacts.lock().unwrap().push(request.cgi);
        if self.fail_contacts.load(Ordering::Relaxed) {
            anyhow::bail!("simulated_transport_failure");
        }
        let flag = self.flag.load(Ordering::Relaxed);
        if flag == REFUSED {
            return Ok(p::bytes(1, &p::int32(1, -1)));
        }
        let ok = p::bytes(1, &p::uint(1, 0));
        if request.path != "/cgi-bin/micromsg-bin/bypgetcontact" {
            return Ok(ok);
        }
        if self.empty_contacts.load(Ordering::Relaxed) {
            return p::message(&[ok]);
        }
        let mut fields = vec![
            p::bytes(1, &p::bytes(1, BOT.as_bytes())),
            p::bytes(2, &p::bytes(1, b"Helper")),
            p::uint(7, u32::MAX.into()),
            p::uint(8, flag.into()),
        ];
        if let Some(url) = self.avatar_url.lock().unwrap().as_deref() {
            fields.push(p::bytes(40, url.as_bytes()));
        }
        let record = p::message(&fields)?;
        p::message(&[
            ok,
            p::bytes(2, &p::message(&[p::uint(1, 1), p::bytes(2, &record)])?),
        ])
    }
    fn lookup_contacts_raw(&self, _: &mut AccountState, ids: &[String]) -> Result<Vec<u8>> {
        assert!(
            ids.iter()
                .all(|id| !wechat_protocol::clawbot::is_clawbot_chat(id)),
            "ClawBot IDs must not reach ordinary CGI 182 getcontact: {ids:?}"
        );
        let known = self.ordinary_contacts.lock().unwrap();
        if known.is_empty() {
            anyhow::bail!("unexpected_ordinary_contact_lookup");
        }
        let mut fields = vec![p::bytes(1, &p::uint(1, 0)), p::uint(2, ids.len() as u64)];
        for id in ids {
            let nick = known
                .iter()
                .find(|(user, _)| user == id)
                .map(|(_, nick)| nick.as_str())
                .unwrap_or("Unknown");
            let record = p::message(&[
                p::bytes(1, &p::bytes(1, id.as_bytes())),
                p::bytes(2, &p::bytes(1, nick.as_bytes())),
                p::uint(7, u32::MAX.into()),
                p::uint(8, 1),
            ])?;
            fields.push(p::bytes(3, &record));
            fields.push(p::uint(4, 0));
        }
        p::message(&fields)
    }
    fn download_avatar(&self, _: &mut AccountState, source: &str) -> Result<Vec<u8>> {
        self.avatar_downloads
            .lock()
            .unwrap()
            .push(source.to_owned());
        Ok(test_png())
    }
    fn notify_read(
        &self,
        _: &mut AccountState,
        read: &wechat_protocol::SessionReadNotification,
    ) -> Result<wechat_protocol::SessionReadReply> {
        self.reads.lock().unwrap().push((
            read.peer_username.clone(),
            read.last_message_server_id.clone(),
            read.last_message_create_time,
        ));
        Ok(wechat_protocol::SessionReadReply {
            service_code: 0,
            accepted: true,
        })
    }
    fn send_text(
        &self,
        _: &mut AccountState,
        thread: &str,
        text: &str,
        _: u32,
        _: u32,
    ) -> Result<wechat_protocol::TextSendResult> {
        assert_eq!(thread, BOT);
        self.texts.lock().unwrap().push(text.to_owned());
        Ok(wechat_protocol::TextSendResult {
            accepted: true,
            outer_code: 0,
            item_code: None,
            server_message_id: Some(SENT_ID.to_string()),
            returned_destination_matches: true,
            returned_client_id_matches: true,
        })
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    store: Arc<Store>,
    core: Arc<Core>,
    bot: Arc<Bot>,
    fence: SessionFence,
}

fn fixture(own: &str, pages: Vec<Result<ClawBotSyncPage>>) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&dir.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let mut core = Core::new(store.clone(), None).unwrap();
    let mut state = super::super::tests::state();
    state.own_username = own.into();
    state.database_password = vec![42; 32];
    state.auto_auth_key =
        p::message(&[p::bytes(1, &p::buffer(b"a")), p::bytes(2, &p::buffer(b"b"))]).unwrap();
    state.key_info = vec![4; 180];
    core.test_managed_profile("one", &state).unwrap();
    let key = core
        .vault
        .seal("one", "received-cursor", &p::uint(1, 0))
        .unwrap();
    store.put_runtime("one", "received-cursor", &key).unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    let bot = Arc::new(Bot {
        pages: StdMutex::new(pages.into()),
        sent: StdMutex::default(),
        texts: StdMutex::default(),
        reads: StdMutex::default(),
        contacts: StdMutex::default(),
        flag: 1.into(),
        avatar_url: StdMutex::default(),
        empty_contacts: false.into(),
        fail_contacts: false.into(),
        ordinary_contacts: StdMutex::default(),
        avatar_downloads: StdMutex::default(),
    });
    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = bot.clone();
    let fence = SessionFence {
        authorization: authorization(&state).unwrap(),
        logout_epoch: None,
    };
    Fixture {
        _dir: dir,
        store,
        core,
        bot,
        fence,
    }
}

fn message(kind: u64, from: &str, to: &str, body: &str, sid: u64, time: u64) -> Vec<u8> {
    p::message(&[
        p::uint(1, sid),
        p::bytes(2, &p::bytes(1, from.as_bytes())),
        p::bytes(3, &p::bytes(1, to.as_bytes())),
        p::uint(4, kind),
        p::bytes(5, &p::bytes(1, body.as_bytes())),
        p::uint(6, 3),
        p::uint(7, 0),
        p::bytes(8, &p::buffer(b"")),
        p::uint(9, time),
        p::uint(12, sid),
        p::uint(13, sid),
    ])
    .unwrap()
}

fn page(position: u8, more: bool, messages: Vec<Vec<u8>>) -> Result<ClawBotSyncPage> {
    Ok(ClawBotSyncPage {
        position: vec![position],
        more,
        messages,
        skipped: Vec::new(),
    })
}

fn question() -> Vec<u8> {
    message(1, OWN, BOT, "hello", 11, 1_700_000_000)
}

fn answer() -> Vec<u8> {
    let body = "<msg><appmsg appid=\"\" sdkver=\"0\"><title>Hi, I got it</title>\
        <type>1</type></appmsg></msg>";
    message(49, BOT, OWN, body, 12, 1_700_000_005)
}

fn texts(core: &Core) -> Vec<Value> {
    core.messages("one", BOT, None, None).unwrap()["items"]
        .as_array()
        .unwrap()
        .clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_are_stored_once_and_the_position_moves_on() {
    let typing = message(
        10002,
        BOT,
        OWN,
        "<sysmsg type=\"onlinestatus\"/>",
        13,
        1_700_000_004,
    );
    let f = fixture(
        OWN,
        vec![
            page(1, true, vec![question(), typing]),
            page(2, false, vec![answer()]),
            // A page read again after an interruption.
            page(2, false, vec![question(), answer()]),
        ],
    );
    let before = f.core.cursor("one").unwrap();
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    assert_eq!(texts(&f.core).len(), 2);
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    assert_eq!(texts(&f.core).len(), 2);
    assert_eq!(*f.bot.sent.lock().unwrap(), [vec![], vec![1], vec![2]]);
    assert_eq!(f.core.cursor("one").unwrap(), before);
    assert_eq!(f.store.pending_sync_count("one").unwrap(), 0);
}

/// Where the committed messages came from, oldest first.
fn origins(store: &Store) -> Vec<Value> {
    let events = store.events("one", 0, 100).unwrap().into_iter();
    events
        .filter(|event| event.kind == "message.committed")
        .map(|event| event.data["origin"].clone())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_are_live_only_once_the_stream_was_read_to_its_end() {
    let later = message(1, BOT, OWN, "later", 13, 1_700_000_009);
    let f = fixture(
        OWN,
        vec![
            page(1, true, vec![question()]),
            page(2, false, vec![answer()]),
            page(3, false, vec![later]),
        ],
    );
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    assert_eq!(origins(&f.store), ["catchup", "catchup"]);
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    assert_eq!(origins(&f.store), ["catchup", "catchup", "live"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_reads_what_it_missed_as_catch_up() {
    let f = fixture(OWN, vec![page(1, false, vec![question()])]);
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    assert!(f.store.runtime("one", CAUGHT_UP).unwrap().is_some());
    // Without a wish to connect, the workers ask WeChat for nothing.
    f.store.clear_runtime("one", "desired").unwrap();
    f.core.start_workers().unwrap();
    assert!(f.store.runtime("one", CAUGHT_UP).unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_item_that_is_no_message_is_kept_and_holds_nothing_up() {
    let mut first = page(1, false, vec![question()]).unwrap();
    first.skipped = vec![p::uint(2, 2), vec![0xff]];
    let f = fixture(OWN, vec![Ok(first), page(2, false, vec![answer()])]);
    for _ in 0..2 {
        f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    }
    assert_eq!(texts(&f.core).len(), 2);
    assert_eq!(f.store.pending_sync_count("one").unwrap(), 0);
    for kept in ["sync-control:", "skipped-control:"] {
        let records = f.store.runtime_prefix("one", kept, 10).unwrap();
        assert_eq!(records.len(), 2, "{kept}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_reply_is_kept_whole() {
    let text = "字".repeat(20_000);
    let body = format!("<msg><appmsg><title>{text}</title><type>1</type></appmsg></msg>");
    let reply = message(49, BOT, OWN, &body, 12, 1_700_000_005);
    let f = fixture(OWN, vec![page(1, false, vec![reply])]);
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    assert!(texts(&f.core)[0]["body"] == text.as_str());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clawbot_page_leaves_main_cursor_and_checkpoint_marker_untouched() {
    let f = fixture(OWN, vec![page(1, false, vec![question()])]);
    let sealed_before = f.store.runtime("one", "received-cursor").unwrap();
    assert!(!f.store.pending_cursor_projection("one").unwrap());
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    assert_eq!(
        f.store.runtime("one", "received-cursor").unwrap(),
        sealed_before
    );
    assert!(!f.store.pending_cursor_projection("one").unwrap());
    assert_eq!(texts(&f.core).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_non_advancing_position_stops_after_one_request() {
    let f = fixture(
        OWN,
        vec![
            page(7, false, vec![question()]),
            page(7, true, vec![answer()]),
        ],
    );
    assert!(!f.core.run_clawbot_sync("one", &f.fence).await.unwrap());
    assert!(!f.core.run_clawbot_sync("one", &f.fence).await.unwrap());
    assert_eq!(*f.bot.sent.lock().unwrap(), [vec![], vec![7]]);
}

#[tokio::test(flavor = "multi_thread")]
async fn clear_ephemeral_account_caches_drops_pending_clawbot_retries() {
    let f = fixture(OWN, vec![Err(anyhow::anyhow!("refused"))]);
    f.core
        .clawbot_sync_with("one", &f.fence, Retry::Heartbeat)
        .await
        .unwrap();
    assert!(f.core.clawbot_retries.lock().unwrap().contains_key("one"));
    f.core.clear_ephemeral_account_caches("one");
    assert!(!f.core.clawbot_retries.lock().unwrap().contains_key("one"));
    f.core
        .retry_clawbot_sync("one", &f.fence, None)
        .await
        .unwrap();
    assert_eq!(f.bot.sent.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn connect_sync_skips_accounts_without_clawbot_state_and_alerts_after_first_backlog() {
    let live = message(1, BOT, OWN, "live reply", 14, 1_700_000_010);
    let f = fixture(
        OWN,
        vec![
            page(1, true, vec![question()]),
            page(2, false, vec![answer()]),
            page(3, false, vec![live]),
        ],
    );
    // An ordinary account with neither a saved position nor a saved ClawBot chat
    // makes zero ClawBot requests on connect and leaves CAUGHT_UP unset.
    f.core
        .clawbot_sync_on_connect("one", &f.fence)
        .await
        .unwrap();
    assert!(f.bot.sent.lock().unwrap().is_empty());
    assert!(f.bot.contacts.lock().unwrap().is_empty());
    assert!(f.store.runtime("one", CAUGHT_UP).unwrap().is_none());
    assert!(f.store.runtime("one", POSITION).unwrap().is_none());

    // First push notice drains the initial backlog as catchup, then sets CAUGHT_UP.
    f.core
        .clawbot_sync_with("one", &f.fence, Retry::Heartbeat)
        .await
        .unwrap();
    assert!(f.store.runtime("one", CAUGHT_UP).unwrap().is_some());
    assert_eq!(origins(&f.store), ["catchup", "catchup"]);

    // First live reply after that backlog emits as live so it alerts.
    f.core
        .clawbot_sync_with("one", &f.fence, Retry::Heartbeat)
        .await
        .unwrap();
    assert_eq!(origins(&f.store), ["catchup", "catchup", "live"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn connect_sync_runs_once_with_saved_position_and_restores_live_alerts_after_restart() {
    let live = message(1, BOT, OWN, "live reply", 14, 1_700_000_010);
    let f = fixture(
        OWN,
        vec![
            page(2, false, vec![question()]),
            page(3, false, vec![answer()]),
            page(4, false, vec![live]),
        ],
    );
    let saved = f.core.vault.seal("one", POSITION, &[1]).unwrap();
    f.store.put_runtime("one", POSITION, &saved).unwrap();

    // Saved position triggers exactly one ClawBot sync on connect.
    f.core
        .clawbot_sync_on_connect("one", &f.fence)
        .await
        .unwrap();
    assert_eq!(*f.bot.sent.lock().unwrap(), [vec![1]]);
    assert!(f.store.runtime("one", CAUGHT_UP).unwrap().is_some());

    // Simulate restart clearing CAUGHT_UP, then push reconnect catching up.
    f.store.clear_runtime("one", CAUGHT_UP).unwrap();
    f.core
        .clawbot_sync_on_connect("one", &f.fence)
        .await
        .unwrap();
    assert_eq!(*f.bot.sent.lock().unwrap(), [vec![1], vec![2]]);
    assert!(f.store.runtime("one", CAUGHT_UP).unwrap().is_some());
    assert_eq!(origins(&f.store), ["catchup", "catchup"]);

    // Next message arriving over live push emits as "live".
    f.core
        .clawbot_sync_with("one", &f.fence, Retry::Heartbeat)
        .await
        .unwrap();
    assert_eq!(origins(&f.store), ["catchup", "catchup", "live"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn connect_sync_runs_with_saved_clawbot_chat_even_without_saved_position() {
    let live = message(1, BOT, OWN, "live reply", 14, 1_700_000_010);
    let f = fixture(
        OWN,
        vec![
            page(1, false, vec![question()]),
            page(2, false, vec![answer()]),
            page(3, false, vec![live]),
        ],
    );
    // Seed a saved ClawBot chat in the profile, then clear POSITION and CAUGHT_UP
    // (as happens when adopting an official profile that already has a ClawBot chat).
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    f.store.clear_runtime("one", POSITION).unwrap();
    f.store.clear_runtime("one", CAUGHT_UP).unwrap();
    f.bot.sent.lock().unwrap().clear();
    f.bot.contacts.lock().unwrap().clear();

    f.core
        .clawbot_sync_on_connect("one", &f.fence)
        .await
        .unwrap();
    assert_eq!(*f.bot.sent.lock().unwrap(), [Vec::<u8>::new()]);
    assert_eq!(f.bot.contacts.lock().unwrap().len(), 1);
    assert!(f.store.runtime("one", CAUGHT_UP).unwrap().is_some());
    assert!(f.store.runtime("one", POSITION).unwrap().is_some());

    f.core
        .clawbot_sync_with("one", &f.fence, Retry::Heartbeat)
        .await
        .unwrap();
    assert_eq!(origins(&f.store), ["catchup", "catchup", "live"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_page_changes_nothing() {
    let f = fixture(OWN, vec![Err(anyhow::anyhow!("refused"))]);
    assert!(f.core.run_clawbot_sync("one", &f.fence).await.is_err());
    assert!(f.store.runtime("one", POSITION).unwrap().is_none());
    assert_eq!(f.bot.sent.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_sync_is_tried_again_soon_and_then_with_a_heartbeat() {
    let refused = || Err(anyhow::anyhow!("refused"));
    let last = page(1, false, vec![question()]);
    let f = fixture(OWN, vec![refused(), refused(), refused(), last]);
    let asked = || f.bot.sent.lock().unwrap().len();
    let retry = |now| f.core.retry_clawbot_sync("one", &f.fence, now);
    // Nothing failed yet, so a heartbeat asks for nothing.
    retry(None).await.unwrap();
    assert_eq!(asked(), 0);
    let due = Instant::now() + RETRY_AFTER;
    let notice = f.core.clawbot_sync_with("one", &f.fence, Retry::Soon(due));
    notice.await.unwrap();
    retry(Some(due - RETRY_AFTER)).await.unwrap();
    assert_eq!(asked(), 1);
    // Tried once after the wait, then only with a heartbeat.
    retry(Some(due)).await.unwrap();
    assert_eq!(asked(), 2);
    retry(Some(due + RETRY_AFTER)).await.unwrap();
    assert_eq!(asked(), 2);
    retry(None).await.unwrap();
    assert_eq!(asked(), 3);
    retry(None).await.unwrap();
    assert_eq!(texts(&f.core).len(), 1);
    // Made up for, so nothing more is asked.
    retry(None).await.unwrap();
    assert_eq!(asked(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn pages_past_the_limit_are_read_with_the_next_heartbeat() {
    let limit = u8::try_from(PAGE_LIMIT).unwrap();
    let mut pages: Vec<_> = (1..=limit).map(|at| page(at, true, Vec::new())).collect();
    pages.push(page(limit + 1, false, vec![question()]));
    let f = fixture(OWN, pages);
    let notice = f.core.clawbot_sync_with("one", &f.fence, Retry::Heartbeat);
    notice.await.unwrap();
    assert_eq!(f.bot.sent.lock().unwrap().len(), PAGE_LIMIT);
    for _ in 0..2 {
        let heartbeat = f.core.retry_clawbot_sync("one", &f.fence, None);
        heartbeat.await.unwrap();
    }
    assert_eq!(texts(&f.core).len(), 1);
    assert_eq!(f.bot.sent.lock().unwrap().len(), PAGE_LIMIT + 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_contact_record_is_not_asked_for_with_each_heartbeat() {
    let f = fixture(OWN, vec![page(1, false, vec![question()])]);
    f.bot.flag.store(REFUSED, Ordering::Relaxed);
    let notice = f.core.clawbot_sync_with("one", &f.fence, Retry::Heartbeat);
    notice.await.unwrap();
    let heartbeat = f.core.retry_clawbot_sync("one", &f.fence, None);
    heartbeat.await.unwrap();
    assert_eq!(f.bot.contacts.lock().unwrap().len(), 1);
    assert_eq!(row(&f.core)["muted"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rejected_session_ends_the_push_session() {
    use wechat_protocol::{is_session_rejected, Service, ServiceRejected};
    let rejected = ServiceRejected::new(Service::ClawBot, ServiceRejected::SESSION_REJECTED);
    let f = fixture(OWN, vec![Err(rejected.into())]);
    let run = f.core.clawbot_sync_with("one", &f.fence, Retry::Heartbeat);
    assert!(is_session_rejected(&run.await.unwrap_err()));
}

#[tokio::test(flavor = "multi_thread")]
async fn reading_a_clawbot_chat_tells_the_other_devices_once() {
    let f = fixture(OWN, vec![page(1, false, vec![question(), answer()])]);
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    for _ in 0..2 {
        let reader = f.core.profile_reader_owned("one").unwrap();
        let version = f
            .core
            .read_state_version("one", BOT, reader.generation())
            .unwrap();
        drop(reader);
        let read = f.core.mark_thread_read("one", BOT, &version).await.unwrap();
        assert_eq!(read["phoneReceiptSent"], true);
    }
    let read = (BOT.to_owned(), "12".to_owned(), 1_700_000_005);
    assert_eq!(*f.bot.reads.lock().unwrap(), [read]);
}

#[tokio::test(flavor = "multi_thread")]
async fn text_goes_to_a_clawbot_chat_once_and_its_echo_is_not_added() {
    let echo = message(1, OWN, BOT, "hello", SENT_ID, 1_700_000_000);
    let f = fixture(OWN, vec![page(1, false, vec![echo])]);
    let intent = f.core.send_text("one", "key", BOT, "hello").await.unwrap();
    for _ in 0..200 {
        if f.store.send("one", &intent.id).unwrap().state == "accepted" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(f.store.send("one", &intent.id).unwrap().state, "accepted");
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    assert_eq!(texts(&f.core).len(), 1);
    assert_eq!(*f.bot.texts.lock().unwrap(), ["hello"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_quote_to_a_clawbot_chat_is_refused_before_it_is_queued() {
    let f = fixture(OWN, Vec::new());
    let quote = crate::QuoteSendReference {
        message_id: None,
        server_id: Some("11".into()),
        partial: None,
    };
    let options = SendOptions {
        quote: Some(quote),
        ..Default::default()
    };
    let error = f
        .core
        .queue_message_send("one", "key", BOT, "no", options)
        .await
        .unwrap_err();
    assert!(codes::CLAWBOT_SEND_UNSUPPORTED.is_in(&error), "{error:#}");
    assert!(f.store.send_by_key("one", "key").is_err());
}

/// Forward the messages with these server IDs to the ClawBot chat.
async fn forward(f: &Fixture, key: &str, mode: &str, ids: &[&str]) -> Result<Operation> {
    let ids: Vec<Value> = texts(&f.core)
        .into_iter()
        .filter(|message| ids.contains(&message["serverId"].as_str().unwrap()))
        .map(|message| message["id"].clone())
        .collect();
    let request = json!({"destination": BOT, "messageIds": ids, "mode": mode});
    let request = serde_json::from_value(request).unwrap();
    f.core.forwards("one").forward(key, request, true).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_text_is_forwarded_to_a_clawbot_chat() {
    let f = fixture(OWN, vec![page(1, false, vec![question()])]);
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    forward(&f, "key", "separate", &["11"]).await.unwrap();
    for _ in 0..200 {
        if !f.bot.texts.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(*f.bot.texts.lock().unwrap(), ["hello"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repeated_forward_is_the_first_one_even_after_a_recall() {
    let text = message(1, BOT, OWN, "hi", 12, 1_700_000_005);
    let recall = "<sysmsg type='revokemsg'><revokemsg><session>bot@weclaw</session>\
        <msgid>12</msgid><newmsgid>12</newmsgid><replacemsg>Recalled</replacemsg></revokemsg></sysmsg>";
    let recall = message(10002, BOT, OWN, recall, 13, 1_700_000_006);
    let pages = vec![page(1, false, vec![text]), page(2, false, vec![recall])];
    let f = fixture(OWN, pages);
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    let id = texts(&f.core)[0]["id"].clone();
    let request = json!({"destination": BOT, "messageIds": [id], "mode": "separate"});
    let request: crate::MessageForwardRequest = serde_json::from_value(request).unwrap();
    let forwards = f.core.forwards("one");
    let first = forwards.forward("key", request.clone(), true);
    let first = first.await.unwrap();
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    let again = forwards.forward("key", request.clone(), true);
    assert_eq!(again.await.unwrap().id, first.id);
    let other = forwards.forward("other", request, true).await.unwrap_err();
    assert!(codes::MESSAGE_RECALLED.is_in(&other), "{other:#}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forward_the_clawbot_service_would_not_take_whole_sends_nothing() {
    let link = "<msg><appmsg appid=\"\" sdkver=\"0\"><title>News</title><type>5</type>\
        <url>https://example.invalid/</url></appmsg></msg>";
    let link = message(49, BOT, OWN, link, 14, 1_700_000_006);
    let location = "<msg><location x=\"1\" y=\"2\" scale=\"16\" label=\"A\" poiname=\"B\"/></msg>";
    let location = message(48, BOT, OWN, location, 15, 1_700_000_007);
    let file = |id, bytes: usize| {
        let body = format!(
            "<msg><appmsg><title>a.zip</title><type>6</type>\
            <appattach><totallen>{bytes}</totallen></appattach></appmsg></msg>"
        );
        message(49, BOT, OWN, &body, id, 1_700_000_008)
    };
    let limit = crate::media_types::MAX_ORDINARY_SOURCE_BYTES;
    let received = vec![question(), link, location, file(16, limit + 1)];
    let f = fixture(OWN, vec![page(1, false, received)]);
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    for (key, mode, ids) in [
        ("combined", "combine", &["11"][..]),
        ("link", "separate", &["11", "14"]),
        ("location", "separate", &["11", "15"]),
        ("large file", "separate", &["11", "16"]),
    ] {
        let error = forward(&f, key, mode, ids).await.unwrap_err();
        assert!(
            codes::CLAWBOT_SEND_UNSUPPORTED.is(&error),
            "{key}: {error:#}"
        );
    }
    assert!(f.bot.texts.lock().unwrap().is_empty());
}

/// The chat's row as the thread list gives it.
fn row(core: &Core) -> Value {
    let query = wechat_profile::ListQuery::default();
    core.threads("one", &query).unwrap()["items"][0].clone()
}

/// Change a setting of the chat through the thread routes and wait for its
/// operation to end.
async fn change(f: &Fixture, key: &str, action: wechat_protocol::GroupMutation) -> Operation {
    let started = f.core.mutate_group("one", action, key).await.unwrap();
    for _ in 0..200 {
        let now = f.store.operation("one", &started.id).unwrap();
        if !matches!(now.state.as_str(), "queued" | "running") {
            return now;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("the operation did not end");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_gets_its_name_pin_and_mute_from_its_contact_record() {
    // A record need not call the chat a friend (flag bit 1).
    for (flag, pinned, muted) in [(0x801, true, false), (0x200, false, true)] {
        let f = fixture(OWN, vec![page(1, false, vec![question()])]);
        f.bot.flag.store(flag, Ordering::Relaxed);
        f.core
            .clawbot_sync_with("one", &f.fence, Retry::Heartbeat)
            .await
            .unwrap();
        let saved = row(&f.core);
        assert_eq!(saved["displayName"], "Helper");
        assert_eq!(
            (&saved["pinned"], &saved["muted"]),
            (&json!(pinned), &json!(muted))
        );
        // Read once for a new chat, then only when asked.
        let missing = f.core.refresh_clawbot_contacts("one", &f.fence, true);
        missing.await.unwrap();
        assert_eq!(f.bot.contacts.lock().unwrap().len(), 1);
        f.bot.flag.store(0, Ordering::Relaxed);
        let all = f.core.refresh_clawbot_contacts("one", &f.fence, false);
        all.await.unwrap();
        let saved = row(&f.core);
        assert_eq!(
            (&saved["pinned"], &saved["muted"]),
            (&json!(false), &json!(false))
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clawbot_chat_is_pinned_and_muted_through_its_own_service() {
    use wechat_protocol::GroupMutation;
    const CONTACT_CGI: u16 = 15915;
    const OPLOG_CGI: u16 = 12607;
    for flag in [0, 1] {
        let f = fixture(OWN, vec![page(1, false, vec![question()])]);
        f.bot.flag.store(flag, Ordering::Relaxed);
        f.core
            .clawbot_sync_with("one", &f.fence, Retry::Heartbeat)
            .await
            .unwrap();
        let pin = |pinned| GroupMutation::Pin {
            thread_id: BOT.into(),
            pinned,
        };
        let mute = GroupMutation::Mute {
            thread_id: BOT.into(),
            muted: true,
        };
        for (key, action) in [("pin", pin(true)), ("mute", mute), ("again", pin(true))] {
            let done = change(&f, key, action).await;
            assert_eq!(done.state, "succeeded", "{key}: {}", done.result);
            assert_eq!(done.result["profileProjection"], "complete");
        }
        let saved = row(&f.core);
        assert_eq!(
            (&saved["pinned"], &saved["muted"]),
            (&json!(true), &json!(true))
        );
        // Pinning a pinned chat sends nothing.
        let sent = [CONTACT_CGI, OPLOG_CGI, OPLOG_CGI];
        assert_eq!(*f.bot.contacts.lock().unwrap(), sent);
        change(&f, "unpin", pin(false)).await;
        assert_eq!(row(&f.core)["pinned"], false);
        let fold = GroupMutation::Fold {
            thread_id: BOT.into(),
            folded: true,
        };
        let refused = f.core.mutate_group("one", fold, "fold").await.unwrap_err();
        assert!(codes::ORDINARY_THREAD_REQUIRED.is_in(&refused));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn service_or_session_errors_do_not_schedule_clawbot_retries() {
    let service_refused =
        Err(wechat_protocol::ServiceRejected::new(wechat_protocol::Service::ClawBot, -1).into());
    let superseded = Err(anyhow::anyhow!(codes::PUSH_SESSION_SUPERSEDED));
    let f = fixture(OWN, vec![service_refused, superseded]);
    let saved = f.core.vault.seal("one", POSITION, &[1]).unwrap();
    f.store.put_runtime("one", POSITION, &saved).unwrap();
    f.core
        .clawbot_sync_on_connect("one", &f.fence)
        .await
        .unwrap();
    assert_eq!(f.bot.sent.lock().unwrap().len(), 1);
    assert!(!f.core.clawbot_retries.lock().unwrap().contains_key("one"));
    let _ = f
        .core
        .clawbot_sync_with("one", &f.fence, Retry::Heartbeat)
        .await;
    assert_eq!(f.bot.sent.lock().unwrap().len(), 2);
    assert!(!f.core.clawbot_retries.lock().unwrap().contains_key("one"));
}

#[tokio::test(flavor = "multi_thread")]
async fn contact_card_and_pat_refuse_clawbot_before_any_lookup_or_scan() {
    let f = fixture(OWN, Vec::new());
    let card_err = f
        .core
        .send_contact_card(
            "one",
            "card-key",
            crate::ContactCardSendRequest::ContactCard {
                thread_id: BOT.into(),
                contact_id: "friend".into(),
            },
        )
        .await
        .unwrap_err();
    assert!(
        codes::CLAWBOT_SEND_UNSUPPORTED.is_in(&card_err),
        "{card_err:#}"
    );
    let share_bot_err = f
        .core
        .send_contact_card(
            "one",
            "share-bot-key",
            crate::ContactCardSendRequest::ContactCard {
                thread_id: "friend".into(),
                contact_id: BOT.into(),
            },
        )
        .await
        .unwrap_err();
    assert!(
        codes::UNSUPPORTED_CONTACT_CARD_TARGET.is_in(&share_bot_err),
        "{share_bot_err:#}"
    );
    let pat_err = f
        .core
        .send_pat(
            "one",
            "pat-key",
            crate::PatSendRequest::Pat {
                thread_id: BOT.into(),
                user_id: BOT.into(),
                reference_message_id: None,
            },
        )
        .await
        .unwrap_err();
    assert!(
        codes::CLAWBOT_SEND_UNSUPPORTED.is_in(&pat_err),
        "{pat_err:#}"
    );
}

async fn finish_metadata(f: &Fixture, action: MetadataAction) -> Operation {
    let started = f.core.start_metadata("one", action).unwrap();
    for _ in 0..200 {
        let now = f.store.operation("one", &started.id).unwrap();
        if !matches!(now.state.as_str(), "queued" | "running") {
            return now;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("metadata operation did not finish");
}

#[tokio::test(flavor = "multi_thread")]
async fn clawbot_contact_refresh_uses_bypgetcontact_and_preserves_saved_state_when_empty() {
    const CONTACT_CGI: u16 = 15915;
    let f = fixture(OWN, vec![page(1, false, vec![question()])]);
    f.bot.flag.store(0x801, Ordering::Relaxed);
    f.core
        .clawbot_sync_with("one", &f.fence, Retry::Heartbeat)
        .await
        .unwrap();
    assert_eq!(row(&f.core)["displayName"], "Helper");
    assert_eq!(row(&f.core)["pinned"], true);
    assert_eq!(row(&f.core)["muted"], false);

    // Explicit contact refresh uses bypgetcontact (never CGI 182, which Bot rejects).
    f.bot.flag.store(0x200, Ordering::Relaxed);
    let done = finish_metadata(
        &f,
        MetadataAction::Contact {
            contact_id: BOT.into(),
        },
    )
    .await;
    assert_eq!(done.state, "succeeded", "{}", done.result);
    assert_eq!(done.result["recordCount"], 1);
    assert_eq!(done.result["failedItems"], 0);
    assert_eq!(done.result["profileProjection"], "complete");
    assert_eq!(row(&f.core)["displayName"], "Helper");
    assert_eq!(row(&f.core)["pinned"], false);
    assert_eq!(row(&f.core)["muted"], true);
    assert_eq!(*f.bot.contacts.lock().unwrap(), [CONTACT_CGI, CONTACT_CGI]);
    assert!(f.core.contact_unavailable("one").unwrap().is_empty());

    // An empty bypgetcontact reply leaves the saved name, pin and mute intact.
    f.bot.empty_contacts.store(true, Ordering::Relaxed);
    let empty = finish_metadata(
        &f,
        MetadataAction::Contact {
            contact_id: BOT.into(),
        },
    )
    .await;
    assert_eq!(empty.state, "succeeded", "{}", empty.result);
    assert_eq!(empty.result["recordCount"], 0);
    assert_eq!(empty.result["failedItems"], 1);
    assert_eq!(empty.result["profileProjection"], "partial");
    assert_eq!(row(&f.core)["displayName"], "Helper");
    assert_eq!(row(&f.core)["pinned"], false);
    assert_eq!(row(&f.core)["muted"], true);
    assert!(f.core.contact_unavailable("one").unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn clawbot_avatar_refresh_uses_bypgetcontact_and_preserves_contact_fields() {
    const CONTACT_CGI: u16 = 15915;
    let f = fixture(OWN, vec![page(1, false, vec![question()])]);
    f.bot.flag.store(0xa00, Ordering::Relaxed);
    f.core
        .clawbot_sync_with("one", &f.fence, Retry::Heartbeat)
        .await
        .unwrap();

    // Without an advertised avatar URL, refresh fails with AVATAR_NOT_ADVERTISED
    // without touching saved fields.
    let err = f
        .core
        .metadata_clawbot_avatar_source("one", BOT)
        .unwrap_err();
    assert!(codes::AVATAR_NOT_ADVERTISED.is(&err), "{err:#}");
    let missing = finish_metadata(
        &f,
        MetadataAction::Avatar {
            contact_id: BOT.into(),
            room_id: None,
        },
    )
    .await;
    assert_eq!(missing.state, "failed", "{}", missing.result);
    assert_eq!(row(&f.core)["displayName"], "Helper");
    assert_eq!(row(&f.core)["pinned"], true);
    assert_eq!(row(&f.core)["muted"], true);
    assert!(f.bot.avatar_downloads.lock().unwrap().is_empty());

    // With an advertised avatar URL, refresh downloads via bypgetcontact and keeps fields.
    let url = "https://avatar.invalid/clawbot.png";
    *f.bot.avatar_url.lock().unwrap() = Some(url.into());
    let done = finish_metadata(
        &f,
        MetadataAction::Avatar {
            contact_id: BOT.into(),
            room_id: None,
        },
    )
    .await;
    assert_eq!(done.state, "succeeded", "{}", done.result);
    assert_eq!(done.result["recordCount"], 1);
    assert_eq!(done.result["profileProjection"], "complete");
    assert_eq!(*f.bot.avatar_downloads.lock().unwrap(), [url]);
    assert_eq!(
        *f.bot.contacts.lock().unwrap(),
        [CONTACT_CGI, CONTACT_CGI, CONTACT_CGI, CONTACT_CGI]
    );
    assert_eq!(row(&f.core)["displayName"], "Helper");
    assert_eq!(row(&f.core)["pinned"], true);
    assert_eq!(row(&f.core)["muted"], true);
    let cached = f.core.contact_account("one").avatar(BOT).await.unwrap();
    assert_eq!(cached.bytes, test_png());
}

fn seed_unavailable(f: &Fixture, usernames: &[&str]) {
    let key = "metadata-contacts-unavailable";
    let entries: Vec<_> = usernames
        .iter()
        .map(|name| json!({"username": name, "serviceCode": 1}))
        .collect();
    let sealed = f
        .core
        .vault
        .seal("one", key, &serde_json::to_vec(&entries).unwrap())
        .unwrap();
    f.store.put_runtime("one", key, &sealed).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn clawbot_unavailable_entry_clears_on_answered_lookup_and_stays_on_error() {
    let f = fixture(OWN, vec![page(1, false, vec![question()])]);
    f.bot.flag.store(0x801, Ordering::Relaxed);
    *f.bot.avatar_url.lock().unwrap() = Some("https://avatar.invalid/clawbot.png".into());
    f.core
        .clawbot_sync_with("one", &f.fence, Retry::Heartbeat)
        .await
        .unwrap();
    let avatar_done = finish_metadata(
        &f,
        MetadataAction::Avatar {
            contact_id: BOT.into(),
            room_id: None,
        },
    )
    .await;
    assert_eq!(avatar_done.state, "succeeded", "{}", avatar_done.result);

    // 1. A failed request must not clear or settle the unavailable entry.
    seed_unavailable(&f, &[BOT]);
    f.core.stage_contact_catalog_page("one", vec![]).unwrap();
    f.bot.fail_contacts.store(true, Ordering::Relaxed);
    assert!(f.core.run_contact_catalog_pass("one").is_err());
    let still_listed: Vec<_> = f
        .core
        .contact_unavailable("one")
        .unwrap()
        .into_iter()
        .map(|entry| entry.username)
        .collect();
    assert_eq!(still_listed, [BOT]);

    // 2. A successful ClawBot lookup removes the entry and lets sync complete.
    f.bot.fail_contacts.store(false, Ordering::Relaxed);
    f.bot.flag.store(0x200, Ordering::Relaxed);
    let ok = f.core.run_contact_catalog_pass("one").unwrap();
    assert_eq!(ok["complete"], true);
    assert_eq!(ok["catalogComplete"], true);
    assert_eq!(ok["unavailableCount"], 0);
    assert_eq!(ok["recordCount"], 1);
    assert!(f.core.contact_unavailable("one").unwrap().is_empty());
    assert_eq!(row(&f.core)["displayName"], "Helper");
    assert_eq!(row(&f.core)["pinned"], false);
    assert_eq!(row(&f.core)["muted"], true);

    // 3. An empty accepted reply also clears the entry and completes without
    // overwriting saved name, avatar, pin or mute.
    seed_unavailable(&f, &[BOT]);
    f.core.stage_contact_catalog_page("one", vec![]).unwrap();
    f.bot.empty_contacts.store(true, Ordering::Relaxed);
    let empty = f.core.run_contact_catalog_pass("one").unwrap();
    assert_eq!(empty["complete"], true);
    assert_eq!(empty["catalogComplete"], true);
    assert_eq!(empty["unavailableCount"], 0);
    assert_eq!(empty["failedItems"], 0);
    assert!(f.core.contact_unavailable("one").unwrap().is_empty());
    assert_eq!(row(&f.core)["displayName"], "Helper");
    assert_eq!(row(&f.core)["pinned"], false);
    assert_eq!(row(&f.core)["muted"], true);
    assert_eq!(
        f.core
            .contact_account("one")
            .avatar(BOT)
            .await
            .unwrap()
            .bytes,
        test_png()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn mixed_contact_sync_saves_ordinary_contact_and_completes_on_empty_clawbot() {
    let f = fixture(OWN, vec![page(1, false, vec![question()])]);
    f.bot.flag.store(0x801, Ordering::Relaxed);
    *f.bot.avatar_url.lock().unwrap() = Some("https://avatar.invalid/clawbot.png".into());
    f.core
        .clawbot_sync_with("one", &f.fence, Retry::Heartbeat)
        .await
        .unwrap();
    let avatar_done = finish_metadata(
        &f,
        MetadataAction::Avatar {
            contact_id: BOT.into(),
            room_id: None,
        },
    )
    .await;
    assert_eq!(avatar_done.state, "succeeded", "{}", avatar_done.result);

    // Put the ClawBot ID both in a mixed unavailable retry batch and on a mixed
    // catalog page alongside ordinary contacts; bypgetcontact returns empty.
    seed_unavailable(&f, &[BOT, "peer_retry"]);
    f.bot.empty_contacts.store(true, Ordering::Relaxed);
    *f.bot.ordinary_contacts.lock().unwrap() = vec![
        ("peer_retry".into(), "Retried Peer".into()),
        ("peer".into(), "Ordinary Peer".into()),
    ];
    f.core
        .stage_contact_catalog_page("one", vec![BOT.into(), "peer".into()])
        .unwrap();

    let result = f.core.run_contact_catalog_pass("one").unwrap();
    assert_eq!(result["complete"], true);
    assert_eq!(result["catalogComplete"], true);
    assert_eq!(result["unavailableCount"], 0);
    assert_eq!(result["failedItems"], 0);
    assert_eq!(result["recordCount"], 2);
    assert!(f.core.contact_unavailable("one").unwrap().is_empty());
    assert!(f
        .store
        .runtime("one", "metadata-contacts-cursor")
        .unwrap()
        .is_some());

    // Both ordinary contacts were saved via CGI 182 while ClawBot stayed intact.
    let saved_retry = f
        .core
        .contact_account("one")
        .get("peer_retry")
        .await
        .unwrap();
    assert_eq!(saved_retry["displayName"], "Retried Peer");
    let saved_peer = f.core.contact_account("one").get("peer").await.unwrap();
    assert_eq!(saved_peer["displayName"], "Ordinary Peer");
    assert_eq!(row(&f.core)["displayName"], "Helper");
    assert_eq!(row(&f.core)["pinned"], true);
    assert_eq!(row(&f.core)["muted"], false);
    assert_eq!(
        f.core
            .contact_account("one")
            .avatar(BOT)
            .await
            .unwrap()
            .bytes,
        test_png()
    );
}
