use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use airhand_proto::files::{FileEntry, FileError, FileKind, FileMsg, WINDOW};
use tokio::sync::mpsc;

use super::*;
use crate::lanes::Router;
use crate::tasks::OwnedTask;

struct ChanPeer(mpsc::UnboundedSender<FileMsg>);

impl Peer for ChanPeer {
    fn send(&self, msg: FileMsg) -> bool {
        self.0.send(msg).is_ok()
    }
}

struct Pair {
    giver: Files,
    taker: Files,
    offers: mpsc::UnboundedReceiver<RemoteOffer>,
    _tasks: Vec<OwnedTask<()>>,
    _conns: (quinn::Connection, quinn::Connection),
}

async fn pair(limit: Option<u64>) -> Pair {
    const SID: u64 = 42;
    let (a, b) = crate::tests::quic_pair().await;
    let (ra, ta) = Router::start(&a);
    let (rb, tb) = Router::start(&b);
    let (inbox_a, reg_a) = ra.register(SID);
    let (inbox_b, reg_b) = rb.register(SID);
    let (keys_a, keys_b) = crate::secure::FileKeys::test_pair();
    let (to_b, mut from_a) = mpsc::unbounded_channel();
    let (to_a, mut from_b) = mpsc::unbounded_channel();
    let (giver, ga) = Files::start(
        SID,
        Paths::new(a.clone()),
        keys_a,
        limit,
        ChanPeer(to_b),
        inbox_a.files,
    );
    let (taker, gb) = Files::start(
        SID,
        Paths::new(b.clone()),
        keys_b,
        limit,
        ChanPeer(to_a),
        inbox_b.files,
    );
    let (offers_tx, offers) = mpsc::unbounded_channel();
    let t = taker.clone();
    let pump_b = tokio::spawn(async move {
        while let Some(m) = from_a.recv().await {
            if let Some(o) = t.handle(m) {
                let _ = offers_tx.send(o);
            }
        }
    });
    let g = giver.clone();
    let pump_a = tokio::spawn(async move {
        while let Some(m) = from_b.recv().await {
            g.handle(m);
        }
    });
    let keep = tokio::spawn(async move {
        let _keep = (reg_a, reg_b, ta, tb);
        std::future::pending::<()>().await
    });
    Pair {
        giver,
        taker,
        offers,
        _tasks: vec![
            ga,
            gb,
            OwnedTask(pump_a),
            OwnedTask(pump_b),
            OwnedTask(keep),
        ],
        _conns: (a, b),
    }
}

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "airhand-files-e2e-{name}-{}-{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn p(s: &[&str]) -> Vec<String> {
    s.iter().map(|s| s.to_string()).collect()
}

fn content(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u32).wrapping_mul(2_654_435_761).to_le_bytes()[1] ^ seed)
        .collect()
}

async fn read_all(f: &mut RemoteFile) -> Result<Vec<u8>, FileError> {
    let mut out = Vec::new();
    let mut buf = vec![0u8; 100_000];
    loop {
        let n = tokio::time::timeout(Duration::from_secs(10), f.read(&mut buf))
            .await
            .expect("reading timed out")?;
        if n == 0 {
            return Ok(out);
        }
        out.extend_from_slice(&buf[..n]);
    }
}

async fn next_offer(pair: &mut Pair) -> RemoteOffer {
    tokio::time::timeout(Duration::from_secs(5), pair.offers.recv())
        .await
        .expect("no offer")
        .unwrap()
}

/// 图片内容走文件流（可以比大块帧还大）；同名的普通 PNG 文件没有图片标记，不会被自动取回。
#[tokio::test]
async fn clipboard_bitmap_and_copied_png_file_are_distinct() {
    let mut pair = pair(None).await;
    let data = bytes::Bytes::from(content(airhand_proto::MAX_BULK_MSG + 123, 7));
    let clip = pair.giver.offer_image(data.clone()).unwrap();
    let offer = next_offer(&mut pair).await;
    assert_eq!(offer.clip(), clip);
    let item = &offer.items()[0];
    assert_eq!(item.name(), "clipboard.png");
    assert_eq!(item.size, data.len() as u64);
    // 旧端用 open 粘贴文件，新桌面端用 image 取回位图：两者看到同一份字节。
    assert_eq!(
        read_all(&mut offer.open(item.path.clone(), item.size, item.mtime))
            .await
            .unwrap(),
        data
    );
    assert_eq!(read_all(&mut offer.image().unwrap()).await.unwrap(), data);
    offer.ready();
    assert!(pair.giver.await_ready(Duration::from_secs(5)).await);

    let t = Temp::new("plain-png");
    let path = t.0.join("clipboard.png");
    std::fs::write(&path, &data).unwrap();
    pair.giver.offer(Arc::new(LocalFs::new(&[path])));
    assert!(next_offer(&mut pair).await.image().is_none());
    assert!(!offer.is_current());
}

