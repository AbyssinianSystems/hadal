// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What `RasterClient` promises when things go wrong, against the fake adapter.

mod common;

use abyss_hadal_port_raster::{
    BlendMode, ColorSpace, Content, DebugOp, Depth, DocSpec, Graph, GraphDelta, Layer, LayerId, Plane, RasterClient, RasterDoc, Request,
};
use brush_model::{Brush, Point, Setting, Setup, Stroke};
use port_harness::PortError;
use port_harness::conformance::Transport;
use port_harness::device::DeviceChoice;
use port_harness::supervisor::CallOptions;
use std::sync::Arc;

const ID: LayerId = LayerId(1);

fn layer() -> Layer {
    Layer::new(ID, Content::pixels([0, 0]))
}

/// A one-tile document filled with opaque `value`.
async fn open(rc: &RasterClient, value: u8) -> RasterDoc {
    let spec = DocSpec { width: 8, height: 8, depth: Depth::U8, color_space: ColorSpace::Srgb };
    let mut doc = rc.create(spec, Graph { layers: vec![layer()] }).await.unwrap();
    let px: Arc<[u8]> = [value, value, value, 255].repeat(256 * 256).into();
    rc.write_tiles(&mut doc, ID, Plane::Pixels, vec![((0, 0), Some(px))]).await.unwrap();
    doc
}

async fn first_pixel(rc: &RasterClient, doc: &mut RasterDoc) -> Result<[u8; 4], PortError> {
    Ok(*rc.render(doc, 0, &[(0, 0)]).await?[0].1.first_chunk().unwrap())
}

fn set(layer: Layer) -> Vec<GraphDelta> {
    vec![GraphDelta::Set(layer)]
}

#[tokio::test]
async fn an_edit_abandoned_halfway_still_lands() {
    let rc = RasterClient::start(common::in_process(None, false)).await.unwrap();
    let mut doc = open(&rc, 200).await;
    {
        // Polled once, so the request is on its way, then dropped.
        let mut edit = std::pin::pin!(rc.apply(&mut doc, set(Layer { opacity: 0.0, ..layer() })));
        let first = std::future::poll_fn(|cx| std::task::Poll::Ready(edit.as_mut().poll(cx))).await;
        assert!(first.is_pending());
    }
    assert_eq!(first_pixel(&rc, &mut doc).await.unwrap(), [0; 4]);
}

#[tokio::test]
async fn an_edit_the_engine_refuses_stays_until_the_caller_goes_back() {
    let rc = RasterClient::start(common::in_process(None, false)).await.unwrap();
    let mut doc = open(&rc, 200).await;
    let before = doc.clone();
    // The fake does not declare Divide.
    let edit = set(Layer { blend: BlendMode::Divide, ..layer() });
    assert!(matches!(rc.apply(&mut doc, edit).await, Err(PortError::Unsupported(_))));
    assert_eq!(doc.graph().layers[0].blend, BlendMode::Divide);
    assert!(matches!(first_pixel(&rc, &mut doc).await, Err(PortError::Unsupported(_))));
    let mut doc = before;
    assert_eq!(first_pixel(&rc, &mut doc).await.unwrap(), [200, 200, 200, 255]);
}

#[tokio::test]
async fn a_clone_is_a_state_to_go_back_to() {
    let rc = RasterClient::start(common::in_process(None, false)).await.unwrap();
    let mut doc = open(&rc, 200).await;
    let mut before = doc.clone();
    rc.apply(&mut doc, set(Layer { opacity: 0.0, ..layer() })).await.unwrap();
    for _ in 0..2 {
        assert_eq!(first_pixel(&rc, &mut doc).await.unwrap(), [0; 4]);
        assert_eq!(first_pixel(&rc, &mut before).await.unwrap(), [200, 200, 200, 255]);
    }
}

