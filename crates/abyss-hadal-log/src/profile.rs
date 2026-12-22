// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Timing from `tracing` spans (ADR-030): [`SpanProbe`] hands chosen spans' times to the caller,
//! and [`chrome_layer`] writes every span to a timeline file.

use std::path::Path;
use std::time::Instant;
use tracing::span::Id;
use tracing::{Level, Metadata, Subscriber};
use tracing_subscriber::filter::filter_fn;
use tracing_subscriber::layer::Context;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::{Layer, filter::LevelFilter};

/// Target of Hadal's own spans that exist only for timing. The logs leave them out.
pub const TIMING_TARGET: &str = "hadal::timing";

/// What a [`SpanProbe`] calls with a span's name and when it was entered and left.
pub type SpanSink = Box<dyn Fn(&'static str, Instant, Instant) + Send + Sync>;

/// Times the spans named in `names` from the crate `krate`, on whichever thread they run. The
/// sink runs inside the subscriber: it must not log.
pub struct SpanProbe {
    pub krate: &'static str,
    pub names: &'static [&'static str],
    pub sink: SpanSink,
}

fn from_crate(target: &str, krate: &str) -> bool {
    target.strip_prefix(krate).is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
}

/// Whether the logs should ignore this: spans that only time things (wgpu's profiling scopes and
/// [`TIMING_TARGET`]). Otherwise `HADAL_LOG=info` would prefix every line logged inside one.
pub(crate) fn is_timing_span(m: &Metadata<'_>) -> bool {
    m.is_span() && (m.target() == TIMING_TARGET || ["wgpu", "wgpu_core", "wgpu_hal"].iter().any(|k| from_crate(m.target(), k)))
}

impl SpanProbe {
    /// The probe as a layer. Spans it does not name stay switched off at their call sites.
    pub(crate) fn layer<S>(self) -> impl Layer<S>
    where
        S: Subscriber + for<'a> LookupSpan<'a>,
    {
        let (krate, names) = (self.krate, self.names);
        let wanted = move |m: &Metadata<'_>| m.is_span() && names.contains(&m.name()) && from_crate(m.target(), krate);
        ProbeLayer(self.sink).with_filter(filter_fn(wanted).with_max_level_hint(LevelFilter::INFO))
    }
}

struct ProbeLayer(SpanSink);

struct Entered(Instant);

impl<S> Layer<S> for ProbeLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_enter(&self, id: &Id, ctx: Context<'_, S>) {
        if let Some(span) = ctx.span(id) {
            span.extensions_mut().replace(Entered(Instant::now()));
        }
    }

    fn on_exit(&self, id: &Id, ctx: Context<'_, S>) {
        let end = Instant::now();
        let Some(span) = ctx.span(id) else { return };
        let entered = span.extensions_mut().remove::<Entered>();
        if let Some(Entered(start)) = entered {
            (self.0)(span.name(), start, end);
        }
    }
}

/// Writes a Chrome trace (JSON, for Perfetto or `chrome://tracing`) to `path`: Hadal's timing
/// spans, wgpu's profiling scopes and every event at info or above. The file is complete once
/// the guard drops.
pub(crate) fn chrome_layer<S>(path: &Path) -> std::io::Result<(impl Layer<S> + use<S>, tracing_chrome::FlushGuard)>
where
    S: Subscriber + for<'a> LookupSpan<'a> + Send + Sync,
{
    let file = std::fs::File::create(path)?;
    let (layer, guard) = tracing_chrome::ChromeLayerBuilder::new().writer(file).include_args(true).build();
    let wanted = filter_fn(|m: &Metadata<'_>| *m.level() <= Level::INFO).with_max_level_hint(LevelFilter::INFO);
    Ok((layer.with_filter(wanted), guard))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tracing_subscriber::layer::SubscriberExt;

    #[test]
    fn a_probe_times_only_the_spans_it_names() {
        let seen = Arc::new(Mutex::new(vec![]));
        let sink = seen.clone();
        let probe = SpanProbe {
            krate: "wgpu_core",
            names: &["Surface::present"],
            sink: Box::new(move |name, start, end| sink.lock().unwrap().push((name, end - start))),
        };
        tracing::subscriber::with_default(tracing_subscriber::registry().with(probe.layer()), || {
            tracing::info_span!(target: "wgpu_core::present", "Surface::present").in_scope(|| std::thread::sleep(Duration::from_millis(5)));
            assert!(tracing::info_span!(target: "wgpu_core::present", "Queue::submit").is_disabled(), "another name");
            assert!(tracing::info_span!(target: "wgpu_core_x", "Surface::present").is_disabled(), "another crate");
        });
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "{seen:?}");
        assert!(seen[0].0 == "Surface::present" && seen[0].1 >= Duration::from_millis(5), "{seen:?}");
    }

    #[test]
    fn a_trace_file_holds_spans_and_events() {
        let path = std::env::temp_dir().join(format!("hadal-trace-test-{}.json", std::process::id()));
        let (layer, guard) = chrome_layer(&path).unwrap();
        tracing::subscriber::with_default(tracing_subscriber::registry().with(layer), || {
            tracing::info_span!(target: TIMING_TARGET, "update").in_scope(|| tracing::info!("inside"));
            tracing::debug!("too fine");
        });
        drop(guard);
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(text.contains(r#""name":"update""#) && text.contains("inside"), "{text}");
        assert!(!text.contains("too fine"), "{text}");
        assert!(text.trim_end().ends_with(']'), "closed: {text}");
    }
}
