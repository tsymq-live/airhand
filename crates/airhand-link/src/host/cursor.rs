use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use super::{Outbox, SendError};
use airhand_proto::session::{CURSOR_SLOTS, CursorRef, CursorShape, CursorVisibility, HostMsg};

#[derive(Clone, Copy)]
struct Entry {
    hash: u64,
    used: u64,
    generation: u64,
}

pub struct CursorCache {
    slots: Vec<Option<Entry>>,
    clock: u64,
    current: Option<CursorRef>,
}

impl Default for CursorCache {
    fn default() -> Self {
        Self {
            slots: vec![None; CURSOR_SLOTS as usize],
            clock: 0,
            current: None,
        }
    }
}

impl CursorCache {
    pub fn send(
        &mut self,
        out: &Outbox,
        visibility: CursorVisibility,
        shape: Option<&CursorShape>,
    ) -> Result<(), SendError> {
        let mut result = Ok(());
        if let Some(shape) = shape {
            let (reference, new, prev) = self.place_saving(shape);
            if new {
                result = out.send(&HostMsg::CursorImage {
                    reference,
                    image: shape.clone(),
                });
                if result.is_err() {
                    self.slots[reference.slot as usize] = prev;
                }
            }
            if result.is_ok() {
                self.current = Some(reference);
            }
        }
        out.send(&HostMsg::Cursor {
            visibility,
            shape: self.current,
        })?;
        result
    }

    fn place_saving(&mut self, shape: &CursorShape) -> (CursorRef, bool, Option<Entry>) {
        let mut h = DefaultHasher::new();
        shape.hash(&mut h);
        let hash = h.finish();
        self.clock += 1;
        let reference = |slot: usize, e: &Entry| CursorRef {
            slot: slot as u8,
            generation: e.generation,
        };
        if let Some(i) = self
            .slots
            .iter()
            .position(|s| s.is_some_and(|e| e.hash == hash))
        {
            let e = self.slots[i].as_mut().expect("found above");
            e.used = self.clock;
            return (reference(i, e), false, None);
        }
        let i = self
            .slots
            .iter()
            .position(Option::is_none)
            .unwrap_or_else(|| {
                (0..self.slots.len())
                    .min_by_key(|&i| self.slots[i].map_or(0, |e| e.used))
                    .unwrap_or(0)
            });
        let e = Entry {
            hash,
            used: self.clock,
            generation: self.clock,
        };
        let prev = self.slots[i].replace(e);
        (reference(i, &e), true, prev)
    }

    #[cfg(test)]
    fn place(&mut self, shape: &CursorShape) -> (CursorRef, bool) {
        let (r, new, _) = self.place_saving(shape);
        (r, new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use airhand_proto::framing;

    fn shape(n: u8) -> CursorShape {
        CursorShape {
            width: 1,
            height: 1,
            hot_x: 0,
            hot_y: 0,
            rgba: vec![n; 4],
        }
    }

    fn decode(b: &bytes::Bytes) -> HostMsg {
        framing::decode_known(&b[framing::PREFIX..]).unwrap()
    }

    #[test]
    fn images_are_retried_without_delaying_visibility() {
        let (out, mut control, mut bulk) = super::super::queue::channel();
        let mut cache = CursorCache::default();
        cache
            .send(&out, CursorVisibility::Shown, Some(&shape(1)))
            .unwrap();
        assert!(matches!(
            decode(&bulk.try_recv().unwrap()),
            HostMsg::CursorImage { .. }
        ));
        assert!(matches!(
            decode(&control.try_recv().unwrap()),
            HostMsg::Cursor {
                visibility: CursorVisibility::Shown,
                shape: Some(_)
            }
        ));
        for _ in 0..32 {
            out.send(&HostMsg::Clipboard { text: "x".into() }).unwrap();
        }
        assert_eq!(
            cache.send(&out, CursorVisibility::Hidden, Some(&shape(2))),
            Err(SendError::Full)
        );
        let HostMsg::Cursor {
            visibility: CursorVisibility::Hidden,
            shape: Some(kept),
        } = decode(&control.try_recv().unwrap())
        else {
            panic!()
        };
        while bulk.try_recv().is_some() {}
        cache
            .send(&out, CursorVisibility::Hidden, Some(&shape(2)))
            .unwrap();
        let HostMsg::CursorImage { reference, image } = decode(&bulk.try_recv().unwrap()) else {
            panic!()
        };
        assert_eq!(image, shape(2));
        assert_ne!(reference, kept);
    }

    #[test]
    fn each_shape_is_sent_once() {
        let mut c = CursorCache::default();
        let first: Vec<(CursorRef, bool)> = (0..8).map(|n| c.place(&shape(n))).collect();
        assert!(first.iter().all(|(_, new)| *new));
        for round in 0..3 {
            for n in 0..8 {
                assert_eq!(
                    c.place(&shape(n)),
                    (first[n as usize].0, false),
                    "round {round}"
                );
            }
        }
        for n in 8..CURSOR_SLOTS {
            assert!(c.place(&shape(n)).1);
        }
        for n in 1..8 {
            c.place(&shape(n));
        }
        let (r, new) = c.place(&shape(200));
        assert!(new);
        assert_eq!(r.slot, first[0].0.slot);
        assert!(r.generation > first[0].0.generation);
        assert!(c.place(&shape(0)).1);
    }
}
