use std::collections::VecDeque;

use airhand_proto::framing;
use airhand_proto::handshake::SEAL_OVERHEAD;
use airhand_proto::media::{self, AudioHeader};
use bytes::Bytes;

pub(crate) const REDUNDANCY: usize = 2;

#[derive(Default)]
pub(crate) struct Bundler {
    recent: VecDeque<Bytes>,
}

impl Bundler {
    pub fn bundle(&mut self, framed: Bytes) -> Option<Vec<u8>> {
        if framed.len() < framing::PREFIX {
            return None;
        }
        self.bundle_packet(framed.slice(framing::PREFIX..))
    }

    pub fn bundle_packet(&mut self, packet: Bytes) -> Option<Vec<u8>> {
        if AudioHeader::decode(&packet).is_none_or(|h| h.start) {
            self.recent.clear();
        }
        let plain = media::audio_datagram(&packet, self.recent.iter().map(|p| &p[..]))?;
        self.recent.push_front(packet);
        self.recent.truncate(REDUNDANCY);
        Some(plain)
    }
}

#[derive(Default)]
pub(crate) struct Unbundler {
    order: AudioOrder,
}

impl Unbundler {
    pub fn unbundle(&mut self, plain: &[u8], out: &mut VecDeque<Vec<u8>>) -> usize {
        let Some(packets) = media::audio_packets(plain) else {
            tracing::debug!(len = plain.len(), "dropped a malformed audio datagram");
            return 0;
        };
        let newest = packets.len() - 1;
        let mut recovered = 0;
        for (i, p) in packets.into_iter().enumerate() {
            if !self.order.accept(p) {
                continue;
            }
            if i < newest {
                recovered += 1;
            }
            let mut packet = Vec::with_capacity(p.len() + SEAL_OVERHEAD);
            packet.extend_from_slice(p);
            out.push_back(packet);
        }
        recovered
    }
}

const CLOCK_RESET_GAP_US: u64 = 5_000_000;

#[derive(Default)]
struct AudioOrder {
    last: Option<AudioHeader>,
}