#[tokio::test]
async fn only_bounded_single_file_image_offers_can_be_fetched_as_images() {
    let mut pair = pair(Some(1)).await;
    assert!(pair.giver.offer_image(bytes::Bytes::new()).is_none());
    pair.giver.offer_image(bytes::Bytes::from_static(b"png"));
    let offer = next_offer(&mut pair).await;
    // 位图也遵守中转限额。
    assert_eq!(
        read_all(&mut offer.image().unwrap()).await,
        Err(FileError::TooLarge)
    );
    for size in [0, airhand_proto::files::MAX_CLIPBOARD_PNG as u64 + 1] {
        assert!(
            pair.taker
                .handle(FileMsg::ImageOffer { clip: 2, size })
                .is_none()
        );
    }
    let entry = offer.items()[0].clone();
    let offer = pair
        .taker
        .handle(FileMsg::Offer {
            clip: 2,
            items: vec![entry],
        })
        .unwrap();
    assert!(offer.image().is_none());
}

#[tokio::test]
async fn image_offer_wait_stale_and_notice_suppression() {
    let mut pair = pair(None).await;
    let mut taker_notices = pair.taker.notices();
    let data = bytes::Bytes::from(content(512, 11));
    pair.giver.offer_image(data.clone());
    let offer1 = next_offer(&mut pair).await;

    // 1. 新 offer 到达时 wait_stale 立即唤醒
    let o1 = offer1.clone();
    let stale_task = tokio::spawn(async move { o1.wait_stale().await });
    tokio::task::yield_now().await;
    pair.giver.offer_image(bytes::Bytes::from(content(256, 12)));
    let offer2 = next_offer(&mut pair).await;
    tokio::time::timeout(Duration::from_secs(2), stale_task)
        .await
        .unwrap()
        .unwrap();

    // 2. remote_cleared() 时 wait_stale 立即唤醒
    let o2 = offer2.clone();
    let stale_task2 = tokio::spawn(async move { o2.wait_stale().await });
    tokio::task::yield_now().await;
    pair.taker.remote_cleared();
    tokio::time::timeout(Duration::from_secs(2), stale_task2)
        .await
        .unwrap()
        .unwrap();

    // 3. 使 offer1 从 giver 端过期（超过 KEEP_OFFERS=2 次后被淘汰），读取 image() 返回 Expired 但不发 FileNotice
    pair.giver.offer_image(bytes::Bytes::from(content(128, 13)));
    let _offer3 = next_offer(&mut pair).await;
    pair.giver.offer_image(bytes::Bytes::from(content(64, 14)));
    let offer4 = next_offer(&mut pair).await;
    assert_eq!(
        read_all(&mut offer1.image().unwrap()).await,
        Err(FileError::Expired)
    );
    assert!(taker_notices.try_recv().is_err());

    // 4. close() 时 wait_stale 立即唤醒
    let o4 = offer4.clone();
    let stale_task4 = tokio::spawn(async move { o4.wait_stale().await });
    tokio::task::yield_now().await;
    pair.taker.close();
    tokio::time::timeout(Duration::from_secs(2), stale_task4)
        .await
        .unwrap()
        .unwrap();

    // 5. TooLarge 仍应正常发出 FileNotice
    let mut limited_pair = self::pair(Some(1)).await;
    let mut limited_notices = limited_pair.taker.notices();
    limited_pair
        .giver
        .offer_image(bytes::Bytes::from_static(b"png"));
    let limited_offer = next_offer(&mut limited_pair).await;
    assert_eq!(
        read_all(&mut limited_offer.image().unwrap()).await,
        Err(FileError::TooLarge)
    );
    let notice = tokio::time::timeout(Duration::from_secs(2), limited_notices.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!((notice.name.as_str(), notice.error), ("clipboard.png", FileError::TooLarge));
}

#[tokio::test]
async fn a_folder_travels_on_paste() {
    let t = Temp::new("folder");
    let dir = t.0.join("photos");
    std::fs::create_dir_all(dir.join("2024").join("empty")).unwrap();
    let big = content(3 * WINDOW as usize + 12_345, 1);
    std::fs::write(dir.join("big.bin"), &big).unwrap();
    std::fs::write(dir.join("2024").join("a.txt"), b"hello").unwrap();
    std::fs::write(dir.join("2024").join("zero"), b"").unwrap();
    std::fs::write(t.0.join("note.txt"), content(1000, 2)).unwrap();
    let mut pair = pair(None).await;

    let provider = Arc::new(LocalFs::new(&[dir.clone(), t.0.join("note.txt")]));
    let clip = pair.giver.offer(provider).unwrap();
    assert!(pair.giver.awaiting_ready());
    let offer = next_offer(&mut pair).await;
    assert_eq!(offer.clip(), clip);
    assert!(offer.is_current());
    let names: Vec<_> = offer.items().iter().map(|i| (i.name(), i.kind)).collect();
    assert_eq!(
        names,
        [("photos", FileKind::Dir), ("note.txt", FileKind::File)]
    );
    offer.ready();
    assert!(pair.giver.await_ready(Duration::from_secs(5)).await);
    assert!(!pair.giver.awaiting_ready());

    let tree = offer.list(&p(&["photos"]), true).await.unwrap();
    let paths: Vec<_> = tree.iter().map(|e| (e.path.join("/"), e.kind)).collect();
    assert_eq!(
        paths,
        [
            ("2024".to_string(), FileKind::Dir),
            ("big.bin".to_string(), FileKind::File),
            ("2024/a.txt".to_string(), FileKind::File),
            ("2024/empty".to_string(), FileKind::Dir),
            ("2024/zero".to_string(), FileKind::File),
        ]
    );
    let one = offer.list(&p(&["photos", "2024"]), false).await.unwrap();
    assert_eq!(one.len(), 3);

    for e in tree.iter().filter(|e| e.kind == FileKind::File) {
        let mut path = p(&["photos"]);
        path.extend(e.path.iter().cloned());
        let mut f = offer.open(path.clone(), e.size, e.mtime);
        let got = read_all(&mut f).await.unwrap();
        let want = std::fs::read(dir.join(e.path.join("/"))).unwrap();
        assert_eq!(got.len(), want.len(), "{path:?}");
        assert!(got == want, "{path:?}");
    }
    let size = big.len() as u64;
    let mut f = offer.open(p(&["photos", "big.bin"]), size, None);
    f.seek(size - 10);
    let mut buf = [0u8; 64];
    let n = f.read(&mut buf).await.unwrap();
    assert_eq!(&buf[..n], &big[big.len() - 10..]);
    assert_eq!(f.read(&mut buf).await.unwrap(), 0);
    f.seek(5);
    let n = f.read(&mut buf).await.unwrap();
    assert!(n > 0);
    assert_eq!(&buf[..n], &big[5..5 + n]);
    drop(f);
    let note = &offer.items()[1];
    let mut f = offer.open(note.path.clone(), note.size, note.mtime);
    assert_eq!(read_all(&mut f).await.unwrap(), content(1000, 2));
}

#[tokio::test]
async fn too_much_for_the_relay_is_refused() {
    let t = Temp::new("limit");
    let dir = t.0.join("d");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a"), content(600, 3)).unwrap();
    std::fs::write(dir.join("b"), content(600, 4)).unwrap();
    std::fs::write(t.0.join("small"), content(600, 5)).unwrap();
    let mut pair = pair(Some(1000)).await;
    let mut giver_notices = pair.giver.notices();
    let mut taker_notices = pair.taker.notices();

    pair.giver
        .offer(Arc::new(LocalFs::new(std::slice::from_ref(&dir))));
    let offer = next_offer(&mut pair).await;
    let tree = offer.list(&p(&["d"]), true).await.unwrap();
    let a = &tree[0];
    let mut f = offer.open(p(&["d", "a"]), a.size, a.mtime);
    assert_eq!(read_all(&mut f).await, Err(FileError::TooLarge));
    let n = giver_notices.recv().await.unwrap();
    assert_eq!((n.name.as_str(), n.error), ("a", FileError::TooLarge));
    let n = taker_notices.recv().await.unwrap();
    assert_eq!((n.name.as_str(), n.error), ("a", FileError::TooLarge));

    pair.giver
        .offer(Arc::new(LocalFs::new(&[t.0.join("small")])));
    let offer = next_offer(&mut pair).await;
    let small = &offer.items()[0];
    let mut f = offer.open(small.path.clone(), small.size, small.mtime);
    assert_eq!(read_all(&mut f).await.unwrap(), content(600, 5));
}

#[tokio::test]
async fn changed_missing_and_replayed_requests_fail() {
    let t = Temp::new("changed");
    std::fs::write(t.0.join("f"), content(100, 6)).unwrap();
    std::fs::write(t.0.join("g"), content(100, 7)).unwrap();
    let mut pair = pair(None).await;
    pair.giver.offer(Arc::new(LocalFs::new(&[t.0.join("f")])));
    let offer = next_offer(&mut pair).await;
    let item = offer.items()[0].clone();
    std::fs::write(t.0.join("f"), content(150, 6)).unwrap();
    let mut f = offer.open(item.path.clone(), item.size, item.mtime);
    assert_eq!(read_all(&mut f).await, Err(FileError::Changed));
    let mut f = offer.open(p(&["g"]), 100, None);
    assert_eq!(read_all(&mut f).await, Err(FileError::NotFound));
    let mut f = offer.open(p(&["f", "..", "g"]), 100, None);
    assert_eq!(read_all(&mut f).await, Err(FileError::Invalid));

    pair.giver.offer(Arc::new(LocalFs::new(&[t.0.join("g")])));
    let second = next_offer(&mut pair).await;
    assert!(!offer.is_current() && second.is_current());
    pair.giver.offer(Arc::new(LocalFs::new(&[t.0.join("g")])));
    let _third = next_offer(&mut pair).await;
    let mut f = offer.open(p(&["f"]), 150, None);
    assert_eq!(read_all(&mut f).await, Err(FileError::Expired));
    let mut f = second.open(p(&["g"]), 100, None);
    assert_eq!(read_all(&mut f).await.unwrap(), content(100, 7));
    pair.taker.remote_cleared();
    assert!(!_third.is_current());

    let (tx, mut rx) = mpsc::unbounded_channel();
    let spy = Files::start(
        1,
        Paths::new(pair._conns.0.clone()),
        crate::secure::FileKeys::test_pair().0,
        None,
        ChanPeer(tx),
        mpsc::unbounded_channel().1,
    )
    .0;
    let clip = spy.offer(Arc::new(LocalFs::new(&[t.0.join("g")]))).unwrap();
    let _ = rx.recv().await;
    let fetch = |fetch| FileMsg::Fetch {
        fetch,
        clip,
        path: p(&["g"]),
        offset: 0,
        size: 100,
        mtime: None,
        until: WINDOW,
    };
    spy.handle(fetch(5));
    spy.handle(FileMsg::Cancel { fetch: 5 });
    spy.handle(fetch(5));
    let failed = loop {
        match tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
        {
            Some(FileMsg::Failed { fetch: 5, error }) => break error,
            Some(_) => continue,
            None => panic!(),
        }
    };
    assert_eq!(failed, FileError::Invalid);
}

#[tokio::test]
async fn cancelling_stops_the_giver() {
    let t = Temp::new("cancel");
    std::fs::write(t.0.join("big"), content(4 * WINDOW as usize, 8)).unwrap();
    let mut pair = pair(None).await;
    pair.giver.offer(Arc::new(LocalFs::new(&[t.0.join("big")])));
    let offer = next_offer(&mut pair).await;
    let item: FileEntry = offer.items()[0].clone();
    for _ in 0..(MAX_SERVING + 2) {
        let mut f = offer.open(item.path.clone(), item.size, item.mtime);
        let mut buf = [0u8; 1000];
        assert_eq!(f.read(&mut buf).await.unwrap(), 1000);
        drop(f);
    }
    let mut f = offer.open(item.path.clone(), item.size, item.mtime);
    assert_eq!(read_all(&mut f).await.unwrap().len(), item.size as usize);
    let serving = || serve::serving(&pair.giver.0);
    for _ in 0..100 {
        if serving() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(serving(), 0);

    let mut f = offer.open(item.path.clone(), item.size, item.mtime);
    pair.taker.close();
    assert_eq!(read_all(&mut f).await, Err(FileError::Closed));
}

#[tokio::test]
async fn blocking_reads_from_a_platform_thread() {
    let t = Temp::new("blocking");
    let data = content(WINDOW as usize + 77, 9);
    std::fs::write(t.0.join("x"), &data).unwrap();
    let mut pair = pair(None).await;
    pair.giver.offer(Arc::new(LocalFs::new(&[t.0.join("x")])));
    let offer = next_offer(&mut pair).await;
    let (done, got) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let tree = offer.list_blocking(&p(&["x"]), false);
        assert_eq!(tree.err(), Some(FileError::NotFound));
        let item = offer.items()[0].clone();
        let mut f = offer.open(item.path, item.size, item.mtime);
        let mut out = Vec::new();
        let mut buf = vec![0u8; 4096];
        loop {
            let n = f.read_blocking(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
        }
        let _ = done.send(out);
    });
    let got = tokio::time::timeout(Duration::from_secs(20), got)
        .await
        .unwrap()
        .unwrap();
    assert!(got == data);
}

#[tokio::test]
async fn malformed_listing_paths_and_final_page_overflow_are_rejected() {
    let t = Temp::new("badlist");
    std::fs::write(t.0.join("a.txt"), b"hello").unwrap();
    let (_a, b) = crate::tests::quic_pair().await;
    let (rb, _tb) = Router::start(&b);
    let (inbox_b, _reg_b) = rb.register(99);
    let (_keys_a, keys_b) = crate::secure::FileKeys::test_pair();
    let (to_a, mut from_b) = mpsc::unbounded_channel();
    let (taker, _gt) = Files::start(
        99,
        Paths::new(b.clone()),
        keys_b,
        None,
        ChanPeer(to_a),
        inbox_b.files,
    );
    let item = FileEntry {
        path: p(&["dir"]),
        kind: FileKind::Dir,
        size: 0,
        mtime: None,
        target: None,
    };
    let offer = taker
        .handle(FileMsg::Offer {
            clip: 1,
            items: vec![item],
        })
        .unwrap();

    // Inject malformed path (`..`) into listing response.
    let list_fut = tokio::spawn({
        let offer = offer.clone();
        async move { offer.list(&p(&["dir"]), false).await }
    });
    let req = match tokio::time::timeout(Duration::from_secs(2), from_b.recv())
        .await
        .unwrap()
        .unwrap()
    {
        FileMsg::List { req, .. } => req,
        other => panic!("expected List, got {other:?}"),
    };
    taker.handle(FileMsg::Listing {
        req,
        entries: vec![FileEntry {
            path: p(&[".."]),
            kind: FileKind::File,
            size: 1,
            mtime: None,
            target: None,
        }],
        next: None,
        error: None,
    });
    assert_eq!(list_fut.await.unwrap(), Err(FileError::Invalid));

    // Inject final page exceeding MAX_TREE with `next: None`.
    let list_fut = tokio::spawn({
        let offer = offer.clone();
        async move { offer.list(&p(&["dir"]), true).await }
    });
    let req = match tokio::time::timeout(Duration::from_secs(2), from_b.recv())
        .await
        .unwrap()
        .unwrap()
    {
        FileMsg::List { req, .. } => req,
        other => panic!("expected List, got {other:?}"),
    };
    let entries = (0..=airhand_proto::files::MAX_TREE)
        .map(|i| FileEntry {
            path: vec![format!("f{i}")],
            kind: FileKind::File,
            size: 1,
            mtime: None,
            target: None,
        })
        .collect();
    taker.handle(FileMsg::Listing {
        req,
        entries,
        next: None,
        error: None,
    });
    assert_eq!(list_fut.await.unwrap(), Err(FileError::TooMany));
}

#[tokio::test]
async fn invalid_fetch_does_not_brick_subsequent_fetches() {
    let t = Temp::new("invalid-fetch");
    std::fs::write(t.0.join("g"), content(100, 7)).unwrap();
    let (a, _b) = crate::tests::quic_pair().await;
    let (ra, _ta) = Router::start(&a);
    let (_inbox_a, _reg_a) = ra.register(77);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let giver = Files::start(
        77,
        Paths::new(a.clone()),
        crate::secure::FileKeys::test_pair().0,
        None,
        ChanPeer(tx),
        mpsc::unbounded_channel().1,
    )
    .0;
    let clip = giver.offer(Arc::new(LocalFs::new(&[t.0.join("g")]))).unwrap();
    let _ = rx.recv().await;
    // Malicious out-of-bounds offset with fetch = u32::MAX must not consume last_fetch!
    giver.handle(FileMsg::Fetch {
        fetch: u32::MAX,
        clip,
        path: p(&["g"]),
        offset: 500,
        size: 100,
        mtime: None,
        until: WINDOW,
    });
    match tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap()
    {
        FileMsg::Failed {
            fetch: u32::MAX,
            error: FileError::Invalid,
        } => {}
        other => panic!("unexpected {other:?}"),
    }
    // Subsequent fetch = 1 still proceeds!
    giver.handle(FileMsg::Fetch {
        fetch: 1,
        clip,
        path: p(&["g"]),
        offset: 0,
        size: 100,
        mtime: None,
        until: WINDOW,
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    giver.close();
}

#[tokio::test]
async fn mismatched_offer_kind_rejected_before_consuming_fetch_seq() {
    let t = Temp::new("kind-mismatch");
    let dir = t.0.join("d");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("child.txt"), b"hello").unwrap();
    std::fs::write(t.0.join("f"), content(100, 7)).unwrap();
    let (a, _b) = crate::tests::quic_pair().await;
    let (ra, _ta) = Router::start(&a);
    let (_inbox_a, _reg_a) = ra.register(78);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let giver = Files::start(
        78,
        Paths::new(a.clone()),
        crate::secure::FileKeys::test_pair().0,
        None,
        ChanPeer(tx),
        mpsc::unbounded_channel().1,
    )
    .0;
    let clip = giver
        .offer(Arc::new(LocalFs::new(&[dir, t.0.join("f")])))
        .unwrap();
    let _ = rx.recv().await;

    giver.handle(FileMsg::List {
        req: 1,
        clip,
        path: p(&["f"]),
        recursive: false,
        cursor: 0,
    });
    match tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap()
    {
        FileMsg::Listing {
            req: 1,
            error: Some(FileError::NotFound),
            ..
        } => {}
        other => panic!("expected Listing NotFound, got {other:?}"),
    }

    giver.handle(FileMsg::Fetch {
        fetch: u32::MAX,
        clip,
        path: p(&["d"]),
        offset: 0,
        size: 0,
        mtime: None,
        until: WINDOW,
    });
    match tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap()
    {
        FileMsg::Failed {
            fetch: u32::MAX,
            error: FileError::NotFound,
        } => {}
        other => panic!("expected Failed NotFound, got {other:?}"),
    }

    // Confirm last_fetch was not consumed by the rejected u32::MAX fetch.
    giver.handle(FileMsg::Fetch {
        fetch: 1,
        clip,
        path: p(&["f"]),
        offset: 0,
        size: 100,
        mtime: None,
        until: WINDOW,
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    while let Ok(msg) = rx.try_recv() {
        if let FileMsg::Failed {
            fetch: 1,
            error: FileError::Invalid,
        } = msg
        {
            panic!("subsequent fetch=1 unexpectedly failed with Invalid");
        }
    }
    giver.close();
}

#[tokio::test]
async fn await_ready_timeout_clears_pending_clip() {
    let mut pair = pair(None).await;
    pair.giver.offer_image(bytes::Bytes::from_static(b"png"));
    let _offer = next_offer(&mut pair).await;
    assert!(pair.giver.awaiting_ready());
    assert!(!pair.giver.await_ready(Duration::from_millis(20)).await);
    assert!(!pair.giver.awaiting_ready());
    assert!(pair.giver.await_ready(Duration::from_millis(20)).await);
}

#[tokio::test]
async fn await_ready_timeout_preserves_newer_offer() {
    let mut pair = pair(None).await;
    pair.giver.offer_image(bytes::Bytes::from_static(b"first"));
    let _offer1 = next_offer(&mut pair).await;
    assert!(pair.giver.awaiting_ready());

    let giver = pair.giver.clone();
    let waiter = tokio::spawn(async move { giver.await_ready(Duration::from_millis(40)).await });
    tokio::task::yield_now().await;

    pair.giver.offer_image(bytes::Bytes::from_static(b"second"));
    let offer2 = next_offer(&mut pair).await;

    assert!(!waiter.await.unwrap());
    assert!(pair.giver.awaiting_ready());

    offer2.ready();
    assert!(pair.giver.await_ready(Duration::from_secs(2)).await);
    assert!(!pair.giver.awaiting_ready());
}

#[cfg(feature = "console")]
#[tokio::test]
async fn forward_disk_file_between_independent_sessions() {
    use airhand_proto::files::DiskOp;
    struct Controller;
    impl disk::Disk for Controller {
        fn allowed(&self) -> bool { true }
        fn list(&self, _: &[String]) -> Result<Vec<FileEntry>, FileError> { Err(FileError::Denied) }
        fn mkdir(&self, _: &[String]) -> Result<(), FileError> { Err(FileError::Denied) }
        fn remove(&self, _: &[String], _: &FileEntry) -> Result<(), FileError> { Err(FileError::Denied) }
        fn source(&self, _: &[String], _: &FileEntry) -> Result<Arc<dyn Provider>, FileError> { Err(FileError::Denied) }
        fn create(&self, _: &[String]) -> Result<Box<dyn disk::Destination>, FileError> { Err(FileError::Denied) }
    }
    let src = pair(None).await;
    let dst = pair(None).await;
    src.taker.mount_disk(Arc::new(Controller), false);
    dst.giver.mount_disk(Arc::new(Controller), false);
    let dir = Temp::new("forward");
    let path = dir.0.join("文件.bin");
    let data = content(2_100_017, 49);
    std::fs::write(&path, &data).unwrap();
    let provider = Arc::new(LocalFs::new(&[path]));
    let entry = provider.items().remove(0);
    let source = serve::prepare(&src.giver.0, provider);
    assert!(src.taker.prepare_forward(&src.taker, source, entry.clone()).is_err());
    let clip = dst.giver.prepare_forward(&src.taker, source, entry.clone()).unwrap();
    let offer = RemoteOffer::detached(dst.taker.0.clone(), clip);
    let mut file = offer.open(entry.path.clone(), entry.size, entry.mtime);
    assert_eq!(read_all(&mut file).await.unwrap(), data);
    drop(file);
    let mut file = offer.open(entry.path.clone(), entry.size, entry.mtime);
    file.seek(12345);
    assert_eq!(read_all(&mut file).await.unwrap(), &data[12345..]);
    drop(file);
    dst.giver.disk_call(false, DiskOp::Release { clip }).await.unwrap();
    serve::release(&src.giver.0, source);
    let mut expired = offer.open(entry.path, entry.size, entry.mtime);
    assert!(read_all(&mut expired).await.is_err());
}

#[cfg(feature = "console")]
#[tokio::test]
async fn forward_clipboard_tree_only_while_both_sessions_allow_it() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let mut src = pair(None).await;
    let mut dst = pair(None).await;
    let dir = Temp::new("clipboard-forward");
    let folder = dir.0.join("folder");
    std::fs::create_dir(&folder).unwrap();
    let data = content(300_053, 3);
    std::fs::write(folder.join("a.txt"), &data).unwrap();
    src.giver.offer(Arc::new(LocalFs::new(&[folder]))).unwrap();
    let source = next_offer(&mut src).await;
    let allow = Arc::new(AtomicBool::new(true));
    let copy = Arc::new(forward::ClipboardCopy {
        source, enabled: [allow.clone(), Arc::new(AtomicBool::new(true))],
    });
    assert!(copy.open(&p(&["other"]), 0).is_err());
    dst.giver.offer(copy.clone()).unwrap();
    let offer = next_offer(&mut dst).await;
    let entry = offer.list(&p(&["folder"]), false).await.unwrap().remove(0);
    assert_eq!(entry.name(), "a.txt");
    let path = p(&["folder", "a.txt"]);
    let mut file = offer.open(path.clone(), entry.size, entry.mtime);
    assert_eq!(read_all(&mut file).await.unwrap(), data);
    allow.store(false, Ordering::Relaxed);
    assert!(copy.open(&path, 0).is_err());
    allow.store(true, Ordering::Relaxed);
    src.taker.remote_cleared();
    assert!(copy.open(&path, 0).is_err());
}
