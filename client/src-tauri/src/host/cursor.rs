use airhand_link::host::{CursorCache, Outbox, SendError};
use airhand_proto::session::{CursorShape, CursorVisibility};

#[derive(Default)]
pub struct SharedCursor {
    cache: CursorCache,
    owner: Option<u8>,
    streams: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Reported {
    Sent,
    Ignored,
}

impl SharedCursor {
    pub fn set_streams(&mut self, streams: usize) {
        self.streams = streams;
        if self.owner.is_some_and(|o| o as usize >= streams) {
            self.owner = None;
        }
    }

    pub fn report(
        &mut self,
        stream: u8,
        here: bool,
        out: &Outbox,
        visibility: CursorVisibility,
        shape: Option<&CursorShape>,
    ) -> Result<Reported, SendError> {
        if self.streams > 1 {
            if here {
                self.owner = Some(stream);
            } else if self.owner == Some(stream) {
                self.owner = None;
            } else if self.owner.is_some() {
                return Ok(Reported::Ignored);
            }
        }
        self.cache.send(out, visibility, shape)?;
        Ok(Reported::Sent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use airhand_link::host::queue;
    use airhand_proto::framing;
    use airhand_proto::session::HostMsg;

    fn visibility(m: HostMsg) -> CursorVisibility {
        match m {
            HostMsg::Cursor { visibility, .. } => visibility,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn only_the_display_with_the_cursor_counts() {
        let (out, mut control, _bulk) = queue::channel();
        let mut c = SharedCursor::default();
        c.set_streams(2);
        let sent = |control: &mut queue::LaneReceiver| -> Vec<CursorVisibility> {
            std::iter::from_fn(|| control.try_recv())
                .map(|b| visibility(framing::decode_known(&b[framing::PREFIX..]).unwrap()))
                .collect()
        };
        use CursorVisibility::*;
        assert_eq!(c.report(1, true, &out, InFrame, None), Ok(Reported::Sent));
        assert_eq!(c.report(0, false, &out, Shown, None), Ok(Reported::Ignored));
        assert_eq!(sent(&mut control), [InFrame]);
        assert_eq!(c.report(0, true, &out, Shown, None), Ok(Reported::Sent));
        assert_eq!(c.report(1, false, &out, Shown, None), Ok(Reported::Ignored));
        assert_eq!(sent(&mut control), [Shown]);
        assert_eq!(c.report(0, false, &out, Shown, None), Ok(Reported::Sent));
        assert_eq!(c.report(1, false, &out, Shown, None), Ok(Reported::Sent));
        assert_eq!(c.report(1, true, &out, Hidden, None), Ok(Reported::Sent));
        assert_eq!(c.report(0, true, &out, Hidden, None), Ok(Reported::Sent));
        assert_eq!(sent(&mut control).last(), Some(&Hidden));
        c.set_streams(1);
        assert_eq!(c.report(0, false, &out, Shown, None), Ok(Reported::Sent));
    }
}
