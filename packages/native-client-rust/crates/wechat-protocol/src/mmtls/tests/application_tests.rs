use super::*;
use crate::sticker_send::RecordMode;

fn fixture() -> (AsyncSession, Arc<std::sync::Mutex<Vec<u8>>>) {
    let written = Arc::new(std::sync::Mutex::new(Vec::new()));
    let stream = ScriptedStream {
        steps: Default::default(),
        written: written.clone(),
        closed: Default::default(),
    };
    let clock = Arc::new(ScriptedClock(std::sync::atomic::AtomicU64::new(0)));
    (
        async_session_for_test(Box::new(stream), clock, vec![1; 16], vec![2; 12]),
        written,
    )
}

#[tokio::test]
async fn sticker_records_keep_one_header_and_the_next_command_in_sync() {
    for (mode, size, lengths) in [
        (RecordMode::Split, 101, vec![59, 58]),
        (RecordMode::Split, 8192, vec![4096, 4096, 16]),
        (RecordMode::Large, 65503, vec![65519]),
        (RecordMode::Large, 65504, vec![65519, 1]),
        (RecordMode::Large, 131072, vec![65519, 65519, 50]),
    ] {
        let (mut session, written) = fixture();
        let payload: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
        session
            .send_sticker_records(9, &payload, mode)
            .await
            .unwrap();
        session.send_application(6, 10, &[]).await.unwrap();
        let bytes = written.lock().unwrap();
        let mut cursor = Cursor::new(&bytes);
        let mut decoder = LonglinkDecoder::default();
        for (index, len) in lengths.iter().copied().chain([16]).enumerate() {
            let header: [u8; 5] = cursor.take(5).unwrap().try_into().unwrap();
            assert_eq!(header[0], 0x17);
            assert_eq!(
                usize::from(u16::from_be_bytes([header[3], header[4]])),
                len + 16
            );
            let record = Record {
                header,
                body: cursor.take(len + 16).unwrap().to_vec(),
            };
            let sequence = 3 + index as u64;
            let plain = open(&record, &[1; 16], &[2; 12], sequence).unwrap();
            assert!(open(&record, &[1; 16], &[2; 12], sequence + 1).is_err());
            decoder.feed(&plain).unwrap();
            let packet = decoder.next_packet().unwrap();
            if index + 1 < lengths.len() {
                assert!(packet.is_none());
            } else if index < lengths.len() {
                let packet = packet.unwrap();
                assert_eq!((packet.command, packet.sequence), (68, 9));
                assert_eq!(packet.payload, payload);
            } else {
                let packet = packet.unwrap();
                assert_eq!((packet.command, packet.sequence), (6, 10));
                assert!(packet.payload.is_empty());
            }
        }
        cursor.end().unwrap();
        assert_eq!(session.core.outgoing, 4 + lengths.len() as u64);
    }
}

#[tokio::test]
async fn oversized_or_exhausted_send_writes_nothing() {
    let (mut session, written) = fixture();
    assert!(session
        .send_application(68, 9, &vec![1; 65504])
        .await
        .is_err());
    assert!(session
        .send_sticker_records(9, &vec![1; 144 * 1024 + 1], RecordMode::Large)
        .await
        .is_err());
    assert_eq!(session.core.outgoing, 3);
    session.core.outgoing = u64::MAX - 1;
    assert!(session
        .send_sticker_records(9, &vec![1; 65504], RecordMode::Large)
        .await
        .is_err());
    assert_eq!(session.core.outgoing, u64::MAX - 1);
    assert!(written.lock().unwrap().is_empty());
}
