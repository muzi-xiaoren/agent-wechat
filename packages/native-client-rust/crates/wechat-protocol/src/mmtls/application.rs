use super::*;
use crate::sticker_send::RecordMode;

impl SessionCore {
    pub(super) fn seal_application(
        &mut self,
        command: u32,
        sequence: u32,
        payload: &[u8],
    ) -> Result<Vec<u8>> {
        let bytes = seal(
            0x17,
            &pack_longlink(command, sequence, payload)?,
            &self.traffic.client_key,
            &self.traffic.client_iv,
            self.outgoing,
        )?;
        self.outgoing = self
            .outgoing
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("Sequence exhausted"))?;
        Ok(bytes)
    }

    // One command and application sequence, with a distinct nonce for every record.
    // Reserve the entire counter range before the first byte reaches the stream.
    fn seal_sticker_records(
        &mut self,
        sequence: u32,
        payload: &[u8],
        mode: RecordMode,
    ) -> Result<Vec<u8>> {
        ensure!(payload.len() <= 144 * 1024, "Sticker packet too large");
        let envelope = longlink_envelope(68, sequence, payload)?;
        let size = match mode {
            // Force the control to span records even if business compression is effective.
            RecordMode::Split => 4096.min(envelope.len().div_ceil(2)),
            RecordMode::Large => MAX_RECORD_PLAINTEXT,
        };
        let records = envelope.chunks(size);
        let next = self
            .outgoing
            .checked_add(records.len() as u64)
            .context("Sequence exhausted")?;
        let mut wire = Vec::with_capacity(envelope.len() + 21 * records.len());
        for (counter, part) in (self.outgoing..next).zip(records) {
            wire.extend(seal(
                0x17,
                part,
                &self.traffic.client_key,
                &self.traffic.client_iv,
                counter,
            )?);
        }
        self.outgoing = next;
        Ok(wire)
    }
}

impl AsyncSession {
    pub(crate) async fn send_sticker_records(
        &mut self,
        sequence: u32,
        payload: &[u8],
        mode: RecordMode,
    ) -> Result<()> {
        let bytes = self.core.seal_sticker_records(sequence, payload, mode)?;
        self.stream.write_all(&bytes, self.timeout).await
    }
}
