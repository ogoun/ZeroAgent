//! Cumulative snapshots to the explicitly configured local OTLP collector.
use super::{dialog::Session, metrics};
use std::io;
use std::num::NonZeroU16;
use std::time::Duration;
use za_web::MetricsCollector;

pub(super) struct Exporter(MetricsCollector);

impl Exporter {
    pub(super) fn new(port: NonZeroU16) -> io::Result<Self> {
        let mut instance = [0u8; 16];
        getrandom::fill(&mut instance)
            .map_err(|_| io::Error::other("нет источника случайных чисел"))?;
        MetricsCollector::new(port, u128::from_be_bytes(instance)).map(Self)
    }

    // One in-flight request. The server select drops this future on shutdown.
    pub(super) async fn run(&self, session: &Session) {
        let mut timer = tokio::time::interval(Duration::from_secs(10));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut healthy = true;
        loop {
            timer.tick().await;
            let accepted = self.0.publish(&metrics::samples(session)).await;
            if healthy && !accepted {
                tracing::warn!("локальный приёмник OTLP не подтвердил все метрики");
            } else if !healthy && accepted {
                tracing::info!("локальный приёмник OTLP снова доступен");
            }
            healthy = accepted;
        }
    }
}