impl AudioOrder {
    fn accept(&mut self, packet: &[u8]) -> bool {
        let Some(h) = AudioHeader::decode(packet) else {
            return false;
        };
        if let Some(last) = self.last {
            let clock_reset = h.start && last.capture_us.saturating_sub(h.capture_us) >= CLOCK_RESET_GAP_US;
            if !clock_reset
                && (h.capture_us < last.capture_us
                    || (h.capture_us == last.capture_us
                        && h.seq.wrapping_sub(last.seq) as i32 <= 0))
            {
                return false;
            }
        }
        self.last = Some(h);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn audio(seq: u32, start: bool, capture_us: u64) -> Vec<u8> {
        AudioHeader {
            seq,
            start,
            capture_us,
        }
        .encode()
        .to_vec()
    }

    fn framed(seq: u32, start: bool, opus: usize) -> Bytes {
        let h = AudioHeader {
            seq,
            start,
            capture_us: seq as u64 * 20_000,
        };
        Bytes::from(media::frame(&h.encode(), &[&vec![seq as u8; opus]]))
    }

    fn seqs(out: &VecDeque<Vec<u8>>) -> Vec<u32> {
        out.iter()
            .map(|p| AudioHeader::decode(p).unwrap().seq)
            .collect()
    }

    #[test]
    fn late_audio_cannot_rewind_playback_even_when_it_starts_a_segment() {
        let mut o = AudioOrder::default();
        assert!(o.accept(&audio(3, false, 60_000)));
        assert!(!o.accept(&audio(1, true, 20_000)));
        assert!(!o.accept(&audio(2, false, 40_000)));
        assert!(!o.accept(&audio(3, false, 60_000)));
        assert!(o.accept(&audio(4, false, 80_000)));
        assert!(o.accept(&audio(2, false, 1_000_000)));
        assert!(!o.accept(&audio(1, true, 980_000)));
        assert!(!o.accept(&audio(5, false, 100_000)));
        assert!(o.accept(&audio(3, false, 1_020_000)));
        let mut o = AudioOrder::default();
        assert!(o.accept(&audio(u32::MAX, true, 0)));
        assert!(o.accept(&audio(0, false, 0)));
        assert!(!o.accept(&audio(u32::MAX, true, 0)));
        assert!(!o.accept(&audio(0, true, 0)));
        assert!(!o.accept(&[]));
    }

    #[test]
    fn lost_datagrams_are_recovered_from_the_next_one() {
        let mut tx = Bundler::default();
        let datagrams: Vec<Vec<u8>> = (1..=20)
            .map(|seq| tx.bundle(framed(seq, seq == 1, 240)).unwrap())
            .collect();
        let mut rx = Unbundler::default();
        let mut out = VecDeque::new();
        let mut recovered = 0;
        for (i, d) in datagrams.iter().enumerate() {
            if ![3, 5, 6, 9, 10, 11].contains(&(i + 1)) {
                recovered += rx.unbundle(d, &mut out);
            }
        }
        let want: Vec<u32> = (1..=20).filter(|&s| s != 9).collect();
        assert_eq!(seqs(&out), want);
        assert_eq!(recovered, 1 + 2 + 2);
        assert!(out.iter().all(|p| p.len() == media::HEADER_LEN + 240));
        assert!(out.iter().all(|p| p.capacity() >= p.len() + SEAL_OVERHEAD));
    }

    #[test]
    fn reordered_and_duplicate_datagrams_play_each_packet_once() {
        let mut tx = Bundler::default();
        let d: Vec<Vec<u8>> = (1..=4)
            .map(|seq| tx.bundle(framed(seq, seq == 1, 100)).unwrap())
            .collect();
        let mut rx = Unbundler::default();
        let mut out = VecDeque::new();
        for i in [0, 2, 1, 2, 3, 3] {
            rx.unbundle(&d[i], &mut out);
        }
        assert_eq!(seqs(&out), [1, 2, 3, 4]);
    }

    #[test]
    fn copies_do_not_cross_a_silence() {
        let mut tx = Bundler::default();
        let before: Vec<Vec<u8>> = (1..=3)
            .map(|seq| tx.bundle(framed(seq, seq == 1, 100)).unwrap())
            .collect();
        let after = tx.bundle(framed(100, true, 100)).unwrap();
        assert_eq!(media::audio_packets(&after).unwrap().len(), 1);
        let next = tx.bundle(framed(101, false, 100)).unwrap();
        assert_eq!(media::audio_packets(&next).unwrap().len(), 2);
        let mut rx = Unbundler::default();
        let mut out = VecDeque::new();
        rx.unbundle(&before[0], &mut out);
        rx.unbundle(&after, &mut out);
        assert_eq!(seqs(&out), [1, 100]);
    }

    #[test]
    fn oversized_packets_are_dropped_and_copies_shrink_to_fit() {
        let mut tx = Bundler::default();
        assert!(
            tx.bundle(framed(1, true, media::MAX_OPUS_PACKET + 1))
                .is_none()
        );
        let first = tx.bundle(framed(2, false, 500)).unwrap();
        assert_eq!(media::audio_packets(&first).unwrap().len(), 1);
        let d = tx.bundle(framed(3, false, 300)).unwrap();
        assert_eq!(media::audio_packets(&d).unwrap().len(), 2);
        let d = tx.bundle(framed(4, false, 300)).unwrap();
        assert_eq!(media::audio_packets(&d).unwrap().len(), 2);
        assert!(d.len() <= media::MAX_AUDIO_DATAGRAM);
        let full = tx.bundle(framed(5, false, media::MAX_OPUS_PACKET)).unwrap();
        assert_eq!(full.len(), media::MAX_AUDIO_DATAGRAM);
    }

    #[test]
    fn malformed_datagrams_and_unknown_packets_are_skipped() {
        let mut rx = Unbundler::default();
        let mut out = VecDeque::new();
        assert_eq!(rx.unbundle(&[1, 2, 3], &mut out), 0);
        let video = airhand_proto::media::VideoHeader {
            seq: 1,
            stream: 0,
            key: true,
            codec: airhand_proto::session::Codec::H264,
            width: 2,
            height: 2,
            capture_us: 0,
            reference: None,
        }
        .encode();
        let plain =
            media::audio_datagram(&framed(2, true, 10)[framing::PREFIX..], [&video[..]]).unwrap();
        rx.unbundle(&plain, &mut out);
        assert_eq!(seqs(&out), [2]);
    }
}
