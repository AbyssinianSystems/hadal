// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the host client promises whatever the adapter does.

mod common;

use abyss_hadal_port_video::{Clip, ClipId, Rate, Reply, Request, Source, Time, Timeline, Track, VideoClient, VideoPort};
use abyss_hadal_port_video_conformance::fake::FakeEngine;
use abyss_hadal_port_video_conformance::films::film_called;
use port_harness::PortError;
use port_harness::adapter::{Handler, RequestCtx};
use port_harness::supervisor::Launch;
use port_harness::wire::Hello;
use std::sync::Arc;
use std::time::Duration;

/// Refuses timelines with more than one clip, as an engine might for reasons of its own, and takes its time
/// over the others.
struct Picky(FakeEngine);

impl Handler<VideoPort> for Picky {
    fn hello(&self) -> Hello {
        self.0.hello()
    }

    fn handle(&self, req: Request, ctx: &RequestCtx<'_, VideoPort>) -> Result<Reply, PortError> {
        if let Request::SetTimeline { timeline, .. } = &req {
            std::thread::sleep(Duration::from_millis(50));
            if timeline.clips().count() > 1 {
                return Err(PortError::EngineError("one clip is enough".into()));
            }
        }
        self.0.handle(req, ctx)
    }
}

async fn start() -> (VideoClient, Source, tempfile::TempDir) {
    let make = || Box::new(Picky(FakeEngine::new(None, false))) as Box<dyn Handler<VideoPort>>;
    let vc = VideoClient::start(Launch::InProcess(Arc::new(make))).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("one.mov");
    std::fs::write(&path, film_called("one").file(false).bytes).unwrap();
    let source = vc.open(&path).await.unwrap();
    (vc, source, dir)
}

fn timeline(source: &Source, starts: &[u64]) -> Timeline {
    let clip = |(i, &start): (usize, &u64)| Clip { id: ClipId(i as u64), source: source.id, start, frames: 10, from: Time::ZERO };
    let video = vec![Track { clips: starts.iter().enumerate().map(clip).collect() }];
    Timeline { width: 128, height: 64, rate: Rate::new(30, 1), sample_rate: 48_000, video, sound: vec![] }
}

/// Polls a future once and drops it.
async fn give_up<F: Future>(f: F) {
    let mut f = Box::pin(f);
    std::future::poll_fn(|cx| {
        let _ = f.as_mut().poll(cx);
        std::task::Poll::Ready(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_timeline_the_engine_refuses_leaves_the_old_one() {
    let (vc, source, _dir) = start().await;
    let good = timeline(&source, &[0]);
    let doc = vc.create(good.clone()).await.unwrap();
    let before = vc.picture(&doc, 3, 0).await.unwrap();
    assert!(matches!(vc.set_timeline(&doc, timeline(&source, &[5, 20])).await, Err(PortError::EngineError(_))));
    assert_eq!(vc.timeline(&doc), Some(good));
    assert_eq!(vc.picture(&doc, 3, 0).await.unwrap(), before);
    // Refused from the start: there is no such timeline.
    assert!(vc.create(timeline(&source, &[5, 20])).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dropped_edit_still_comes_before_the_next_picture() {
    let (vc, source, _dir) = start().await;
    let doc = vc.create(timeline(&source, &[0])).await.unwrap();
    let first = vc.picture(&doc, 0, 0).await.unwrap();
    let new = timeline(&source, &[7]);
    give_up(vc.set_timeline(&doc, new.clone())).await;
    assert_eq!(vc.picture(&doc, 7, 0).await.unwrap(), first);
    assert_eq!(vc.timeline(&doc), Some(new));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slots_come_back_and_calls_wait_for_them() {
    let (vc, source, _dir) = start().await;
    let all = vc.pool.free_slots();
    // One of these takes 32 of the 40 slots.
    let doc = vc.create(Timeline { width: 4096, height: 4096, ..timeline(&source, &[0]) }).await.unwrap();
    for frame in 0..3 {
        give_up(vc.picture(&doc, 100 + frame, 0)).await;
    }
    let (a, b, c) = tokio::join!(vc.picture(&doc, 200, 0), vc.picture(&doc, 201, 0), vc.sound(&doc, 0, 100));
    assert_eq!(a.unwrap().px.len(), 4096 * 4096 * 4);
    b.unwrap();
    assert_eq!(c.unwrap(), vec![0.0; 200]);
    for _ in 0..200 {
        if vc.pool.free_slots() == all {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{} of {all} slots are free", vc.pool.free_slots());
}