#[tokio::test]
async fn an_edit_the_port_forbids_never_leaves_the_host() {
    let rc = RasterClient::start(common::in_process(None, false)).await.unwrap();
    let mut doc = open(&rc, 200).await;
    let invalid = |r: Result<_, PortError>| assert!(matches!(r, Err(PortError::InvalidRequest(_))), "{r:?}");
    invalid(rc.apply(&mut doc, set(Layer { opacity: 2.0, ..layer() })).await);
    invalid(rc.write_tiles(&mut doc, ID, Plane::Mask(0), vec![]).await);
    invalid(rc.write_tiles(&mut doc, ID, Plane::Pixels, vec![((0, 0), Some(vec![0; 3].into()))]).await);
    assert_eq!(doc.graph().layers[0], layer());
    assert_eq!(first_pixel(&rc, &mut doc).await.unwrap(), [200, 200, 200, 255]);
}

/// More tiles than the pool has slots, there and back.
#[tokio::test]
async fn documents_can_be_larger_than_the_pool() {
    let rc = RasterClient::start(common::in_process(None, false)).await.unwrap();
    let spec = DocSpec { width: 20 * 256, height: 1, depth: Depth::U8, color_space: ColorSpace::Srgb };
    let mut doc = rc.create(spec, Graph { layers: vec![layer()] }).await.unwrap();
    let tile = |i: i32| ((i, 0), Some([i as u8, 0, 0, 255].repeat(256 * 256).into()));
    rc.write_tiles(&mut doc, ID, Plane::Pixels, (0..20).map(tile).collect()).await.unwrap();
    let all: Vec<_> = (0..20).map(|tx| (tx, 0)).collect();
    let got = rc.render(&mut doc, 0, &all).await.unwrap();
    assert!(got.iter().enumerate().all(|(i, (at, px))| *at == (i as u32, 0) && px[0] == i as u8));
    assert_eq!(rc.pool.free_slots(), 16, "every slot is back");
}

/// A GPU whose driver takes the adapter down is left after the second time, and the user's next
/// choice starts afresh.
#[tokio::test]
async fn two_crashes_on_a_gpu_move_the_work_to_the_cpu() {
    let rc = RasterClient::start(common::launch(Transport::Process, false)).await.unwrap();
    let gpu = rc.use_device(DeviceChoice::Auto).await.unwrap();
    assert!(gpu.kind.is_gpu());
    let mut doc = open(&rc, 200).await;
    for crash in 1..=2 {
        let r = rc.client.call(Request::Debug(DebugOp::CrashNow), CallOptions::default()).await;
        assert!(matches!(r, Err(PortError::AdapterLost(_))), "{r:?}");
        assert_eq!(first_pixel(&rc, &mut doc).await.unwrap(), [200, 200, 200, 255]);
        let status = rc.device().unwrap();
        assert_eq!((status.device == gpu, status.fell_back.is_some()), (crash == 1, crash == 2), "{status:?}");
    }
    rc.use_device(DeviceChoice::Gpu { id: gpu.id.clone() }).await.unwrap();
    assert_eq!(first_pixel(&rc, &mut doc).await.unwrap(), [200, 200, 200, 255]);
    let status = rc.device().unwrap();
    assert_eq!((status.device, status.fell_back), (gpu, None));
}

/// The adapter may have changed device although nobody waited for its answer.
#[tokio::test]
async fn an_abandoned_choice_leaves_the_old_device_in_use() {
    let rc = RasterClient::start(common::launch(Transport::Process, false)).await.unwrap();
    let cpu = rc.use_device(DeviceChoice::CPU).await.unwrap();
    let mut doc = open(&rc, 200).await;
    {
        let mut choosing = std::pin::pin!(rc.use_device(DeviceChoice::Auto));
        // One poll sends the request.
        let polled = std::future::poll_fn(|cx| std::task::Poll::Ready(choosing.as_mut().poll(cx))).await;
        assert!(polled.is_pending(), "it was answered at once: {polled:?}");
    }
    assert_eq!(first_pixel(&rc, &mut doc).await.unwrap(), [200, 200, 200, 255]);
    assert_eq!(rc.device().unwrap().device, cpu);
    let on_a_cpu = rc.client.call(Request::Debug(DebugOp::LoseDevice), CallOptions::default()).await;
    assert!(matches!(on_a_cpu, Err(PortError::Unsupported(_))), "the adapter runs on the GPU: {on_a_cpu:?}");
}

