use std::sync::Arc;

use airhand_proto::SessionLane;
use airhand_proto::handshake::PublicKey;
use airhand_proto::signal::RelayAssignment;
use anyhow::Result;
use quinn::{Connection, Endpoint, SendStream};

use super::receiver::HostReceiver;
use crate::lanes::{Feed, LaneStreams, Registration, Router, Via, first_stream, open_lane};
use crate::merge::Merge;
use crate::paths::{DatagramSender, Paths};
use crate::relay_conn::EdgeRelayGuard;
use crate::secure::{FileKeys, Initiator, PortForwardKeys, STEP_TIMEOUT, Sealer};

pub struct Established {
    pub session_id: u64,
    pub peer: PublicKey,
    pub safety: String,
    pub control: (SendStream, Sealer),
    pub bulk: (SendStream, Sealer),
    pub paths: Paths,
    pub datagrams: DatagramSender,
    pub camera: Sealer,
    pub mic: Sealer,
    pub receiver: HostReceiver,
    pub feed: Feed,
    pub files: (FileKeys, LaneStreams),
    pub port_forward: LaneStreams,
    pub port_forward_keys: PortForwardKeys,
    pub registration: Registration,
    pub relay_guard: Option<EdgeRelayGuard>,
    pub relay_node_id: Option<String>,
}

pub async fn establish(
    router: &Arc<Router>,
    conn: &Connection,
    session_id: u64,
    initiator: Initiator,
) -> Result<Established> {
    establish_selected(router, conn, None, None, session_id, initiator).await
}

pub async fn establish_with_relays(
    endpoint: &Endpoint,
    center_router: &Arc<Router>,
    center_conn: &Connection,
    session_id: u64,
    relays: &[RelayAssignment],
    initiator: Initiator,
) -> Result<Established> {
    establish_with_relays_uplink(
        endpoint,
        center_router,
        center_conn,
        session_id,
        relays,
        None,
        initiator,
    )
    .await
}

pub async fn establish_with_relays_uplink(
    endpoint: &Endpoint,
    center_router: &Arc<Router>,
    center_conn: &Connection,
    session_id: u64,
    relays: &[RelayAssignment],
    uplink: Option<&crate::bypass::PhysicalUplink>,
    initiator: Initiator,
) -> Result<Established> {
    let selected = crate::relay_conn::select_relay_with_uplink(
        endpoint,
        center_conn,
        center_router,
        session_id,
        relays,
        uplink,
    )
    .await?;
    establish_selected(
        &selected.router,
        &selected.conn,
        selected.guard,
        selected.node_id,
        session_id,
        initiator,
    )
    .await
}

async fn establish_selected(
    router: &Arc<Router>,
    conn: &Connection,
    relay_guard: Option<EdgeRelayGuard>,
    relay_node_id: Option<String>,
    session_id: u64,
    initiator: Initiator,
) -> Result<Established> {
    let (mut inbox, registration) = router.register(session_id);
    let mut control_in = first_stream(&mut inbox.control, STEP_TIMEOUT).await?;
    let mut control = open_lane(conn, session_id, SessionLane::Control).await?;
    let done = initiator.finish(&mut control_in, &mut control).await?;
    let bulk = open_lane(conn, session_id, SessionLane::Bulk).await?;
    let mut secured = done.secured;
    let paths = Paths::new(conn.clone());
    let datagrams = DatagramSender::new(session_id, paths.clone(), secured.datagrams.sealer);
    let mut control_merge = Merge::new(SessionLane::Control, done.opener, inbox.control);
    control_merge.add(control_in, Via::Relay)?;
    let (openers, mut sealers): (Vec<_>, Vec<_>) = std::mem::take(&mut secured.video)
        .into_iter()
        .map(|k| (k.opener, k.sealer))
        .unzip();
    let video = openers
        .into_iter()
        .zip(inbox.video.drain(..))
        .enumerate()
        .map(|(stream, (opener, streams))| {
            Merge::new(SessionLane::Video(stream as u8), opener, streams)
        })
        .collect();
    let receiver = HostReceiver::new(
        control_merge,
        Merge::new(SessionLane::Bulk, secured.bulk.opener, inbox.bulk),
        video,
        (inbox.audio, secured.audio.opener),
        (inbox.datagrams, secured.datagrams.opener),
        datagrams.clone(),
    );
    Ok(Established {
        session_id,
        peer: secured.peer,
        safety: secured.safety,
        control: (control, done.sealer),
        bulk: (bulk, secured.bulk.sealer),
        paths,
        datagrams,
        mic: secured.audio.sealer,
        camera: sealers.remove(0),
        receiver,
        feed: inbox.feed,
        files: (secured.files, inbox.files),
        port_forward: inbox.port_forward,
        port_forward_keys: secured.port_forward,
        registration,
        relay_guard,
        relay_node_id,
    })
}