fn stroke(points: usize) -> (Setup, Vec<Point>) {
    let brush = Brush { color: [1.0, 0.0, 0.0], ..Brush::default().with(Setting::Flow, 0.3) };
    (Setup { brush, ..Setup::default() }, (0..points).map(|i| Point::new(i as f32, 4.0, i as f32 * 8.0)).collect())
}

/// What `doc` has on its layer once a whole stroke is painted.
async fn painted(rc: &RasterClient, doc: &mut RasterDoc) -> Arc<[u8]> {
    let (setup, points) = stroke(8);
    rc.paint(doc, ID, Plane::Pixels, &Stroke { setup, points }, [None, None, None]).await.unwrap();
    doc.tiles(ID, Plane::Pixels).unwrap()[&(0, 0)].clone()
}

#[tokio::test]
async fn points_whose_call_was_abandoned_count_once() {
    let rc = RasterClient::start(common::in_process(None, false)).await.unwrap();
    let want = painted(&rc, &mut open(&rc, 200).await).await;
    let mut doc = open(&rc, 200).await;
    let (setup, points) = stroke(8);
    rc.begin_stroke(&mut doc, ID, Plane::Pixels, setup, [None, None, None]).await.unwrap();
    {
        let mut add = std::pin::pin!(rc.add_points(&mut doc, &points[..5]));
        let first = std::future::poll_fn(|cx| std::task::Poll::Ready(add.as_mut().poll(cx))).await;
        assert!(first.is_pending());
    }
    rc.add_points(&mut doc, &points[5..]).await.unwrap();
    rc.end_stroke(&mut doc).await.unwrap();
    assert!(!doc.is_painting());
    assert!(doc.tiles(ID, Plane::Pixels).unwrap()[&(0, 0)] == want);
}

#[tokio::test]
async fn an_open_stroke_moves_with_its_clone_and_keeps_edits_out() {
    let rc = RasterClient::start(common::in_process(None, false)).await.unwrap();
    let mut doc = open(&rc, 200).await;
    let mut before = doc.clone();
    let (setup, points) = stroke(8);
    rc.begin_stroke(&mut doc, ID, Plane::Pixels, setup.clone(), [None, None, None]).await.unwrap();
    rc.add_points(&mut doc, &points).await.unwrap();
    let invalid = |r: Result<_, PortError>| assert!(matches!(r, Err(PortError::InvalidRequest(_))), "{r:?}");
    invalid(rc.apply(&mut doc, vec![]).await);
    invalid(rc.write_tiles(&mut doc, ID, Plane::Pixels, vec![]).await);
    invalid(rc.begin_stroke(&mut doc, ID, Plane::Pixels, setup, [None, None, None]).await.map(|()| vec![]));
    for _ in 0..2 {
        assert_eq!(first_pixel(&rc, &mut before).await.unwrap(), [200, 200, 200, 255]);
        assert_ne!(first_pixel(&rc, &mut doc).await.unwrap(), [200, 200, 200, 255]);
    }
    rc.cancel_stroke(&mut doc).await.unwrap();
    assert_eq!(first_pixel(&rc, &mut doc).await.unwrap(), [200, 200, 200, 255]);
    invalid(rc.end_stroke(&mut doc).await);
}

#[tokio::test]
async fn warming_up_leaves_no_trace_and_works_while_a_document_is_open() {
    let rc = RasterClient::start(common::in_process(None, false)).await.unwrap();
    rc.warm_up().await.unwrap();
    let mut doc = open(&rc, 200).await;
    rc.warm_up().await.unwrap();
    assert_eq!(first_pixel(&rc, &mut doc).await.unwrap(), [200, 200, 200, 255]);
}
